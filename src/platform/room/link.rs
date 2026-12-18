//! What carries a room between players: iroh. Each player of a room is an
//! endpoint, found by its key alone (the n0 lookup) and reached straight
//! through the routers between the two where that works, through n0's
//! relays where it does not; either way only the two read what is sent.
//!
//! The host's endpoint lives as long as its room, under a key made for it:
//! an invite is of no use once its room is closed. A guest connects, shows
//! the invite's secret ([`Frame::Ask`]) and waits for the host's user. Who
//! does not show the secret is turned away unasked, and nobody is told
//! anything of the room before the host accepts them.
//!
//! The link's thread waits for a room to be opened or joined, and runs a
//! runtime only while there is one.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use iroh::endpoint::{
    presets, ApplicationClose, Connection, ConnectionError, Incoming, RecvStream, SendStream,
    VarInt,
};
use iroh::{Endpoint, EndpointAddr, EndpointId};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::{oneshot, watch, OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

use super::wire::{self, Frame};
use super::{note, Carrying, Command, Event, Heard, Invite, KEY_LENGTH, SECRET_LENGTH};

/// What the two ends of a room's connection agree to speak.
const ALPN: &[u8] = b"618player/room/1";

/// Why a connection was closed, as its other end reads it.
const REFUSED: u32 = 1;
const FULL: u32 = 2;
const REMOVED: u32 = 3;
const CLOSED: u32 = 4;

/// Who asks and who is in, at most; and who may be connecting, not yet
/// having shown the invite, at once.
const MOST_PEOPLE: usize = 16;
const MOST_ADMITTING: usize = 8;
/// The bytes of the frame that asks, at most.
const MOST_ASK: usize = 4096;
/// How long a connection has to show the invite.
const ASK_TIME: Duration = Duration::from_secs(10);
/// How long a host is looked for, asked again every so often: a room just
/// opened takes a moment to be found. And how long a new room has to be
/// reachable from outside.
const CONNECT_TIME: Duration = Duration::from_secs(20);
const RETRY_TIME: Duration = Duration::from_millis(750);
const ONLINE_TIME: Duration = Duration::from_secs(20);
/// How long a connection that ended has to say why.
const REASON_TIME: Duration = Duration::from_secs(1);
/// How long a host that declined waits for its word to be read.
const DECLINE_TIME: Duration = Duration::from_secs(5);
/// How long the link's runtime has to wind down once its room is left.
const SHUTDOWN_TIME: Duration = Duration::from_secs(2);

const OFFLINE: &str = "The room could not be opened: the network could not be reached.";
const UNREACHED: &str = "The room could not be reached. Its host may have closed it, or be \
                         offline.";
const LOST: &str = "The connection to the room was lost.";
const DECLINED: &str = "The host declined.";
const WRONG: &str = "That join code is not for the room its host has open.";
const CROWDED: &str = "The room is full.";
const HOST_CLOSED: &str = "The host closed the room.";
const HOST_REMOVED: &str = "The host removed you from the room.";

/// Whether the bytes are the key of a player.
pub(super) fn is_key(bytes: &[u8; KEY_LENGTH]) -> bool {
    EndpointId::from_bytes(bytes).is_ok()
}

#[cfg(test)]
pub(super) fn test_key() -> [u8; KEY_LENGTH] {
    *iroh::SecretKey::from_bytes(&[7; 32]).public().as_bytes()
}

/// The link's thread: waits for a room to be opened or joined, carries it
/// until it is left, and waits again. `carrying` tells whether it carries
/// one: it no longer does once those in the room were told it was left.
pub(super) fn run(
    mut commands: UnboundedReceiver<Command>,
    mut emit: impl FnMut(Event) -> bool,
    carrying: &Carrying,
) {
    let mut next = None;
    while let Some(command) = next.take().or_else(|| commands.blocking_recv()) {
        let session = match &command {
            Command::Open { session, .. } | Command::Join { session, .. } => *session,
            // Asked of a room that was left already.
            _ => continue,
        };
        carrying.set(true);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("room-link")
            .enable_all()
            .build();
        match runtime {
            Ok(runtime) => {
                next = runtime.block_on(room(command, &mut commands, &mut emit));
                if next.is_none() {
                    carrying.set(false);
                }
                runtime.shutdown_timeout(SHUTDOWN_TIME);
            }
            Err(error) => {
                carrying.set(false);
                note(format_args!("the link's runtime did not start: {error}"));
                let why = format!("The room's link could not start: {error}");
                let heard = match command {
                    Command::Open { .. } => Heard::Opened(Err(why)),
                    _ => Heard::Joined(Err(why)),
                };
                emit(Event { session, heard });
            }
        }
    }
}

/// Carries the room `first` opens or joins until it is left: what it was
/// left for, when that is the next room.
async fn room(
    first: Command,
    commands: &mut UnboundedReceiver<Command>,
    emit: &mut impl FnMut(Event) -> bool,
) -> Option<Command> {
    match first {
        Command::Open { session, name } => match until_left(commands, open()).await {
            Err(next) => next,
            Ok(Err(why)) => {
                note(format_args!("the room did not open: {why}"));
                emit(Event {
                    session,
                    heard: Heard::Opened(Err(why)),
                });
                None
            }
            Ok(Ok((endpoint, secret))) => {
                note("the room is open");
                let invite = Invite {
                    host: *endpoint.id().as_bytes(),
                    secret,
                };
                let next = host(endpoint, session, invite, name, commands, emit).await;
                note("the room is closed");
                next
            }
        },
        Command::Join {
            session,
            invite,
            name,
        } => {
            let bound = until_left(commands, async {
                let host = EndpointId::from_bytes(&invite.host).map_err(|_| WRONG.to_owned())?;
                let endpoint = Endpoint::bind(presets::N0).await.map_err(|error| {
                    note(format_args!("the endpoint to join with did not start: {error}"));
                    UNREACHED.to_owned()
                })?;
                Ok::<_, String>((endpoint, host))
            })
            .await;
            match bound {
                Err(next) => next,
                Ok(Err(why)) => {
                    emit(Event {
                        session,
                        heard: Heard::Joined(Err(why)),
                    });
                    None
                }
                Ok(Ok((endpoint, host))) => {
                    let asking = Asking {
                        host: host.into(),
                        secret: invite.secret,
                        name,
                        patience: CONNECT_TIME,
                    };
                    guest(endpoint, asking, session, commands, emit).await
                }
            }
        }
        Command::Answer { .. }
        | Command::Remove(_)
        | Command::Tell(_)
        | Command::Show(_)
        | Command::Leave => None,
    }
}

/// Waits for `doing` unless the room is left meanwhile: then, what it was
/// left for, when that is the next room.
async fn until_left<T>(
    commands: &mut UnboundedReceiver<Command>,
    doing: impl Future<Output = T>,
) -> Result<T, Option<Command>> {
    tokio::pin!(doing);
    loop {
        tokio::select! {
            done = &mut doing => return Ok(done),
            command = commands.recv() => match command {
                None | Some(Command::Leave) => return Err(None),
                Some(next @ (Command::Open { .. } | Command::Join { .. })) => {
                    return Err(Some(next));
                }
                // Asked of a room that is not there yet.
                Some(
                    Command::Answer { .. }
                    | Command::Remove(_)
                    | Command::Tell(_)
                    | Command::Show(_),
                ) => {}
            },
        }
    }
}

/// A host's endpoint, under a key of its own, once it can be found from
/// outside; and the secret of its room's invite.
async fn open() -> Result<(Endpoint, [u8; SECRET_LENGTH]), String> {
    let mut secret = [0; SECRET_LENGTH];
    getrandom::fill(&mut secret)
        .map_err(|error| format!("The system gave no randomness for an invite: {error}"))?;
    let endpoint = Endpoint::builder(presets::N0)
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .map_err(|error| format!("The room could not be opened: {error}"))?;
    if timeout(ONLINE_TIME, endpoint.online()).await.is_err() {
        note(format_args!(
            "the room's endpoint reached no relay within {ONLINE_TIME:?}"
        ));
        endpoint.close().await;
        return Err(OFFLINE.to_owned());
    }
    Ok((endpoint, secret))
}

/// Someone who showed the invite, as the host's loop keeps them.
struct Peer {
    connection: Connection,
    /// The host's word, until it is given.
    decide: Option<oneshot::Sender<bool>>,
}

/// What a connection's task tells the host's loop.
enum Met {
    Asked {
        peer: u64,
        name: String,
        connection: Connection,
        decide: oneshot::Sender<bool>,
    },
    Gone(u64),
}

/// What the host has its guests told, as it is sent: the frame that tells
/// what plays now and the frame of its cover, each once the host gave it.
#[derive(Clone, Default)]
struct Said {
    told: Option<Arc<[u8]>>,
    cover: Option<Arc<[u8]>>,
}

/// What every connection's task has of its room.
#[derive(Clone)]
struct Door {
    secret: [u8; SECRET_LENGTH],
    /// What the host is called.
    name: Arc<str>,
    met: UnboundedSender<Met>,
    said: watch::Receiver<Said>,
}

/// Hosts the room of `invite` on `endpoint` until it is closed: what it
/// was closed for, when that is the next room.
async fn host(
    endpoint: Endpoint,
    session: u64,
    invite: Invite,
    name: String,
    commands: &mut UnboundedReceiver<Command>,
    emit: &mut impl FnMut(Event) -> bool,
) -> Option<Command> {
    let mut emit = |heard| emit(Event { session, heard });
    let (met, mut meets) = unbounded_channel();
    let (say, said) = watch::channel(Said::default());
    let door = Door {
        secret: invite.secret,
        name: name.into(),
        met,
        said,
    };
    let admitting = Arc::new(Semaphore::new(MOST_ADMITTING));
    let mut peers: HashMap<u64, Peer> = HashMap::new();
    let mut last_peer = 0;

    let mut listening = emit(Heard::Opened(Ok(invite)));
    let next = loop {
        if !listening {
            break None;
        }
        tokio::select! {
            command = commands.recv() => match command {
                None | Some(Command::Leave) => break None,
                Some(next @ (Command::Open { .. } | Command::Join { .. })) => break Some(next),
                Some(Command::Answer { peer, accepted }) => {
                    let decide = peers.get_mut(&peer).and_then(|peer| peer.decide.take());
                    if let Some(decide) = decide {
                        // Its task ended with its connection: it is gone.
                        let _ = decide.send(accepted);
                        if !accepted {
                            peers.remove(&peer);
                        }
                    }
                }
                Some(Command::Remove(peer)) => {
                    if let Some(peer) = peers.remove(&peer) {
                        peer.connection.close(VarInt::from_u32(REMOVED), b"removed");
                    }
                }
                Some(Command::Tell(programme)) => {
                    let told = Frame::Told(programme).written().into();
                    say.send_modify(|said| said.told = Some(told));
                }
                Some(Command::Show(cover)) => {
                    let cover = Frame::Cover(cover).written().into();
                    say.send_modify(|said| said.cover = Some(cover));
                }
            },
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else {
                    note("the room's endpoint takes no more connections");
                    break None;
                };
                match Arc::clone(&admitting).try_acquire_owned() {
                    Ok(permit) => {
                        last_peer += 1;
                        tokio::spawn(admit(incoming, last_peer, door.clone(), permit));
                    }
                    Err(_) => {
                        note("a connection was refused: too many show the invite at once");
                        incoming.refuse();
                    }
                }
            }
            Some(met) = meets.recv() => match met {
                Met::Asked { peer, name, connection, decide } => {
                    if peers.len() < MOST_PEOPLE {
                        let decide = Some(decide);
                        peers.insert(peer, Peer { connection, decide });
                        listening = emit(Heard::Asked { peer, name });
                    } else {
                        note(format_args!("connection {peer} was turned away: the room is full"));
                        connection.close(VarInt::from_u32(FULL), b"full");
                    }
                }
                Met::Gone(peer) => {
                    // Not who was declined or removed: the app knows of those.
                    if peers.remove(&peer).is_some() {
                        listening = emit(Heard::Left(peer));
                    }
                }
            },
        }
    };
    for peer in peers.values() {
        peer.connection.close(VarInt::from_u32(CLOSED), b"closed");
    }
    endpoint.close().await;
    next
}

