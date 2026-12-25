//! The door beside a room whose host lets its friends see it: where it is
//! told, who is let as far as the invite, and how a friend knocks.
//!
//! The door is an endpoint of its own, under a key made for it, which is
//! told nowhere: neither the room's key nor the install's is seen by who
//! dials it. A friend finds it by what stands in the lookup under the name
//! of the two ([`Kept::sign_of`]), and is handed the invite once it proved
//! who it is ([`Meeting`]). Anyone else is told nothing, and cannot tell
//! being no friend from having said something wrong.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use iroh::address_lookup::{
    PkarrRelayClient, DEFAULT_PKARR_TTL, DEFAULT_REPUBLISH_INTERVAL, N0_DNS_PKARR_RELAY_PROD,
};
use iroh::dns::DnsResolver;
use iroh::endpoint::{presets, Connection, Incoming, QuicTransportConfig, RecvStream, SendStream, VarInt};
use iroh::endpoint_info::{EndpointData, EndpointInfo, UserData};
use iroh::tls::{default_provider, CaTlsConfig};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, TransportAddr};
use tokio::sync::{oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;
use tokio::time::timeout;

use super::super::{note, Invite};
use super::book::{Book, FriendId, Kept};
use super::meeting::{Meeting, News};
use super::proof::{Line, Place, Role};

/// What the two ends of a door agree to speak.
const ALPN: &[u8] = b"618player/friends/1";
/// The bytes of a letter at a door, at most: a greeting of one tag, a
/// signature and an invite are far fewer.
const MOST_LETTER: usize = 512;
/// The bytes an end takes of what the other sent and it has not read yet.
const WINDOW: u32 = 4 * 1024;
/// Who may be at a door at once, and how long each may take.
const MOST_KNOCKING: usize = 8;
const KNOCK_TIME: Duration = Duration::from_secs(8);
/// How long the lookup has to answer.
const ASK_TIME: Duration = Duration::from_secs(8);
/// How long a door has to be reachable from outside, and how long until it
/// is tried again when it could not be opened.
const ONLINE_TIME: Duration = Duration::from_secs(20);
const AGAIN_TIME: Duration = Duration::from_secs(60);
/// How often it is looked at whether the door is still where its friends
/// were told.
const MOVED_TIME: Duration = Duration::from_secs(15);
/// How long it may take to tell every friend that the door is gone.
const HIDE_TIME: Duration = Duration::from_millis(1500);
/// What stands in the lookup before the key of a door, and in place of it
/// when there is none.
const DOOR: &str = "door1 ";
const NO_DOOR: &str = "none";

/// Where friends' doors are told and looked up.
#[derive(Debug, Clone)]
pub(super) enum Board {
    /// n0's lookup, in which every endpoint of a room's stands too. It is
    /// asked itself, over HTTPS, and not through DNS: what a server on the
    /// way remembers, that there was no door a while ago, would keep one
    /// from being seen, and whoever runs it would read whom this player
    /// asks after.
    N0(PkarrRelayClient),
    /// A folder on this computer, for working on the app: nothing reaches
    /// the network, and neither does an endpoint made for it.
    Folder(PathBuf),
}

/// What the board says of a friend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Told {
    /// Its door is there.
    Door(EndpointAddr),
    /// It has none.
    Nothing,
    /// The board could not be asked, or knows nothing of it.
    Unknown,
}

impl Board {
    /// The lookup; or a folder where rooms are kept to this computer too
    /// (`PLAYER618_ROOM_PORT`), in a build for working on the app.
    ///
    /// What reaches the lookup lives on the runtime it is made on, and so is
    /// made anew for each.
    pub(super) fn of_this_build() -> Result<Self, String> {
        if cfg!(debug_assertions)
            && let Ok(port) = std::env::var("PLAYER618_ROOM_PORT")
            && let Ok(port) = port.parse::<u16>()
        {
            let folder = std::env::temp_dir().join(format!("618player-friends-{port}"));
            return Ok(Self::Folder(folder));
        }
        Self::n0()
    }

    pub(super) fn n0() -> Result<Self, String> {
        Self::lookup_at(N0_DNS_PKARR_RELAY_PROD)
    }

    pub(super) fn lookup_at(url: &str) -> Result<Self, String> {
        let url = url
            .parse()
            .map_err(|_| "the lookup's address does not read".to_owned())?;
        let tls = CaTlsConfig::default()
            .client_config(default_provider())
            .map_err(|error| error.to_string())?;
        Ok(Self::N0(PkarrRelayClient::new(url, tls, DnsResolver::new())))
    }

    /// An endpoint for a door, or to knock at one with: it stands in no
    /// lookup under its own key.
    pub(super) async fn endpoint(&self, opens: bool) -> Result<Endpoint, String> {
        let builder = Endpoint::builder(presets::Minimal).transport_config(transport(opens));
        let builder = match self {
            Self::N0(_) => builder.relay_mode(RelayMode::Default),
            Self::Folder(_) => builder
                .relay_mode(RelayMode::Disabled)
                .clear_ip_transports()
                .bind_addr((Ipv4Addr::LOCALHOST, 0))
                .map_err(|error| error.to_string())?,
        };
        let builder = if opens { builder.alpns(vec![ALPN.to_vec()]) } else { builder };
        builder.bind().await.map_err(|error| error.to_string())
    }

    /// Has the board say under `sign` that the door is at `door`, or that
    /// there is none.
    pub(super) async fn tell(&self, sign: &SecretKey, door: Option<&EndpointAddr>) -> Result<(), String> {
        let said = match door {
            Some(door) => format!("{DOOR}{}", door.id.to_z32()),
            None => NO_DOOR.to_owned(),
        };
        let said = UserData::try_from(said).map_err(|error| error.to_string())?;
        // In the lookup the relay alone: the ends find the straight way
        // between them, and no address of this player's stands there.
        let keeps = |at: &&TransportAddr| at.is_relay() || matches!(self, Self::Folder(_));
        let at: Vec<TransportAddr> =
            door.map_or_else(Vec::new, |door| door.addrs.iter().filter(keeps).cloned().collect());
        let info = EndpointInfo::from_parts(
            sign.public(),
            EndpointData::new(at).with_user_data(said),
        );
        match self {
            Self::Folder(folder) => std::fs::create_dir_all(folder)
                .and_then(|()| {
                    let path = folder.join(sign.public().to_z32());
                    let scratch = path.with_extension("tmp");
                    std::fs::write(&scratch, info.to_txt_strings().join("\n"))?;
                    std::fs::rename(&scratch, &path)
                })
                .map_err(|error| error.to_string()),
            Self::N0(client) => {
                let packet = info
                    .to_pkarr_signed_packet(sign, DEFAULT_PKARR_TTL)
                    .map_err(|error| error.to_string())?;
                // It has no limit of its own, and holds up the others.
                match timeout(ASK_TIME, client.publish(&packet)).await {
                    Ok(told) => told.map_err(|error| error.to_string()),
                    Err(_) => Err(format!("the lookup did not answer within {ASK_TIME:?}")),
                }
            }
        }
    }

    /// What the board says under the name `sign`.
    pub(super) async fn ask(&self, sign: EndpointId) -> Told {
        let info = match self {
            // One who never had a door, or not for days, has nothing there,
            // which is told as any other failure is: it shows nothing.
            Self::N0(client) => match timeout(ASK_TIME, client.resolve(sign)).await {
                Ok(Ok(packet)) => match EndpointInfo::from_pkarr_signed_packet(&packet) {
                    Ok(info) => info,
                    Err(_) => return Told::Unknown,
                },
                _ => return Told::Unknown,
            },
            Self::Folder(folder) => {
                let said = match std::fs::read_to_string(folder.join(sign.to_z32())) {
                    Ok(said) => said,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => return Told::Nothing,
                    Err(_) => return Told::Unknown,
                };
                match EndpointInfo::from_txt_lookup(format!("_iroh.{}.", sign.to_z32()), said.lines()) {
                    Ok(info) => info,
                    Err(_) => return Told::Unknown,
                }
            }
        };
        let door = info
            .user_data()
            .and_then(|said| said.as_ref().strip_prefix(DOOR))
            .and_then(|door| EndpointId::from_z32(door).ok());
        match door {
            Some(id) => Told::Door(EndpointAddr {
                id,
                addrs: match self {
                    Self::N0(_) => dialed(info.addrs()),
                    Self::Folder(_) => info.addrs().cloned().collect(),
                },
            }),
            None => Told::Nothing,
        }
    }
}