/// One connection to the host, from its handshake to its end: it has
/// [`ASK_TIME`] to show the invite, then waits for the host's word, and
/// once let in is told what plays and shown its cover whenever they change.
async fn admit(incoming: Incoming, peer: u64, door: Door, permit: OwnedSemaphorePermit) {
    let asked = timeout(ASK_TIME, async {
        let connection = incoming
            .await
            .map_err(|error| format!("its handshake failed: {error}"))?;
        let (send, mut recv) = connection
            .accept_bi()
            .await
            .map_err(|error| format!("it opened no stream: {error}"))?;
        let frame = read(&mut recv, MOST_ASK).await.ok_or("it did not ask")?;
        Ok::<_, String>((connection, send, recv, frame))
    })
    .await;
    drop(permit);
    let (connection, mut send, _recv, frame) = match asked {
        Ok(Ok(asked)) => asked,
        Ok(Err(why)) => {
            note(format_args!("connection {peer} came to nothing: {why}"));
            return;
        }
        Err(_) => {
            note(format_args!(
                "connection {peer} came to nothing: it showed no invite within {ASK_TIME:?}"
            ));
            return;
        }
    };
    let name = match Frame::read(&frame) {
        Some(Frame::Ask { secret, name }) if same(&secret, &door.secret) => name,
        _ => {
            note(format_args!(
                "connection {peer} was turned away: it did not show the room's invite"
            ));
            connection.close(VarInt::from_u32(REFUSED), b"refused");
            return;
        }
    };

    let (decide, decided) = oneshot::channel();
    let asked = Met::Asked {
        peer,
        name,
        connection: connection.clone(),
        decide,
    };
    if door.met.send(asked).is_err() {
        return;
    }
    note(format_args!("connection {peer} showed the invite and asks to be let in"));
    let accepted = tokio::select! {
        // No word: the room is full, or closed.
        decided = decided => decided.unwrap_or(false),
        why = connection.closed() => {
            note(format_args!("connection {peer} went before the host's word: {why}"));
            let _ = door.met.send(Met::Gone(peer));
            return;
        }
    };
    if !accepted {
        note(format_args!("connection {peer} is not let in"));
        if send.write_all(&Frame::Declined.written()).await.is_ok() {
            let _ = send.finish();
            // The guest closes once it has read the host's word.
            let _ = timeout(DECLINE_TIME, connection.closed()).await;
        }
        return;
    }

    note(format_args!("connection {peer} is let in: guest {peer}"));
    let host = door.name.to_string();
    match send.write_all(&Frame::Accepted { host }.written()).await {
        Ok(()) => keep_told(peer, &mut send, door.said, &connection).await,
        Err(error) => note(format_args!("connection {peer} could not be let in: {error}")),
    }
    let _ = door.met.send(Met::Gone(peer));
}