/// Of the addresses a friend wrote into the lookup, those that are dialed:
/// the relays rooms use. A friend writes there what it likes, and this
/// player is not to be sent to an address of its choosing, in this player's
/// own network least of all.
pub(super) fn dialed<'a>(
    written: impl Iterator<Item = &'a TransportAddr>,
) -> BTreeSet<TransportAddr> {
    let known = RelayMode::Default.relay_map();
    written
        .filter(|at| matches!(at, TransportAddr::Relay(url) if known.contains(url)))
        .cloned()
        .collect()
}

/// What an end of a door takes of the other, from the first packet on: a
/// door one stream it is spoken to on, and who knocks none it did not open.
fn transport(opens: bool) -> QuicTransportConfig {
    let window = VarInt::from_u32(WINDOW);
    QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(VarInt::from_u32(u32::from(opens)))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .stream_receive_window(window)
        .receive_window(window)
        .datagram_receive_buffer_size(None)
        .build()
}

/// What a door is closed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shut {
    /// The room is shown no longer.
    ForGood,
    /// Another door to the room takes its place: what stands under a
    /// friend's name is written over by that one. Only who is a friend no
    /// more is told that there is none.
    Moved,
}

/// A door that is open, or being opened.
pub(super) struct Open {
    close: oneshot::Sender<Shut>,
    task: JoinHandle<Left>,
}

/// The names a door that moved left standing, each with its key: the one
/// that takes its place writes over them, or takes them down.
pub(super) type Left = HashMap<FriendId, SecretKey>;

impl Open {
    /// Opens a door to the room of `invite` for the friends in `book`, in
    /// place of one that `left` something behind.
    pub(super) fn start(invite: Invite, book: Book, board: Board, left: Left) -> Self {
        let (close, closed) = oneshot::channel();
        Self {
            close,
            task: tokio::spawn(keep(invite, book, board, left, closed)),
        }
    }

    /// Closes it: nobody is let in from here on, and the lookup says so as
    /// far as it can be reached in a moment.
    pub(super) async fn shut(self, why: Shut) -> Left {
        let _ = self.close.send(why);
        self.task.await.unwrap_or_default()
    }
}

/// Keeps a door open until it is to be closed: what it leaves standing.
async fn keep(
    invite: Invite,
    book: Book,
    board: Board,
    left: Left,
    mut closed: oneshot::Receiver<Shut>,
) -> Left {
    let mut signs = Signs {
        board: board.clone(),
        up: left,
    };
    let opened = tokio::select! {
        endpoint = open(&board) => Ok(endpoint),
        why = &mut closed => Err(why.unwrap_or(Shut::ForGood)),
    };
    let endpoint = match opened {
        Ok(endpoint) => endpoint,
        // What the door before it left stands there still.
        Err(why) => return signs.hide(why, &book).await,
    };
    note("friends are shown the room");
    let telling = Arc::new(tokio::sync::Mutex::new(signs));
    let told = tokio::spawn(tell_friends(Arc::clone(&telling), endpoint.clone(), book.clone()));
    let knocking = Arc::new(Semaphore::new(MOST_KNOCKING));
    let why = loop {
        tokio::select! {
            why = &mut closed => break why.unwrap_or(Shut::ForGood),
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { break Shut::ForGood };
                match Arc::clone(&knocking).try_acquire_owned() {
                    Ok(permit) => {
                        let me = endpoint.id();
                        tokio::spawn(answer(incoming, me, invite.clone(), book.clone(), permit));
                    }
                    Err(_) => incoming.refuse(),
                }
            }
        }
    };
    told.abort();
    // What it was in the middle of telling is let go of by now.
    let _ = told.await;
    let mut signs = telling.lock().await;
    // Both at once: an endpoint takes its time to close on a bad network,
    // longer than an app that goes waits.
    let (left, ()) = tokio::join!(signs.hide(why, &book), endpoint.close());
    note(match why {
        Shut::ForGood => "friends are no longer shown the room",
        Shut::Moved => "friends are shown the room by another door",
    });
    left
}