/// Has a guest told what plays and shown its cover, as the host said them
/// last and whenever it says either anew, until the guest's connection
/// ends or the room does.
async fn keep_told(
    peer: u64,
    send: &mut SendStream,
    mut said: watch::Receiver<Said>,
    connection: &Connection,
) {
    let mut has = Said::default();
    loop {
        let latest = said.borrow_and_update().clone();
        // What plays before its cover: a guest takes a cover to be of
        // what it was last told plays.
        for (frame, had) in [(latest.told, &mut has.told), (latest.cover, &mut has.cover)] {
            let Some(frame) = frame else { continue };
            if had.as_ref().is_some_and(|had| Arc::ptr_eq(had, &frame)) {
                continue;
            }
            if let Err(error) = send.write_all(&frame).await {
                note(format_args!("guest {peer} could not be told: {error}"));
                return;
            }
            *had = Some(frame);
        }
        tokio::select! {
            changed = said.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            why = connection.closed() => {
                note(format_args!("guest {peer} is gone: {why}"));
                return;
            }
        }
    }
}

/// What a guest asks with.
struct Asking {
    host: EndpointAddr,
    secret: [u8; SECRET_LENGTH],
    /// What this player is called.
    name: String,
    /// How long the host is looked for.
    patience: Duration,
}

/// Asks the host to be let into its room and stays in it until it ends or
/// is left: what it was left for, when that is the next room.
async fn guest(
    endpoint: Endpoint,
    asking: Asking,
    session: u64,
    commands: &mut UnboundedReceiver<Command>,
    emit: &mut impl FnMut(Event) -> bool,
) -> Option<Command> {
    let (heard, mut hears) = unbounded_channel();
    let visiting = tokio::spawn(visit(endpoint.clone(), asking, heard));
    let next = loop {
        tokio::select! {
            command = commands.recv() => match command {
                None | Some(Command::Leave) => break None,
                Some(next @ (Command::Open { .. } | Command::Join { .. })) => break Some(next),
                // A host's to be asked.
                Some(
                    Command::Answer { .. }
                    | Command::Remove(_)
                    | Command::Tell(_)
                    | Command::Show(_),
                ) => {}
            },
            heard = hears.recv() => match heard {
                Some(heard) => {
                    if !emit(Event { session, heard }) {
                        break None;
                    }
                }
                // The visit is over, and said why.
                None => break None,
            },
        }
    };
    visiting.abort();
    endpoint.close().await;
    next
}

/// A guest's side of its connection: what came of asking, then what the
/// host tells, then why it ended.
async fn visit(endpoint: Endpoint, asking: Asking, heard: UnboundedSender<Heard>) {
    let (connection, _send, mut recv, host) = match enter(&endpoint, asking).await {
        Ok(entered) => entered,
        Err(why) => {
            note(format_args!("the room was not joined: {why}"));
            let _ = heard.send(Heard::Joined(Err(why.to_owned())));
            return;
        }
    };
    note("let into the room");
    if heard.send(Heard::Joined(Ok(host))).is_err() {
        return;
    }
    while let Some(frame) = read(&mut recv, wire::MOST_FRAME).await {
        let told = match Frame::read(&frame) {
            Some(Frame::Told(programme)) => Heard::Told(programme),
            Some(Frame::Cover(cover)) => Heard::Shown(cover),
            // A frame a later version tells is passed over.
            _ => continue,
        };
        if heard.send(told).is_err() {
            return;
        }
    }
    let why = match closed_for(&connection).await {
        Some(REMOVED) => HOST_REMOVED,
        Some(CLOSED) => HOST_CLOSED,
        _ => LOST,
    };
    note(format_args!("the room ended: {why}"));
    let _ = heard.send(Heard::Ended(why.to_owned()));
}