/// The endpoint of a door, once it can be reached from outside: however long
/// that takes.
async fn open(board: &Board) -> Endpoint {
    loop {
        let why = match board.endpoint(true).await {
            Ok(endpoint) => {
                let reached = matches!(board, Board::Folder(_))
                    || timeout(ONLINE_TIME, endpoint.online()).await.is_ok();
                if reached {
                    return endpoint;
                }
                endpoint.close().await;
                format!("no relay was reached within {ONLINE_TIME:?}")
            }
            Err(why) => why,
        };
        note(format_args!("friends are not shown the room: {why}"));
        tokio::time::sleep(AGAIN_TIME).await;
    }
}

/// What a door's host has the board say, a name for each friend.
struct Signs {
    board: Board,
    /// The friends whose names it stands under, each with its key.
    up: HashMap<FriendId, SecretKey>,
}

impl Signs {
    /// Has the board say that there is no door, as far as it is closed for
    /// good (`why`): what is left to the one that takes its place.
    async fn hide(&mut self, why: Shut, book: &Book) -> Left {
        let stay: Vec<FriendId> = match why {
            Shut::ForGood => Vec::new(),
            Shut::Moved => book.friends().iter().map(|friend| friend.id).collect(),
        };
        let left = self.up.iter().filter(|(id, _)| stay.contains(id));
        let left = left.map(|(id, sign)| (*id, sign.clone())).collect();
        let _ = timeout(HIDE_TIME, self.take_down(&stay)).await;
        left
    }

    /// Has every friend told where the door is, and who is a friend no more
    /// that there is none: whether all of it was said.
    async fn put_up(&mut self, me: FriendId, friends: &[Kept], door: &EndpointAddr) -> bool {
        let mut said = true;
        let signs: HashMap<FriendId, SecretKey> =
            friends.iter().map(|kept| (kept.id(), kept.sign_of(me))).collect();
        // One trusted anew has another name.
        let gone: Vec<FriendId> = self
            .up
            .iter()
            .filter(|&(id, had)| {
                signs.get(id).is_none_or(|sign| sign.to_bytes() != had.to_bytes())
            })
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            if let Some(sign) = self.up.get(&id) {
                match self.board.tell(sign, None).await {
                    Ok(()) => drop(self.up.remove(&id)),
                    Err(_) => said = false,
                }
            }
        }
        for (id, sign) in signs {
            if self.up.contains_key(&id) && self.up[&id].to_bytes() != sign.to_bytes() {
                // Its old name still says there is a door: that goes first.
                continue;
            }
            // Noted before it is told: cut short, it may stand there.
            self.up.insert(id, sign.clone());
            if let Err(error) = self.board.tell(&sign, Some(door)).await {
                note(format_args!("a friend could not be told of the room: {error}"));
                said = false;
            }
        }
        said
    }

    /// Has the board say that there is no door to everyone but those who
    /// `stay`: all at once, as there is only a moment for it.
    async fn take_down(&mut self, stay: &[FriendId]) {
        let mut telling = tokio::task::JoinSet::new();
        for (_, sign) in self.up.drain().filter(|(id, _)| !stay.contains(id)) {
            let board = self.board.clone();
            telling.spawn(async move { board.tell(&sign, None).await });
        }
        while telling.join_next().await.is_some() {}
    }
}