/// Connects to the host, shows the invite's secret and waits for the
/// host's word, as long as its user takes: the connection, its stream and
/// what the host is called, once let in.
async fn enter(
    endpoint: &Endpoint,
    asking: Asking,
) -> Result<(Connection, SendStream, RecvStream, String), &'static str> {
    let Asking {
        host,
        secret,
        name,
        patience,
    } = asking;
    let reaching = async {
        loop {
            match endpoint.connect(host.clone(), ALPN).await {
                Ok(connection) => break connection,
                Err(error) => {
                    note(format_args!("the host is not reached yet: {error}"));
                    tokio::time::sleep(RETRY_TIME).await;
                }
            }
        }
    };
    let connection = timeout(patience, reaching).await.map_err(|_| {
        note(format_args!("the host was not reached within {patience:?}"));
        UNREACHED
    })?;
    note("the host is reached: showing the invite");
    let (mut send, mut recv) = connection.open_bi().await.map_err(|error| {
        note(format_args!("no stream to the host opened: {error}"));
        LOST
    })?;
    let ask = Frame::Ask { secret, name }.written();
    send.write_all(&ask).await.map_err(|error| {
        note(format_args!("the invite could not be shown: {error}"));
        LOST
    })?;
    let answer = read(&mut recv, wire::MOST_FRAME).await;
    match answer.as_deref().and_then(Frame::read) {
        Some(Frame::Accepted { host }) => Ok((connection, send, recv, host)),
        Some(Frame::Declined) => Err(DECLINED),
        Some(Frame::Ask { .. } | Frame::Told(_) | Frame::Cover(_)) => Err(LOST),
        None => Err(match closed_for(&connection).await {
            Some(REFUSED) => WRONG,
            Some(FULL) => CROWDED,
            Some(CLOSED) => HOST_CLOSED,
            _ => LOST,
        }),
    }
}

/// The next frame's JSON, when it is no longer than `most` bytes; none
/// once the stream or its connection ended.
async fn read(recv: &mut RecvStream, most: usize) -> Option<Vec<u8>> {
    let mut head = [0; 4];
    recv.read_exact(&mut head).await.ok()?;
    let length = wire::length(head).filter(|&length| length <= most)?;
    let mut body = vec![0; length];
    recv.read_exact(&mut body).await.ok()?;
    Some(body)
}

/// What the other end closed the connection for, when it did and said so.
async fn closed_for(connection: &Connection) -> Option<u32> {
    match timeout(REASON_TIME, connection.closed()).await {
        Ok(ConnectionError::ApplicationClosed(ApplicationClose { error_code, .. })) => {
            note(format_args!("the other end closed the connection: code {error_code}"));
            u32::try_from(error_code.into_inner()).ok()
        }
        Ok(error) => {
            note(format_args!("the connection ended: {error}"));
            None
        }
        Err(_) => {
            note(format_args!(
                "the stream ended, its connection not within {REASON_TIME:?}"
            ));
            None
        }
    }
}

/// Whether two secrets are the same, told in the same time whichever of
/// their bytes differ.
fn same(one: &[u8; SECRET_LENGTH], other: &[u8; SECRET_LENGTH]) -> bool {
    let differing = one.iter().zip(other).fold(0, |all, (a, b)| all | (a ^ b));
    differing == 0
}

#[cfg(test)]
mod tests {
    use iroh::RelayMode;
    use tokio::task::JoinHandle;

    use super::super::{Programme, Song};
    use super::*;

    const SECRET: [u8; SECRET_LENGTH] = [0x5e; SECRET_LENGTH];

    /// One end of a room, as the app has it.
    struct Side {
        commands: UnboundedSender<Command>,
        events: UnboundedReceiver<Event>,
        left: JoinHandle<Option<Command>>,
    }

    impl Side {
        fn send(&self, command: Command) {
            self.commands.send(command).unwrap();
        }

        async fn heard(&mut self) -> Heard {
            let event = timeout(Duration::from_secs(20), self.events.recv()).await;
            event.expect("told in time").expect("still linked").heard
        }

        async fn asked(&mut self, by: &str) -> u64 {
            match self.heard().await {
                Heard::Asked { peer, name } if name == by => peer,
                other => panic!("{by} did not ask: {other:?}"),
            }
        }
    }