/// Keeps the board saying where the door is: anew when the friends change or
/// the door has moved, and every so often, as what stands there does not
/// stand for ever.
async fn tell_friends(signs: Arc<tokio::sync::Mutex<Signs>>, endpoint: Endpoint, book: Book) {
    let mut changes = book.changes();
    loop {
        let Some(held) = book.me() else { return };
        let me = FriendId(*held.key().public().as_bytes());
        drop(held);
        let door = endpoint.addr();
        let said = signs.lock().await.put_up(me, &book.kept(), &door).await;
        let again = tokio::time::sleep(if said { DEFAULT_REPUBLISH_INTERVAL } else { AGAIN_TIME });
        tokio::pin!(again);
        loop {
            tokio::select! {
                () = &mut again => break,
                changed = changes.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    break;
                }
                () = tokio::time::sleep(MOVED_TIME) => {
                    let relays = |at: &EndpointAddr| at.relay_urls().cloned().collect::<Vec<_>>();
                    if relays(&endpoint.addr()) != relays(&door) {
                        break;
                    }
                }
            }
        }
    }
}

/// Answers one who knocks: with the invite when it is a friend, and with
/// nothing otherwise.
async fn answer(
    incoming: Incoming,
    me: EndpointId,
    invite: Invite,
    book: Book,
    _permit: OwnedSemaphorePermit,
) {
    let _ = timeout(KNOCK_TIME, async {
        let connection = incoming.await.ok()?;
        let handed = hand(&connection, me, &invite, &book).await;
        if handed.is_some() {
            // Who knocked closes once it has read the invite.
            connection.closed().await;
        }
        // The same to everyone who is handed nothing, whatever it said.
        connection.close(VarInt::from_u32(0), b"");
        handed
    })
    .await;
}

/// Hands `invite` to who knocked, if that proves to be a friend.
pub(super) async fn hand(connection: &Connection, me: EndpointId, invite: &Invite, book: &Book) -> Option<()> {
    let (mut send, mut recv) = connection.accept_bi().await.ok()?;
    let line = Line::of(connection, me, Role::Host, Place::Door)?;
    let mut meeting = Meeting::new(book.clone(), line, "");
    let known = meeting.greeted(&read(&mut recv).await?)?;
    write(&mut send, &known).await?;
    meeting.hear(&read(&mut recv).await?);
    // Not one who was let go of as it stood here.
    meeting.friend()?;
    write(&mut send, &invite.to_string()).await?;
    send.finish().ok()
}

/// Knocks at the door the board says `friend` has: the invite it hands out.
/// None when nobody is there, or nobody who proves to be the friend.
pub(super) async fn knock(
    endpoint: &Endpoint,
    door: EndpointAddr,
    friend: &Kept,
    book: &Book,
) -> Option<Invite> {
    timeout(KNOCK_TIME, async {
        let connection = endpoint.connect(door, ALPN).await.ok()?;
        let handed = async {
            let (mut send, mut recv) = connection.open_bi().await.ok()?;
            let line = Line::of(&connection, endpoint.id(), Role::Guest, Place::Door)?;
            let mut meeting = Meeting::new(book.clone(), line, "");
            write(&mut send, &meeting.greeting_to(friend)).await?;
            let said = meeting.hear(&read(&mut recv).await?);
            if !matches!(said.news, Some(News::Recognised(host)) if host.id() == friend.id()) {
                return None;
            }
            write(&mut send, said.letters.first()?).await?;
            Invite::read(&read(&mut recv).await?)
        }
        .await;
        connection.close(VarInt::from_u32(0), b"");
        handed
    })
    .await
    .ok()
    .flatten()
}

async fn write(send: &mut SendStream, letter: &str) -> Option<()> {
    let length = u16::try_from(letter.len()).ok()?;
    send.write_all(&length.to_be_bytes()).await.ok()?;
    send.write_all(letter.as_bytes()).await.ok()
}

async fn read(recv: &mut RecvStream) -> Option<String> {
    let mut length = [0; 2];
    recv.read_exact(&mut length).await.ok()?;
    let length = usize::from(u16::from_be_bytes(length));
    if length > MOST_LETTER {
        return None;
    }
    let mut letter = vec![0; length];
    recv.read_exact(&mut letter).await.ok()?;
    String::from_utf8(letter).ok()
}