    /// An endpoint that reaches only what it is given the address of: no
    /// relay, no lookup, nothing outside this computer.
    async fn local(hosts: bool) -> Endpoint {
        let builder = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled);
        let builder = if hosts {
            builder.alpns(vec![ALPN.to_vec()])
        } else {
            builder
        };
        builder.bind().await.unwrap()
    }

    fn hosting(endpoint: Endpoint, invite: Invite) -> Side {
        let (commands, mut asked) = unbounded_channel();
        let (tell, events) = unbounded_channel();
        let left = tokio::spawn(async move {
            let mut emit = |event| tell.send(event).is_ok();
            let name = "Studio".to_owned();
            host(endpoint, 1, invite, name, &mut asked, &mut emit).await
        });
        Side {
            commands,
            events,
            left,
        }
    }

    async fn visiting(host: &EndpointAddr, secret: [u8; SECRET_LENGTH], name: &str) -> Side {
        let endpoint = local(false).await;
        let (commands, mut asked) = unbounded_channel();
        let (tell, events) = unbounded_channel();
        let asking = Asking {
            host: host.clone(),
            secret,
            name: name.to_owned(),
            patience: Duration::from_secs(2),
        };
        let left = tokio::spawn(async move {
            let mut emit = |event| tell.send(event).is_ok();
            guest(endpoint, asking, 2, &mut asked, &mut emit).await
        });
        Side {
            commands,
            events,
            left,
        }
    }

    fn programme(playing: &str) -> Programme {
        Programme {
            playing: Some(Song {
                title: playing.to_owned(),
                artist: "Someone".to_owned(),
                album: "Songs".to_owned(),
                year: Some(1997),
            }),
            people: vec!["Ada".to_owned()],
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn who_shows_the_invite_is_let_in_by_the_host_and_told_what_plays() {
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting(endpoint, invite.clone());
        assert_eq!(host.heard().await, Heard::Opened(Ok(invite)));
        host.send(Command::Tell(programme("One")));

        // Let in, a guest is told what plays, and again when it changes.
        let mut ada = visiting(&address, SECRET, "Ada").await;
        let ada_peer = host.asked("Ada").await;
        host.send(Command::Answer {
            peer: ada_peer,
            accepted: true,
        });
        assert_eq!(ada.heard().await, Heard::Joined(Ok("Studio".to_owned())));
        assert_eq!(ada.heard().await, Heard::Told(programme("One")));
        host.send(Command::Tell(programme("Two")));
        assert_eq!(ada.heard().await, Heard::Told(programme("Two")));

        // Without the invite's secret the host's user is not even asked:
        // the next the host hears of is Bo, who is declined.
        let mut eve = visiting(&address, [0; SECRET_LENGTH], "Eve").await;
        assert_eq!(eve.heard().await, Heard::Joined(Err(WRONG.to_owned())));
        assert_eq!(eve.left.await.unwrap(), None);
        let mut bo = visiting(&address, SECRET, "Bo").await;
        let bo_peer = host.asked("Bo").await;
        host.send(Command::Answer {
            peer: bo_peer,
            accepted: false,
        });
        assert_eq!(bo.heard().await, Heard::Joined(Err(DECLINED.to_owned())));

        // A guest that leaves is gone to the host.
        let mut cy = visiting(&address, SECRET, "Cy").await;
        let cy_peer = host.asked("Cy").await;
        host.send(Command::Answer {
            peer: cy_peer,
            accepted: true,
        });
        assert_eq!(cy.heard().await, Heard::Joined(Ok("Studio".to_owned())));
        assert_eq!(cy.heard().await, Heard::Told(programme("Two")));
        cy.send(Command::Leave);
        assert_eq!(cy.left.await.unwrap(), None);
        assert_eq!(host.heard().await, Heard::Left(cy_peer));

        // A guest the host removes is told so; one still asking when the
        // room closes, and one in it, that it closed.
        let mut di = visiting(&address, SECRET, "Di").await;
        let di_peer = host.asked("Di").await;
        host.send(Command::Answer {
            peer: di_peer,
            accepted: true,
        });
        assert_eq!(di.heard().await, Heard::Joined(Ok("Studio".to_owned())));
        assert_eq!(di.heard().await, Heard::Told(programme("Two")));
        let mut ed = visiting(&address, SECRET, "Ed").await;
        host.asked("Ed").await;

        host.send(Command::Remove(ada_peer));
        assert_eq!(ada.heard().await, Heard::Ended(HOST_REMOVED.to_owned()));
        host.send(Command::Leave);
        assert_eq!(host.left.await.unwrap(), None);
        assert_eq!(di.heard().await, Heard::Ended(HOST_CLOSED.to_owned()));
        assert_eq!(
            ed.heard().await,
            Heard::Joined(Err(HOST_CLOSED.to_owned()))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_is_shown_the_cover_of_what_plays_once_it_is_told() {
        let cover = {
            let picture = image::RgbImage::from_pixel(8, 8, image::Rgb([40, 90, 200]));
            let mut written = Vec::new();
            image::codecs::jpeg::JpegEncoder::new(&mut written)
                .encode_image(&picture)
                .unwrap();
            written
        };
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting(endpoint, invite.clone());
        assert_eq!(host.heard().await, Heard::Opened(Ok(invite)));
        host.send(Command::Tell(programme("One")));
        host.send(Command::Show(Some(cover.clone())));

        // Let in later, a guest is told what plays, then shown its cover.
        let mut ada = visiting(&address, SECRET, "Ada").await;
        let peer = host.asked("Ada").await;
        host.send(Command::Answer {
            peer,
            accepted: true,
        });
        assert_eq!(ada.heard().await, Heard::Joined(Ok("Studio".to_owned())));
        assert_eq!(ada.heard().await, Heard::Told(programme("One")));
        assert_eq!(ada.heard().await, Heard::Shown(Some(cover.clone())));

        // The next track is told, the last one's cover taken down, and its
        // own shown once the host has it.
        host.send(Command::Tell(programme("Two")));
        host.send(Command::Show(None));
        assert_eq!(ada.heard().await, Heard::Told(programme("Two")));
        assert_eq!(ada.heard().await, Heard::Shown(None));
        host.send(Command::Show(Some(cover.clone())));
        assert_eq!(ada.heard().await, Heard::Shown(Some(cover)));

        // What is told anew shows no cover anew.
        host.send(Command::Tell(programme("Three")));
        assert_eq!(ada.heard().await, Heard::Told(programme("Three")));
        host.send(Command::Show(None));
        assert_eq!(ada.heard().await, Heard::Shown(None));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_room_that_is_not_there_is_not_reached_and_a_new_one_supersedes() {
        // Nobody listens at the key of the invite.
        let nobody = EndpointAddr::from(EndpointId::from_bytes(&test_key()).unwrap());
        let mut ada = visiting(&nobody, SECRET, "Ada").await;
        assert_eq!(ada.heard().await, Heard::Joined(Err(UNREACHED.to_owned())));
        assert_eq!(ada.left.await.unwrap(), None);

        // A room opened while another is hosted closes that one first.
        let endpoint = local(true).await;
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting(endpoint, invite.clone());
        assert_eq!(host.heard().await, Heard::Opened(Ok(invite)));
        let next = Command::Open {
            session: 9,
            name: "Studio".to_owned(),
        };
        host.send(next.clone());
        assert_eq!(host.left.await.unwrap(), Some(next));
    }

    #[test]
    fn secrets_are_the_same_only_byte_for_byte() {
        let mut other = SECRET;
        assert!(same(&SECRET, &other));
        other[SECRET_LENGTH - 1] ^= 1;
        assert!(!same(&SECRET, &other));
    }
}
