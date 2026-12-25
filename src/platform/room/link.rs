//! What carries a room between players: iroh. Each player of a room is an
//! endpoint, found by its key alone (the n0 lookup) and reached straight
//! through the routers between the two where that works, through n0's
//! relays where it does not; either way only the two read what is sent.
//!
//! A player's endpoint lives from when it opens a room or asks to come into
//! one until it leaves, under a key made for that: an invite is of no use
//! once its host hosts no longer. A guest connects, shows
//! the invite's secret ([`Frame::Ask`]) and waits for the host's user. Who
//! does not show the secret is turned away unasked, and nobody is told
//! anything of the room before the host accepts them.
//!
//! What plays is heard by every guest whose player has sound. The host
//! offers each the file of what plays and of what follows, and sends the
//! file's own bytes on a stream of its own ([`send_file`]): first what a
//! decoder reads to tell what a file is, its start and its end, then the
//! rest in order. A guest writes what arrives where it was told to put the
//! room's files ([`Arriving`]) and, when its player reads for bytes that
//! have not arrived, says which it wants: the host then sends those in
//! place of what it was sending. The host says where what plays is by its
//! own clock, which each guest reads against its own by asking for it now
//! and then ([`Offsets`]).
//!
//! All a guest is sent is its host's word. A file's bytes go only where
//! they lie within the length it was offered with, which is no more than a
//! room sends; no name of the host's reaches the disk; a file counts as
//! received only when its hash is the one the host said; and a cover is
//! drawn from its pixels, read here, never from the bytes the host wrote
//! ([`shown`]).
//!
//! A guest sends its host a file only when the host fetches it: one of a
//! request the host let it make and then took ([`Frame::Request`],
//! [`Frame::Fetch`]). It comes as an offered file goes, on streams the
//! host takes only while it fetches, into a file as long as the guest said
//! it is and no longer than a room sends, and counts once its hash is the
//! one the guest said.
//!
//! Two players whose users trust each other know each other again over the
//! connection itself, before the host's user is asked about the guest
//! ([`trust`]): what they write of it goes between the other frames, on the
//! same stream.
//!
//! When the host is gone, or gives the room to a guest, the others go on
//! with the next one ([`handing`]): [`carries`] has this player host and
//! follow in turns. A member comes back to its host, or to the next one, by
//! the key it was let in under, and nobody is asked again.
//!
//! Whoever connects is another player too, and one that has shown nothing
//! yet. An endpoint takes of a connection only what a room's own end
//! sends, and says so as the connection is made ([`host_transport`],
//! [`guest_transport`]); frames are taken no faster than a room's come
//! ([`Pace`]); and nothing is held here for an end that sends more than
//! is taken, or takes nothing of what it is sent.
//!
//! The link's thread waits for a room to be opened or joined, and runs a
//! runtime only while there is one.

mod handing;
mod trust;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Read};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use iroh::endpoint::{
    presets, ApplicationClose, Builder, ConnectOptions, Connection, ConnectionError, QuicTransportConfig,
    RecvStream, SendStream, VarInt,
};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc::{channel, unbounded_channel, Sender, UnboundedReceiver, UnboundedSender};
use tokio::sync::{oneshot, watch, OwnedSemaphorePermit};
use tokio::time::{timeout, MissedTickBehavior};

use super::friends::{Book, Meeting, News, Role, Standing, Together, Word, RECOGNISE_TIME};
use super::succession::{self, Input, MemberId, News as Turns, Roster, Stand as Stance, Word as Say};
use super::wire::{self, Frame, Sealed, Stand};
use super::{
    note, Carrying, Command, Entered, Estate, Event, Hands, Heard, Invite, Member, Mine, Programme, Reactions,
    Reply, Requested, Timing,
    COVER_SIDE, HASH_LENGTH, KEY_LENGTH, MOST_ARRIVED, MOST_COVER, MOST_LISTED, MOST_PLAYS,
    MOST_REQUESTS, MOST_TRACK, SECRET_LENGTH, HOST_PEER,
};
use crate::audio::{Arriving, Clock, Timeline};
use crate::library::{Gains, TrackIdentity};
use handing::{standby, Arrival, Handing, Hold, Places};
use trust::{coming, Coming, Trusting, Waiting};

/// What the two ends of a room's connection agree to speak.
const ALPN: &[u8] = b"618player/room/1";

/// Why a connection was closed, as its other end reads it.
const REFUSED: u32 = 1;
const FULL: u32 = 2;
const REMOVED: u32 = 3;
const CLOSED: u32 = 4;
const TOO_MUCH: u32 = 5;
/// Who is asked hosts no room, or none any more, or not at this moment.
const NOT_HOST: u32 = 6;
/// The member is on another connection by now.
const ELSEWHERE: u32 = 7;
/// Why a file's stream was cut short: its guest wants other bytes, or the
/// host has the file no more.
const MOVED_ON: u32 = 1;
/// Why a guest takes no more of a file's stream: it is of no file it was
/// offered, or its bytes go nowhere in it.
const UNWANTED: u32 = 2;

/// Who asks and who is in, at most; and who may be connecting, not yet
/// having shown the invite, at once.
const MOST_PEOPLE: usize = 16;
const MOST_ADMITTING: usize = 8;
/// The bytes of the frame that asks, and of any a guest says after, at
/// most.
const MOST_ASK: usize = 4096;
/// The frames a guest reads before its host's word, at most: a friend sends
/// one more than that word.
const MOST_BEFORE: usize = 16;
/// The streams a guest takes files on at once: one for what plays, one for
/// what follows, and those being cut short as others take over.
const MOST_STREAMS: u32 = 8;
/// The bytes a host takes of what whoever connects to it sends and it has
/// not read yet, on the one stream a guest speaks on: several of the frames
/// a guest says ([`MOST_ASK`]) and no more, whoever connects and whatever
/// it sends, before it has shown the invite as after it was let in.
const HOST_WINDOW: u32 = 64 * 1024;
/// The frames one end takes of the other's at once, and how many a second
/// once it has: a room's own are far fewer, its tracks skipped through as
/// fast as a hand goes, and those of an end that floods wait their turn
/// where they are sent from. And the frames read that wait to be taken up.
const MOST_FRAMES: u32 = 256;
const FRAMES_A_SECOND: u32 = 32;
const FRAMES_WAITING: usize = 64;
/// The frames a guest has for a host that does not read them, at most: the
/// ones after are not said.
const MOST_UNSAID: usize = 256;
/// The files a guest holds of a room at once, at most: as with their bytes
/// ([`MOST_ARRIVED`]), those that arrived first make way. And, apart from
/// those, the tracks it plays its own copy of, of which it holds no bytes
/// but what it was told of them: past as many, the first offered is let go.
const MOST_FILES: usize = 256;
/// The streams a host takes a fetched file on at once, a part of the file
/// each: one stream is sent no faster than its window lets it be
/// ([`HOST_WINDOW`]). And the least a part is, unless the file is less.
const FETCH_STREAMS: u32 = 8;
const LEAST_PART: u64 = 1024 * 1024;
/// How long a fetched file may go without a byte, or be whole without its
/// hash, before its host gives it up; and how often that is looked at.
const FETCH_PATIENCE: Duration = Duration::from_secs(30);
const FETCH_WATCH: Duration = Duration::from_secs(1);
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
/// How long a guest's link waits for its player's word on a track the host
/// named ([`Command::Own`]) before it wants the host's file all the same;
/// and the songs a host's link is told at once, at most: what plays, what
/// follows, and what either was a moment ago.
const OWN_TIME: Duration = Duration::from_secs(2);
const MOST_NAMES: usize = 8;
/// The songs a guest lets its host name at once, and how long it is until
/// it lets it name one more: what a room names as it plays, a track and
/// the one behind it, and not a list to hold against the guest's library.
/// A song named beyond that is not looked for: its file is taken.
const NAMED_AT_ONCE: u32 = 6;
const NAMED_EVERY: Duration = Duration::from_secs(20);
/// The words of a guest on what plays that its host takes at once, and how
/// long it is until it takes one more: each is told on to everybody in the
/// room. What comes faster waits, and only its last word on each play.
const REACTS_AT_ONCE: u32 = 8;
const REACTS_EVERY: Duration = Duration::from_millis(500);
/// And how much of what everybody makes of what plays each guest is told
/// at once, and how long it is until it is told more: whatever the whole
/// room says, that is well within the frames a guest takes
/// ([`FRAMES_A_SECOND`]), and holds up nothing else it is told.
const RELAYED_AT_ONCE: u32 = 24;
const RELAYED_EVERY: Duration = Duration::from_millis(125);
/// How long the last words have to go out before a connection is closed, which
/// takes with it what is on its way; and how long a guest that was put out
/// has to say goodbye.
const FLUSH_TIME: Duration = Duration::from_millis(200);
const GOODBYE_TIME: Duration = Duration::from_secs(2);
/// How long a room that is over goes on telling so to its others.
const LINGER_TIME: Duration = Duration::from_secs(4);
/// How long a player that takes a room over has to play something, before its
/// guests are told that nothing plays.
const TAKES_TIME: Duration = Duration::from_secs(3);
/// How often a guest that lost its host's connection tries for another.
const REJOIN_TIME: Duration = Duration::from_secs(1);
const REJOIN_PATIENCE: Duration = Duration::from_secs(5);
/// How many tracks one connection may name: the next one's are numbered from
/// there on for this player, as each host counts for itself.
const TRACKS_A_VISIT: u32 = 100_000;
/// The files a guest keeps of the connections before, at most, to know them
/// again when they are offered once more.
const MOST_HELD: usize = 64;
/// How long the link's runtime has to wind down once its room is left.
const SHUTDOWN_TIME: Duration = Duration::from_secs(2);
/// How often a host looks where what plays is; how far from where it last
/// said, in microseconds, that is news to its guests; and how long it goes
/// without saying it again all the same, which keeps the guests where the
/// host's output is, whatever their own clocks make of the time between.
const STAND_TIME: Duration = Duration::from_millis(200);
const STAND_SLACK: u64 = 20_000;
const STAND_AGAIN: Duration = Duration::from_secs(2);
/// How often a guest asks for its host's clock: a few times as it comes
/// in, then every so often. And how many answers it reckons with.
const PING_TIME: Duration = Duration::from_secs(2);
const FIRST_PING_TIME: Duration = Duration::from_millis(150);
const FIRST_PINGS: u32 = 5;
const PINGS_KEPT: usize = 8;
/// How far the reckoned clock may move, in microseconds, without the
/// guest's player being told where the track is anew.
const CLOCK_SLACK: i64 = 1_000;
/// How long the file of what plays may go without a byte before the guest
/// asks for the rest again.
const STALL_TIME: Duration = Duration::from_secs(5);
/// How long the stream of a file waits for the file to have been offered,
/// looked for every so often.
const OFFER_TIME: Duration = Duration::from_secs(2);
const OFFER_PAUSE: Duration = Duration::from_millis(10);
/// Where in a track a host may say it is, at most, in microseconds; and
/// how far from now, by the guest's clock, it may say that was.
const MOST_POSITION: u64 = 24 * 3600 * 1_000_000;
const MOST_APART: Duration = Duration::from_secs(600);

const OFFLINE: &str = "The room could not be opened: the network could not be reached.";
const UNREACHED: &str = "The room could not be reached. Its host may have closed it or handed it \
                         on, or be offline.";
const LOST: &str = "The connection to the room was lost.";
const DECLINED: &str = "The host declined.";
const STANDS_STILL: &str = "The room is waiting for others who lost their connection. Try again in a \
                            moment.";
pub(super) const NOBODY_HOSTS: &str = "The host is gone and nobody else hosts, so the room is over.";
const WRONG: &str = "That join code is not for the room its host has open.";
const CROWDED: &str = "The room is full.";
pub(super) const HOST_CLOSED: &str = "The host closed the room.";
const HOST_REMOVED: &str = "The host removed you from the room.";
const FETCH_UNASKED: &str = "The track is of no request that was taken.";
const FETCH_BUSY: &str = "Another track is still being fetched.";
const FETCH_GONE: &str = "Its owner no longer has the file as it was.";
const FETCH_LOST: &str = "The track stopped arriving.";
const FETCH_UNWRITTEN: &str = "The track could not be written.";
const FETCH_WRONG: &str = "The file that arrived is not the one that was sent.";

/// Whether the bytes are the key of a player.
pub(super) fn is_key(bytes: &[u8; KEY_LENGTH]) -> bool {
    EndpointId::from_bytes(bytes).is_ok()
}

/// What a host's endpoint takes of whoever connects to it, from the first
/// packet on: the one stream a guest speaks on and a few frames of it
/// ([`HOST_WINDOW`]), no stream of files, and nothing sent beside streams.
/// It is said as a connection is made, as what is said later takes nothing
/// back of what a connection was let do when it began: a hundred streams
/// of either kind, each of more than a megabyte nobody reads.
fn host_transport() -> QuicTransportConfig {
    let window = VarInt::from_u32(HOST_WINDOW);
    QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(VarInt::from_u32(1))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .stream_receive_window(window)
        .receive_window(window)
        .datagram_receive_buffer_size(None)
        .build()
}

/// What a guest's endpoint takes of its host: the streams files come on,
/// as many at once as a guest takes ([`MOST_STREAMS`]) and each as fast as
/// any stream; none it would have to answer on, and nothing sent beside
/// streams.
fn guest_transport() -> QuicTransportConfig {
    QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(VarInt::from_u32(0))
        .max_concurrent_uni_streams(VarInt::from_u32(MOST_STREAMS))
        .datagram_receive_buffer_size(None)
        .build()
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
    clock: &Clock,
    book: &Book,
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
                next = runtime.block_on(room(command, &mut commands, &mut emit, (clock, book)));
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

/// Who this player is in a room, whatever becomes of who hosts it.
struct Me {
    session: u64,
    name: String,
    /// Where the files the room sends are put.
    folder: PathBuf,
    /// It plays its own copy of what the room plays, when it has one.
    own: bool,
    book: Book,
    clock: Clock,
}

/// This player's seat in a room others can host, for as long as it is in it.
struct Seat {
    endpoint: Endpoint,
    handing: Arc<Handing>,
    turns: UnboundedReceiver<Turns>,
    /// Where those go who ask to come into a room this player hosts, while it
    /// does.
    arrivals: Arc<Mutex<Option<UnboundedSender<Arrival>>>>,
    tasks: [tokio::task::JoinHandle<()>; 2],
}

impl Seat {
    fn new(
        endpoint: Endpoint,
        places: &Places,
        (handing, turns): (Arc<Handing>, UnboundedReceiver<Turns>),
    ) -> Self {
        let arrivals = Arc::default();
        let taking = handing::takes_in(endpoint.clone(), Arc::clone(&handing), Arc::clone(&arrivals));
        let going = handing::goes_on(endpoint.clone(), Arc::clone(&handing), places.clone());
        Self {
            endpoint,
            handing,
            turns,
            arrivals,
            tasks: [tokio::spawn(taking), tokio::spawn(going)],
        }
    }

    /// Of a room this player opened, in which members have numbers after
    /// `given`.
    fn opened(endpoint: Endpoint, places: &Places, me: MemberId, given: MemberId) -> Self {
        let handing = Handing::opened(succession::Member {
            id: me,
            standby: standby(endpoint.id()),
            trusted: false,
            able: true,
        });
        handing.0.is_given(given);
        Self::new(endpoint, places, handing)
    }

    fn arrive_at(&self, to: Option<UnboundedSender<Arrival>>) {
        *self.arrivals.lock().unwrap_or_else(PoisonError::into_inner) = to;
    }

    /// Goes on for a moment, for the others to hear that the room is over
    /// here, and is no more.
    async fn lingers(self) {
        tokio::time::sleep(LINGER_TIME).await;
        self.endpoint.close().await;
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        self.handing.leaves();
    }
}

/// What becomes of a player's part in a room.
enum Turn {
    /// It is left: for this, when that is the next room.
    Left(Option<Command>),
    /// It is over, and nobody left it.
    Over,
    /// This player hosts from here on.
    Hosts,
    /// It is a guest of this member from here on.
    Follows(MemberId),
    /// It hosts another in place of this one, which this is the seat in, and
    /// lets in who shows one of these.
    Reopened(Box<Seat>, Invite, Vec<([u8; SECRET_LENGTH], MemberId)>),
}

/// Carries the room `first` opens or joins until it is left: what it was
/// left for, when that is the next room.
async fn room(
    first: Command,
    commands: &mut UnboundedReceiver<Command>,
    emit: &mut impl FnMut(Event) -> bool,
    (clock, book): (&Clock, &Book),
) -> Option<Command> {
    let places = places();
    match first {
        Command::Open {
            session,
            name,
            keeping,
            folder,
            own,
        } => match until_left(commands, open()).await {
            Err(next) => next.map(|next| *next),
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
                let me = Me {
                    session,
                    name,
                    folder,
                    own,
                    book: book.clone(),
                    clock: clock.clone(),
                };
                let next = opened(endpoint, places, me, (secret, keeping), commands, emit).await;
                note("the room is closed");
                next
            }
        },
        Command::Join {
            session,
            invite,
            name,
            folder,
            own,
        } => {
            let bound = until_left(commands, async {
                let host = EndpointId::from_bytes(&invite.host).map_err(|_| WRONG.to_owned())?;
                let endpoint = bind().await.map_err(|error| {
                    note(format_args!("the endpoint to join with did not start: {error}"));
                    UNREACHED.to_owned()
                })?;
                Ok::<_, String>((endpoint, host))
            })
            .await;
            match bound {
                Err(next) => next.map(|next| *next),
                Ok(Err(why)) => {
                    emit(Event {
                        session,
                        heard: Heard::Joined(Err(why)),
                    });
                    None
                }
                Ok(Ok((endpoint, host))) => {
                    let me = Me {
                        session,
                        name,
                        folder,
                        own,
                        book: book.clone(),
                        clock: clock.clone(),
                    };
                    let asking = Asking {
                        host: invited(&places, host),
                        secret: invite.secret,
                        pass: None,
                        back: false,
                        patience: CONNECT_TIME,
                    };
                    joined(endpoint, places, me, asking, commands, emit).await
                }
            }
        }
        _ => None,
    }
}

/// Is in the room this player opened on `endpoint`, under an invite of this
/// secret, until it leaves.
async fn opened(
    endpoint: Endpoint,
    places: Places,
    me: Me,
    (secret, keeping): ([u8; SECRET_LENGTH], bool),
    commands: &mut UnboundedReceiver<Command>,
    emit: &mut impl FnMut(Event) -> bool,
) -> Option<Command> {
    let invite = Invite {
        host: *endpoint.id().as_bytes(),
        secret,
    };
    places.tell(&endpoint);
    let seat = Seat::opened(endpoint, &places, Member::FIRST, Member::FIRST);
    let part = Part::Hosts(Opening::First, invite, Vec::new());
    carries(seat, part, (places, me, keeping, Visits::default()), commands, emit).await
}

/// Asks to be let into a room from `endpoint`, and is in it until it leaves.
async fn joined(
    endpoint: Endpoint,
    places: Places,
    me: Me,
    asking: Asking,
    commands: &mut UnboundedReceiver<Command>,
    emit: &mut impl FnMut(Event) -> bool,
) -> Option<Command> {
    places.tell(&endpoint);
    let mut visits = Visits::default();
    match guest(Err(endpoint), To::Room(asking), (&places, &me), &mut visits, commands, emit).await {
        (seat, Turn::Left(next)) => {
            match seat {
                Ok(seat) => seat.endpoint.close().await,
                Err(endpoint) => endpoint.close().await,
            }
            next
        }
        (Ok(seat), Turn::Hosts) => {
            let part = Part::Takes;
            carries(seat, part, (places, me, false, visits), commands, emit).await
        }
        (seat, _) => {
            if let Ok(seat) = seat {
                return over(seat, commands).await;
            }
            None
        }
    }
}

/// How a host comes to host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opening {
    /// It opened the room.
    First,
    /// It took the room over.
    Takes,
    /// It opened this one in place of one that stood still.
    Again,
}

/// What a player is about in its room.
enum Part {
    Hosts(Opening, Invite, Vec<([u8; SECRET_LENGTH], MemberId)>),
    /// It hosts from here on, under an invite of its own.
    Takes,
    Follows(MemberId),
}

/// Has the player host and follow in turns, as it comes, until it is in the
/// room no more.
async fn carries(
    mut seat: Seat,
    mut part: Part,
    (places, me, keeping, mut visits): (Places, Me, bool, Visits),
    commands: &mut UnboundedReceiver<Command>,
    emit: &mut impl FnMut(Event) -> bool,
) -> Option<Command> {
    loop {
        let turn = match part {
            Part::Hosts(opening, invite, passes) => {
                let hosting = Hosting {
                    opening,
                    invite,
                    passes,
                    keeping,
                };
                host(&mut seat, &places, &me, hosting, commands, emit).await
            }
            Part::Takes => {
                let mut secret = [0; SECRET_LENGTH];
                if let Err(error) = getrandom::fill(&mut secret) {
                    note(format_args!("no randomness for an invite: {error}"));
                    seat.handing.step(Input::Closes);
                    Turn::Over
                } else {
                    let invite = Invite {
                        host: *seat.endpoint.id().as_bytes(),
                        secret,
                    };
                    part = Part::Hosts(Opening::Takes, invite, Vec::new());
                    continue;
                }
            }
            Part::Follows(member) => {
                let to = To::Member(member);
                let (stays, turn) = guest(Ok(seat), to, (&places, &me), &mut visits, commands, emit).await;
                match stays {
                    Ok(stays) => seat = stays,
                    Err(endpoint) => {
                        endpoint.close().await;
                        return match turn {
                            Turn::Left(next) => next,
                            _ => None,
                        };
                    }
                }
                turn
            }
        };
        part = match turn {
            Turn::Left(next) => {
                seat.endpoint.close().await;
                return next;
            }
            Turn::Over => return over(seat, commands).await,
            Turn::Hosts => Part::Takes,
            Turn::Follows(member) => Part::Follows(member),
            Turn::Reopened(new, invite, passes) => {
                let old = std::mem::replace(&mut seat, *new);
                tokio::spawn(old.lingers());
                Part::Hosts(Opening::Again, invite, passes)
            }
        };
    }
}

/// The room is over, and goes on telling so for a moment, unless another is
/// opened or joined meanwhile.
async fn over(seat: Seat, commands: &mut UnboundedReceiver<Command>) -> Option<Command> {
    match until_left(commands, seat.lingers()).await {
        Ok(()) => None,
        Err(next) => next.map(|next| *next),
    }
}

/// Waits for `doing` unless the room is left meanwhile: then, what it was
/// left for, when that is the next room.
async fn until_left<T>(
    commands: &mut UnboundedReceiver<Command>,
    doing: impl Future<Output = T>,
) -> Result<T, Option<Box<Command>>> {
    tokio::pin!(doing);
    loop {
        tokio::select! {
            done = &mut doing => return Ok(done),
            command = commands.recv() => match command {
                None | Some(Command::Leave) => return Err(None),
                Some(next @ (Command::Open { .. } | Command::Join { .. })) => {
                    return Err(Some(Box::new(next)));
                }
                // Asked of a room that is not there yet, or any more.
                Some(_) => {}
            },
        }
    }
}

/// Where a room is opened and looked for on this computer alone, in a build
/// for working on the app that has `PLAYER618_ROOM_PORT` in its environment:
/// two players at one desk then meet by that port, and nothing of them
/// reaches the network. A released build knows of no such thing.
fn nearby() -> Option<SocketAddr> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let port = std::env::var("PLAYER618_ROOM_PORT").ok()?.parse().ok()?;
    Some(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
}

/// What a room's endpoint is made with: n0's lookup and its relays, or
/// neither where rooms are kept to this computer ([`nearby`]).
fn builder() -> Builder {
    match nearby() {
        Some(_) => Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled),
        None => Endpoint::builder(presets::N0),
    }
}

/// Where a room's members find each other.
fn places() -> Places {
    match nearby() {
        Some(at) => {
            Places::Folder(std::env::temp_dir().join(format!("618player-room-{}", at.port())))
        }
        None => Places::Lookup,
    }
}

/// Where the host of an invite is: in a build that keeps rooms to this
/// computer, by the port a room is opened on when it does not tell itself.
fn invited(places: &Places, host: EndpointId) -> EndpointAddr {
    let told = places.at(host);
    match nearby() {
        Some(at) if told.addrs.is_empty() => told.with_ip_addr(at),
        _ => told,
    }
}

/// A guest's endpoint, under a key made for the room it asks to come into.
/// Others in that room may reach it as a host's is once it may be one.
async fn bind() -> Result<Endpoint, String> {
    let bound = builder()
        .alpns(alpns())
        .transport_config(host_transport())
        .bind()
        .await;
    bound.map_err(|error| error.to_string())
}

fn alpns() -> Vec<Vec<u8>> {
    vec![ALPN.to_vec(), handing::ALPN.to_vec()]
}

/// A host's endpoint, under a key of its own, once it can be found from
/// outside; and the secret of its room's invite.
async fn open() -> Result<(Endpoint, [u8; SECRET_LENGTH]), String> {
    let mut secret = [0; SECRET_LENGTH];
    getrandom::fill(&mut secret)
        .map_err(|error| format!("The system gave no randomness for an invite: {error}"))?;
    let unopened = |error: &dyn std::fmt::Display| format!("The room could not be opened: {error}");
    let builder = builder()
        .alpns(alpns())
        .transport_config(host_transport());
    // The port is the first room's, as long as that is there.
    if let Some(at) = nearby() {
        let at = match std::net::UdpSocket::bind(at) {
            Err(_) => SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            Ok(_) => at,
        };
        let builder = builder.clear_ip_transports().bind_addr(at);
        let endpoint = builder.map_err(|error| unopened(&error))?.bind().await;
        return Ok((endpoint.map_err(|error| unopened(&error))?, secret));
    }
    let endpoint = builder.bind().await.map_err(|error| unopened(&error))?;
    if timeout(ONLINE_TIME, endpoint.online()).await.is_err() {
        note(format_args!(
            "the room's endpoint reached no relay within {ONLINE_TIME:?}"
        ));
        endpoint.close().await;
        return Err(OFFLINE.to_owned());
    }
    Ok((endpoint, secret))
}

/// What a host hosts.
struct Hosting {
    opening: Opening,
    invite: Invite,
    /// Its guests may keep what plays.
    keeping: bool,
    /// What each guest of the room this one is in place of shows to come in
    /// unasked, and the number it had there.
    passes: Vec<([u8; SECRET_LENGTH], MemberId)>,
}

/// Someone who showed the invite, as the host's loop keeps them.
struct Peer {
    connection: Connection,
    /// The host's word, until it is given.
    decide: Option<oneshot::Sender<Answer>>,
    /// What the host asks of its task once it is let in.
    orders: UnboundedSender<Order>,
    /// Its number in the room, once it is let in.
    member: Option<MemberId>,
    /// Its player knows how a room goes to another host.
    hands: bool,
    /// The host's user trusts it.
    trusted: bool,
    /// It was in the roster the members go by.
    listed: bool,
    /// Its connection is, which it may yet have another in place of.
    gone: bool,
}

/// The host's word on one who asks.
enum Answer {
    /// It is in, as this member and under this number of the app's.
    In(u64, MemberId),
    Declined,
    /// The room stands still.
    Still,
}

/// How one who asks to come in has a right to: none by the invite alone,
/// which its host is asked about.
enum Right {
    None,
    /// It is a member of the room already.
    Member(MemberId),
    /// It was one, of this number, of the room this one is in place of.
    Was(MemberId),
}

/// What a connection's task tells the host's loop.
enum Met {
    Asked {
        peer: u64,
        name: String,
        sound: bool,
        votes: bool,
        standing: Standing,
        hands: bool,
        right: Right,
        connection: Connection,
        decide: oneshot::Sender<Answer>,
        orders: UnboundedSender<Order>,
    },
    /// How the host's user and the guest's stand has changed.
    Trust {
        peer: u64,
        standing: Standing,
        news: Option<News>,
    },
    /// The guest asks for tracks of its own to be queued: all of them.
    Requested {
        peer: u64,
        request: u32,
        list: Option<String>,
        tracks: Vec<Requested>,
    },
    /// What came of fetching a file from the guest.
    Fetched {
        peer: u64,
        request: u32,
        index: u32,
        fetched: Result<(), String>,
    },
    /// What the guest makes of a play, all of it.
    Reacted {
        peer: u64,
        play: u64,
        reactions: Reactions,
    },
    /// Whether the guest wants a play skipped.
    Voted {
        peer: u64,
        play: u64,
        skip: bool,
    },
    /// The guest leaves the room for good.
    Goodbye(u64),
    /// The connection the guest had, of this [`Connection::stable_id`], is
    /// over.
    Gone(u64, usize),
}

/// What the host's loop asks of a guest's task.
enum Order {
    /// The guest may ask for tracks of its own to be queued, or no longer.
    Let(bool),
    /// The host's word on a request of the guest's.
    Reply { request: u32, reply: Reply },
    /// The file of a track of a request the host took is fetched into `to`.
    Fetch { request: u32, index: u32, to: PathBuf },
    /// What the host's user says about trusting the guest.
    Trust(Word),
    /// The guest is out: it is told, and heard until it said goodbye.
    TurnOut,
    /// The host opened another room in place of this one.
    Move(Invite, [u8; SECRET_LENGTH]),
}

/// What a guest asked its host to queue, as the guest's task keeps it
/// until the host is done with it.
struct Wish {
    list: Option<String>,
    /// How many tracks it has, and those told so far.
    of: usize,
    tracks: Vec<Requested>,
    /// The host took it: its files are fetched.
    taken: bool,
}

impl Wish {
    /// Takes in more of its tracks: not more than it was said to have, nor
    /// one whose file is of no length a room sends.
    fn add(&mut self, tracks: Vec<Requested>) -> bool {
        let fit = self.tracks.len() + tracks.len() <= self.of
            && tracks.iter().all(|track| (1..=MOST_TRACK).contains(&track.size));
        if fit {
            self.tracks.extend(tracks);
        }
        fit
    }

    /// Every track of it was told.
    fn is_whole(&self) -> bool {
        self.tracks.len() == self.of
    }
}

/// The file of a request's track, as its host fetches it from its guest.
struct Fetching {
    request: u32,
    index: u32,
    /// What names the file on the way.
    track: u32,
    taking: Taking,
}

/// Ends the fetch of a file: its guest is taken no more streams of, and
/// what arrived of a file that is not `kept` goes.
fn end_fetch(fetch: Fetching, files: &Files, connection: &Connection, kept: bool) {
    files
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&fetch.track);
    if !kept {
        fetch.taking.source.withdraw();
        let _ = std::fs::remove_file(fetch.taking.source.path());
    }
    connection.set_max_concurrent_uni_streams(VarInt::from_u32(0));
    connection.set_receive_window(VarInt::from_u32(HOST_WINDOW));
}

/// A file the host has for its guests, which `track` names to them.
struct Sent {
    track: u32,
    path: PathBuf,
    size: u64,
    file: File,
    /// Its hash, once it is reckoned.
    hash: watch::Receiver<Option<[u8; HASH_LENGTH]>>,
    /// What song it is, when the host's player said: told to the guests
    /// that may have it themselves.
    song: Option<TrackIdentity>,
}

impl Sent {
    /// The file at `path` as it is now, its hash being reckoned; `song`
    /// is what it is told to be.
    fn open(track: u32, path: PathBuf, song: Option<TrackIdentity>) -> io::Result<Arc<Self>> {
        let file = File::open(&path)?;
        let size = file.metadata()?.len();
        let (reckoned, hash) = watch::channel(None);
        let sent = Self {
            track,
            path,
            size,
            file,
            hash,
            song,
        };
        if sent.is_sent() {
            let path = sent.path.clone();
            tokio::task::spawn_blocking(move || match hash_of(&path) {
                Ok(hash) => drop(reckoned.send(Some(hash))),
                Err(error) => note(format_args!("track {track} was not hashed: {error}")),
            });
        }
        Ok(Arc::new(sent))
    }

    /// Whether its bytes are sent: not those of a file longer than a room
    /// sends, nor of an empty one.
    fn is_sent(&self) -> bool {
        (1..=MOST_TRACK).contains(&self.size)
    }
}

/// The SHA-256 of the file at `path`.
fn hash_of(path: &Path) -> io::Result<[u8; HASH_LENGTH]> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(hasher.finalize().into()),
            read => hasher.update(&buffer[..read]),
        }
    }
}

/// Reads the bytes of `file` at `offset` that fill `buffer`, wherever
/// others read it.
#[cfg(unix)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buffer, offset)
}

#[cfg(windows)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt as _;

    let mut read = 0;
    while read < buffer.len() {
        match file.seek_read(&mut buffer[read..], offset + read as u64)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            more => read += more,
        }
    }
    Ok(())
}

/// What the host has its guests told, as it is sent: the frame that tells
/// what plays now, the frame of its cover and the frame that says where
/// it is, each once the host gave it; the files of what plays and of what
/// follows; and whether the guests may keep what plays.
#[derive(Clone, Default)]
struct Said {
    told: Option<Arc<[u8]>>,
    cover: Option<Arc<[u8]>>,
    stand: Option<Arc<[u8]>>,
    playing: Option<Arc<Sent>>,
    next: Option<Arc<Sent>>,
    keeping: bool,
    /// How loud those files are, as far as their player knows.
    gains: Vec<(PathBuf, Gains)>,
    /// The frames that tell what everybody made of the last plays, by the
    /// play each is of: for the guests whose players know of reactions.
    reactions: BTreeMap<u64, Arc<[u8]>>,
    /// The frame that tells what the next host takes over.
    estate: Option<Arc<[u8]>>,
}

/// What every connection's task has of its room.
#[derive(Clone)]
struct Door {
    secret: [u8; SECRET_LENGTH],
    passes: Arc<[([u8; SECRET_LENGTH], MemberId)]>,
    /// Who is in the room, and whether this player hosts it at all.
    handing: Arc<Handing>,
    /// What the host is called.
    name: Arc<str>,
    /// The host's own endpoint, and whom its user trusts.
    me: EndpointId,
    book: Book,
    met: UnboundedSender<Met>,
    said: watch::Receiver<Said>,
    /// When the room was opened: where the host's clock starts.
    opened: Instant,
}

/// Hosts the room this player has a `seat` in until it no longer does.
async fn host(
    seat: &mut Seat,
    places: &Places,
    me: &Me,
    hosting: Hosting,
    commands: &mut UnboundedReceiver<Command>,
    emit: &mut impl FnMut(Event) -> bool,
) -> Turn {
    let session = me.session;
    let mut emit = |heard| emit(Event { session, heard });
    let (met, mut meets) = unbounded_channel();
    let (say, said) = watch::channel(Said {
        keeping: hosting.keeping,
        ..Said::default()
    });
    let opened = Instant::now();
    let handing = Arc::clone(&seat.handing);
    let door = Door {
        secret: hosting.invite.secret,
        passes: hosting.passes.into(),
        handing: Arc::clone(&handing),
        name: me.name.as_str().into(),
        me: seat.endpoint.id(),
        book: me.book.clone(),
        met,
        said,
        opened,
    };
    let (arrives, mut arriving) = unbounded_channel();
    seat.arrive_at(Some(arrives));
    // Players from before a room could go to another host cannot follow it
    // to this one.
    if hosting.opening == Opening::Takes {
        for member in handing.roster().members.iter().filter(|member| !member.able) {
            handing.step(Input::Left { id: member.id });
        }
    }
    let mut peers: HashMap<u64, Peer> = HashMap::new();
    let mut last_peer = HOST_PEER;
    // Members that were put out while the room stood still, which is done
    // once it goes on; and that it was given to another, who is not there yet.
    let mut leaving: Vec<MemberId> = Vec::new();
    let mut gave = false;
    let (reopens, mut reopened) = unbounded_channel();
    let mut reopening = false;
    let mut last_track = 0;
    // What songs the files the room carries are, as its player last said.
    let mut names: Vec<(PathBuf, TrackIdentity)> = Vec::new();
    // Where what plays was last said to be, and when it was said: nothing
    // plays in a room just opened, which goes without saying.
    let takes = hosting.opening == Opening::Takes;
    let mut stood = (!takes).then_some((None, opened));
    // What the guests are still to be told everybody made of the last
    // plays: the last of it on each.
    let mut relayed: BTreeMap<u64, Arc<[u8]>> = BTreeMap::new();
    let mut relaying = Pace::new(RELAYED_AT_ONCE, RELAYED_EVERY, opened);
    // What plays, as its player last said; and whether the votes on it are
    // all that is news of it, which go with those.
    let mut told = Programme::default();
    let mut counted = false;
    // The last that went on was the votes.
    let mut counts = false;
    let mut looking = tokio::time::interval(STAND_TIME);
    looking.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let mut listening = emit(match hosting.opening {
        Opening::First => Heard::Opened(Ok(hosting.invite)),
        Opening::Takes => Heard::Hosts(hosting.invite),
        Opening::Again => Heard::Reopened(Ok(hosting.invite)),
    });
    let turn = loop {
        if !listening {
            break Turn::Left(None);
        }
        // What waits goes on as the room looks where what plays is.
        // The votes and the reactions take turns, so that neither holds the
        // other back.
        while (counted || !relayed.is_empty()) && relaying.take(Instant::now()).is_none() {
            counts = counted && (relayed.is_empty() || !counts);
            if counts {
                counted = false;
                let frame = Frame::Told(told.clone()).written().into();
                say.send_modify(|said| said.told = Some(frame));
            } else if let Some((play, frame)) = relayed.pop_last() {
                say.send_modify(|said| {
                    said.reactions.insert(play, frame);
                    while said.reactions.len() > MOST_PLAYS {
                        said.reactions.pop_first();
                    }
                });
            }
        }
        tokio::select! {
            command = commands.recv() => match command {
                None | Some(Command::Leave) => break Turn::Left(None),
                Some(next @ (Command::Open { .. } | Command::Join { .. })) => break Turn::Left(Some(next)),
                Some(Command::Answer { peer, accepted }) => {
                    let Some(asks) = peers.get_mut(&peer) else { continue };
                    let Some(decide) = asks.decide.take() else { continue };
                    // Its task ended with its connection: it is gone.
                    if !accepted {
                        let _ = decide.send(Answer::Declined);
                        peers.remove(&peer);
                    } else if let Some(member) = lets_in(&handing, asks) {
                        asks.member = Some(member);
                        let _ = decide.send(Answer::In(peer, member));
                        listening = emit(Heard::LetIn { peer, member });
                    } else {
                        let _ = decide.send(Answer::Still);
                        peers.remove(&peer);
                        listening = emit(Heard::Left(peer));
                    }
                }
                Some(Command::Remove(peer)) => {
                    let Some(out) = peers.remove(&peer) else { continue };
                    if let Some(member) = out.member {
                        handing.puts_out(member);
                        if !handing.step(Input::Left { id: member }) {
                            leaving.push(member);
                        }
                    }
                    // One that knows how says goodbye, and then its connection
                    // is closed.
                    if out.hands && out.member.is_some() && !out.gone {
                        let _ = out.orders.send(Order::TurnOut);
                    } else {
                        out.connection.close(VarInt::from_u32(REMOVED), b"removed");
                    }
                }
                Some(Command::Tell(programme)) => {
                    let votes = std::mem::replace(&mut told.votes, programme.votes);
                    if told == programme && votes != programme.votes {
                        counted = true;
                    } else {
                        counted = false;
                        let frame = Frame::Told(programme.clone()).written().into();
                        told = programme;
                        say.send_modify(|said| said.told = Some(frame));
                    }
                }
                Some(Command::Show(cover)) => {
                    let cover = Frame::Cover(cover).written().into();
                    say.send_modify(|said| said.cover = Some(cover));
                }
                Some(Command::Name(now)) => {
                    // One that cannot be told as it is is not told.
                    let told = now.into_iter().filter(|(_, song)| wire::tellable(song));
                    names = told.take(MOST_NAMES).collect();
                }
                Some(Command::Carry { playing, next }) => {
                    let had = say.borrow().clone();
                    // The file of what follows is the same one once it plays.
                    let mut carried = |path: Option<PathBuf>| {
                        let path = path?;
                        let known = [&had.playing, &had.next].into_iter().flatten();
                        if let Some(known) = known.into_iter().find(|sent| sent.path == path) {
                            return Some(Arc::clone(known));
                        }
                        last_track += 1;
                        let song = names.iter().find(|(named, _)| *named == path);
                        let song = song.map(|(_, song)| song.clone());
                        tokio::task::block_in_place(|| Sent::open(last_track, path, song))
                            .inspect_err(|error| {
                                note(format_args!("track {last_track} is not sent: {error}"));
                            })
                            .ok()
                    };
                    let (playing, next) = (carried(playing), carried(next));
                    let track = |sent: &Option<Arc<Sent>>| sent.as_ref().map(|sent| sent.track);
                    if let Some(sent) = playing.as_ref().filter(|_| track(&playing) != track(&had.playing)) {
                        listening = emit(Heard::Carrying {
                            size: sent.size,
                            sent: sent.is_sent(),
                        });
                    }
                    say.send_modify(|said| {
                        said.playing = playing;
                        said.next = next;
                    });
                }
                Some(Command::Gains(gains)) => say.send_modify(|said| said.gains = gains),
                Some(Command::Keeping(keeping)) => say.send_modify(|said| said.keeping = keeping),
                Some(Command::Reacted { play, by }) => {
                    relayed.insert(play, Frame::Reactions { play, by }.written().into());
                    while relayed.len() > MOST_PLAYS {
                        relayed.pop_first();
                    }
                }
                Some(Command::Offer(to)) => {
                    let member = to.map(|to| peers.get(&to).and_then(|peer| peer.member));
                    let taken = match member {
                        None => handing.step(Input::Offers(None)),
                        Some(member) => member.is_some_and(|member| {
                            handing.step(Input::Offers(Some(member)))
                        }),
                    };
                    if let Some(to) = to.filter(|_| !taken) {
                        listening = emit(Heard::Hands(Hands::NotGiven(to)));
                    }
                }
                Some(Command::Estate(now)) => {
                    let given = handing.given();
                    let frame = Frame::Estate(Estate { given, ..now }).written().into();
                    say.send_modify(|said| said.estate = Some(frame));
                }
                Some(Command::Reopen) if !reopening && !handing.hosts() => {
                    reopening = true;
                    let reopens = reopens.clone();
                    tokio::spawn(async move {
                        let _ = reopens.send(open().await);
                    });
                }
                // Asked already, or of a room that goes on.
                Some(Command::Reopen) => {}
                // A guest's to say.
                Some(Command::Host(_)) => {}
                Some(Command::Trust { peer, word }) => {
                    if let Some(peer) = peers.get(&peer) {
                        let _ = peer.orders.send(Order::Trust(word));
                    }
                }
                // A guest's to be asked.
                Some(Command::Own { .. } | Command::React { .. } | Command::Vote { .. }) => {}
                // Who is gone is asked nothing: the app is told it left.
                Some(Command::Let { peer, requests }) => {
                    if let Some(peer) = peers.get(&peer) {
                        let _ = peer.orders.send(Order::Let(requests));
                    }
                }
                Some(Command::Reply { peer, request, reply }) => {
                    if let Some(peer) = peers.get(&peer) {
                        let _ = peer.orders.send(Order::Reply { request, reply });
                    }
                }
                Some(Command::Fetch { peer, request, index, to }) => {
                    if let Some(peer) = peers.get(&peer) {
                        let _ = peer.orders.send(Order::Fetch { request, index, to });
                    }
                }
                // A guest's to ask.
                Some(Command::Request { .. }) => {}
            },
            _ = looking.tick() => {
                let roster = handing.roster();
                for peer in peers.values_mut() {
                    peer.listed |= peer.member.is_some_and(|member| roster.get(member).is_some());
                }
                let out: Vec<u64> = peers
                    .iter()
                    .filter(|(_, peer)| {
                        let is_in = peer.member.is_none_or(|member| roster.get(member).is_some());
                        peer.gone && peer.listed && !is_in
                    })
                    .map(|(id, _)| *id)
                    .collect();
                for peer in out {
                    peers.remove(&peer);
                    listening &= emit(Heard::Left(peer));
                }
                // One who hosts no longer says nothing as one.
                if !handing.hosts() {
                    continue;
                }
                let playing = say.borrow().playing.clone();
                let stand = match &playing {
                    // Its guests hear a song of the host before, and this
                    // one's own is on its way.
                    None if stood.is_none() && opened.elapsed() < TAKES_TIME => None,
                    None => Some(None),
                    // Not said while the engine is still at the file before.
                    Some(sent) => stand_of(&me.clock, sent, opened).map(Some),
                };
                if let Some(stand) = stand.filter(|stand| moved(stood.as_ref(), stand)) {
                    stood = Some((stand, Instant::now()));
                    let frame = Frame::State(stand).written().into();
                    say.send_modify(|said| said.stand = Some(frame));
                }
            }
            Some((connection, permit)) = arriving.recv() => {
                last_peer += 1;
                tokio::spawn(admit(connection, last_peer, door.clone(), permit));
            }
            Some(turn) = seat.turns.recv() => {
                let peer_of = |member| {
                    let of = |(_, peer): &(&u64, &Peer)| peer.member == Some(member);
                    peers.iter().find(of).map(|(id, _)| *id)
                };
                match turn {
                    Turns::NotTaken(member) => {
                        if let Some(peer) = peer_of(member) {
                            listening = emit(Heard::Hands(Hands::NotTaken(peer)));
                        }
                    }
                    Turns::Vanished(member) => {
                        if let Some(peer) = peer_of(member) {
                            listening = emit(Heard::Hands(Hands::Vanished(peer)));
                        }
                    }
                    Turns::NotGiven(member) => {
                        if let Some(peer) = peer_of(member) {
                            listening = emit(Heard::Hands(Hands::NotGiven(peer)));
                        }
                    }
                    Turns::Gave(member) => {
                        gave = true;
                        if let Some(peer) = peer_of(member) {
                            listening = emit(Heard::Hands(Hands::Gave(peer)));
                        }
                    }
                    Turns::Paused => {
                        note("the room stands still: too many are out of reach");
                        // Nobody new comes in meanwhile, and whoever asks is
                        // told why.
                        let asking: Vec<u64> = peers
                            .iter_mut()
                            .filter_map(|(id, peer)| {
                                let _ = peer.decide.take()?.send(Answer::Still);
                                Some(*id)
                            })
                            .collect();
                        for peer in asking {
                            peers.remove(&peer);
                            listening &= emit(Heard::Left(peer));
                        }
                        listening &= emit(Heard::Hands(Hands::Paused));
                    }
                    Turns::GoesOn => {
                        note("the room goes on");
                        gave = false;
                        leaving.retain(|&id| !handing.step(Input::Left { id }));
                        listening = emit(Heard::Hands(Hands::GoesOn));
                        // What was held back meanwhile is told now.
                        say.send_modify(|_| {});
                    }
                    Turns::Follows(member) => {
                        note(format_args!("member {member} hosts the room from here on"));
                        break Turn::Follows(member);
                    }
                    Turns::Over => {
                        let why = if handing.is_closed() { HOST_CLOSED } else { NOBODY_HOSTS };
                        emit(Heard::Ended(why.to_owned()));
                        break Turn::Over;
                    }
                    // A guest's to know.
                    Turns::Waiting(_)
                    | Turns::StandsStill(_)
                    | Turns::Back
                    | Turns::Asking(_)
                    | Turns::AskMe
                    | Turns::AskNoMore
                    | Turns::OfferedMe
                    | Turns::OfferedNoMore
                    | Turns::Hosts => {}
                }
            }
            Some(opened) = reopened.recv() => {
                reopening = false;
                match opened {
                    // It went on meanwhile, or another hosts it.
                    Ok((endpoint, _)) if handing.hosts() || gave => {
                        tokio::spawn(async move { endpoint.close().await });
                    }
                    Err(why) => listening = emit(Heard::Reopened(Err(why))),
                    Ok((endpoint, secret)) => {
                        places.tell(&endpoint);
                        let invite = Invite {
                            host: *endpoint.id().as_bytes(),
                            secret,
                        };
                        // Who is there still comes along: told the way in
                        // before this room is closed.
                        let mut passes = Vec::new();
                        for peer in peers.values().filter(|peer| peer.hands && !peer.gone) {
                            let mut pass = [0; SECRET_LENGTH];
                            if let (Some(member), Ok(())) = (peer.member, getrandom::fill(&mut pass)) {
                                passes.push((pass, member));
                                let _ = peer.orders.send(Order::Move(invite.clone(), pass));
                            }
                        }
                        let new = Seat::opened(endpoint, places, handing.me, handing.given());
                        tokio::time::sleep(FLUSH_TIME).await;
                        break Turn::Reopened(Box::new(new), invite, passes);
                    }
                }
            }
            Some(met) = meets.recv() => match met {
                Met::Asked { peer, name, sound, votes, standing, hands, right, connection, decide, orders } => {
                    let trusted = standing.friend.is_some();
                    let mut new = Peer {
                        connection,
                        decide: Some(decide),
                        orders,
                        member: None,
                        hands,
                        trusted,
                        listed: false,
                        gone: false,
                    };
                    let had = match &right {
                        Right::Member(member) => {
                            let of = |(_, peer): &(&u64, &Peer)| peer.member == Some(*member);
                            peers.iter().find(of).map(|(id, _)| *id)
                        }
                        _ => None,
                    };
                    if had.is_none() && peers.len() >= MOST_PEOPLE {
                        note(format_args!("connection {peer} was turned away: the room is full"));
                        new.connection.close(VarInt::from_u32(FULL), b"full");
                        continue;
                    }
                    let was = match right {
                        Right::None if !handing.hosts() => {
                            if let Some(decide) = new.decide.take() {
                                let _ = decide.send(Answer::Still);
                            }
                            continue;
                        }
                        Right::None => {
                            peers.insert(peer, new);
                            listening = emit(Heard::Asked { peer, name, sound, votes, hands, standing });
                            continue;
                        }
                        Right::Member(member) => {
                            new.member = Some(member);
                            new.listed = true;
                            member
                        }
                        Right::Was(was) => {
                            new.member = lets_in(&handing, &new);
                            was
                        }
                    };
                    let Some(member) = new.member else {
                        if let Some(decide) = new.decide.take() {
                            let _ = decide.send(Answer::Still);
                        }
                        continue;
                    };
                    handing.step(Input::Trusts(member, trusted));
                    // The one that is there again is who it was.
                    let known = had.unwrap_or(peer);
                    if let Some(decide) = new.decide.take() {
                        let _ = decide.send(Answer::In(known, member));
                    }
                    if let Some(before) = peers.insert(known, new) {
                        before.connection.close(VarInt::from_u32(ELSEWHERE), b"elsewhere");
                    }
                    listening = emit(Heard::Returned {
                        peer: known,
                        member,
                        was,
                        name,
                        sound,
                        votes,
                        hands,
                        standing,
                    });
                }
                Met::Trust { peer, standing, news } => {
                    if let Some(known) = peers.get_mut(&peer) {
                        known.trusted = standing.friend.is_some();
                        if let Some(member) = known.member {
                            handing.step(Input::Trusts(member, known.trusted));
                        }
                        listening = emit(Heard::Trust { peer, standing, news });
                    }
                }
                // Not of who was removed meanwhile.
                Met::Requested { peer, request, list, tracks } => {
                    if peers.contains_key(&peer) {
                        listening = emit(Heard::Requested { peer, request, list, tracks });
                    }
                }
                Met::Fetched { peer, request, index, fetched } => {
                    if peers.contains_key(&peer) {
                        listening = emit(Heard::Fetched { peer, request, index, fetched });
                    }
                }
                Met::Reacted { peer, play, reactions } => {
                    if peers.contains_key(&peer) {
                        listening = emit(Heard::Reacted { peer, play, reactions });
                    }
                }
                Met::Voted { peer, play, skip } => {
                    if peers.contains_key(&peer) {
                        listening = emit(Heard::Voted { peer, play, skip });
                    }
                }
                Met::Goodbye(peer) => {
                    if peers.remove(&peer).is_some() {
                        listening = emit(Heard::Left(peer));
                    }
                }
                Met::Gone(peer, connection) => {
                    // Not who was declined or removed: the app knows of those.
                    // Nor one that has another connection by now.
                    let Some(gone) = peers.get_mut(&peer) else { continue };
                    if gone.connection.stable_id() != connection {
                        continue;
                    }
                    gone.gone = true;
                    // One that can come back is waited for, for as long as
                    // the members count it.
                    if gone.hands && gone.member.is_some() {
                        continue;
                    }
                    if let Some(id) = gone.member
                        && !handing.step(Input::Left { id })
                    {
                        leaving.push(id);
                    }
                    peers.remove(&peer);
                    listening = emit(Heard::Left(peer));
                }
            },
        }
    };
    seat.arrive_at(None);
    match &turn {
        Turn::Left(_) => {
            // The room ends for everybody with its host, unless that gave it
            // to another: then only its own part does.
            handing.step(Input::Closes);
            // It may have been given away just now.
            while let Ok(turn) = seat.turns.try_recv() {
                gave = match turn {
                    Turns::Gave(_) => true,
                    Turns::GoesOn => false,
                    _ => gave,
                };
            }
            tokio::time::sleep(FLUSH_TIME).await;
            let (code, why): (u32, &[u8]) = if gave { (0, b"") } else { (CLOSED, b"closed") };
            for peer in peers.values() {
                peer.connection.close(VarInt::from_u32(code), why);
            }
        }
        // Players from before this cannot follow, and hear that it is over.
        Turn::Follows(_) | Turn::Reopened(..) | Turn::Over | Turn::Hosts => {
            for peer in peers.values().filter(|peer| !peer.hands || peer.member.is_none()) {
                peer.connection.close(VarInt::from_u32(CLOSED), b"closed");
            }
            if matches!(turn, Turn::Reopened(..)) {
                handing.step(Input::Closes);
            }
        }
    }
    turn
}

/// Lets in who asks: its number in the room, when that can take it now.
fn lets_in(handing: &Handing, asks: &Peer) -> Option<MemberId> {
    let member = succession::Member {
        id: handing.next_member(),
        standby: standby(asks.connection.remote_id()),
        trusted: asks.trusted,
        able: asks.hands,
    };
    handing.step(Input::Joined(member)).then_some(member.id)
}

/// Where the file that plays is, by the host's clock, when it is the file
/// the engine says is heard.
fn stand_of(clock: &Clock, sent: &Sent, opened: Instant) -> Option<Stand> {
    let heard = clock.heard()?;
    if heard.path.as_deref() != Some(sent.path.as_path()) {
        return None;
    }
    Some(Stand {
        track: sent.track,
        playing: heard.timeline.playing,
        position: micros(heard.timeline.position),
        at: micros(heard.timeline.at.saturating_duration_since(opened)),
    })
}

/// Whether where what plays is now is news to the guests, who were last
/// told `stood`: another track, played or paused, somewhere a track
/// playing on from where it was would not be, or the same again after a
/// while.
fn moved(stood: Option<&(Option<Stand>, Instant)>, now: &Option<Stand>) -> bool {
    let Some((was, when)) = stood else {
        return true;
    };
    match (was, now) {
        (None, None) => false,
        (Some(was), Some(now)) => {
            let leapt = if now.playing {
                let ahead = |stand: &Stand| i128::from(stand.position) - i128::from(stand.at);
                (ahead(now) - ahead(was)).unsigned_abs() > u128::from(STAND_SLACK)
            } else {
                now.position.abs_diff(was.position) > STAND_SLACK
            };
            was.track != now.track
                || was.playing != now.playing
                || leapt
                || when.elapsed() >= STAND_AGAIN
        }
        _ => true,
    }
}

fn micros(time: Duration) -> u64 {
    u64::try_from(time.as_micros()).unwrap_or(u64::MAX)
}

/// One connection to the host, from its handshake to its end: it has
/// [`ASK_TIME`] to show the invite, and a moment more to prove that it is a
/// friend when it says so, then waits for the host's word, and once let in
/// is told what plays and shown its cover whenever they
/// change, and sent its sound when its player has any.
async fn admit(connection: Connection, peer: u64, door: Door, permit: OwnedSemaphorePermit) {
    let asked = timeout(ASK_TIME, async {
        // A guest speaks on the one stream it opens, and sends no file:
        // the endpoint's own word already ([`host_transport`]).
        connection.set_max_concurrent_uni_streams(VarInt::from_u32(0));
        connection.set_max_concurrent_bi_streams(VarInt::from_u32(1));
        let (send, mut recv) = connection
            .accept_bi()
            .await
            .map_err(|error| format!("it opened no stream: {error}"))?;
        let frame = read(&mut recv, MOST_ASK).await.ok_or("it did not ask")?;
        Ok::<_, String>((send, recv, frame))
    })
    .await;
    drop(permit);
    let (mut send, recv, frame) = match asked {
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
    // A member of the room comes in by the key it asks under, as no other has
    // it, and has no invite of a host that took the room over.
    let member = door.handing.who(connection.remote_id());
    let member = member.filter(|&member| !door.handing.is_put_out(member));
    let knows = |secret: &[u8; SECRET_LENGTH], back: bool, pass: &Option<[u8; SECRET_LENGTH]>| {
        if back {
            return member.map(Right::Member);
        }
        if !same(secret, &door.secret) {
            return None;
        }
        let was = pass.and_then(|pass| {
            let of = |(known, _): &&([u8; SECRET_LENGTH], MemberId)| same(known, &pass);
            door.passes.iter().find(of).map(|(_, was)| *was)
        });
        Some(was.map_or(Right::None, Right::Was))
    };
    let (name, sound, own, plays, reacts, votes, friends, hands, right) = match Frame::read(&frame) {
        Some(Frame::Ask {
            secret,
            name,
            sound,
            own,
            plays,
            reacts,
            votes,
            friends,
            hands,
            back,
            pass,
        }) if (!back || door.handing.hosts()) && knows(&secret, back, &pass).is_some() => {
            let right = knows(&secret, back, &pass).unwrap_or(Right::None);
            (name, sound, own, plays, reacts, votes, friends, hands, right)
        }
        // It is a member, and this player hosts at some other time.
        Some(Frame::Ask { back: true, .. }) if member.is_some() => {
            connection.close(VarInt::from_u32(NOT_HOST), b"no host");
            return;
        }
        _ => {
            note(format_args!(
                "connection {peer} was turned away: it did not show the room's invite"
            ));
            connection.close(VarInt::from_u32(REFUSED), b"refused");
            return;
        }
    };

    let mut waiting = Waiting::new(recv);
    // One whose player knows of friends may be one, whatever it is called.
    let greeted = friends.filter(|_| sound).and_then(|greeting| {
        // Of a member that is back there is no invite either end goes by.
        let secret = if matches!(right, Right::Member(_)) { NO_SECRET } else { door.secret };
        let meeting = trust::meeting(&door.book, &connection, door.me, Role::Host, &secret, &name);
        meeting.map(|meeting| (meeting, greeting))
    });
    let mut meeting = None;
    if let Some((mut met, Sealed(greeting))) = greeted {
        let answer = tokio::task::block_in_place(|| met.greeted(&greeting));
        if let Some(answer) = answer {
            if send.write_all(&trust::written(vec![answer])).await.is_err() {
                return;
            }
            let proving = timeout(RECOGNISE_TIME, async {
                while met.awaits_proof() {
                    let letter = waiting.letter().await?;
                    tokio::task::block_in_place(|| met.hear(&letter));
                }
                Some(())
            });
            tokio::select! {
                // One that takes longer is asked about like any other.
                proved = proving => if let Ok(None) = proved {
                    turn_away(peer, &connection);
                    return;
                },
                why = connection.closed() => {
                    note(format_args!("connection {peer} went before it was asked about: {why}"));
                    return;
                }
            }
        }
        meeting = Some(met);
    }

    let mut standing = meeting.as_ref().map(Meeting::standing).unwrap_or_default();
    let (decide, mut decided) = oneshot::channel();
    let (order, orders) = unbounded_channel();
    let asked = Met::Asked {
        peer,
        name: name.clone(),
        sound,
        // Without sound, nothing it says is heard.
        votes: votes && sound,
        standing,
        hands: hands && sound,
        right,
        connection: connection.clone(),
        decide,
        orders: order,
    };
    if door.met.send(asked).is_err() {
        return;
    }
    note(format_args!("connection {peer} showed the invite and asks to be let in"));
    let id = connection.stable_id();
    let answer = loop {
        tokio::select! {
            // No word: the room is full, or closed.
            decided = &mut decided => break decided.unwrap_or(Answer::Declined),
            why = connection.closed() => {
                note(format_args!("connection {peer} went before the host's word: {why}"));
                let _ = door.met.send(Met::Gone(peer, id));
                return;
            }
            letter = waiting.letter() => match (letter, &mut meeting) {
                // It proved late who it is.
                (Some(letter), Some(meeting)) => {
                    let said = tokio::task::block_in_place(|| meeting.hear(&letter));
                    if said.news.is_some() {
                        standing = meeting.standing();
                        let _ = door.met.send(Met::Trust { peer, standing, news: said.news });
                    }
                }
                (Some(_), None) => {}
                (None, _) => {
                    turn_away(peer, &connection);
                    let _ = door.met.send(Met::Gone(peer, id));
                    return;
                }
            },
        }
    };
    let still = matches!(answer, Answer::Still);
    let Answer::In(peer, member) = answer else {
        note(format_args!("connection {peer} is not let in"));
        if send.write_all(&Frame::Declined { still }.written()).await.is_ok() {
            let _ = send.finish();
            // The guest closes once it has read the host's word.
            let _ = timeout(DECLINE_TIME, connection.closed()).await;
        }
        return;
    };

    note(format_args!(
        "guest {peer} is let in as member {member}, {} sound, {} plays by number",
        if sound { "with" } else { "without" },
        if plays { "knows" } else { "does not know" }
    ));
    let accepted = Frame::Accepted {
        host: door.name.to_string(),
        sound: true,
        keeping: door.said.borrow().keeping,
        me: Some(member),
        reacts: true,
        friends: meeting.is_some(),
        roster: hands.then(|| (door.handing.roster(), door.handing.me)),
    };
    match send.write_all(&accepted.written()).await {
        Ok(()) => {
            let says = sound.then(|| waiting.let_in()).flatten();
            let Frame::Accepted { keeping, .. } = accepted else {
                return;
            };
            // From here on the two may trust each other: it reads the same
            // in what it was sent.
            let together = tokio::task::block_in_place(|| meeting.map(|meeting| meeting.let_in(&name)));
            let room = (door.opened, keeping, own, reacts);
            let host = (orders, door.met.clone());
            let trusting = Trusting::new(together, standing);
            let place = Placed {
                peer,
                member,
                hold: hands.then(|| door.handing.holds(member)),
                handing: door.handing,
            };
            serve(place, &mut send, (says, sound), door.said, &connection, room, (host, trusting)).await;
        }
        Err(error) => note(format_args!("connection {peer} could not be let in: {error}")),
    }
    let _ = door.met.send(Met::Gone(peer, id));
}

/// A guest that is in the room, as its task has it.
struct Placed {
    peer: u64,
    member: MemberId,
    /// What there is to say to it about who hosts, when its player knows of
    /// that.
    hold: Option<Hold>,
    handing: Arc<Handing>,
}

/// The next word there is to say about who hosts; none ever where nothing is.
async fn next_word(hold: &mut Option<Hold>) -> Say {
    match hold {
        Some(hold) => match hold.words.recv().await {
            Some(word) => word,
            None => std::future::pending().await,
        },
        None => std::future::pending().await,
    }
}

/// Ends the connection of one that waits and does not stop saying things.
fn turn_away(peer: u64, connection: &Connection) {
    note(format_args!("connection {peer} was turned away: it says too much for one who waits"));
    connection.close(VarInt::from_u32(TOO_MUCH), b"too much");
}

/// Has a guest told what plays and shown its cover, as the host said them
/// last and whenever it says either anew, until the guest's connection
/// ends or the room does. One whose player has sound (and `says` this) is
/// offered the files of what plays and what follows, sent the
/// bytes of them it wants (one that plays its own copies, `own`, is told
/// what song each is, and sent no byte of a named one it does not want),
/// and told where what plays is, what the host's
/// clock reads (it started when the room `opened`), and whether what
/// plays may be kept when that is no longer as it was let in with
/// (`kept`). One whose player knows of reactions (`reacts`) is told what
/// everybody makes of the last plays, whenever that changes, and is heard
/// on what it makes of them itself. One the host lets (`orders`, what the host asks of this task)
/// is taken requests of, which the host's loop is told (`met`) once they
/// are whole, and sends the files the host fetches of those it took: one
/// at a time, on streams taken only meanwhile. The letters of the two about
/// trusting each other are read and written here too (`trusting`).
async fn serve(
    Placed {
        peer,
        member,
        mut hold,
        handing,
    }: Placed,
    send: &mut SendStream,
    (says, sound): (Option<Coming>, bool),
    mut said: watch::Receiver<Said>,
    connection: &Connection,
    (opened, kept, own, reacts): (Instant, bool, bool, bool),
    ((mut orders, met), mut trusting): ((UnboundedReceiver<Order>, UnboundedSender<Met>), Trusting),
) {
    let (asked, mut asks) = channel(FRAMES_WAITING);
    let reading = says.map(|says| tokio::spawn(read_frames(says, MOST_ASK, asked)));
    let (summed, mut sums) = unbounded_channel();
    let mut has = Said::default();
    // The files it was offered, whether it was told it may keep what
    // plays, and the streams it is being sent files on: one a track,
    // cut short when its end here is dropped.
    let mut offered: Vec<Arc<Sent>> = Vec::new();
    // Which of them it was last told follows what plays.
    let mut follows: Option<u32> = None;
    let mut keeping = kept;
    let mut sending: HashMap<u32, oneshot::Sender<()>> = HashMap::new();
    // Whether it may ask for tracks of its own to be queued, what it asked
    // for and the host is not done with, and the file being fetched of
    // that, which the last fetch's number names on the way.
    let mut lets = false;
    let mut requests: HashMap<u32, Wish> = HashMap::new();
    let mut fetching: Option<Fetching> = None;
    let mut last_fetch = 0;
    let files = Files::default();
    // What it makes of the last plays and its host was not told yet: the
    // last word on each, which goes on no faster than it may.
    let mut reactions: BTreeMap<u64, Reactions> = BTreeMap::new();
    let mut reacting = Pace::new(REACTS_AT_ONCE, REACTS_EVERY, Instant::now());
    // Its last word on whether a play is to be skipped goes on with
    // those, and before them.
    let mut vote: Option<(u64, bool)> = None;
    // How loud it was told the files are that it was offered.
    let mut leveled: HashMap<u32, Gains> = HashMap::new();
    let (did, mut done) = unbounded_channel();
    let taking = tokio::spawn(take_streams(connection.clone(), Arc::clone(&files), did.clone()));
    let mut watching = tokio::time::interval(FETCH_WATCH.min(GOODBYE_TIME));
    watching.set_missed_tick_behavior(MissedTickBehavior::Skip);
    // Gives a fetch up, and tells the host's loop why.
    let give_up = |fetch: Fetching, why: &str| {
        let (request, index) = (fetch.request, fetch.index);
        note(format_args!("guest {peer}'s request {request} lost track {index}: {why}"));
        end_fetch(fetch, &files, connection, false);
        let _ = met.send(Met::Fetched {
            peer,
            request,
            index,
            fetched: Err(why.to_owned()),
        });
    };
    // It was put out, and is heard until then, for its goodbye.
    let mut out: Option<Instant> = None;
    let hands = hold.is_some();
    'served: loop {
        if out.is_some_and(|until| Instant::now() >= until) {
            connection.close(VarInt::from_u32(REMOVED), b"removed");
            break;
        }
        // One who does not host at this moment does nothing as a host. What
        // there is to tell waits, and is told once it does.
        let hosts = out.is_none() && handing.hosts();
        while hosts && (vote.is_some() || !reactions.is_empty()) && reacting.take(Instant::now()).is_none() {
            if let Some((play, skip)) = vote.take() {
                let _ = met.send(Met::Voted { peer, play, skip });
            } else if let Some((play, reactions)) = reactions.pop_last() {
                let _ = met.send(Met::Reacted { peer, play, reactions });
            }
        }
        while let Some(came) = trusting.read() {
            if let Some((standing, news)) = came.told {
                let _ = met.send(Met::Trust { peer, standing, news });
            }
            if send.write_all(&trust::written(came.letters)).await.is_err() {
                break 'served;
            }
        }
        let latest = said.borrow_and_update().clone();
        let latest = if hosts { latest } else { has.clone() };
        let mut frames: Vec<Arc<[u8]>> = Vec::new();
        if hands
            && let Some(estate) = &latest.estate
            && has.estate.as_ref().is_none_or(|had| !Arc::ptr_eq(had, estate))
        {
            frames.push(Arc::clone(estate));
            has.estate = Some(Arc::clone(estate));
        }
        // What plays before its cover: a guest takes a cover to be of
        // what it was last told plays.
        for (frame, had) in [(&latest.told, &mut has.told), (&latest.cover, &mut has.cover)] {
            let Some(frame) = frame else { continue };
            if had.as_ref().is_none_or(|had| !Arc::ptr_eq(had, frame)) {
                frames.push(Arc::clone(frame));
                *had = Some(Arc::clone(frame));
            }
        }
        // Of a play it was told of by now.
        if reacts {
            for (play, frame) in &latest.reactions {
                if has.reactions.get(play).is_none_or(|had| !Arc::ptr_eq(had, frame)) {
                    frames.push(Arc::clone(frame));
                }
            }
            has.reactions.clone_from(&latest.reactions);
        }
        if sound && hosts {
            if keeping != latest.keeping {
                keeping = latest.keeping;
                frames.push(Frame::Keeping(latest.keeping).written().into());
            }
            let carried = [(&latest.playing, false), (&latest.next, true)];
            let carried = carried
                .into_iter()
                .filter_map(|(sent, next)| Some((sent.as_ref()?, next)));
            let carried: Vec<(&Arc<Sent>, bool)> = carried.collect();
            offered.retain(|sent| {
                let still = carried.iter().any(|(carried, _)| carried.track == sent.track);
                if !still {
                    follows.take_if(|follows| *follows == sent.track);
                    sending.remove(&sent.track);
                    frames.push(Frame::Gone { track: sent.track }.written().into());
                }
                still
            });
            leveled.retain(|track, _| offered.iter().any(|sent| sent.track == *track));
            for &(sent, next) in &carried {
                let track = sent.track;
                // How loud it is before it is offered, so that it starts
                // at its level.
                let gains = latest.gains.iter().find(|(path, _)| *path == sent.path);
                if let Some(&(_, gains)) = gains
                    && leveled.insert(track, gains) != Some(gains)
                {
                    frames.push(Frame::Gains { track, gains }.written().into());
                }
                let size = sent.size;
                if offered.iter().any(|had| had.track == track) {
                    // It played, or followed before another did.
                    if next && follows != Some(track) {
                        follows = Some(track);
                        frames.push(Frame::Offer { track, size, next }.written().into());
                    }
                    continue;
                }
                if next {
                    follows = Some(track);
                }
                offered.push(Arc::clone(sent));
                // A guest that may have the song itself is told what it
                // is, and sent nothing of the file before it wants it.
                let named = sent.song.as_ref().filter(|_| own && sent.is_sent());
                if let Some(song) = named {
                    let song = song.clone();
                    frames.push(Frame::Named { track, song }.written().into());
                }
                frames.push(Frame::Offer { track, size, next }.written().into());
                if !sent.is_sent() {
                    continue;
                }
                let (mut hash, summed) = (sent.hash.clone(), summed.clone());
                tokio::spawn(async move {
                    let hash = hash.wait_for(Option::is_some).await.ok().and_then(|hash| *hash);
                    if let Some(hash) = hash {
                        let _ = summed.send((track, hash));
                    }
                });
                // What plays is sent unasked; what follows when the guest
                // has what plays, and asks.
                if !next && named.is_none() {
                    sending.insert(track, start(connection, sent, 0, whole_of(size)));
                }
            }
            // Where a track is, once it was offered.
            if let Some(stand) = &latest.stand
                && has.stand.as_ref().is_none_or(|had| !Arc::ptr_eq(had, stand))
            {
                frames.push(Arc::clone(stand));
                has.stand = Some(Arc::clone(stand));
            }
        }
        for frame in frames {
            if let Err(error) = send.write_all(&frame).await {
                note(format_args!("guest {peer} could not be told: {error}"));
                break 'served;
            }
        }
        tokio::select! {
            changed = said.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            why = connection.closed() => {
                note(format_args!("guest {peer} is gone: {why}"));
                break;
            }
            word = next_word(&mut hold) => {
                if send.write_all(&Frame::Hand(word).written()).await.is_err() {
                    break;
                }
            }
            Some(body) = asks.recv() => {
                let answer = match Frame::read(&body) {
                    Some(Frame::Hand(word)) if hands => {
                        let goes = matches!(&word, Say::With { how: Stance::Over, .. });
                        handing.step(Input::Said(member, word));
                        if goes {
                            note(format_args!("guest {peer} says goodbye"));
                            let _ = met.send(Met::Goodbye(peer));
                            // Its word is acted on, and nothing else of it.
                            out.get_or_insert(Instant::now() + FLUSH_TIME);
                        }
                        None
                    }
                    // One that is put out is heard on nothing else.
                    _ if out.is_some() => None,
                    Some(Frame::Ping { sent }) => Some(Frame::Pong {
                        sent,
                        at: micros(opened.elapsed()),
                    }),
                    Some(Frame::Want { track, stream, from, to }) => {
                        let wanted = offered.iter().find(|sent| sent.track == track);
                        match wanted {
                            Some(sent) if sent.is_sent() && from < to && to <= sent.size => {
                                let spans = vec![(from, to)];
                                sending.insert(track, start(connection, sent, stream, spans));
                            }
                            _ => note(format_args!(
                                "guest {peer} wants what there is not of track {track}"
                            )),
                        }
                        None
                    }
                    // The guest's word, which is all it is: it is sent
                    // nothing of that file until it wants some.
                    Some(Frame::Own { track }) => {
                        if offered.iter().any(|sent| sent.track == track) {
                            sending.remove(&track);
                            note(format_args!("guest {peer} plays its own copy of track {track}"));
                        }
                        None
                    }
                    Some(Frame::Vote { play, skip }) => {
                        vote = Some((play, skip));
                        None
                    }
                    Some(Frame::Friend(letter)) => {
                        trusting.take(letter);
                        None
                    }
                    Some(Frame::React { play, reactions: now }) => {
                        reactions.insert(play, now);
                        while reactions.len() > MOST_PLAYS {
                            reactions.pop_first();
                        }
                        None
                    }
                    // Asked twice under one number, it is asked once.
                    Some(Frame::Request { request, .. }) if requests.contains_key(&request) => None,
                    Some(Frame::Request { request, list, of, tracks }) => {
                        let mut wish = Wish {
                            list,
                            of: usize::try_from(of).unwrap_or(usize::MAX),
                            tracks: Vec::new(),
                            taken: false,
                        };
                        let fits = lets
                            && handing.hosts()
                            && (1..=MOST_LISTED).contains(&wish.of)
                            && (wish.list.is_some() || wish.of == 1)
                            && requests.len() < MOST_REQUESTS
                            && wish.add(tracks);
                        if fits {
                            if wish.is_whole() {
                                let _ = met.send(Met::Requested {
                                    peer,
                                    request,
                                    list: wish.list.clone(),
                                    tracks: wish.tracks.clone(),
                                });
                            }
                            requests.insert(request, wish);
                            None
                        } else {
                            note(format_args!(
                                "guest {peer} asks for what it may not: request {request}"
                            ));
                            Some(Frame::Reply { request, reply: Reply::Denied })
                        }
                    }
                    Some(Frame::More { request, tracks }) => {
                        let wish = requests.get_mut(&request).filter(|wish| !wish.is_whole());
                        match wish.map(|wish| (wish.add(tracks), wish)) {
                            Some((true, wish)) => {
                                if wish.is_whole() {
                                    let _ = met.send(Met::Requested {
                                        peer,
                                        request,
                                        list: wish.list.clone(),
                                        tracks: wish.tracks.clone(),
                                    });
                                }
                                None
                            }
                            // More than it said it has.
                            Some((false, _)) => {
                                requests.remove(&request);
                                Some(Frame::Reply { request, reply: Reply::Denied })
                            }
                            None => None,
                        }
                    }
                    // The hash of the file being fetched, or that its guest
                    // has it no more.
                    Some(Frame::Sum { track, hash }) => {
                        if let Some(fetch) = fetching.as_mut().filter(|fetch| fetch.track == track) {
                            fetch.taking.hash = Some(hash);
                            check(&mut fetch.taking, track, &did);
                        }
                        None
                    }
                    Some(Frame::Gone { track }) => {
                        if let Some(fetch) = fetching.take_if(|fetch| fetch.track == track) {
                            give_up(fetch, FETCH_GONE);
                        }
                        None
                    }
                    _ => None,
                };
                if let Some(answer) = answer
                    && send.write_all(&answer.written()).await.is_err()
                {
                    break;
                }
            }
            Some((track, hash)) = sums.recv() => {
                let sum = Frame::Sum { track, hash };
                if offered.iter().any(|sent| sent.track == track)
                    && send.write_all(&sum.written()).await.is_err()
                {
                    break;
                }
            }
            Some(order) = orders.recv() => {
                let frame = match order {
                    Order::TurnOut => {
                        out = Some(Instant::now() + GOODBYE_TIME);
                        Some(Frame::TurnedOut)
                    }
                    Order::Move(invite, pass) => Some(Frame::Moved { invite, pass }),
                    Order::Trust(word) => {
                        let Some(came) = trusting.say(word) else {
                            continue;
                        };
                        if let Some((standing, news)) = came.told {
                            let _ = met.send(Met::Trust { peer, standing, news });
                        }
                        if send.write_all(&trust::written(came.letters)).await.is_err() {
                            break;
                        }
                        None
                    }
                    Order::Let(now) => {
                        let news = lets != now;
                        lets = now;
                        news.then_some(Frame::Lets(now))
                    }
                    Order::Reply { request, reply } => {
                        let known = match reply {
                            Reply::Accepted => requests
                                .get_mut(&request)
                                .map(|wish| wish.taken = true)
                                .is_some(),
                            Reply::Denied | Reply::Queued | Reply::Failed => {
                                requests.remove(&request).is_some()
                            }
                        };
                        // Done with, nothing more of it is fetched.
                        if reply != Reply::Accepted
                            && let Some(fetch) = fetching.take_if(|fetch| fetch.request == request)
                        {
                            end_fetch(fetch, &files, connection, false);
                        }
                        known.then_some(Frame::Reply { request, reply })
                    }
                    Order::Fetch { request, index, to } => {
                        let size = requests
                            .get(&request)
                            .filter(|wish| wish.taken)
                            .and_then(|wish| wish.tracks.get(usize::try_from(index).ok()?))
                            .map(|track| track.size);
                        let made = match (size, &fetching) {
                            (None, _) => Err(FETCH_UNASKED.to_owned()),
                            (_, Some(_)) => Err(FETCH_BUSY.to_owned()),
                            (Some(size), None) => tokio::task::block_in_place(|| {
                                if let Some(folder) = to.parent() {
                                    std::fs::create_dir_all(folder)?;
                                }
                                Arriving::create(to, size)
                            })
                            .map_err(|error| error.to_string()),
                        };
                        match made {
                            Ok(source) => {
                                last_fetch += 1;
                                files
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .insert(last_fetch, source.clone());
                                fetching = Some(Fetching {
                                    request,
                                    index,
                                    track: last_fetch,
                                    taking: Taking {
                                        source,
                                        stream: 0,
                                        coming: true,
                                        asked: Instant::now(),
                                        hash: None,
                                        checking: false,
                                        whose: Whose::Hosts,
                                    },
                                });
                                // The streams the file comes on, and what
                                // of them is here and not read yet: taken
                                // only while a file is fetched.
                                let streams = VarInt::from_u32(FETCH_STREAMS);
                                let window = VarInt::from_u32(HOST_WINDOW * (FETCH_STREAMS + 1));
                                connection.set_max_concurrent_uni_streams(streams);
                                connection.set_receive_window(window);
                                Some(Frame::Fetch { request, index, track: last_fetch })
                            }
                            Err(why) => {
                                note(format_args!(
                                    "guest {peer}'s request {request} has track {index} not \
                                     fetched: {why}"
                                ));
                                let _ = met.send(Met::Fetched {
                                    peer,
                                    request,
                                    index,
                                    fetched: Err(why),
                                });
                                None
                            }
                        }
                    }
                };
                if let Some(frame) = frame
                    && send.write_all(&frame.written()).await.is_err()
                {
                    break;
                }
            }
            Some(happened) = done.recv() => match happened {
                // A stream of the file ended: whole, its hash is reckoned.
                Did::Ended { track, .. } => {
                    if let Some(fetch) = fetching.as_mut().filter(|fetch| fetch.track == track)
                        && fetch.taking.source.is_whole()
                    {
                        check(&mut fetch.taking, track, &did);
                    }
                }
                Did::Failed { track } => {
                    if let Some(fetch) = fetching.take_if(|fetch| fetch.track == track) {
                        give_up(fetch, FETCH_UNWRITTEN);
                    }
                }
                Did::Checked { track, whole } => {
                    if let Some(fetch) = fetching.take_if(|fetch| fetch.track == track) {
                        if whole {
                            let (request, index) = (fetch.request, fetch.index);
                            end_fetch(fetch, &files, connection, true);
                            let _ = met.send(Met::Fetched {
                                peer,
                                request,
                                index,
                                fetched: Ok(()),
                            });
                        } else {
                            give_up(fetch, FETCH_WRONG);
                        }
                    }
                }
                Did::Lacked { .. } => {}
            },
            _ = watching.tick() => {
                let stalled = |fetch: &mut Fetching| {
                    !fetch.taking.checking && fetch.taking.source.idle() >= FETCH_PATIENCE
                };
                if let Some(fetch) = fetching.take_if(stalled) {
                    give_up(fetch, FETCH_LOST);
                }
            }
        }
    }
    if let Some(reading) = reading {
        reading.abort();
    }
    taking.abort();
    // Its last words count, though it left with them.
    for (play, reactions) in reactions {
        let _ = met.send(Met::Reacted { peer, play, reactions });
    }
    if let Some(fetch) = fetching {
        end_fetch(fetch, &files, connection, false);
    }
}

/// The parts a file of `size` bytes is sent its host in, a stream each: as
/// many as a host takes streams of, none shorter than [`LEAST_PART`]
/// unless the file is.
fn parts_of(size: u64) -> Vec<(u64, u64)> {
    let parts = (size / LEAST_PART).clamp(1, u64::from(FETCH_STREAMS));
    let each = size.div_ceil(parts);
    (0..parts)
        .map(|part| (part * each, ((part + 1) * each).min(size)))
        .filter(|(from, to)| from < to)
        .collect()
}

/// The spans of a file of `size` bytes in the order its guest is sent
/// them unasked: its start and its end, which a decoder reads to tell
/// what the file is, then all between.
fn whole_of(size: u64) -> Vec<(u64, u64)> {
    let piece = wire::MOST_RECORD as u64;
    if size <= 2 * piece {
        return vec![(0, size)];
    }
    let tail = size - piece;
    vec![(0, piece), (tail, size), (piece, tail)]
}

/// Starts sending the `spans` of a file on a stream of its own, which
/// says it answers the guest's request `stream`: until what this
/// returns is dropped.
fn start(
    connection: &Connection,
    sent: &Arc<Sent>,
    stream: u32,
    spans: Vec<(u64, u64)>,
) -> oneshot::Sender<()> {
    let (cancel, cancelled) = oneshot::channel();
    let (connection, sent) = (connection.clone(), Arc::clone(sent));
    tokio::spawn(send_file(connection, sent, stream, spans, cancelled));
    cancel
}

/// Sends the `spans` of a file, in records, on a stream that starts
/// with the track it is of and the request it answers. Cut short
/// (`cancelled`), the stream is reset: what was written and not sent
/// is not sent.
async fn send_file(
    connection: Connection,
    sent: Arc<Sent>,
    id: u32,
    spans: Vec<(u64, u64)>,
    mut cancelled: oneshot::Receiver<()>,
) {
    let track = sent.track;
    let mut stream = tokio::select! {
        biased;
        _ = &mut cancelled => return,
        opened = connection.open_uni() => match opened {
            Ok(stream) => stream,
            Err(error) => {
                note(format_args!("no stream opened for track {track}: {error}"));
                return;
            }
        },
    };
    let sending = async {
        stream.write_all(&wire::stream_head(track, id)).await.map_err(io::Error::other)?;
        let mut buffer = vec![0; wire::MOST_RECORD];
        for (from, to) in spans {
            let mut at = from;
            while at < to {
                let length = usize::try_from(to - at).map_or(buffer.len(), |left| left.min(buffer.len()));
                let bytes = &mut buffer[..length];
                tokio::task::block_in_place(|| read_at(&sent.file, bytes, at))?;
                stream.write_all(&wire::record(at, length)).await.map_err(io::Error::other)?;
                stream.write_all(bytes).await.map_err(io::Error::other)?;
                at += length as u64;
            }
        }
        Ok::<_, io::Error>(())
    };
    let sent = tokio::select! {
        biased;
        _ = &mut cancelled => None,
        sent = sending => Some(sent),
    };
    match sent {
        Some(Ok(())) => {
            let _ = stream.finish();
        }
        Some(Err(error)) => {
            note(format_args!("track {track} stopped being sent: {error}"));
            let _ = stream.reset(VarInt::from_u32(MOVED_ON));
        }
        None => {
            let _ = stream.reset(VarInt::from_u32(MOVED_ON));
        }
    }
}

/// How fast what the other end sends is taken: `most` at once, and one
/// more every `each` from then on, up to as many again. Its frames
/// ([`MOST_FRAMES`], [`FRAMES_A_SECOND`]), and the songs a host names
/// ([`NAMED_AT_ONCE`], [`NAMED_EVERY`]).
pub(in crate::platform) struct Pace {
    most: u32,
    each: Duration,
    /// How many may be taken now.
    left: u32,
    /// Since when the next one is being earned.
    since: Instant,
}

impl Pace {
    pub(in crate::platform) fn new(most: u32, each: Duration, now: Instant) -> Self {
        Self {
            most,
            each,
            left: most,
            since: now,
        }
    }

    /// Takes one at `now`; or how long the next one waits, when none may
    /// be taken yet.
    pub(in crate::platform) fn take(&mut self, now: Instant) -> Option<Duration> {
        let passed = now.saturating_duration_since(self.since);
        let earned = passed.as_nanos() / self.each.as_nanos().max(1);
        let earned = u32::try_from(earned).unwrap_or(u32::MAX);
        self.left = self.left.saturating_add(earned).min(self.most);
        // While as many as there may be are left, none is being earned.
        self.since = if self.left == self.most {
            now
        } else {
            self.since + self.each * earned
        };
        match self.left.checked_sub(1) {
            Some(left) => {
                self.left = left;
                None
            }
            None => Some((self.since + self.each).saturating_duration_since(now)),
        }
    }
}

/// Passes on the frames that come in, `first` the one that is waited for
/// already, and none after it longer than `most`, until the stream ends or nobody takes them: no faster than a room's
/// frames come ([`Pace`]) and no further ahead of whoever takes them than
/// `frames` holds, so that what an end sends beyond that waits at that
/// end, and is held nowhere here.
async fn read_frames(first: Coming, most: usize, frames: Sender<Vec<u8>>) {
    let each = Duration::from_secs(1) / FRAMES_A_SECOND;
    let mut pace = Pace::new(MOST_FRAMES, each, Instant::now());
    let Some((mut recv, frame)) = first.await else {
        return;
    };
    let mut next = Some(frame);
    while let Some(frame) = next {
        while let Some(wait) = pace.take(Instant::now()) {
            tokio::time::sleep(wait).await;
        }
        if frames.send(frame).await.is_err() {
            return;
        }
        next = read(&mut recv, most).await;
    }
}

/// The room of a member that is back in it, for what two friends prove to
/// each other: it knows no invite of its host's.
const NO_SECRET: [u8; SECRET_LENGTH] = [0; SECRET_LENGTH];

/// How a guest asks to come into a room.
#[derive(Clone)]
struct Asking {
    host: EndpointAddr,
    secret: [u8; SECRET_LENGTH],
    /// What its host let it in with unasked, into the room it opened in place
    /// of another.
    pass: Option<[u8; SECRET_LENGTH]>,
    /// It is in the room already, and comes back or follows it.
    back: bool,
    /// How long the host is looked for.
    patience: Duration,
}

/// Where a guest goes.
enum To {
    /// Into a room it is not in.
    Room(Asking),
    /// To this member of the room it is in, which hosts it.
    Member(MemberId),
}

/// The connections a player had to hosts of its room, and what it has of
/// them: its files, which it knows again when they are offered once more.
#[derive(Default)]
struct Visits {
    count: u32,
    held: Arc<Mutex<VecDeque<HeldFile>>>,
}

/// A file that is here whole and is the one its host said, as the app has it.
#[derive(Clone)]
struct HeldFile {
    track: u32,
    source: Arriving,
}

/// What a connection's task tells the guest's loop.
enum Visited {
    /// The host let this player in. The task goes on once it is given this
    /// player's part in who hosts, when the host has one.
    In {
        entered: Entered,
        roster: Option<Roster>,
        go_on: oneshot::Sender<Option<Arc<Handing>>>,
    },
    Heard(Heard),
    /// The host put this player out.
    TurnedOut,
    /// The host opened another room in place of this one.
    Moved(Invite, [u8; SECRET_LENGTH]),
    /// It is over, or came to nothing: why, as the host closed it for, and
    /// what the user is told where that is all there is.
    Over(Option<u32>, &'static str),
}

/// A guest's connection to a host, and what it is told to say.
struct Visit {
    number: u32,
    task: tokio::task::JoinHandle<()>,
    ask: UnboundedSender<Asks>,
    own: UnboundedSender<Owns>,
    says: UnboundedSender<Says>,
    /// The host let it in.
    is_in: bool,
}

impl Drop for Visit {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Is a guest in a room, whoever hosts it, until it leaves, hosts itself or
/// the room is over. It has a seat in it from when it was let in, by a host
/// whose player knows how a room goes to another.
async fn guest(
    mut seat: Result<Seat, Endpoint>,
    to: To,
    (places, me): (&Places, &Me),
    visits: &mut Visits,
    commands: &mut UnboundedReceiver<Command>,
    emit: &mut impl FnMut(Event) -> bool,
) -> (Result<Seat, Endpoint>, Turn) {
    let mut emit = |heard| emit(Event { session: me.session, heard });
    let (tell, mut hears) = unbounded_channel();
    let goes = |endpoint: &Endpoint, asking: Asking, visits: &mut Visits| {
        visits.count += 1;
        let number = visits.count;
        let ((ask, asks), (own, owns)) = (unbounded_channel(), unbounded_channel());
        let (says, words) = unbounded_channel();
        let has = Has {
            number,
            folder: me.folder.clone(),
            held: Arc::clone(&visits.held),
        };
        let who = (me.name.clone(), me.own, me.book.clone());
        let tell = tell.clone();
        let visit = visit(endpoint.clone(), asking, who, has, tell, (asks, owns, words));
        Visit {
            number,
            task: tokio::spawn(visit),
            ask,
            own,
            says,
            is_in: false,
        }
    };
    let member = |seat: &Seat, id: MemberId| {
        let host = places.at(seat.handing.key_of(id)?);
        Some(Asking {
            host,
            secret: NO_SECRET,
            pass: None,
            back: true,
            patience: REJOIN_PATIENCE,
        })
    };
    // The host it goes to; the connection it has, and one that is to be in
    // its place. Before the first host let it in, it is in no room.
    let mut host = None;
    let (mut has, mut tries): (Option<Visit>, Option<Visit>) = (None, None);
    let mut enters = false;
    // The way into a room its host opened in place of this one.
    let mut moves = false;
    match (to, &seat) {
        (To::Room(asking), Err(endpoint)) => {
            enters = true;
            tries = Some(goes(endpoint, asking, visits));
        }
        (To::Member(id), Ok(_)) => host = Some(id),
        _ => return (seat, Turn::Left(None)),
    }
    let mut again = tokio::time::interval(REJOIN_TIME);
    again.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // Nothing is heard of the host, though its connection may stand yet.
    let mut silent = false;
    let turn = loop {
        tokio::select! {
            command = commands.recv() => {
                let visit = has.as_ref().filter(|visit| visit.is_in);
                match command {
                    None | Some(Command::Leave) => break Turn::Left(None),
                    Some(next @ (Command::Open { .. } | Command::Join { .. })) => {
                        break Turn::Left(Some(next));
                    }
                    // Passed on to the host, while there is one.
                    Some(Command::Request { request, list, tracks }) => {
                        let asked = visit.is_some_and(|visit| visit.ask.send((request, list, tracks)).is_ok());
                        if !asked && !emit(Heard::Replied { request, reply: Reply::Denied }) {
                            break Turn::Left(None);
                        }
                    }
                    Some(Command::Own { track, mine }) => {
                        if let Some(visit) = visit {
                            let _ = visit.own.send((track, mine));
                        }
                    }
                    Some(Command::React { play, reactions }) => {
                        if let Some(visit) = visit {
                            let _ = visit.says.send(Says::Of(Frame::React { play, reactions }));
                        }
                    }
                    Some(Command::Vote { play, skip }) => {
                        if let Some(visit) = visit {
                            let _ = visit.says.send(Says::Of(Frame::Vote { play, skip }));
                        }
                    }
                    // The host is who a guest's connection is to.
                    Some(Command::Trust { peer: _, word }) => {
                        if let Some(visit) = visit {
                            let _ = visit.says.send(Says::Trust(word));
                        }
                    }
                    Some(Command::Host(yes)) => {
                        if let Ok(seat) = &seat {
                            seat.handing.step(Input::Answers(yes));
                        }
                    }
                    // A host's to be asked.
                    Some(_) => {}
                }
            }
            turn = next_turn(&mut seat) => {
                let news = match turn {
                    Turns::Waiting(_) => {
                        silent = true;
                        Some(Hands::Waiting)
                    }
                    Turns::StandsStill(_) => Some(Hands::StandsStill),
                    Turns::Back => {
                        silent = false;
                        Some(Hands::Back)
                    }
                    Turns::Asking(member) => Some(Hands::Asking(member)),
                    Turns::AskMe => Some(Hands::AskMe),
                    Turns::OfferedMe => Some(Hands::OfferedMe),
                    Turns::AskNoMore => Some(Hands::AskedNoMore),
                    Turns::OfferedNoMore => Some(Hands::OfferedNoMore),
                    Turns::Follows(member) => {
                        note(format_args!("member {member} hosts the room from here on"));
                        (host, silent) = (Some(member), false);
                        (has, tries) = (None, None);
                        again.reset_immediately();
                        None
                    }
                    Turns::Hosts => break Turn::Hosts,
                    Turns::Over => {
                        let closed = seat.as_ref().is_ok_and(|seat| seat.handing.is_closed());
                        let why = if closed { HOST_CLOSED } else { NOBODY_HOSTS };
                        emit(Heard::Ended(why.to_owned()));
                        break Turn::Over;
                    }
                    // A host's to know.
                    Turns::NotTaken(_)
                    | Turns::Vanished(_)
                    | Turns::NotGiven(_)
                    | Turns::Gave(_)
                    | Turns::Paused
                    | Turns::GoesOn => None,
                };
                if let Some(news) = news && !emit(Heard::Hands(news)) {
                    break Turn::Left(None);
                }
            }
            _ = again.tick(), if tries.is_none() && !enters && !moves => {
                if let (Ok(seat), Some(id)) = (&seat, host)
                    && (has.is_none() || silent)
                    && let Some(asking) = member(seat, id)
                {
                    tries = Some(goes(&seat.endpoint, asking, visits));
                }
            }
            Some((number, visited)) = hears.recv() => {
                let is = |visit: &Option<Visit>| visit.as_ref().is_some_and(|visit| visit.number == number);
                let (current, trying) = (is(&has), is(&tries));
                if !current && !trying {
                    continue;
                }
                match visited {
                    Visited::In { entered, roster, go_on } => {
                        let Some(mut visit) = tries.take() else { continue };
                        visit.is_in = true;
                        if let Some(before) = has.replace(visit) {
                            drop(before);
                        }
                        silent = false;
                        if enters || moves {
                            // From here on it has a seat, when this host's
                            // player knows how a room goes to another.
                            seat = match (seat, roster) {
                                (Err(endpoint), Some(roster)) => {
                                    host = Some(roster.host());
                                    let me = entered.me.unwrap_or_default();
                                    Ok(Seat::new(endpoint, places, Handing::entered(me, roster)))
                                }
                                (seat, _) => seat,
                            };
                        }
                        let _ = go_on.send(seat.as_ref().ok().map(|seat| Arc::clone(&seat.handing)));
                        let heard = if std::mem::take(&mut enters) {
                            Heard::Joined(Ok(entered))
                        } else {
                            moves = false;
                            Heard::Followed(entered)
                        };
                        if !emit(heard) {
                            break Turn::Left(None);
                        }
                    }
                    Visited::Heard(heard) => {
                        if !emit(heard) {
                            break Turn::Left(None);
                        }
                    }
                    Visited::TurnedOut => {
                        if let Ok(seat) = &seat {
                            seat.handing.step(Input::Closes);
                        }
                        emit(Heard::Ended(HOST_REMOVED.to_owned()));
                        // Its goodbye is on its way, and the host closes the
                        // connection once it has that: without it the host
                        // counts on nobody new for as long as it might be back.
                        let says_goodbye = async {
                            while let Some((_, visited)) = hears.recv().await {
                                if matches!(visited, Visited::Over(..)) {
                                    break;
                                }
                            }
                        };
                        let _ = timeout(GOODBYE_TIME, says_goodbye).await;
                        break Turn::Over;
                    }
                    Visited::Moved(invite, pass) => {
                        // A new key for the new room, as for any.
                        let (Ok(endpoint), Ok(at)) = (bind().await, EndpointId::from_bytes(&invite.host)) else {
                            continue;
                        };
                        note("the host opened another room in place of this one");
                        places.tell(&endpoint);
                        let asking = Asking {
                            host: invited(places, at),
                            secret: invite.secret,
                            pass: Some(pass),
                            back: false,
                            patience: CONNECT_TIME,
                        };
                        (has, host, moves) = (None, None, true);
                        tries = Some(goes(&endpoint, asking, visits));
                        if let Ok(old) = std::mem::replace(&mut seat, Err(endpoint)) {
                            old.handing.step(Input::Closes);
                            tokio::spawn(old.lingers());
                        }
                    }
                    Visited::Over(code, why) => {
                        if trying {
                            tries = None;
                        }
                        if current {
                            has = None;
                        }
                        let ends = match (&seat, code) {
                            _ if enters => {
                                emit(Heard::Joined(Err(why.to_owned())));
                                break Turn::Left(None);
                            }
                            // It has no part in who hosts: its host is gone,
                            // and the room with it.
                            (Err(_), _) => Some(why),
                            (Ok(_), Some(REMOVED)) if current => Some(HOST_REMOVED),
                            (Ok(seat), Some(CLOSED)) if current && Some(seat.handing.host()) == host => {
                                Some(HOST_CLOSED)
                            }
                            // Its connection is, and it has another as soon
                            // as there is a host to have it to.
                            (Ok(_), _) => None,
                        };
                        if let Some(why) = ends {
                            if let Ok(seat) = &seat {
                                seat.handing.step(Input::Closes);
                            }
                            note(format_args!("the room ended: {why}"));
                            emit(Heard::Ended(why.to_owned()));
                            break Turn::Over;
                        }
                    }
                }
            }
        }
    };
    if let (Turn::Left(_), Ok(seat)) = (&turn, &seat) {
        seat.handing.step(Input::Closes);
        tokio::time::sleep(FLUSH_TIME).await;
    }
    drop((has, tries));
    (seat, turn)
}

/// What is next to know about who hosts; nothing ever without a seat.
async fn next_turn(seat: &mut Result<Seat, Endpoint>) -> Turns {
    let next = match seat {
        Ok(seat) => seat.turns.recv().await,
        Err(_) => None,
    };
    match next {
        Some(turn) => turn,
        None => std::future::pending().await,
    }
}

/// What a guest asks its host to queue, as its link is given it: the
/// request's number, the playlist it is when it is one, and its tracks,
/// each with where its file is.
type Asks = (u32, Option<String>, Vec<(Requested, PathBuf)>);

/// A guest's word on a track its host named, as its link is given it: the
/// track, and its own file of the song when it has one.
type Owns = (u32, Option<Mine>);

/// What a guest's user says, as its link is given it.
enum Says {
    /// Of what plays, as it is told.
    Of(Frame),
    /// About trusting the host.
    Trust(Word),
}

/// What a connection has of those before it, and where its files go.
struct Has {
    number: u32,
    folder: PathBuf,
    held: Arc<Mutex<VecDeque<HeldFile>>>,
}

/// Where a connection's task tells the guest's loop what it hears. Each host
/// numbers its tracks by itself, and so does the same one on its next
/// connection: the app is told numbers that no two of them share.
#[derive(Clone)]
struct Teller {
    number: u32,
    to: UnboundedSender<(u32, Visited)>,
    /// The tracks that came over a connection before, by the host's numbers:
    /// what the app has them under.
    known: Arc<Mutex<HashMap<u32, u32>>>,
}

impl Teller {
    fn known(&self) -> MutexGuard<'_, HashMap<u32, u32>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn first(&self) -> u32 {
        self.number.saturating_sub(1).saturating_mul(TRACKS_A_VISIT)
    }

    /// The host's track, as the app has it.
    fn number_of(&self, track: u32) -> u32 {
        let known = self.known().get(&track).copied();
        known.unwrap_or(self.first().saturating_add(track))
    }

    /// The app's track, as the host has it; none that is of a connection
    /// before.
    fn track_of(&self, number: u32) -> Option<u32> {
        let known = self.known().iter().find(|(_, known)| **known == number).map(|(track, _)| *track);
        let own = number.checked_sub(self.first()).filter(|track| *track < TRACKS_A_VISIT);
        known.or(own)
    }

    fn is_known(&self, track: u32, number: u32) {
        self.known().insert(track, number);
    }

    /// It is not the one it was taken for: whether it was taken for any.
    fn unknown(&self, track: u32) -> bool {
        self.known().remove(&track).is_some()
    }

    fn tell(&self, visited: Visited) -> bool {
        self.to.send((self.number, visited)).is_ok()
    }

    fn heard(&self, mut heard: Heard) -> bool {
        match &mut heard {
            Heard::Gains { track, .. }
            | Heard::Named { track, .. }
            | Heard::Offered { track, .. }
            | Heard::Refused { track, .. }
            | Heard::Received { track, .. }
            | Heard::Owned { track, .. }
            | Heard::Withdrawn(track)
            | Heard::Follows(Some(track))
            | Heard::Timed(Some(Timing { track, .. })) => *track = self.number_of(*track),
            _ => {}
        }
        self.tell(Visited::Heard(heard))
    }
}

/// A guest's side of its connection: what came of asking, then what the
/// host tells, then why it ended. What the guest asks its host to queue
/// meanwhile comes in on `asks`, its word on the tracks the host names on
/// `owns`, and what else it says on `words`.
async fn visit(
    endpoint: Endpoint,
    asking: Asking,
    who: (String, bool, Book),
    has: Has,
    to: UnboundedSender<(u32, Visited)>,
    says: (UnboundedReceiver<Asks>, UnboundedReceiver<Owns>, UnboundedReceiver<Says>),
) {
    let heard = Teller {
        number: has.number,
        to,
        known: Arc::default(),
    };
    let (connection, send, mut recv, entered, roster, trusting) = match enter(&endpoint, asking, &who).await {
        Ok(entered) => entered,
        Err((code, why)) => {
            note(format_args!("the room was not come into: {why}"));
            heard.tell(Visited::Over(code, why));
            return;
        }
    };
    let (sound, host) = (entered.sound, entered.member);
    note(format_args!(
        "let into the room, {} sound",
        if sound { "with" } else { "without" }
    ));
    let (go_on, goes_on) = oneshot::channel();
    if !heard.tell(Visited::In { entered, roster, go_on }) {
        return;
    }
    let handing = goes_on.await.ok().flatten();
    if sound {
        let hands = handing.map(|handing| (handing.holds(host), handing, host));
        listen(&connection, send, recv, has, &heard, says, (trusting, hands)).await;
    } else {
        // A host from before rooms had sound tells what plays, no more.
        while let Some(frame) = read(&mut recv, wire::MOST_FRAME).await {
            let told = match Frame::read(&frame) {
                Some(Frame::Told(programme)) => Heard::Told(programme),
                Some(Frame::Cover(cover)) => Heard::Shown(shown(cover)),
                // A frame a later version tells is passed over.
                _ => continue,
            };
            if !heard.heard(told) {
                return;
            }
        }
    }
    let code = closed_for(&connection).await;
    let why = match code {
        Some(REMOVED) => HOST_REMOVED,
        Some(CLOSED) => HOST_CLOSED,
        _ => LOST,
    };
    note(format_args!("the connection to the host ended: {why}"));
    heard.tell(Visited::Over(code, why));
}

/// The cover a host sent, as this player shows it: its pixels, read here
/// by a reader that takes nothing with it when it gives up, and written
/// anew. What draws a picture is the system's own reader on many a system,
/// and nothing the host wrote reaches it. None for a cover whose pixels do
/// not read.
fn shown(cover: Option<Vec<u8>>) -> Option<Vec<u8>> {
    let cover = cover?;
    tokio::task::block_in_place(|| crate::library::received::shown(&cover, COVER_SIDE, MOST_COVER))
}

/// What happened to a file a guest is being sent.
enum Did {
    /// The player read for a byte of it that has not arrived.
    Lacked { track: u32, offset: u64 },
    /// The stream that answered a request for bytes of it ended.
    Ended { track: u32, stream: u32 },
    /// It could not be written.
    Failed { track: u32 },
    /// Whole, its hash was reckoned: whether it is the one the host said.
    Checked { track: u32, whole: bool },
}

/// A file a guest is being sent.
struct Taking {
    source: Arriving,
    /// The last request for bytes of it: the stream that answers it is
    /// the one whose end matters.
    stream: u32,
    /// A stream is bringing bytes of it, as far as this end knows.
    coming: bool,
    /// When bytes of it were last asked for.
    asked: Instant,
    /// The hash the host said it has.
    hash: Option<[u8; HASH_LENGTH]>,
    /// Whole, its own hash is being reckoned or was.
    checking: bool,
    whose: Whose,
}

/// Whose file of a track a guest plays. Only of a track whose song the
/// host said, and this player looked for, does it play a file of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// The host's, of a track this player looked for no song of: its
    /// bytes are wanted, and stay so.
    Hosts,
    /// The host named the song, and this player has not said, since
    /// then, whether it has it: nothing is wanted yet.
    Asked(Instant),
    /// The host's, of a song this player looked for and has none of, or
    /// none that plays: its bytes are wanted, until it says it has one.
    Lacked,
    /// This player's own: nothing of the host's is wanted.
    Own,
}

impl Whose {
    /// Whether the bytes of the host's file are wanted.
    fn is_hosts(self) -> bool {
        matches!(self, Self::Hosts | Self::Lacked)
    }
}

/// The files a guest is being sent, by the track each is of, where the
/// tasks that write them find them.
type Files = Arc<Mutex<HashMap<u32, Arriving>>>;

/// How a guest's clock reads against its host's: what the last few
/// answers to its pings made of it, each with how long the answer took.
/// The one that took least is the one least held up on the way, and the
/// one reckoned with.
#[derive(Default)]
struct Offsets(VecDeque<(u64, i64)>);

impl Offsets {
    /// Takes in an answer: the ping was `sent` and is answered `now` by
    /// the guest's clock, and read `at` by the host's, all in microseconds.
    fn add(&mut self, sent: u64, now: u64, at: u64) {
        let Some(took) = now.checked_sub(sent) else {
            return;
        };
        let middle = i128::from(sent) + i128::from(took / 2);
        let Ok(ahead) = i64::try_from(i128::from(at) - middle) else {
            return;
        };
        self.0.push_back((took, ahead));
        if self.0.len() > PINGS_KEPT {
            self.0.pop_front();
        }
    }

    /// How far the host's clock is ahead of the guest's, in microseconds.
    fn ahead(&self) -> Option<i64> {
        self.0.iter().min().map(|&(_, ahead)| ahead)
    }
}

/// Where a track is by the guest's own clock, which started at `entered`
/// and which the host's is `ahead` of; none for what no host says of a
/// track.
fn timing(stand: Stand, ahead: i64, entered: Instant) -> Option<Timing> {
    if stand.position > MOST_POSITION {
        return None;
    }
    let at = i64::try_from(stand.at).ok()?.checked_sub(ahead)?;
    let at = if at >= 0 {
        entered.checked_add(Duration::from_micros(at.unsigned_abs()))?
    } else {
        entered.checked_sub(Duration::from_micros(at.unsigned_abs()))?
    };
    let now = Instant::now();
    let apart = now.saturating_duration_since(at).max(at.saturating_duration_since(now));
    (apart <= MOST_APART).then_some(Timing {
        track: stand.track,
        timeline: Timeline {
            position: Duration::from_micros(stand.position),
            at,
            playing: stand.playing,
        },
    })
}

/// A guest in a room with sound: tells what the host tells, takes the
/// files it is offered into `folder`, asks for the bytes its player
/// lacks and for the rest of what a stream left out, and keeps its clock
/// read against the host's; until the host's stream ends. Let by its host,
/// it asks for tracks of its own to be queued (`asks`), and sends the file
/// of one when the host fetches it: none it did not ask to have queued.
///
/// A track the host names is one this player may have itself: nothing of
/// its file is wanted until the player said it has none (`owns`), or said
/// nothing for a moment ([`OWN_TIME`]). The host is told when it has one,
/// and from then on the file is wanted only once the player says so.
async fn listen(
    connection: &Connection,
    mut send: SendStream,
    recv: RecvStream,
    Has { folder, held, .. }: Has,
    heard: &Teller,
    (mut asks, mut owns, mut words): (
        UnboundedReceiver<Asks>,
        UnboundedReceiver<Owns>,
        UnboundedReceiver<Says>,
    ),
    (mut trusting, hands): (Trusting, Option<(Hold, Arc<Handing>, MemberId)>),
) {
    let (mut hold, handing) = match hands {
        Some((hold, handing, host)) => (Some(hold), Some((handing, host))),
        None => (None, None),
    };
    connection.set_max_concurrent_uni_streams(VarInt::from_u32(MOST_STREAMS));
    let entered = Instant::now();
    // What a host that reads nothing is not told is not kept for it, but
    // for what is said of trust: one side alone would think it true.
    let (say, mut says) = channel::<Frame>(MOST_UNSAID);
    let mut unsaid: VecDeque<String> = VecDeque::new();
    let saying = Task(tokio::spawn(async move {
        while let Some(frame) = says.recv().await {
            if send.write_all(&frame.written()).await.is_err() {
                return;
            }
        }
    }));
    let (told, mut frames) = channel(FRAMES_WAITING);
    let reading = Task(tokio::spawn(read_frames(coming(recv, wire::MOST_FRAME), wire::MOST_FRAME, told)));
    let (did, mut done) = unbounded_channel();
    let files = Files::default();
    let taking = Task(tokio::spawn(take_streams(connection.clone(), Arc::clone(&files), did.clone())));

    let mut tracks = Tracks::default();
    // The tracks whose files are here, the first to arrive first; the one
    // that plays, and the one last offered as what follows.
    let mut arrived: VecDeque<u32> = VecDeque::new();
    let mut following = None;
    // The song the host said the file it offers next is, and how many
    // more it may name.
    let mut named: Option<(u32, TrackIdentity)> = None;
    let mut naming = Pace::new(NAMED_AT_ONCE, NAMED_EVERY, Instant::now());
    let mut stand: Option<Stand> = None;
    let mut offsets = Offsets::default();
    let mut reckoned = None;
    let mut pings = 0;
    let mut ping = tokio::time::interval(FIRST_PING_TIME);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // Whether the host lets this player ask for tracks of its own to be
    // queued; the files of what it asked for, each with its length, by the
    // request's number; and the streams one of them is being sent on, for
    // which request: cut short when dropped.
    let mut lets = false;
    let mut requested: HashMap<u32, Vec<(u64, PathBuf)>> = HashMap::new();
    let mut sending: Option<(u32, Vec<oneshot::Sender<()>>)> = None;

    // Asks for the first bytes missing of a track's file at or after
    // `from`, or before it when none are after: on a stream of their
    // own, in place of what was coming.
    let want = |tracks: &mut HashMap<u32, Taking>, track: u32, from: u64| {
        // Nothing of a file this player has, or may have, itself.
        let Some(taking) = tracks.get_mut(&track).filter(|taking| taking.whose.is_hosts()) else {
            return;
        };
        let gap = taking.source.gap(from).or_else(|| taking.source.gap(0));
        let Some((from, to)) = gap else {
            return;
        };
        taking.stream += 1;
        taking.coming = true;
        taking.asked = Instant::now();
        let _ = say.try_send(Frame::Want {
            track,
            stream: taking.stream,
            from,
            to,
        });
    };

    loop {
        // Each letter to the host goes in its turn once there is room for
        // it, and none of the host's is read before: one that reads nothing
        // has nothing more kept for it.
        while !unsaid.is_empty() && let Ok(place) = say.try_reserve() {
            if let Some(letter) = unsaid.pop_front() {
                place.send(Frame::Friend(Sealed(letter)));
            }
        }
        if unsaid.is_empty()
            && let Some(came) = trusting.read()
        {
            tell(came, &mut unsaid, heard);
            continue;
        }
        tokio::select! {
            word = next_word(&mut hold) => {
                let _ = say.try_send(Frame::Hand(word));
            }
            frame = frames.recv() => {
                let Some(frame) = frame else {
                    break;
                };
                // A song is told right before the offer of its file: told
                // before anything else, it is the song of nothing.
                let song = named.take();
                let told = match Frame::read(&frame) {
                    Some(Frame::Hand(word)) => {
                        if let Some((handing, host)) = &handing {
                            handing.step(Input::Said(*host, word));
                        }
                        None
                    }
                    Some(Frame::Estate(estate)) => handing.as_ref().map(|(handing, _)| {
                        handing.is_given(estate.given);
                        Heard::Estate(estate)
                    }),
                    Some(Frame::TurnedOut) => {
                        heard.tell(Visited::TurnedOut);
                        None
                    }
                    Some(Frame::Moved { invite, pass }) if handing.is_some() => {
                        heard.tell(Visited::Moved(invite, pass));
                        None
                    }
                    Some(Frame::Told(programme)) => Some(Heard::Told(programme)),
                    Some(Frame::Cover(cover)) => Some(Heard::Shown(shown(cover))),
                    Some(Frame::Keeping(keeping)) => Some(Heard::Keeping(keeping)),
                    Some(Frame::Reactions { play, by }) => Some(Heard::Reactions { play, by }),
                    Some(Frame::Gains { track, gains }) => Some(Heard::Gains { track, gains }),
                    Some(Frame::Named { track, song }) => {
                        named = Some((track, song));
                        None
                    }
                    Some(Frame::Lets(now)) => {
                        lets = now;
                        Some(Heard::Lets(now))
                    }
                    Some(Frame::Friend(letter)) => {
                        trusting.take(letter);
                        None
                    }
                    Some(Frame::Reply { request, reply }) => {
                        let known = requested.contains_key(&request);
                        // Done with, its files are the host's to ask for
                        // no more.
                        if known && reply != Reply::Accepted {
                            requested.remove(&request);
                            sending.take_if(|(of, _)| *of == request);
                        }
                        known.then_some(Heard::Replied { request, reply })
                    }
                    Some(Frame::Fetch { request, index, track }) => {
                        // One file at a time: what was being sent is cut
                        // short.
                        sending = None;
                        let file = requested
                            .get(&request)
                            .and_then(|files| files.get(usize::try_from(index).ok()?))
                            .cloned();
                        // The file as it was told, or none.
                        let sent = file.and_then(|(size, path)| {
                            let sent = tokio::task::block_in_place(|| Sent::open(track, path, None)).ok()?;
                            (sent.size == size && sent.is_sent()).then_some(sent)
                        });
                        match sent {
                            Some(sent) => {
                                let (mut hash, summed) = (sent.hash.clone(), say.clone());
                                tokio::spawn(async move {
                                    let hash = hash.wait_for(Option::is_some).await;
                                    let frame = match hash.ok().and_then(|hash| *hash) {
                                        Some(hash) => Frame::Sum { track, hash },
                                        None => Frame::Gone { track },
                                    };
                                    let _ = summed.send(frame).await;
                                });
                                let streams = parts_of(sent.size)
                                    .into_iter()
                                    .zip(0..)
                                    .map(|(part, stream)| start(connection, &sent, stream, vec![part]))
                                    .collect();
                                sending = Some((request, streams));
                                Some(Heard::Fetching { request, index })
                            }
                            None => {
                                note(format_args!(
                                    "the host fetches what there is not of request {request}"
                                ));
                                let _ = say.try_send(Frame::Gone { track });
                                None
                            }
                        }
                    }
                    Some(Frame::Offer { track, size, next }) => {
                        if next {
                            following = Some(track);
                        }
                        if tracks.contains_key(&track) {
                            next.then_some(Heard::Follows(Some(track)))
                        } else if !(1..=MOST_TRACK).contains(&size) {
                            note(format_args!("track {track} is not taken: {size} bytes"));
                            Some(Heard::Refused { track, size })
                        } else {
                            // The files that arrived first make way: for
                            // its bytes, and for one file more than a
                            // guest holds, however short each is.
                            // Of one it plays its own copy of, it holds
                            // nothing, and that makes way for none.
                            let own = |tracks: &HashMap<u32, Taking>, track: u32| {
                                tracks.get(&track).is_some_and(|taking| taking.whose == Whose::Own)
                            };
                            let full = |tracks: &HashMap<u32, Taking>| {
                                let held = || tracks.values().filter(|taking| taking.whose != Whose::Own);
                                let bytes: u64 = held().map(|taking| taking.source.size()).sum();
                                bytes.saturating_add(size) > MOST_ARRIVED || held().count() >= MOST_FILES
                            };
                            let playing = stand.map(|stand| stand.track);
                            while full(&tracks) {
                                let oldest = arrived.iter().position(|&had| {
                                    Some(had) != playing && Some(had) != following && !own(&tracks, had)
                                });
                                let Some(gone) = oldest.and_then(|index| arrived.remove(index)) else {
                                    break;
                                };
                                drop_file(&mut tracks, &files, gone);
                                heard.heard(Heard::Withdrawn(gone));
                            }
                            // One that came over a connection before is here
                            // already, and stays what it was to the app.
                            let known = match handing.is_some() {
                                true => held_as(&held, heard, size),
                                false => None,
                            };
                            let made = match &known {
                                Some(known) => Ok(known.source.clone()),
                                None => made(&folder.join(heard.number_of(track).to_string()), size),
                            };
                            match made {
                                Ok(source) => {
                                    if let Some(known) = &known {
                                        note(format_args!("track {track} is here from before"));
                                        heard.is_known(track, known.track);
                                    }
                                    let lacked = did.clone();
                                    source.on_lack(move |offset| {
                                        let _ = lacked.send(Did::Lacked { track, offset });
                                    });
                                    files
                                        .lock()
                                        .unwrap_or_else(PoisonError::into_inner)
                                        .insert(track, source.clone());
                                    arrived.push_back(track);
                                    // Named, nothing of it comes unasked,
                                    // whether or not it is looked for.
                                    let song = song.filter(|(of, _)| *of == track && known.is_none());
                                    let named = song.is_some();
                                    let song = song.filter(|_| naming.take(Instant::now()).is_none());
                                    tracks.insert(track, Taking {
                                        source: source.clone(),
                                        stream: 0,
                                        // What plays is sent unasked,
                                        // unless it was named.
                                        coming: !next && !named && known.is_none(),
                                        asked: Instant::now(),
                                        hash: None,
                                        checking: false,
                                        whose: match song {
                                            Some(_) => Whose::Asked(Instant::now()),
                                            None => Whose::Hosts,
                                        },
                                    });
                                    if let Some((_, song)) = song {
                                        heard.heard(Heard::Named { track, song });
                                    }
                                    Some(Heard::Offered { track, source, next })
                                }
                                Err(error) => {
                                    note(format_args!("track {track} has nowhere to go: {error}"));
                                    Some(Heard::Withdrawn(track))
                                }
                            }
                        }
                    }
                    Some(Frame::Sum { track, hash }) => {
                        if let Some(taking) = tracks.get_mut(&track) {
                            taking.hash = Some(hash);
                            check(taking, track, &did);
                        }
                        None
                    }
                    Some(Frame::Gone { track }) => {
                        if following == Some(track) {
                            following = None;
                            if !heard.heard(Heard::Follows(None)) {
                                break;
                            }
                        }
                        // What is whole stays: it played, and may be kept.
                        // So does what this player played of its own.
                        let partial = tracks.get(&track).is_some_and(|taking| {
                            !taking.source.is_whole() && taking.whose != Whose::Own
                        });
                        if partial {
                            arrived.retain(|&had| had != track);
                            drop_file(&mut tracks, &files, track);
                        }
                        partial.then_some(Heard::Withdrawn(track))
                    }
                    Some(Frame::State(now)) => {
                        stand = now;
                        match (now, reckoned) {
                            (None, _) => Some(Heard::Timed(None)),
                            (Some(now), Some(ahead)) => {
                                timing(now, ahead, entered).map(|timing| Heard::Timed(Some(timing)))
                            }
                            // Said once the host's clock is read.
                            (Some(_), None) => None,
                        }
                    }
                    Some(Frame::Pong { sent, at }) => {
                        offsets.add(sent, micros(entered.elapsed()), at);
                        let ahead = offsets.ahead();
                        let news = match (reckoned, ahead) {
                            (Some(was), Some(now)) => was.abs_diff(now) > CLOCK_SLACK.unsigned_abs(),
                            (None, Some(_)) => true,
                            _ => false,
                        };
                        if news {
                            reckoned = ahead;
                        }
                        match (stand, reckoned) {
                            (Some(stand), Some(ahead)) if news => {
                                timing(stand, ahead, entered).map(|timing| Heard::Timed(Some(timing)))
                            }
                            _ => None,
                        }
                    }
                    // A frame a later version tells is passed over.
                    _ => None,
                };
                if let Some(told) = told
                    && !heard.heard(told)
                {
                    break;
                }
            }
            Some(happened) = done.recv() => match happened {
                Did::Lacked { track, offset } => {
                    let piece = wire::MOST_RECORD as u64;
                    want(&mut tracks, track, offset / piece * piece);
                }
                Did::Ended { track, stream } => {
                    let Some(taking) = tracks.get_mut(&track).filter(|taking| taking.stream == stream)
                    else {
                        continue;
                    };
                    taking.coming = false;
                    let _ = say.try_send(Frame::Have { track, bytes: taking.source.have() });
                    if taking.source.is_whole() {
                        check(taking, track, &did);
                    } else if !taking.source.is_gone() {
                        // The stream left bytes out: the rest is asked for.
                        want(&mut tracks, track, 0);
                    }
                }
                Did::Failed { track } => {
                    arrived.retain(|&had| had != track);
                    drop_file(&mut tracks, &files, track);
                    if !heard.heard(Heard::Withdrawn(track)) {
                        break;
                    }
                }
                Did::Checked { track, whole: false } if heard.unknown(track) => {
                    // Another file of the same length as one from before.
                    let Some(taking) = tracks.get_mut(&track) else { continue };
                    let size = taking.source.size();
                    let Ok(source) = made(&folder.join(heard.number_of(track).to_string()), size) else {
                        let _ = did.send(Did::Failed { track });
                        continue;
                    };
                    let lacked = did.clone();
                    source.on_lack(move |offset| {
                        let _ = lacked.send(Did::Lacked { track, offset });
                    });
                    files
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(track, source.clone());
                    (taking.source, taking.checking) = (source.clone(), false);
                    let next = following == Some(track);
                    if !heard.heard(Heard::Offered { track, source, next }) {
                        break;
                    }
                    want(&mut tracks, track, 0);
                    if let (Some(stand), Some(ahead)) = (stand.filter(|stand| stand.track == track), reckoned) {
                        heard.heard(Heard::Timed(timing(stand, ahead, entered)));
                    }
                }
                Did::Checked { track, whole } => {
                    if whole && let Some(taking) = tracks.get(&track) {
                        holds(&held, heard, HeldFile {
                            track: heard.number_of(track),
                            source: taking.source.clone(),
                        });
                    }
                    if !whole {
                        note(format_args!("track {track} is not the file its host said"));
                    }
                    if !heard.heard(Heard::Received { track, whole }) {
                        break;
                    }
                }
            },
            Some((request, list, tracks)) = asks.recv() => {
                let (told, files): (Vec<Requested>, Vec<(u64, PathBuf)>) = tracks
                    .into_iter()
                    .map(|(track, path)| {
                        let size = track.size;
                        (track, (size, path))
                    })
                    .unzip();
                let may = lets
                    && told.len() <= MOST_LISTED
                    && requested.len() < MOST_REQUESTS
                    && !requested.contains_key(&request);
                let frames = wire::requests(request, list.as_deref(), &told, MOST_ASK);
                match frames.filter(|_| may) {
                    Some(frames) => {
                        requested.insert(request, files);
                        // A long playlist's frames wait their turn where
                        // they hold nothing else up.
                        let say = say.clone();
                        tokio::spawn(async move {
                            for frame in frames {
                                if say.send(frame).await.is_err() {
                                    return;
                                }
                            }
                        });
                    }
                    // Not asked: the host does not let it be, or takes no
                    // more.
                    None => {
                        let denied = Heard::Replied { request, reply: Reply::Denied };
                        if !heard.heard(denied) {
                            break;
                        }
                    }
                }
            }
            Some(says) = words.recv() => match says {
                Says::Of(frame) => {
                    let _ = say.try_send(frame);
                }
                Says::Trust(word) => {
                    if let Some(came) = trusting.say(word) {
                        tell(came, &mut unsaid, heard);
                    }
                }
            },
            Some((track, mine)) = owns.recv() => {
                // As the host has it numbered.
                let Some(track) = heard.track_of(track) else { continue };
                // Of a track that is not offered any more, it has none.
                let Some(taking) = tracks.get_mut(&track) else {
                    if !heard.heard(Heard::Owned { track, source: None }) {
                        break;
                    }
                    continue;
                };
                // Its own file, when that is still the one its library
                // read: the host is told to send nothing of its own.
                let mine = mine.filter(|_| taking.whose != Whose::Hosts);
                let source = mine.and_then(|mine| {
                    let opened = tokio::task::block_in_place(|| mine.open());
                    let said = |error: &io::Error| {
                        note(format_args!("track {track} is not played from this player's own library: {error}"));
                    };
                    opened.inspect_err(said).ok()
                });
                match &source {
                    Some(_) => {
                        note(format_args!("track {track} is played from this player's own library"));
                        taking.whose = Whose::Own;
                        // What was coming of it is not waited for, nor
                        // is its file held open for it.
                        taking.stream += 1;
                        taking.coming = false;
                        taking.source.rest();
                        let _ = say.try_send(Frame::Own { track });
                    }
                    None => {
                        if taking.whose == Whose::Own {
                            note(format_args!("track {track} is wanted from the host after all"));
                            // Its file is written again, when it can be.
                            if let Err(error) = tokio::task::block_in_place(|| taking.source.resume()) {
                                note(format_args!("track {track} could not be written: {error}"));
                                let _ = did.send(Did::Failed { track });
                            }
                        }
                        if taking.whose != Whose::Hosts {
                            taking.whose = Whose::Lacked;
                        }
                    }
                }
                if !heard.heard(Heard::Owned { track, source }) {
                    break;
                }
                // The host withdraws none it plays of its own, and they
                // make way for no file: they make way for each other.
                let kept = [stand.map(|stand| stand.track), following];
                if let Some(gone) = own_past_most(&tracks, &arrived, kept) {
                    arrived.retain(|&had| had != gone);
                    drop_file(&mut tracks, &files, gone);
                    heard.heard(Heard::Withdrawn(gone));
                }
            }
            _ = ping.tick() => {
                // A named track its player said nothing of is wanted.
                for (&track, taking) in tracks.iter_mut() {
                    if matches!(taking.whose, Whose::Asked(since) if since.elapsed() >= OWN_TIME) {
                        taking.whose = Whose::Lacked;
                        heard.heard(Heard::Owned { track, source: None });
                    }
                }
                pings += 1;
                if pings == FIRST_PINGS {
                    ping = tokio::time::interval(PING_TIME);
                    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
                    ping.reset();
                }
                let _ = say.try_send(Frame::Ping { sent: micros(entered.elapsed()) });
                // What plays and stopped coming is asked for again.
                if let Some(track) = stand.map(|stand| stand.track)
                    && tracks.get(&track).is_some_and(|taking| {
                        taking.whose.is_hosts()
                            && !taking.source.is_whole()
                            && taking.asked.elapsed() >= STALL_TIME
                            && taking.source.idle() >= STALL_TIME
                    })
                {
                    want(&mut tracks, track, 0);
                }
            }
        }
        // What plays is fetched, whatever was coming of it; and what
        // follows, once what plays is here.
        let waits = |track: u32| {
            let taking = tracks.get(&track);
            taking.is_some_and(|taking| {
                taking.whose.is_hosts() && !taking.coming && !taking.source.is_whole()
            })
        };
        // Its own copy is as good as here.
        let here = |track: u32| {
            let taking = tracks.get(&track);
            taking.is_none_or(|taking| taking.source.is_whole() || taking.whose == Whose::Own)
        };
        if let Some(playing) = stand.map(|stand| stand.track) {
            if waits(playing) {
                want(&mut tracks, playing, 0);
            } else if let Some(next) = following.filter(|&next| here(playing) && waits(next)) {
                want(&mut tracks, next, 0);
            }
        }
    }
    drop((saying, reading, taking));
}

/// Passes on what a letter or a word about trusting the host came to: its
/// letters to `unsaid`, and the rest to the app.
fn tell(came: trust::Came, unsaid: &mut VecDeque<String>, heard: &Teller) {
    unsaid.extend(came.letters);
    if let Some((standing, news)) = came.told {
        let peer = HOST_PEER;
        heard.heard(Heard::Trust { peer, standing, news });
    }
}

/// A file for `size` bytes that are to arrive at `path`.
fn made(path: &Path, size: u64) -> io::Result<Arriving> {
    tokio::task::block_in_place(|| {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        Arriving::create(path.to_path_buf(), size)
    })
}

/// The file of `size` bytes that came over a connection before this one. Two
/// different ones are hardly ever as long to the byte, and its hash is held
/// against what the host says as any other's.
fn held_as(held: &Mutex<VecDeque<HeldFile>>, heard: &Teller, size: u64) -> Option<HeldFile> {
    let held = held.lock().unwrap_or_else(PoisonError::into_inner);
    let is = |had: &&HeldFile| {
        had.source.size() == size && !had.source.is_gone() && heard.track_of(had.track).is_none()
    };
    held.iter().rev().find(is).cloned()
}

/// Keeps `file` to know it again. The first of those before make way, for as
/// many bytes and files as a connection may bring, and are gone for the app
/// too, unless they are this connection's own.
fn holds(held: &Mutex<VecDeque<HeldFile>>, heard: &Teller, file: HeldFile) {
    let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
    held.retain(|had| had.track != file.track && !had.source.is_gone());
    held.push_back(file);
    let bytes = |held: &VecDeque<HeldFile>| held.iter().map(|had| had.source.size()).sum::<u64>();
    while held.len() > MOST_HELD || (held.len() > 1 && bytes(&held) > MOST_ARRIVED) {
        let Some(gone) = held.pop_front() else { break };
        if heard.track_of(gone.track).is_none() {
            gone.source.withdraw();
            let _ = std::fs::remove_file(gone.source.path());
            heard.tell(Visited::Heard(Heard::Withdrawn(gone.track)));
        }
    }
}

/// A task that ends with whoever started it.
struct Task(tokio::task::JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The tracks a connection brings. When it ends, however it does, what is not
/// whole is no file: nothing reads it any more.
#[derive(Default)]
struct Tracks(HashMap<u32, Taking>);

impl Drop for Tracks {
    fn drop(&mut self) {
        for taking in self.0.values().filter(|taking| !taking.source.is_whole()) {
            taking.source.withdraw();
        }
    }
}

impl std::ops::Deref for Tracks {
    type Target = HashMap<u32, Taking>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Tracks {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// Has the own hash of a file reckoned once it is whole and the host said
/// what its hash is.
fn check(taking: &mut Taking, track: u32, did: &UnboundedSender<Did>) {
    let Some(said) = taking.hash else {
        return;
    };
    if taking.checking || !taking.source.is_whole() {
        return;
    }
    taking.checking = true;
    let (path, did) = (taking.source.path().to_path_buf(), did.clone());
    tokio::task::spawn_blocking(move || {
        let whole = hash_of(&path).is_ok_and(|hash| hash == said);
        let _ = did.send(Did::Checked { track, whole });
    });
}

/// The track a guest lets go once it plays its own copy of more than a
/// room has files ([`MOST_FILES`]): the first offered of them that is
/// none of `kept`, the one that plays and the one that follows.
fn own_past_most(
    tracks: &HashMap<u32, Taking>,
    arrived: &VecDeque<u32>,
    kept: [Option<u32>; 2],
) -> Option<u32> {
    let own = |track: &u32| tracks.get(track).is_some_and(|taking| taking.whose == Whose::Own);
    let mut owned = arrived.iter().filter(|&track| own(track));
    let gone = owned.clone().find(|&&track| !kept.contains(&Some(track))).copied();
    gone.filter(|_| owned.nth(MOST_FILES).is_some())
}

/// Takes what arrived of a track's file away: nothing reads it any more.
fn drop_file(tracks: &mut HashMap<u32, Taking>, files: &Files, track: u32) {
    files
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&track);
    if let Some(taking) = tracks.remove(&track) {
        taking.source.withdraw();
        let _ = std::fs::remove_file(taking.source.path());
    }
}

/// Takes the streams the host sends files on, each in a task of its own.
async fn take_streams(connection: Connection, files: Files, did: UnboundedSender<Did>) {
    while let Ok(stream) = connection.accept_uni().await {
        tokio::spawn(take_file(stream, Arc::clone(&files), did.clone()));
    }
}

/// Writes what a stream brings of a file where each record says it goes,
/// until the stream ends or is cut short. A stream of no file that was
/// offered, or with a record that lies outside its file, is taken no
/// further.
async fn take_file(mut stream: RecvStream, files: Files, did: UnboundedSender<Did>) {
    let mut head = [0; wire::STREAM_HEAD];
    if stream.read_exact(&mut head).await.is_err() {
        return;
    }
    let (track, id) = wire::read_stream_head(head);
    // A file's stream may be here before the frame that offers the file
    // was read: it has a moment to be.
    let offered = || {
        let files = files.lock().unwrap_or_else(PoisonError::into_inner);
        files.get(&track).cloned()
    };
    let mut source = offered();
    let waited = Instant::now();
    while source.is_none() && waited.elapsed() < OFFER_TIME {
        tokio::time::sleep(OFFER_PAUSE).await;
        source = offered();
    }
    let Some(source) = source else {
        note(format_args!("a stream came for track {track}, which was not offered"));
        let _ = stream.stop(VarInt::from_u32(UNWANTED));
        return;
    };
    let mut buffer = vec![0; wire::MOST_RECORD];
    loop {
        let mut head = [0; wire::RECORD_HEAD];
        if stream.read_exact(&mut head).await.is_err() {
            break;
        }
        let Some((offset, length)) = wire::read_record(head, source.size()) else {
            note(format_args!("track {track} came with bytes that lie outside it"));
            let _ = stream.stop(VarInt::from_u32(UNWANTED));
            break;
        };
        let bytes = &mut buffer[..length];
        if stream.read_exact(bytes).await.is_err() {
            break;
        }
        match tokio::task::block_in_place(|| source.write(offset, bytes)) {
            Ok(()) => {}
            // Whole already, withdrawn, or not wanted for now.
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                let _ = stream.stop(VarInt::from_u32(UNWANTED));
                break;
            }
            Err(error) => {
                note(format_args!("track {track} could not be written: {error}"));
                let _ = stream.stop(VarInt::from_u32(UNWANTED));
                let _ = did.send(Did::Failed { track });
                return;
            }
        }
    }
    let _ = did.send(Did::Ended { track, stream: id });
}

/// A connection whose host let this player in, and who is in its room.
type Came = (Connection, SendStream, RecvStream, Entered, Option<Roster>, Trusting);

/// Connects to the host, shows the invite's secret and waits for the
/// host's word, as long as its user takes: the connection, its stream and
/// what the room is, once let in.
async fn enter(
    endpoint: &Endpoint,
    asking: Asking,
    (name, own, book): &(String, bool, Book),
) -> Result<Came, (Option<u32>, &'static str)> {
    let Asking {
        host,
        secret,
        pass,
        back,
        patience,
    } = asking;
    let lost = |why| (None, why);
    let options = || ConnectOptions::new().with_transport_config(guest_transport());
    let reaching = async {
        loop {
            let error = match endpoint.connect_with_opts(host.clone(), ALPN, options()).await {
                Ok(connecting) => match connecting.await {
                    Ok(connection) => break connection,
                    Err(error) => error.to_string(),
                },
                Err(error) => error.to_string(),
            };
            note(format_args!("the host is not reached yet: {error}"));
            tokio::time::sleep(RETRY_TIME).await;
        }
    };
    let connection = timeout(patience, reaching).await.map_err(|_| {
        note(format_args!("the host was not reached within {patience:?}"));
        lost(UNREACHED)
    })?;
    note("the host is reached: showing the invite");
    let (mut send, mut recv) = connection.open_bi().await.map_err(|error| {
        note(format_args!("no stream to the host opened: {error}"));
        lost(LOST)
    })?;
    let mut meeting = trust::meeting(book, &connection, endpoint.id(), Role::Guest, &secret, "");
    // The same to look at whether or not there is a friend, and said to
    // whoever hosts: one that is none learns nothing by it.
    let greeting = meeting.as_mut().map(|meeting| tokio::task::block_in_place(|| meeting.greeting()));
    let ask = Frame::Ask {
        secret,
        name: name.clone(),
        sound: true,
        own: *own,
        plays: true,
        reacts: true,
        votes: true,
        friends: greeting.map(Sealed),
        hands: true,
        back,
        pass,
    }
    .written();
    send.write_all(&ask).await.map_err(|error| {
        note(format_args!("the invite could not be shown: {error}"));
        lost(LOST)
    })?;
    for _ in 0..MOST_BEFORE {
        let Some(frame) = read(&mut recv, wire::MOST_FRAME).await else {
            let code = closed_for(&connection).await;
            return Err((code, match code {
                Some(REFUSED) => WRONG,
                Some(FULL) => CROWDED,
                Some(CLOSED) => HOST_CLOSED,
                Some(NOT_HOST) => UNREACHED,
                _ => LOST,
            }));
        };
        match Frame::read(&frame) {
            Some(Frame::Accepted {
                host,
                sound,
                keeping,
                me,
                reacts,
                friends,
                roster,
            }) => {
                let meeting = meeting.filter(|_| friends);
                let together = meeting.map(|meeting| tokio::task::block_in_place(|| meeting.let_in(&host)));
                let standing = together.as_ref().map(Together::standing).unwrap_or_default();
                let trusting = Trusting::new(together, standing);
                let entered = Entered {
                    host,
                    sound,
                    keeping,
                    me,
                    reacts,
                    standing,
                    member: roster.as_ref().map_or(Member::FIRST, |(_, host)| *host),
                    hands: roster.is_some(),
                    key: *connection.remote_id().as_bytes(),
                };
                let roster = roster.map(|(roster, _)| roster);
                return Ok((connection, send, recv, entered, roster, trusting));
            }
            Some(Frame::Declined { still }) => {
                return Err(lost(if still { STANDS_STILL } else { DECLINED }));
            }
            // The host is a friend, or says so, and is shown who asks.
            Some(Frame::Friend(letter)) => {
                let Some(meeting) = &mut meeting else { continue };
                let said = tokio::task::block_in_place(|| meeting.hear(&letter.0));
                send.write_all(&trust::written(said.letters)).await.map_err(|_| lost(LOST))?;
            }
            // A later version's to say.
            _ => {}
        }
    }
    note("the host says much and does not say whether this player is let in");
    Err(lost(LOST))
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
    use tokio::task::JoinHandle;

    use super::super::friends::test_book;
    use super::super::{Due, Member, Reacted, Reaction, Song, Tally};
    use crate::library::Gain;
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
            loop {
                let heard = self.heard_all().await;
                if !matches!(heard, Heard::LetIn { .. }) {
                    return heard;
                }
            }
        }

        /// As `heard`, and which member each guest let in is.
        async fn heard_all(&mut self) -> Heard {
            let event = timeout(Duration::from_secs(20), self.events.recv()).await;
            let mut heard = event.expect("told in time").expect("still linked").heard;
            // Which key a host has is another's to test.
            if let Heard::Joined(Ok(entered)) | Heard::Followed(entered) = &mut heard {
                entered.key = [0; 32];
            }
            heard
        }

        async fn asked(&mut self, by: &str) -> u64 {
            match self.heard().await {
                Heard::Asked { peer, name, .. } if name == by => peer,
                other => panic!("{by} did not ask: {other:?}"),
            }
        }
    }

    /// An endpoint that reaches only what it is given the address of: no
    /// relay, no lookup, nothing outside this computer.
    async fn local(hosts: bool) -> Endpoint {
        let builder = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled);
        // As a room's own endpoints: what each takes of the other.
        let builder = if hosts {
            builder.alpns(alpns()).transport_config(host_transport())
        } else {
            builder.transport_config(guest_transport())
        };
        builder.bind().await.unwrap()
    }

    /// Where the players of a test find each other.
    fn found() -> Places {
        let folder = format!("618player-tests/places-{}", std::process::id());
        Places::Folder(std::env::temp_dir().join(folder))
    }

    /// The list of a player that trusts nobody, and so has no key for it.
    fn nobody() -> Book {
        test_book(std::env::temp_dir().join("618player-tests/nobody"))
    }

    fn hosting(endpoint: Endpoint, invite: Invite) -> Side {
        hosting_by(endpoint, invite, Clock::default())
    }

    /// As `hosting`, by a host whose engine tells `clock` what is heard.
    fn hosting_by(endpoint: Endpoint, invite: Invite, clock: Clock) -> Side {
        hosting_as(endpoint, invite, clock, nobody())
    }

    /// As `hosting_by`, by a host whose user trusts who is in `book`.
    fn hosting_as(endpoint: Endpoint, invite: Invite, clock: Clock, book: Book) -> Side {
        let (commands, mut asked) = unbounded_channel();
        let (tell, events) = unbounded_channel();
        let left = tokio::spawn(async move {
            let mut emit = |event| tell.send(event).is_ok();
            let me = Me {
                session: 1,
                name: "Studio".to_owned(),
                folder: std::env::temp_dir().join("618player-tests/studio"),
                own: true,
                book,
                clock,
            };
            opened(endpoint, found(), me, (invite.secret, true), &mut asked, &mut emit).await
        });
        Side {
            commands,
            events,
            left,
        }
    }

    async fn visiting(host: &EndpointAddr, secret: [u8; SECRET_LENGTH], name: &str) -> Side {
        visiting_with(host, secret, name, std::env::temp_dir()).await
    }

    /// As `visiting`, by a guest that puts the room's files in `folder`.
    async fn visiting_with(
        host: &EndpointAddr,
        secret: [u8; SECRET_LENGTH],
        name: &str,
        folder: PathBuf,
    ) -> Side {
        visiting_as(host, secret, name, folder, true).await
    }

    /// As `visiting_with`, by a guest that plays its own copies (`own`)
    /// or takes every file.
    async fn visiting_as(
        host: &EndpointAddr,
        secret: [u8; SECRET_LENGTH],
        name: &str,
        folder: PathBuf,
        own: bool,
    ) -> Side {
        visiting_by(host, secret, name, (folder, own), nobody()).await
    }

    /// As `visiting_as`, by a guest whose user trusts who is in `book`.
    async fn visiting_by(
        host: &EndpointAddr,
        secret: [u8; SECRET_LENGTH],
        name: &str,
        (folder, own): (PathBuf, bool),
        book: Book,
    ) -> Side {
        let endpoint = local(true).await;
        let (commands, mut asked) = unbounded_channel();
        let (tell, events) = unbounded_channel();
        let asking = Asking {
            host: host.clone(),
            secret,
            pass: None,
            back: false,
            patience: Duration::from_secs(2),
        };
        let me = Me {
            session: 2,
            name: name.to_owned(),
            folder,
            own,
            book,
            clock: Clock::default(),
        };
        let left = tokio::spawn(async move {
            let mut emit = |event| tell.send(event).is_ok();
            joined(endpoint, found(), me, asking, &mut asked, &mut emit).await
        });
        Side {
            commands,
            events,
            left,
        }
    }

    /// What the first guest let into the test's room knows of it.
    fn entered() -> Entered {
        entered_as(1)
    }

    /// As `entered`, by the guest of this number.
    fn entered_as(peer: u64) -> Entered {
        Entered {
            host: "Studio".to_owned(),
            sound: true,
            keeping: true,
            me: Some(peer),
            reacts: true,
            standing: Standing {
                knows: true,
                ..Standing::default()
            },
            member: Member::FIRST,
            hands: true,
            key: [0; 32],
        }
    }

    /// As `entered`, by a host that is no player and knows nothing of how a
    /// room goes to another.
    fn entered_plainly() -> Entered {
        Entered {
            hands: false,
            ..entered()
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
            play: Some(1),
            by: None,
            people: vec![Member {
                id: Some(1),
                name: "Ada".to_owned(),
            }],
            votes: None,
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
        assert_eq!(ada.heard().await, Heard::Joined(Ok(entered())));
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
        assert_eq!(cy.heard().await, Heard::Joined(Ok(entered_as(2))));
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
        assert_eq!(di.heard().await, Heard::Joined(Ok(entered_as(3))));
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
        assert_eq!(ada.heard().await, Heard::Joined(Ok(entered())));
        assert_eq!(ada.heard().await, Heard::Told(programme("One")));
        // Not the bytes the host wrote: their pixels, written here.
        let drawn = crate::library::received::shown(&cover, COVER_SIDE, MOST_COVER);
        assert!(drawn.as_ref().is_some_and(|drawn| *drawn != cover));
        assert_eq!(ada.heard().await, Heard::Shown(drawn.clone()));

        // The next track is told, the last one's cover taken down, and its
        // own shown once the host has it.
        host.send(Command::Tell(programme("Two")));
        host.send(Command::Show(None));
        assert_eq!(ada.heard().await, Heard::Told(programme("Two")));
        assert_eq!(ada.heard().await, Heard::Shown(None));
        host.send(Command::Show(Some(cover.clone())));
        assert_eq!(ada.heard().await, Heard::Shown(drawn));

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
            keeping: true,
            folder: PathBuf::new(),
            own: true,
        };
        host.send(next.clone());
        assert_eq!(host.left.await.unwrap(), Some(next));
    }

    /// Three players in one room, each with a folder for the room's files:
    /// the host, who is member 0, and the guests Ada and Bo, 1 and 2.
    async fn three(folder: &Path) -> (Side, Side, Side) {
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting(endpoint, invite);
        assert!(matches!(host.heard().await, Heard::Opened(Ok(_))));
        let mut guests = Vec::new();
        for (name, member) in [("Ada", 1), ("Bo", 2)] {
            let mut guest = visiting_with(&address, SECRET, name, folder.join(name)).await;
            let peer = host.asked(name).await;
            host.send(Command::Answer { peer, accepted: true });
            assert_eq!(host.heard_all().await, Heard::LetIn { peer, member });
            assert_eq!(guest.heard().await, Heard::Joined(Ok(entered_as(member))));
            guests.push(guest);
        }
        let bo = guests.pop().unwrap();
        (host, guests.pop().unwrap(), bo)
    }

    /// What is heard until `wanted` has something of it, which may take the
    /// minutes a room waits.
    async fn until<T>(side: &mut Side, wanted: impl Fn(&Heard) -> Option<T>) -> T {
        let hears = async {
            loop {
                let event = side.events.recv().await.expect("still linked");
                if let Some(found) = wanted(&event.heard) {
                    return found;
                }
            }
        };
        timeout(Duration::from_secs(150), hears).await.expect("told in time")
    }

    fn hands(wanted: Hands) -> impl Fn(&Heard) -> Option<()> {
        move |heard| (*heard == Heard::Hands(wanted)).then_some(())
    }

    fn hosts_now(heard: &Heard) -> Option<Invite> {
        match heard {
            Heard::Hosts(invite) => Some(invite.clone()),
            _ => None,
        }
    }

    fn followed(heard: &Heard) -> Option<(String, u64, Option<u64>)> {
        match heard {
            Heard::Followed(entered) => Some((entered.host.clone(), entered.member, entered.me)),
            _ => None,
        }
    }

    fn returned(heard: &Heard) -> Option<(u64, u64, String)> {
        match heard {
            Heard::Returned { peer, member, name, .. } => Some((*peer, *member, name.clone())),
            _ => None,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_that_takes_the_room_hosts_it_and_everybody_is_in_it_as_who_they_were() {
        let folder = tempfile::tempdir().unwrap();
        let (mut host, mut ada, mut bo) = three(folder.path()).await;
        let estate = Estate {
            songs: vec![Due { song: song("One"), by: None }],
            play: 4,
            playing: true,
            ..Estate::default()
        };
        host.send(Command::Estate(estate.clone()));
        let told = |heard: &Heard| match heard {
            Heard::Estate(estate) => Some(estate.clone()),
            _ => None,
        };
        // With the highest number a member was given, by the link's own word.
        let whole = Estate { given: 2, ..estate };
        assert_eq!(until(&mut ada, told).await, whole);
        assert_eq!(until(&mut bo, told).await, whole);

        // No is a full answer, and changes nothing.
        host.send(Command::Offer(Some(1)));
        until(&mut ada, hands(Hands::OfferedMe)).await;
        ada.send(Command::Host(false));
        until(&mut host, hands(Hands::NotTaken(1))).await;

        host.send(Command::Offer(Some(1)));
        until(&mut ada, hands(Hands::OfferedMe)).await;
        ada.send(Command::Host(true));
        until(&mut host, hands(Hands::Gave(1))).await;
        let invite = until(&mut ada, hosts_now).await;
        // Nobody is asked about, and each keeps its number.
        let mut back = [until(&mut ada, returned).await, until(&mut ada, returned).await];
        back.sort_by_key(|(_, member, _)| *member);
        let named = back.clone().map(|(_, member, name)| (member, name));
        assert_eq!(named, [(0, "Studio".to_owned()), (2, "Bo".to_owned())]);
        assert_eq!(until(&mut host, followed).await, ("Ada".to_owned(), 1, Some(0)));
        assert_eq!(until(&mut bo, followed).await, ("Ada".to_owned(), 1, Some(2)));

        // What it tells is heard by both, and what they say comes to it.
        ada.send(Command::Tell(programme("Two")));
        let tells = |heard: &Heard| (*heard == Heard::Told(programme("Two"))).then_some(());
        until(&mut host, tells).await;
        until(&mut bo, tells).await;
        bo.send(Command::Vote { play: 1, skip: true });
        let voted = |heard: &Heard| match heard {
            Heard::Voted { peer, .. } => Some(*peer),
            _ => None,
        };
        assert_eq!(until(&mut ada, voted).await, back[1].0);

        // The way in is the new host's now, and whoever comes is another
        // than anybody was.
        let address = found().at(EndpointId::from_bytes(&invite.host).unwrap());
        let mut cy = visiting(&address, invite.secret, "Cy").await;
        let asks = |heard: &Heard| match heard {
            Heard::Asked { peer, .. } => Some(*peer),
            _ => None,
        };
        let peer = until(&mut ada, asks).await;
        ada.send(Command::Answer { peer, accepted: true });
        until(&mut ada, |heard| (*heard == Heard::LetIn { peer, member: 3 }).then_some(())).await;
        assert!(matches!(cy.heard().await, Heard::Joined(Ok(Entered { me: Some(3), member: 1, .. }))));

        // The host closes the room for everybody.
        ada.send(Command::Leave);
        for side in [&mut host, &mut bo, &mut cy] {
            let ended = |heard: &Heard| match heard {
                Heard::Ended(why) => Some(why.clone()),
                _ => None,
            };
            assert_eq!(until(side, ended).await, HOST_CLOSED);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_of_an_older_version_stays_as_long_as_its_host_and_is_told_that_it_is_over() {
        let folder = tempfile::tempdir().unwrap();
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting(endpoint, invite);
        assert!(matches!(host.heard().await, Heard::Opened(Ok(_))));
        let mut ada = visiting_with(&address, SECRET, "Ada", folder.path().join("Ada")).await;
        let peer = host.asked("Ada").await;
        host.send(Command::Answer { peer, accepted: true });
        assert_eq!(ada.heard().await, Heard::Joined(Ok(entered())));
        // One that says nothing of how a room goes to another.
        let (_endpoint, connection, _send, mut recv) = outsider(&address, |_, _| String::new()).await;
        let peer = host.asked("Ada").await;
        host.send(Command::Answer { peer, accepted: true });
        let accepted = read(&mut recv, wire::MOST_FRAME).await.unwrap();
        assert!(matches!(Frame::read(&accepted), Some(Frame::Accepted { me: Some(2), .. })));

        // It hosts nothing, whoever asks it to.
        host.send(Command::Offer(Some(peer)));
        until(&mut host, hands(Hands::NotGiven(peer))).await;
        host.send(Command::Offer(Some(1)));
        until(&mut ada, hands(Hands::OfferedMe)).await;
        ada.send(Command::Host(true));
        until(&mut ada, hosts_now).await;
        until(&mut host, followed).await;
        assert_eq!(closed_for(&connection).await, Some(CLOSED));
        // And nothing it was told till then is a frame of what it knows not.
        while let Some(frame) = read(&mut recv, wire::MOST_FRAME).await {
            let frame = Frame::read(&frame);
            assert!(!matches!(frame, Some(Frame::Hand(_) | Frame::Estate(_))), "{frame:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_whose_yes_comes_to_nothing_is_told_so() {
        let folder = tempfile::tempdir().unwrap();
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting(endpoint, invite);
        assert!(matches!(host.heard().await, Heard::Opened(Ok(_))));
        let mut ada = visiting_with(&address, SECRET, "Ada", folder.path().join("Ada")).await;
        let peer = host.asked("Ada").await;
        host.send(Command::Answer { peer, accepted: true });
        assert_eq!(ada.heard().await, Heard::Joined(Ok(entered())));
        // Two of an older version, who could not follow her: they are half.
        let mut older = Vec::new();
        for _ in 0..2 {
            let (endpoint, connection, send, mut recv) = outsider(&address, |_, _| String::new()).await;
            let peer = host.asked("Ada").await;
            host.send(Command::Answer { peer, accepted: true });
            let accepted = read(&mut recv, wire::MOST_FRAME).await.unwrap();
            assert!(matches!(Frame::read(&accepted), Some(Frame::Accepted { .. })));
            older.push((endpoint, connection, send, recv));
        }
        host.send(Command::Offer(Some(1)));
        until(&mut ada, hands(Hands::OfferedMe)).await;
        ada.send(Command::Host(true));
        until(&mut host, hands(Hands::NotGiven(1))).await;
        until(&mut ada, hands(Hands::OfferedNoMore)).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_that_is_put_out_says_goodbye_though_nobody_else_is_there() {
        // A host that is no player, whose other guest is out of reach: that
        // the one it puts out will not be back it knows by her word alone.
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let mut ada = visiting(&address, SECRET, "Ada").await;
        let connection = endpoint.accept().await.unwrap().await.unwrap();
        let (mut send, mut recv) = connection.accept_bi().await.unwrap();
        let ask = read(&mut recv, MOST_ASK).await.unwrap();
        assert!(matches!(Frame::read(&ask), Some(Frame::Ask { hands: true, .. })));
        let member = |id, standby| succession::Member {
            id,
            standby,
            trusted: false,
            able: true,
        };
        let term = succession::Term { round: 1, host: 0 };
        let roster = Roster {
            stamp: succession::Stamp { term, number: 1 },
            members: vec![
                member(0, standby(endpoint.id())),
                member(1, standby(connection.remote_id())),
                member(2, succession::Standby([2; 32])),
            ],
        };
        let accepted = Frame::Accepted {
            host: "Studio".to_owned(),
            sound: true,
            keeping: true,
            me: Some(1),
            reacts: true,
            friends: true,
            roster: Some((roster, 0)),
        };
        send.write_all(&accepted.written()).await.unwrap();
        assert!(matches!(ada.heard().await, Heard::Joined(Ok(_))));
        send.write_all(&Frame::TurnedOut.written()).await.unwrap();
        loop {
            let frame = read(&mut recv, MOST_ASK).await.expect("a goodbye before the connection ends");
            if let Some(Frame::Hand(Say::With { how: Stance::Over, .. })) = Frame::read(&frame) {
                break;
            }
        }
        connection.close(VarInt::from_u32(REMOVED), b"removed");
        assert_eq!(ada.heard().await, Heard::Ended(HOST_REMOVED.to_owned()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_that_is_here_from_the_host_before_is_the_one_it_was_to_the_next() {
        let folder = tempfile::tempdir().unwrap();
        let (one, _) = file(folder.path(), "one.flac", 300_000);
        // As long, and another.
        let (two, two_bytes) = file(folder.path(), "second.flac", 200_000);
        let (third, third_bytes) = file(folder.path(), "the-third.flac", 200_000);
        let (host, mut ada, mut bo) = three(folder.path()).await;
        let received = |of: u32| move |heard: &Heard| (*heard == Heard::Received { track: of, whole: true }).then_some(());
        for (track, path) in [(1, &one), (2, &two)] {
            host.send(Command::Carry { playing: Some(path.clone()), next: None });
            until(&mut bo, received(track)).await;
        }

        host.send(Command::Offer(Some(1)));
        until(&mut ada, hands(Hands::OfferedMe)).await;
        ada.send(Command::Host(true));
        until(&mut ada, hosts_now).await;
        ada.send(Command::Carry { playing: Some(one), next: None });
        let offered = |heard: &Heard| match heard {
            Heard::Offered { track, source, .. } => Some((*track, source.clone())),
            _ => None,
        };
        let (track, source) = until(&mut bo, offered).await;
        assert_eq!(track, 1);
        assert!(source.is_whole());
        ada.send(Command::Carry { playing: Some(third), next: None });
        // The one that is as long as another is taken for that until the host
        // says what it is, and then sent.
        assert_eq!(until(&mut bo, offered).await.0, 2);
        let (track, source) = until(&mut bo, offered).await;
        assert!(track > TRACKS_A_VISIT);
        until(&mut bo, received(track)).await;
        assert_eq!(std::fs::read(source.path()).unwrap(), third_bytes);
        assert_ne!(two_bytes, third_bytes);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_that_gives_the_room_away_and_goes_at_once_leaves_it_to_the_next() {
        let folder = tempfile::tempdir().unwrap();
        let (mut host, mut ada, mut bo) = three(folder.path()).await;
        host.send(Command::Offer(Some(1)));
        until(&mut ada, hands(Hands::OfferedMe)).await;
        ada.send(Command::Host(true));
        until(&mut host, hands(Hands::Gave(1))).await;
        host.send(Command::Leave);
        assert_eq!(host.left.await.unwrap(), None);
        until(&mut ada, hosts_now).await;
        assert_eq!(until(&mut bo, followed).await, ("Ada".to_owned(), 1, Some(2)));
        assert_eq!(until(&mut ada, returned).await.2, "Bo");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_put_out_is_told_so_and_not_let_in_again_by_its_key() {
        let folder = tempfile::tempdir().unwrap();
        let (mut host, mut ada, mut bo) = three(folder.path()).await;
        host.send(Command::Remove(1));
        let ended = |heard: &Heard| match heard {
            Heard::Ended(why) => Some(why.clone()),
            _ => None,
        };
        assert_eq!(until(&mut ada, ended).await, HOST_REMOVED);
        // The room is for those who are in it as it was.
        host.send(Command::Offer(Some(2)));
        until(&mut bo, hands(Hands::OfferedMe)).await;
        bo.send(Command::Host(true));
        until(&mut bo, hosts_now).await;
        assert_eq!(until(&mut host, followed).await, ("Bo".to_owned(), 2, Some(0)));
        assert_eq!(until(&mut bo, returned).await.2, "Studio");
    }

    /// Waits as long as a room does when its host is gone: over a minute.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "waits for minutes; run it when the link or the succession changed"]
    async fn a_room_whose_host_is_gone_goes_on_with_whoever_says_yes() {
        let folder = tempfile::tempdir().unwrap();
        let (host, mut ada, mut bo) = three(folder.path()).await;
        // Gone without a word, as when the power is.
        host.left.abort();
        until(&mut ada, hands(Hands::Waiting)).await;
        until(&mut bo, hands(Hands::Waiting)).await;
        let asked = |heard: &Heard| match heard {
            Heard::Hands(Hands::AskMe) => Some(true),
            Heard::Hands(Hands::Asking(_)) => Some(false),
            _ => None,
        };
        // One is asked and the other told whom: whoever is asked first says
        // no, and then the other is.
        let (first, second) = match until(&mut ada, asked).await {
            true => (&mut ada, &mut bo),
            false => (&mut bo, &mut ada),
        };
        if !matches!(first.commands.send(Command::Host(false)), Ok(())) {
            panic!("its link is gone");
        }
        until(second, hands(Hands::AskMe)).await;
        second.send(Command::Host(true));
        until(second, hosts_now).await;
        until(first, followed).await;
    }

    /// Waits until the others count as out of reach, and are.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "waits for minutes; run it when the link or the succession changed"]
    async fn a_host_whose_guests_are_all_out_of_reach_goes_on_in_a_new_room() {
        let folder = tempfile::tempdir().unwrap();
        let (mut host, ada, mut bo) = three(folder.path()).await;
        ada.left.abort();
        bo.left.abort();
        until(&mut host, hands(Hands::Paused)).await;
        host.send(Command::Reopen);
        let reopened = |heard: &Heard| match heard {
            Heard::Reopened(opened) => Some(opened.clone().unwrap()),
            _ => None,
        };
        let invite = until(&mut host, reopened).await;
        let address = found().at(EndpointId::from_bytes(&invite.host).unwrap());
        bo = visiting(&address, invite.secret, "Bo").await;
        let peer = host.asked("Bo").await;
        host.send(Command::Answer { peer, accepted: true });
        assert!(matches!(bo.heard().await, Heard::Joined(Ok(Entered { me: Some(3), .. }))));
    }

    /// A file of `length` bytes that are not all the same, in `folder`.
    fn file(folder: &Path, name: &str, length: usize) -> (PathBuf, Vec<u8>) {
        let salt = name.len();
        let bytes: Vec<u8> = (0..length).map(|byte| ((byte + salt) % 251) as u8).collect();
        let path = folder.join(name);
        std::fs::write(&path, &bytes).unwrap();
        (path, bytes)
    }

    /// Has `clock` say the file at `path` is heard, a minute in.
    fn hears(clock: &Clock, path: &Path, playing: bool) {
        clock.set(Some(crate::audio::Heard {
            path: Some(path.into()),
            timeline: Timeline {
                position: Duration::from_secs(60),
                at: Instant::now(),
                playing,
            },
        }));
    }

    /// A room that carries nothing yet, and the guest Ada let into it,
    /// who puts what it sends in `folder`.
    async fn room_with_ada(clock: Clock, folder: PathBuf) -> (Side, Side) {
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting_by(endpoint, invite.clone(), clock);
        assert_eq!(host.heard().await, Heard::Opened(Ok(invite)));
        let mut ada = visiting_with(&address, SECRET, "Ada", folder).await;
        let peer = host.asked("Ada").await;
        host.send(Command::Answer {
            peer,
            accepted: true,
        });
        assert_eq!(ada.heard().await, Heard::Joined(Ok(entered())));
        (host, ada)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_is_sent_the_file_of_what_plays_then_of_what_follows_and_told_where_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let (one, one_bytes) = file(folder.path(), "one.flac", 700_001);
        let (two, two_bytes) = file(folder.path(), "second.flac", 300_000);
        let clock = Clock::default();
        hears(&clock, &one, true);
        let arrived = folder.path().join("arrived");
        let (mut host, mut ada) = room_with_ada(clock.clone(), arrived.clone()).await;

        host.send(Command::Carry {
            playing: Some(one.clone()),
            next: Some(two.clone()),
        });
        let carrying = Heard::Carrying {
            size: 700_001,
            sent: true,
        };
        assert_eq!(host.heard().await, carrying);

        // Offered the two, told where the first is, and sent both whole:
        // the second once the first is here.
        let mut sources = HashMap::new();
        let (mut timed, mut received) = (None, Vec::new());
        while received.len() < 2 || timed.is_none() {
            match ada.heard().await {
                Heard::Offered { track, source, next } => {
                    assert_eq!(next, track == 2);
                    sources.insert(track, source);
                }
                Heard::Timed(Some(timing)) => timed = Some(timing),
                Heard::Received { track, whole } => {
                    assert!(whole);
                    received.push(track);
                    // Nothing of the second came before the first was
                    // here; which of the two is checked against its hash
                    // first, and so said to be, is not told.
                    assert!(sources[&1].is_whole());
                }
                other => panic!("not what a guest is told: {other:?}"),
            }
        }
        received.sort_unstable();
        assert_eq!(received, [1, 2]);
        assert_eq!(std::fs::read(sources[&1].path()).unwrap(), one_bytes);
        assert_eq!(std::fs::read(sources[&2].path()).unwrap(), two_bytes);
        // Where the guest was told to put them, under no name of the host's.
        assert_eq!(sources[&1].path(), arrived.join("1"));
        assert_eq!(sources[&2].path(), arrived.join("2"));
        let timing = timed.unwrap();
        let position = timing.timeline.seconds_at(Instant::now());
        assert_eq!(timing.track, 1);
        assert!(timing.timeline.playing && (60.0..63.0).contains(&position), "{position}");

        // What followed plays, paused: the same file under the same name,
        // which is not offered again, and nothing follows it.
        hears(&clock, &two, false);
        host.send(Command::Carry {
            playing: Some(two),
            next: None,
        });
        let carrying = Heard::Carrying {
            size: 300_000,
            sent: true,
        };
        assert_eq!(host.heard().await, carrying);
        loop {
            match ada.heard().await {
                Heard::Timed(Some(timing)) if timing.track == 2 => {
                    assert!(!timing.timeline.playing);
                    assert_eq!(timing.timeline.position, Duration::from_secs(60));
                    break;
                }
                Heard::Timed(Some(timing)) => assert_eq!(timing.track, 1),
                other => panic!("not what a guest is told: {other:?}"),
            }
        }
        // The first is here whole, and stays: it played, and may be kept.
        assert!(sources[&1].path().exists());

        // Nothing plays any more.
        host.send(Command::Carry {
            playing: None,
            next: None,
        });
        loop {
            match ada.heard().await {
                Heard::Timed(None) => break,
                Heard::Timed(Some(_)) => {}
                Heard::Follows(None) => {}
                other => panic!("not what a guest is told: {other:?}"),
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_is_told_each_time_what_follows_is_another_also_one_it_has() {
        let folder = tempfile::tempdir().unwrap();
        let [one, two, three] = ["one", "two", "three"].map(|name| file(folder.path(), name, 50_000).0);
        let clock = Clock::default();
        hears(&clock, &one, true);
        let (host, mut ada) = room_with_ada(clock.clone(), folder.path().join("arrived")).await;
        let carry = |playing: &PathBuf, next: Option<&PathBuf>| Command::Carry {
            playing: Some(playing.clone()),
            next: next.cloned(),
        };
        let follows = |heard: &Heard| match heard {
            Heard::Offered { track, next: true, .. } => Some(Some(*track)),
            Heard::Follows(track) => Some(*track),
            _ => None,
        };
        host.send(carry(&one, Some(&two)));
        assert_eq!(until(&mut ada, follows).await, Some(2));
        host.send(carry(&two, Some(&three)));
        assert_eq!(until(&mut ada, follows).await, Some(3));
        // Back to the first: the third is taken back, and the second is next.
        host.send(carry(&one, Some(&two)));
        assert_eq!(until(&mut ada, follows).await, None);
        assert_eq!(until(&mut ada, follows).await, Some(2));
        // And nothing, as when the second was taken out of the queue.
        host.send(carry(&one, None));
        assert_eq!(until(&mut ada, follows).await, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_is_sent_the_bytes_its_player_lacks_and_then_the_rest() {
        let folder = tempfile::tempdir().unwrap();
        let (one, one_bytes) = file(folder.path(), "one.flac", 900_000);
        let (two, _) = file(folder.path(), "second.flac", 300_000);
        let arrived = folder.path().join("arrived");
        let (host, mut ada) = room_with_ada(Clock::default(), arrived).await;

        // What follows is not sent before it is asked for.
        host.send(Command::Carry {
            playing: None,
            next: Some(one),
        });
        let Heard::Offered { track: 1, source, next: true } = ada.heard().await else {
            panic!("not offered");
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(source.have(), 0);

        // The player reads for a byte far into it: sent from there, then
        // the rest, and it is whole.
        source.lack(700_123);
        loop {
            match ada.heard().await {
                Heard::Received { track: 1, whole } => {
                    assert!(whole);
                    break;
                }
                Heard::Timed(None) => {}
                other => panic!("not what a guest is told: {other:?}"),
            }
        }
        assert_eq!(std::fs::read(source.path()).unwrap(), one_bytes);

        // A file the host moves on from before it was sent is gone here;
        // the whole one stays.
        host.send(Command::Carry {
            playing: None,
            next: Some(two.clone()),
        });
        // Nothing follows for a moment, then this does.
        assert_eq!(ada.heard().await, Heard::Follows(None));
        let Heard::Offered { track: 2, source: second, next: true } = ada.heard().await else {
            panic!("not offered");
        };
        host.send(Command::Carry {
            playing: None,
            next: None,
        });
        assert_eq!(ada.heard().await, Heard::Follows(None));
        assert_eq!(ada.heard().await, Heard::Withdrawn(2));
        assert!(second.is_gone() && !second.path().exists());
        assert!(source.path().exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_longer_than_a_room_sends_is_offered_and_not_sent() {
        let folder = tempfile::tempdir().unwrap();
        let long = folder.path().join("long.flac");
        File::create(&long).unwrap().set_len(MOST_TRACK + 1).unwrap();
        let arrived = folder.path().join("arrived");
        let (mut host, mut ada) = room_with_ada(Clock::default(), arrived.clone()).await;

        host.send(Command::Carry {
            playing: Some(long),
            next: None,
        });
        let carrying = Heard::Carrying {
            size: MOST_TRACK + 1,
            sent: false,
        };
        assert_eq!(host.heard().await, carrying);
        let refused = Heard::Refused {
            track: 1,
            size: MOST_TRACK + 1,
        };
        loop {
            match ada.heard().await {
                Heard::Timed(_) => {}
                heard => {
                    assert_eq!(heard, refused);
                    break;
                }
            }
        }
        // Nothing of it was put anywhere.
        assert!(!arrived.join("1").exists());
    }

    #[test]
    fn a_host_says_where_a_track_is_when_that_is_news() {
        let stand = |position: u64, at: u64, playing: bool| Stand {
            track: 1,
            playing,
            position,
            at,
        };
        let now = Instant::now();
        let said = |stand: Stand| Some((Some(stand), now));
        // Nothing was said yet, or something else was.
        assert!(moved(None, &None));
        assert!(moved(said(stand(0, 0, true)).as_ref(), &None));
        assert!(!moved(Some(&(None, now)), &None));
        // Playing on from where it was said to be is no news; a leap is,
        // and so are a pause and another track.
        let was = said(stand(1_000_000, 5_000_000, true));
        assert!(!moved(was.as_ref(), &Some(stand(1_500_000, 5_500_000, true))));
        assert!(!moved(was.as_ref(), &Some(stand(1_510_000, 5_500_000, true))));
        assert!(moved(was.as_ref(), &Some(stand(1_530_000, 5_500_000, true))));
        assert!(moved(was.as_ref(), &Some(stand(1_500_000, 5_500_000, false))));
        let other = Stand {
            track: 2,
            ..stand(1_500_000, 5_500_000, true)
        };
        assert!(moved(was.as_ref(), &Some(other)));
        // Paused, it is where it was however late it gets.
        let paused = said(stand(1_000_000, 5_000_000, false));
        assert!(!moved(paused.as_ref(), &Some(stand(1_000_000, 9_000_000, false))));
        // And after a while the same is said again.
        let long_ago = Some((Some(stand(0, 0, true)), now - STAND_AGAIN));
        assert!(moved(long_ago.as_ref(), &Some(stand(2_000_000, 2_000_000, true))));
    }

    #[test]
    fn a_guest_reads_the_hosts_clock_by_the_answer_that_took_least() {
        let mut offsets = Offsets::default();
        assert_eq!(offsets.ahead(), None);
        // Sent at 1,000, answered at 1,040: read by the host at 5,020, its
        // clock is 4,000 ahead.
        offsets.add(1_000, 1_040, 5_020);
        assert_eq!(offsets.ahead(), Some(4_000));
        // An answer held up on its way back says less true a thing.
        offsets.add(2_000, 2_300, 6_020);
        assert_eq!(offsets.ahead(), Some(4_000));
        // A host whose clock is behind is less than none ahead.
        let mut behind = Offsets::default();
        behind.add(9_000, 9_010, 5);
        assert_eq!(behind.ahead(), Some(-9_000));
        // Only the last few answers are reckoned with.
        for sent in 0..PINGS_KEPT as u64 {
            offsets.add(10_000 + sent, 10_100 + sent, 14_100 + sent);
        }
        assert_eq!(offsets.ahead(), Some(4_050));

        // A track is where the host says by the guest's own clock, and
        // nowhere when the host says what no track is.
        let entered = Instant::now() - Duration::from_secs(10);
        let stand = Stand {
            track: 3,
            playing: true,
            position: 30_000_000,
            at: 12_000_000,
        };
        let timed = timing(stand, 4_000_000, entered).unwrap();
        assert_eq!(timed.track, 3);
        assert_eq!(timed.timeline.at, entered + Duration::from_secs(8));
        assert_eq!(timed.timeline.position, Duration::from_secs(30));
        let early = timing(stand, 13_000_000, entered).unwrap();
        assert_eq!(early.timeline.at, entered - Duration::from_secs(1));
        let far = Stand {
            at: 3_600_000_000,
            ..stand
        };
        assert_eq!(timing(far, 0, entered), None);
        let long = Stand {
            position: MOST_POSITION + 1,
            ..stand
        };
        assert_eq!(timing(long, 4_000_000, entered), None);
    }

    #[test]
    fn a_file_is_sent_from_both_ends_first() {
        let piece = wire::MOST_RECORD as u64;
        assert_eq!(whole_of(10), [(0, 10)]);
        assert_eq!(whole_of(2 * piece), [(0, 2 * piece)]);
        let size = 10 * piece + 7;
        assert_eq!(
            whole_of(size),
            [(0, piece), (size - piece, size), (piece, size - piece)]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn whoever_connects_to_a_host_is_let_send_one_stream_of_frames_and_no_more() {
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting(endpoint, invite.clone());
        assert_eq!(host.heard().await, Heard::Opened(Ok(invite)));

        // Having shown no invite, and wanting none: any player's endpoint,
        // which lets its own peers do what one does when nothing is said.
        let stranger = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .bind()
            .await
            .unwrap();
        let connection = stranger.connect(address, ALPN).await.unwrap();
        let moment = Duration::from_millis(300);
        // No stream of files, the one stream a guest speaks on, no second
        // one, and nothing beside streams.
        assert!(timeout(moment, connection.open_uni()).await.is_err());
        let _speaking = connection.open_bi().await.unwrap();
        assert!(timeout(moment, connection.open_bi()).await.is_err());
        assert_eq!(connection.max_datagram_size(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_holds_no_more_files_than_a_room_has_however_many_its_host_offers() {
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let folder = tempfile::tempdir().unwrap();
        let room = folder.path().join("room");
        let mut ada = visiting_with(&address, SECRET, "Ada", room.clone()).await;

        // A host that is no player: it lets Ada in, and offers file after
        // file of a byte each, more than a room ever has at once.
        let connection = endpoint.accept().await.unwrap().await.unwrap();
        let (mut send, mut recv) = connection.accept_bi().await.unwrap();
        let ask = read(&mut recv, MOST_ASK).await.unwrap();
        assert!(matches!(Frame::read(&ask), Some(Frame::Ask { .. })));
        let accepted = Frame::Accepted {
            host: "Studio".to_owned(),
            sound: true,
            keeping: true,
            me: Some(1),
            reacts: true,
            friends: true,
            roster: None,
        };
        send.write_all(&accepted.written()).await.unwrap();
        assert_eq!(ada.heard().await, Heard::Joined(Ok(entered_plainly())));
        // No stream it would have to answer on, either.
        assert!(timeout(Duration::from_millis(300), connection.open_bi()).await.is_err());

        let (more, most) = (40, u32::try_from(MOST_FILES).unwrap());
        for track in 1..=most + more {
            let offer = Frame::Offer {
                track,
                size: 1,
                next: false,
            };
            send.write_all(&offer.written()).await.unwrap();
        }
        // Each is taken, the first to arrive making way for the last.
        let (mut taken, mut withdrawn) = (0, Vec::new());
        while taken < most + more {
            match ada.heard().await {
                Heard::Offered { .. } => taken += 1,
                Heard::Withdrawn(track) => withdrawn.push(track),
                other => panic!("neither offered nor withdrawn: {other:?}"),
            }
        }
        assert_eq!(withdrawn, (1..=more).collect::<Vec<_>>());
        assert_eq!(std::fs::read_dir(&room).unwrap().count(), MOST_FILES);
    }

    #[test]
    fn frames_are_taken_at_once_up_to_a_point_and_at_a_pace_from_there() {
        let start = Instant::now();
        let each = Duration::from_secs(1) / FRAMES_A_SECOND;
        let mut pace = Pace::new(MOST_FRAMES, each, start);
        assert!((0..MOST_FRAMES).all(|_| pace.take(start).is_none()));
        assert_eq!(pace.take(start), Some(each));
        // One more is earned every so often, and no sooner.
        assert_eq!(pace.take(start + each / 2), Some(each / 2));
        assert_eq!(pace.take(start + each), None);
        assert_eq!(pace.take(start + each), Some(each));
        let later = start + each + Duration::from_secs(1);
        assert!((0..FRAMES_A_SECOND).all(|_| pace.take(later).is_none()));
        assert!(pace.take(later).is_some());
        // And an end that said nothing for long has earned no more than
        // it may send at once.
        let rested = later + Duration::from_secs(3600);
        assert!((0..MOST_FRAMES).all(|_| pace.take(rested).is_none()));
        assert!(pace.take(rested).is_some());
    }

    #[test]
    fn a_fetched_file_is_sent_in_parts_that_make_it_up() {
        assert_eq!(parts_of(10), [(0, 10)]);
        assert_eq!(parts_of(2 * LEAST_PART - 1), [(0, 2 * LEAST_PART - 1)]);
        assert_eq!(
            parts_of(2 * LEAST_PART + 1),
            [(0, LEAST_PART + 1), (LEAST_PART + 1, 2 * LEAST_PART + 1)]
        );
        // No more parts than a host takes streams of, each after the last.
        let size = 100 * LEAST_PART + 3;
        let parts = parts_of(size);
        assert_eq!(parts.len(), FETCH_STREAMS as usize);
        assert_eq!(parts.first().map(|part| part.0), Some(0));
        assert_eq!(parts.last().map(|part| part.1), Some(size));
        assert!(parts.windows(2).all(|pair| pair[0].1 == pair[1].0));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_its_host_lets_asks_for_tracks_and_sends_the_files_the_host_fetches() {
        let folder = tempfile::tempdir().unwrap();
        // Longer than a part is: it comes on several streams.
        let (one, one_bytes) = file(folder.path(), "one.flac", 3 * 1024 * 1024 + 17);
        let (two, two_bytes) = file(folder.path(), "second.flac", 70_000);
        let asked = |path: &Path, title: &str, size: usize| {
            let song = Song {
                title: title.to_owned(),
                artist: "Someone".to_owned(),
                album: "Songs".to_owned(),
                year: Some(1997),
            };
            let size = size as u64;
            (Requested { song, size, recording: super::super::Recording::default() }, path.to_path_buf())
        };
        let told = |asked: &[(Requested, PathBuf)]| -> Vec<Requested> {
            asked.iter().map(|(track, _)| track.clone()).collect()
        };
        let replied = |request, reply| Heard::Replied { request, reply };

        let endpoint = local(true).await;
        let address = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting(endpoint, invite.clone());
        assert_eq!(host.heard().await, Heard::Opened(Ok(invite)));
        let mut ada = visiting(&address, SECRET, "Ada").await;
        let peer = host.asked("Ada").await;
        host.send(Command::Answer {
            peer,
            accepted: true,
        });
        assert_eq!(ada.heard().await, Heard::Joined(Ok(entered())));
        let fetched = |request, index, fetched| Heard::Fetched {
            peer,
            request,
            index,
            fetched,
        };
        let fetch = |request, index, to: &Path| Command::Fetch {
            peer,
            request,
            index,
            to: to.to_path_buf(),
        };
        let reply = |request, reply| Command::Reply {
            peer,
            request,
            reply,
        };

        // A guest its host does not let asks for nothing: its own link
        // says so.
        let single = vec![asked(&one, "One", one_bytes.len())];
        let request = |request, list: Option<&str>, tracks: &[(Requested, PathBuf)]| Command::Request {
            request,
            list: list.map(str::to_owned),
            tracks: tracks.to_vec(),
        };
        ada.send(request(1, None, &single));
        assert_eq!(ada.heard().await, replied(1, Reply::Denied));

        host.send(Command::Let {
            peer,
            requests: true,
        });
        assert_eq!(ada.heard().await, Heard::Lets(true));
        ada.send(request(2, None, &single));
        let requested = Heard::Requested {
            peer,
            request: 2,
            list: None,
            tracks: told(&single),
        };
        assert_eq!(host.heard().await, requested);

        // Nothing is fetched of what the host did not take.
        let to = folder.path().join("fetched/one");
        host.send(fetch(2, 0, &to));
        assert_eq!(host.heard().await, fetched(2, 0, Err(FETCH_UNASKED.to_owned())));
        assert!(!to.exists());

        // Taken, its file is fetched: every byte of it, where the host
        // said it goes.
        host.send(reply(2, Reply::Accepted));
        assert_eq!(ada.heard().await, replied(2, Reply::Accepted));
        host.send(fetch(2, 0, &to));
        assert_eq!(ada.heard().await, Heard::Fetching { request: 2, index: 0 });
        assert_eq!(host.heard().await, fetched(2, 0, Ok(())));
        assert_eq!(std::fs::read(&to).unwrap(), one_bytes);
        host.send(reply(2, Reply::Queued));
        assert_eq!(ada.heard().await, replied(2, Reply::Queued));

        // A playlist is asked for whole and fetched a file at a time. One
        // that is no longer the file it was told as is not sent.
        let list = vec![
            asked(&one, "One", one_bytes.len()),
            asked(&two, "Two", two_bytes.len()),
        ];
        ada.send(request(3, Some("Mix"), &list));
        let requested = Heard::Requested {
            peer,
            request: 3,
            list: Some("Mix".to_owned()),
            tracks: told(&list),
        };
        assert_eq!(host.heard().await, requested);
        host.send(reply(3, Reply::Accepted));
        assert_eq!(ada.heard().await, replied(3, Reply::Accepted));
        std::fs::write(&one, b"another file").unwrap();
        let gone = folder.path().join("fetched/gone");
        host.send(fetch(3, 0, &gone));
        assert_eq!(host.heard().await, fetched(3, 0, Err(FETCH_GONE.to_owned())));
        assert!(!gone.exists());
        let second = folder.path().join("fetched/second");
        host.send(fetch(3, 1, &second));
        assert_eq!(ada.heard().await, Heard::Fetching { request: 3, index: 1 });
        assert_eq!(host.heard().await, fetched(3, 1, Ok(())));
        assert_eq!(std::fs::read(&second).unwrap(), two_bytes);

        // Done with, a request has no more files to fetch.
        host.send(reply(3, Reply::Failed));
        assert_eq!(ada.heard().await, replied(3, Reply::Failed));
        host.send(fetch(3, 1, &folder.path().join("fetched/late")));
        assert_eq!(host.heard().await, fetched(3, 1, Err(FETCH_UNASKED.to_owned())));

        // No longer let, a guest asks for nothing more.
        host.send(Command::Let {
            peer,
            requests: false,
        });
        assert_eq!(ada.heard().await, Heard::Lets(false));
        ada.send(request(4, None, &single));
        assert_eq!(ada.heard().await, replied(4, Reply::Denied));
    }

    #[test]
    fn secrets_are_the_same_only_byte_for_byte() {
        let mut other = SECRET;
        assert!(same(&SECRET, &other));
        other[SECRET_LENGTH - 1] ^= 1;
        assert!(!same(&SECRET, &other));
    }

    /// The song the test's files are told to be.
    fn song(title: &str) -> TrackIdentity {
        TrackIdentity {
            isrc: Some("USRC17607839".to_owned()),
            title: title.to_owned(),
            artist: Some("Someone".to_owned()),
            duration_ms: Some(215_000),
            ..TrackIdentity::default()
        }
    }

    /// The file at `path` as a library that read it just now has it.
    fn mine(path: &Path) -> Mine {
        let metadata = std::fs::metadata(path).unwrap();
        Mine {
            path: path.to_path_buf(),
            size: metadata.len(),
            modified_ns: crate::library::modified_ns(&metadata),
        }
    }

    /// A room that plays the file `one`, told to be the song "One", with
    /// Ada in it: who was told the song and offered the file, which this
    /// gives, and has not said yet whether she has it.
    async fn room_that_names(one: &Path, arrived: PathBuf) -> (Side, Side, EndpointAddr, Arriving) {
        let clock = Clock::default();
        hears(&clock, one, true);
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting_by(endpoint, invite.clone(), clock);
        assert_eq!(host.heard().await, Heard::Opened(Ok(invite)));
        host.send(Command::Name(vec![(one.to_path_buf(), song("One"))]));
        host.send(Command::Carry {
            playing: Some(one.to_path_buf()),
            next: None,
        });
        assert!(matches!(host.heard().await, Heard::Carrying { sent: true, .. }));
        let mut ada = visiting_with(&address, SECRET, "Ada", arrived).await;
        let peer = host.asked("Ada").await;
        host.send(Command::Answer {
            peer,
            accepted: true,
        });
        assert_eq!(ada.heard().await, Heard::Joined(Ok(entered())));
        // The song is told before its file is offered.
        let (mut named, mut offered) = (false, None);
        while offered.is_none() {
            match ada.heard().await {
                Heard::Named { track: 1, song: told } => {
                    assert_eq!(told, song("One"));
                    named = true;
                }
                Heard::Offered { track: 1, source, next: false } => {
                    assert!(named, "the file was offered before its song was told");
                    offered = Some(source);
                }
                Heard::Timed(_) => {}
                other => panic!("not what a guest is told: {other:?}"),
            }
        }
        (host, ada, address, offered.unwrap())
    }

    /// What `side` hears next that is not where the track is.
    async fn heard_of_files(side: &mut Side) -> Heard {
        loop {
            match side.heard().await {
                Heard::Timed(_) => {}
                heard => break heard,
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_that_has_the_song_is_sent_no_byte_of_it_until_it_wants_the_file_after_all() {
        let folder = tempfile::tempdir().unwrap();
        let (one, one_bytes) = file(folder.path(), "one.flac", 700_001);
        // Ada's own file of the song is not the host's, byte for byte.
        let (own, own_bytes) = file(folder.path(), "ada-own.flac", 650_000);
        let arrived = folder.path().join("arrived");
        let (mut host, mut ada, address, source) = room_that_names(&one, arrived).await;

        // She has it: her own file is what she plays, and nothing of the
        // host's comes, however long she listens.
        ada.send(Command::Own {
            track: 1,
            mine: Some(mine(&own)),
        });
        let Heard::Owned { track: 1, source: Some(played) } = heard_of_files(&mut ada).await else {
            panic!("her own file is not played");
        };
        assert!(played.was_here() && played.is_whole());
        assert_eq!(played.path(), own);
        let heard = timeout(Duration::from_millis(1500), heard_of_files(&mut ada)).await;
        assert!(heard.is_err(), "something came of a file she has: {heard:?}");
        assert_eq!(source.gap(0), Some((0, 700_001)));

        // Another guest, in the same room at the same time, has it not,
        // and is sent it as ever.
        let theirs = folder.path().join("bo");
        let mut bo = visiting_with(&address, SECRET, "Bo", theirs).await;
        let peer = host.asked("Bo").await;
        host.send(Command::Answer {
            peer,
            accepted: true,
        });
        assert_eq!(bo.heard().await, Heard::Joined(Ok(entered_as(peer))));
        let mut sent = None;
        loop {
            match heard_of_files(&mut bo).await {
                Heard::Named { track: 1, .. } => bo.send(Command::Own { track: 1, mine: None }),
                Heard::Offered { track: 1, source, .. } => sent = Some(source),
                Heard::Owned { track: 1, source: None } => {}
                Heard::Received { track: 1, whole } => {
                    assert!(whole);
                    break;
                }
                other => panic!("not what a guest is told: {other:?}"),
            }
        }
        assert_eq!(std::fs::read(sent.unwrap().path()).unwrap(), one_bytes);
        // Which was nothing to Ada.
        assert_eq!(source.gap(0), Some((0, 700_001)));

        // Her own file fails her in the middle of the track: she wants
        // the host's, and is sent all of it, late as it is.
        ada.send(Command::Own { track: 1, mine: None });
        assert_eq!(heard_of_files(&mut ada).await, Heard::Owned { track: 1, source: None });
        let received = Heard::Received { track: 1, whole: true };
        assert_eq!(heard_of_files(&mut ada).await, received);
        assert_eq!(std::fs::read(source.path()).unwrap(), one_bytes);
        // And her own file is as it was: it is hers, not the room's.
        assert_eq!(std::fs::read(&own).unwrap(), own_bytes);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_whose_own_file_is_gone_or_changed_since_its_library_read_it_takes_the_hosts() {
        for change in ["gone", "longer", "written again", "none said"] {
            let folder = tempfile::tempdir().unwrap();
            let (one, one_bytes) = file(folder.path(), "one.flac", 300_001);
            let (own, _) = file(folder.path(), "ada-own.flac", 250_000);
            let arrived = folder.path().join("arrived");
            let (_host, mut ada, _, source) = room_that_names(&one, arrived).await;

            // As her library read it, a while ago.
            let mut read = mine(&own);
            match change {
                "gone" => std::fs::remove_file(&own).unwrap(),
                "longer" => std::fs::write(&own, vec![7; 250_001]).unwrap(),
                // As long as it was, and written since.
                "written again" => read.modified_ns -= 1_000_000_000,
                // Its player says nothing: the file comes by itself.
                _ => {}
            }
            if change != "none said" {
                ada.send(Command::Own {
                    track: 1,
                    mine: Some(read),
                });
            }
            let owned = Heard::Owned { track: 1, source: None };
            assert_eq!(heard_of_files(&mut ada).await, owned, "{change}");
            let received = Heard::Received { track: 1, whole: true };
            assert_eq!(heard_of_files(&mut ada).await, received, "{change}");
            assert_eq!(std::fs::read(source.path()).unwrap(), one_bytes, "{change}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_from_before_own_copies_is_told_no_song_and_sent_the_file_as_ever() {
        let folder = tempfile::tempdir().unwrap();
        let (one, one_bytes) = file(folder.path(), "one.flac", 100_000);
        let arrived = folder.path().join("arrived");
        let (mut host, _ada, address, _) = room_that_names(&one, arrived).await;
        host.send(Command::Tell(programme("One")));

        // A player of 0.1.14, by what it says: it asks with sound, and
        // says nothing of own copies.
        let old = local(false).await;
        let connection = old.connect(address, ALPN).await.unwrap();
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        let ask = format!(
            r#"{{"is":"ask","secret":"{}","name":"Old","sound":1}}"#,
            crate::hex(&SECRET)
        );
        let mut written = u32::try_from(ask.len()).unwrap().to_be_bytes().to_vec();
        written.extend_from_slice(ask.as_bytes());
        send.write_all(&written).await.unwrap();
        let peer = host.asked("Old").await;
        host.send(Command::Answer {
            peer,
            accepted: true,
        });

        // Its file comes unasked, whole, on a stream of its own; and no
        // frame it is sent tells a song, up to the file's sum.
        let (frames, file) = tokio::join!(
            async {
                let mut kinds = Vec::new();
                loop {
                    let frame = read(&mut recv, wire::MOST_FRAME).await.unwrap();
                    let said: serde_json::Value = serde_json::from_slice(&frame).unwrap();
                    let kind = said["is"].as_str().unwrap().to_owned();
                    // It reads no people that are not all names.
                    if kind == "told" {
                        assert_eq!(said["people"], serde_json::json!(["Ada"]));
                        assert_eq!(said["playing"]["title"], "One");
                    }
                    let done = kind == "sum";
                    kinds.push(kind);
                    if done {
                        break kinds;
                    }
                }
            },
            async {
                let mut stream = connection.accept_uni().await.unwrap();
                let mut head = [0; wire::STREAM_HEAD];
                stream.read_exact(&mut head).await.unwrap();
                assert_eq!(wire::read_stream_head(head), (1, 0));
                let mut bytes = vec![0; 100_000];
                let mut got = 0;
                while got < bytes.len() {
                    let mut head = [0; wire::RECORD_HEAD];
                    stream.read_exact(&mut head).await.unwrap();
                    let (offset, length) = wire::read_record(head, 100_000).unwrap();
                    let offset = usize::try_from(offset).unwrap();
                    stream.read_exact(&mut bytes[offset..offset + length]).await.unwrap();
                    got += length;
                }
                bytes
            }
        );
        assert!(frames.contains(&"told".to_owned()), "{frames:?}");
        assert!(frames.contains(&"offer".to_owned()), "{frames:?}");
        assert!(!frames.contains(&"named".to_owned()), "{frames:?}");
        assert_eq!(file, one_bytes);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_from_before_members_had_numbers_is_heard_as_ever() {
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let mut ada = visiting(&address, SECRET, "Ada").await;

        // A player of 0.1.17, by what it says.
        let connection = endpoint.accept().await.unwrap().await.unwrap();
        let (mut send, mut recv) = connection.accept_bi().await.unwrap();
        let ask = read(&mut recv, MOST_ASK).await.unwrap();
        assert!(matches!(Frame::read(&ask), Some(Frame::Ask { plays: true, .. })));
        for said in [
            r#"{"is":"accepted","host":"Studio","sound":1,"keeping":true}"#,
            r#"{"is":"told","playing":{"title":"One","artist":"Someone","album":"Songs","year":1997},"people":["Ada"]}"#,
        ] {
            let mut written = u32::try_from(said.len()).unwrap().to_be_bytes().to_vec();
            written.extend_from_slice(said.as_bytes());
            send.write_all(&written).await.unwrap();
        }
        let joined = Entered {
            me: None,
            reacts: false,
            standing: Standing::default(),
            ..entered_plainly()
        };
        assert_eq!(ada.heard().await, Heard::Joined(Ok(joined)));
        let told = Programme {
            play: None,
            people: vec![Member::unnumbered("Ada")],
            ..programme("One")
        };
        assert_eq!(ada.heard().await, Heard::Told(told));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_knows_how_loud_a_file_is_before_it_is_offered_and_when_more_is_known() {
        let folder = tempfile::tempdir().unwrap();
        let (one, _) = file(folder.path(), "one.flac", 9_000);
        let (two, _) = file(folder.path(), "two.flac", 9_000);
        let (host, mut ada) = room_with_ada(Clock::default(), folder.path().join("ada")).await;
        let gains = |gain| Gains {
            track: Some(Gain { gain, peak: Some(-20) }),
            album: None,
        };
        // Only what is of the files it is offered, and once; of one that
        // is measured later, then.
        let known = |known: &[(&PathBuf, i32)]| {
            let known = known.iter().map(|&(path, gain)| (path.clone(), gains(gain)));
            Command::Gains(known.collect())
        };
        host.send(known(&[(&one, -700), (&folder.path().join("other"), -100)]));
        let carry = || Command::Carry {
            playing: Some(one.clone()),
            next: Some(two.clone()),
        };
        host.send(carry());
        host.send(carry());
        host.send(known(&[(&one, -700), (&two, -300)]));
        host.send(known(&[(&one, -700), (&two, -300)]));
        host.send(Command::Keeping(false));
        let (mut told, mut offered, mut keeping) = (Vec::new(), Vec::new(), true);
        while keeping || told.len() < 2 || offered.len() < 2 {
            match ada.heard().await {
                Heard::Gains { track, gains: heard } => {
                    assert!(track == 2 || offered.is_empty());
                    told.push((track, heard));
                }
                Heard::Offered { track, .. } => offered.push(track),
                Heard::Keeping(now) => keeping = now,
                Heard::Timed(_) | Heard::Received { .. } => {}
                other => panic!("not what a guest is told: {other:?}"),
            }
        }
        assert_eq!((told, offered), (vec![(1, gains(-700)), (2, gains(-300))], vec![1, 2]));
    }

    /// What `peer` of the test's room made of a play.
    fn reacted(peer: u64, name: &str, reactions: Reactions) -> Reacted {
        Reacted {
            member: Member {
                id: Some(peer),
                name: name.to_owned(),
            },
            reactions,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_guest_makes_of_a_play_reaches_its_host_and_everybodys_every_guest() {
        let folder = tempfile::tempdir().unwrap();
        let (mut host, mut ada) = room_with_ada(Clock::default(), folder.path().join("ada")).await;
        let fire = Reactions::default().toggled(Reaction::Fire);

        ada.send(Command::React { play: 7, reactions: fire });
        // Who it is from is the connection's word.
        assert_eq!(host.heard().await, Heard::Reacted { peer: 1, play: 7, reactions: fire });
        let by = vec![reacted(1, "Ada", fire)];
        host.send(Command::Reacted { play: 7, by: by.clone() });
        assert_eq!(ada.heard().await, Heard::Reactions { play: 7, by: by.clone() });
        // Another play's do not say this one's again.
        host.send(Command::Reacted { play: 8, by: Vec::new() });
        assert_eq!(ada.heard().await, Heard::Reactions { play: 8, by: Vec::new() });

        // However fast she goes on, the host hears no more than it takes at
        // once and then a few, the last of them her last word.
        let love = fire.toggled(Reaction::Love);
        for _ in 0..50 {
            ada.send(Command::React { play: 7, reactions: Reactions::default() });
            ada.send(Command::React { play: 7, reactions: fire });
        }
        ada.send(Command::React { play: 7, reactions: love });
        let mut heard = 0;
        loop {
            heard += 1;
            match host.heard().await {
                Heard::Reacted { peer: 1, play: 7, reactions } if reactions == love => break,
                Heard::Reacted { peer: 1, play: 7, .. } => {}
                other => panic!("not a reaction: {other:?}"),
            }
        }
        assert!(heard <= REACTS_AT_ONCE + 6, "{heard}");

        // Nor is she told more than that, whatever the whole room says:
        // the last word there is, and what else she is told beside it.
        for _ in 0..200 {
            host.send(Command::Reacted { play: 9, by: Vec::new() });
            host.send(Command::Reacted { play: 9, by: by.clone() });
        }
        host.send(Command::Keeping(false));
        host.send(Command::Reacted { play: 9, by: vec![reacted(1, "Ada", love)] });
        let (mut told, mut keeping) = (0, false);
        loop {
            told += 1;
            match ada.heard().await {
                Heard::Reactions { play: 9, by } if by == [reacted(1, "Ada", love)] => break,
                Heard::Reactions { play: 9, .. } => {}
                Heard::Keeping(false) => keeping = true,
                other => panic!("not a reaction: {other:?}"),
            }
        }
        assert!(keeping);
        assert!(told <= RELAYED_AT_ONCE + 8, "{told}");

        // So with the votes: every other change is told her, and of those
        // the last.
        let counted = |has| Programme {
            votes: Some(Tally { has, needs: 9 }),
            ..programme("Two")
        };
        for has in (0..9).cycle().take(200) {
            host.send(Command::Tell(counted(has)));
        }
        let renamed = Programme {
            people: Vec::new(),
            ..counted(3)
        };
        host.send(Command::Tell(renamed.clone()));
        let last = Programme {
            votes: Some(Tally { has: 7, needs: 9 }),
            ..renamed.clone()
        };
        host.send(Command::Tell(last.clone()));
        let (mut told, mut others) = (0, 0);
        loop {
            told += 1;
            match ada.heard().await {
                Heard::Told(programme) if programme == last => break,
                Heard::Told(programme) if programme == renamed => others += 1,
                Heard::Told(programme) => assert_eq!(programme.playing, renamed.playing),
                other => panic!("not what plays: {other:?}"),
            }
        }
        assert!(others <= 1 && told <= RELAYED_AT_ONCE + 8, "{told}");

        // However the votes change, a reaction is told in its turn.
        for has in (0..9).cycle().take(200) {
            host.send(Command::Tell(counted(has)));
        }
        host.send(Command::Reacted { play: 9, by: by.clone() });
        for has in (0..9).cycle().take(150) {
            host.send(Command::Tell(counted(has)));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        host.send(Command::Tell(last.clone()));
        let mut reacted_first = false;
        loop {
            match ada.heard().await {
                Heard::Reactions { play: 9, .. } => reacted_first = true,
                Heard::Told(programme) if programme == last => break,
                Heard::Told(_) => {}
                other => panic!("not of what plays: {other:?}"),
            }
        }
        assert!(reacted_first);

        // So with a vote, which waits behind none of her reactions.
        for skip in [true, false].into_iter().cycle().take(40) {
            ada.send(Command::React { play: 7, reactions: love });
            ada.send(Command::Vote { play: 7, skip });
        }
        ada.send(Command::Vote { play: 8, skip: true });
        let mut heard = 0;
        loop {
            heard += 1;
            match host.heard().await {
                Heard::Voted { peer: 1, play: 8, skip } => {
                    assert!(skip);
                    break;
                }
                Heard::Voted { peer: 1, play: 7, .. } | Heard::Reacted { peer: 1, .. } => {}
                other => panic!("not her word: {other:?}"),
            }
        }
        assert!(heard <= REACTS_AT_ONCE + 6, "{heard}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_from_before_reactions_is_told_none_and_one_let_in_later_those_there_are() {
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting(endpoint, invite.clone());
        assert_eq!(host.heard().await, Heard::Opened(Ok(invite)));
        host.send(Command::Tell(programme("One")));
        let like = Reactions::default().toggled(Reaction::Like);
        let by = |play| vec![reacted(play, "Studio", like)];
        // Of more plays than are kept, the first are told no more.
        let last = MOST_PLAYS as u64 + 3;
        for play in 1..=last {
            host.send(Command::Reacted { play, by: by(play) });
        }

        // A player of 0.1.17, by what it says.
        let old = local(false).await;
        let connection = old.connect(address.clone(), ALPN).await.unwrap();
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        let ask = format!(
            r#"{{"is":"ask","secret":"{}","name":"Old","sound":1,"own":1}}"#,
            crate::hex(&SECRET)
        );
        let mut written = u32::try_from(ask.len()).unwrap().to_be_bytes().to_vec();
        written.extend_from_slice(ask.as_bytes());
        send.write_all(&written).await.unwrap();
        let peer = host.asked("Old").await;
        host.send(Command::Answer { peer, accepted: true });

        let mut ada = visiting(&address, SECRET, "Ada").await;
        let peer = host.asked("Ada").await;
        host.send(Command::Answer { peer, accepted: true });
        assert_eq!(ada.heard().await, Heard::Joined(Ok(entered_as(peer))));
        // What plays comes first: a reaction is to something she was told.
        assert_eq!(ada.heard().await, Heard::Told(programme("One")));
        for play in last - MOST_PLAYS as u64 + 1..=last {
            assert_eq!(ada.heard().await, Heard::Reactions { play, by: by(play) });
        }

        let mut kinds = Vec::new();
        loop {
            let frame = read(&mut recv, wire::MOST_FRAME).await.unwrap();
            let said: serde_json::Value = serde_json::from_slice(&frame).unwrap();
            if said["playing"]["title"] == "End" {
                break;
            }
            // It is in by now, and was told of the play that was reacted to.
            if said["is"] == "told" && !kinds.contains(&"told".to_owned()) {
                host.send(Command::Tell(programme("End")));
            }
            kinds.push(said["is"].as_str().unwrap().to_owned());
        }
        assert!(!kinds.contains(&"reactions".to_owned()), "{kinds:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_learns_of_a_guests_library_only_by_the_tracks_it_offers_and_of_few_at_once() {
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let folder = tempfile::tempdir().unwrap();
        let (own, _) = file(folder.path(), "ada-own.flac", 1_000);
        let room = folder.path().join("room");
        let mut ada = visiting_with(&address, SECRET, "Ada", room).await;

        // A host that is no player, and names what it likes.
        let connection = endpoint.accept().await.unwrap().await.unwrap();
        let (mut send, mut recv) = connection.accept_bi().await.unwrap();
        let ask = read(&mut recv, MOST_ASK).await.unwrap();
        assert!(matches!(Frame::read(&ask), Some(Frame::Ask { own: true, .. })));
        let accepted = Frame::Accepted {
            host: "Studio".to_owned(),
            sound: true,
            keeping: true,
            me: Some(1),
            reacts: true,
            friends: true,
            roster: None,
        };
        send.write_all(&accepted.written()).await.unwrap();
        assert_eq!(ada.heard().await, Heard::Joined(Ok(entered_plainly())));

        let named = |track: u32| Frame::Named {
            track,
            song: song(&format!("Song {track}")),
        };
        let offer = |track: u32| Frame::Offer {
            track,
            size: 1,
            next: true,
        };
        // A song with no file offered behind it, and one whose file is
        // another's: neither is a song to look for.
        send.write_all(&named(50).written()).await.unwrap();
        send.write_all(&Frame::Told(programme("One")).written()).await.unwrap();
        send.write_all(&named(51).written()).await.unwrap();
        send.write_all(&offer(52).written()).await.unwrap();
        // And a list of songs, each with a file offered as a room would.
        for track in 1..=40 {
            send.write_all(&named(track).written()).await.unwrap();
            send.write_all(&offer(track).written()).await.unwrap();
        }
        send.write_all(&Frame::Told(programme("End")).written()).await.unwrap();

        let (mut looked, mut offered) = (Vec::new(), 0);
        loop {
            match ada.heard().await {
                Heard::Named { track, .. } => looked.push(track),
                Heard::Offered { .. } => offered += 1,
                Heard::Told(told) if told == programme("End") => break,
                Heard::Told(_) => {}
                other => panic!("not what a guest is told: {other:?}"),
            }
        }
        // Every file is taken; only the first few songs are looked for.
        assert_eq!(offered, 41);
        assert_eq!(looked, (1..=NAMED_AT_ONCE).collect::<Vec<_>>());

        // Whatever its player says of a track that was not looked for, or
        // of one that is not offered, it plays no file of its own for it
        // and says nothing of it to the host.
        for track in [NAMED_AT_ONCE + 1, 52, 900] {
            ada.send(Command::Own {
                track,
                mine: Some(mine(&own)),
            });
            assert_eq!(ada.heard().await, Heard::Owned { track, source: None });
        }
        // Of one that was, the host is told that much: it has the song.
        ada.send(Command::Own {
            track: 2,
            mine: Some(mine(&own)),
        });
        assert!(matches!(ada.heard().await, Heard::Owned { track: 2, source: Some(_) }));
        let mut owns = Vec::new();
        let listening = async {
            loop {
                let frame = read(&mut recv, MOST_ASK).await.unwrap();
                match Frame::read(&frame) {
                    Some(Frame::Own { track }) => owns.push(track),
                    Some(Frame::Ping { .. } | Frame::Want { .. }) => {}
                    other => panic!("not what a guest says: {other:?}"),
                }
            }
        };
        let _ = timeout(Duration::from_millis(800), listening).await;
        assert_eq!(owns, [2]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_holds_nothing_of_a_track_it_plays_its_own_copy_of_and_it_makes_way_for_none() {
        let endpoint = local(true).await;
        let address = endpoint.addr();
        let folder = tempfile::tempdir().unwrap();
        let (own, _) = file(folder.path(), "ada-own.flac", 1_000);
        let room = folder.path().join("room");
        let mut ada = visiting_with(&address, SECRET, "Ada", room.clone()).await;

        // A host that is no player: it lets Ada in, and offers a file,
        // then as many songs as she looks for at once, a file with each.
        let connection = endpoint.accept().await.unwrap().await.unwrap();
        let (mut send, mut recv) = connection.accept_bi().await.unwrap();
        let ask = read(&mut recv, MOST_ASK).await.unwrap();
        assert!(matches!(Frame::read(&ask), Some(Frame::Ask { own: true, .. })));
        let accepted = Frame::Accepted {
            host: "Studio".to_owned(),
            sound: true,
            keeping: true,
            me: Some(1),
            reacts: true,
            friends: true,
            roster: None,
        };
        send.write_all(&accepted.written()).await.unwrap();
        assert_eq!(ada.heard().await, Heard::Joined(Ok(entered_plainly())));
        let offer = |track: u32| Frame::Offer {
            track,
            size: 1,
            next: false,
        };
        send.write_all(&offer(1).written()).await.unwrap();
        for track in 2..=1 + NAMED_AT_ONCE {
            let song = song(&format!("Song {track}"));
            send.write_all(&Frame::Named { track, song }.written()).await.unwrap();
            send.write_all(&offer(track).written()).await.unwrap();
        }

        // She has every one of the songs, and plays her own file of each:
        // the room's file of it is closed to what would write it.
        let (mut offered, mut owned) = (HashMap::new(), 0);
        while owned < NAMED_AT_ONCE {
            match ada.heard().await {
                Heard::Offered { track: 1, .. } | Heard::Named { .. } => {}
                Heard::Offered { track, source, .. } => {
                    offered.insert(track, source);
                    let mine = Some(mine(&own));
                    ada.send(Command::Own { track, mine });
                }
                Heard::Owned { track, source: Some(hers) } => {
                    assert_eq!(hers.path(), own);
                    let closed = offered[&track].write(0, &[7]).unwrap_err();
                    assert_eq!(closed.kind(), io::ErrorKind::BrokenPipe);
                    owned += 1;
                }
                other => panic!("not what a guest is told: {other:?}"),
            }
        }

        // With the first file, as many as a room has at once: none makes
        // way, as the ones she plays of her own are no files she holds.
        let most = u32::try_from(MOST_FILES).unwrap();
        for track in 101..100 + most {
            send.write_all(&offer(track).written()).await.unwrap();
        }
        for _ in 101..100 + most {
            let heard = ada.heard().await;
            assert!(matches!(heard, Heard::Offered { .. }), "{heard:?}");
        }
        // One more, and the first file does: none she plays of her own.
        send.write_all(&offer(100 + most).written()).await.unwrap();
        assert_eq!(ada.heard().await, Heard::Withdrawn(1));
        assert!(matches!(ada.heard().await, Heard::Offered { .. }));
        let files = MOST_FILES + usize::try_from(NAMED_AT_ONCE).unwrap();
        assert_eq!(std::fs::read_dir(&room).unwrap().count(), files);
    }

    #[test]
    fn a_guest_lets_go_the_first_track_it_plays_of_its_own_past_as_many_as_a_room_has_files() {
        let folder = tempfile::tempdir().unwrap();
        let most = u32::try_from(MOST_FILES).unwrap();
        let taking = |track: u32, whose| Taking {
            source: Arriving::create(folder.path().join(track.to_string()), 1).unwrap(),
            stream: 0,
            coming: false,
            asked: Instant::now(),
            hash: None,
            checking: false,
            whose,
        };
        // The host's file that arrived first, then as many of her own as
        // a room has files: none is let go.
        let arrived: VecDeque<u32> = (0..=most).collect();
        let mut tracks: HashMap<u32, Taking> = HashMap::from([(0, taking(0, Whose::Hosts))]);
        tracks.extend((1..=most).map(|track| (track, taking(track, Whose::Own))));
        assert_eq!(own_past_most(&tracks, &arrived, [None, None]), None);

        // One more is the host's file played of her own after all: the
        // first of her own goes, unless it plays or follows.
        tracks.get_mut(&0).unwrap().whose = Whose::Own;
        assert_eq!(own_past_most(&tracks, &arrived, [None, None]), Some(0));
        assert_eq!(own_past_most(&tracks, &arrived, [Some(1), Some(0)]), Some(2));
    }

    #[test]
    fn so_many_are_let_at_once_and_one_more_as_time_passes() {
        let start = Instant::now();
        let every = Duration::from_secs(20);
        let mut naming = Pace::new(3, every, start);
        let mut take = |now| naming.take(now).is_none();
        assert!((0..3).all(|_| take(start)));
        assert!(!take(start));
        assert!(!take(start + every - Duration::from_millis(1)));
        // One more, and no more than that.
        assert!(take(start + every));
        assert!(!take(start + every));
        // However long nothing was named, no more than at first.
        let later = start + every * 1000;
        assert!((0..3).all(|_| take(later)));
        assert!(!take(later));
    }

    /// Two players who are in one room: its host and its guest.
    async fn room_of(host_book: &Book, guest_book: &Book) -> (Side, Side, Standing) {
        let endpoint = local(true).await;
        let host_addr = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting_as(endpoint, invite.clone(), Clock::default(), host_book.clone());
        assert_eq!(host.heard().await, Heard::Opened(Ok(invite)));
        let folder = (std::env::temp_dir(), true);
        let mut guest = visiting_by(&host_addr, SECRET, "Ada", folder, guest_book.clone()).await;
        let (peer, asked) = match host.heard().await {
            Heard::Asked { peer, standing, .. } => (peer, standing),
            other => panic!("nobody asked: {other:?}"),
        };
        assert_eq!(peer, 1);
        host.send(Command::Answer { peer, accepted: true });
        let joined = match guest.heard().await {
            Heard::Joined(Ok(entered)) => entered.standing,
            other => panic!("not let in: {other:?}"),
        };
        // Either knows the other, or neither does.
        assert_eq!(asked.friend.is_some(), joined.friend.is_some());
        (host, guest, asked)
    }

    /// What the side is told next of how it and `peer` stand.
    async fn stands(side: &mut Side, with: u64) -> (Standing, Option<News>) {
        match side.heard().await {
            Heard::Trust { peer, standing, news } if peer == with => (standing, news),
            other => panic!("not of trust: {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_who_trust_each_other_in_a_room_are_known_in_the_next_before_its_host_is_asked() {
        let folder = tempfile::tempdir().unwrap();
        let (sam, ada) = (test_book(folder.path().join("sam")), test_book(folder.path().join("ada")));
        let trust = |peer, word| Command::Trust { peer, word };
        {
            let (mut host, mut guest, asked) = room_of(&sam, &ada).await;
            assert_eq!(asked, Standing { knows: true, ..Standing::default() });

            guest.send(trust(HOST_PEER, Word::Trust));
            let (at_guest, news) = stands(&mut guest, HOST_PEER).await;
            assert!(at_guest.waiting && news.is_none(), "{at_guest:?} {news:?}");
            let (at_host, news) = stands(&mut host, 1).await;
            assert!(at_host.wished && at_host.friend.is_none(), "{at_host:?}");
            assert_eq!(news, Some(News::Wished));
            // One yes makes no friends.
            assert!(sam.friends().is_empty() && ada.friends().is_empty());

            host.send(trust(1, Word::Trust));
            for (side, with) in [(&mut host, 1), (&mut guest, HOST_PEER)] {
                let friend = loop {
                    if let (Standing { friend: Some(friend), .. }, news) = stands(side, with).await {
                        break (friend, news);
                    }
                };
                assert_eq!(friend.1, Some(News::Trusted(friend.0)));
            }
            guest.send(Command::Leave);
        }
        assert_eq!(sam.friends()[0].name, "Ada");
        assert_eq!(ada.friends()[0].name, "Studio");

        // The other hosts now, whoever it was that asked before.
        let (mut host, mut guest, asked) = room_of(&ada, &sam).await;
        assert_eq!(asked.friend.map(|friend| friend.id()), Some(ada.friends()[0].id));

        // One who is let go of in the list first is told in the room too.
        ada.forget(ada.friends()[0].id);
        host.send(trust(1, Word::End));
        assert_eq!(stands(&mut host, 1).await.0.friend, None);
        let (at_guest, news) = stands(&mut guest, HOST_PEER).await;
        assert_eq!((at_guest.friend, sam.friends().len()), (None, 0));
        assert!(matches!(news, Some(News::Ended(_))), "{news:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_friend_let_go_of_as_it_is_let_in_is_told_to_be_none() {
        let folder = tempfile::tempdir().unwrap();
        let (sam, ada) = (test_book(folder.path().join("sam")), test_book(folder.path().join("ada")));
        let line = local(true).await;
        let guest = local(false).await;
        let (at_host, at_guest) = tokio::join!(
            async { line.accept().await.unwrap().await.unwrap() },
            async { guest.connect(line.addr(), ALPN).await.unwrap() },
        );
        let meet = || {
            let host = trust::meeting(&sam, &at_host, line.id(), Role::Host, &SECRET, "Ada");
            let guest = trust::meeting(&ada, &at_guest, guest.id(), Role::Guest, &SECRET, "");
            (host.unwrap(), guest.unwrap())
        };
        let (host, guest) = meet();
        let (mut host, mut guest) = (host.let_in("Ada"), guest.let_in("Studio"));
        let wish = host.say(Word::Trust).letters;
        let _ = guest.hear(&wish[0]);
        for letter in guest.say(Word::Trust).letters {
            for answer in host.hear(&letter).letters {
                let _ = guest.hear(&answer);
            }
        }
        let friend = sam.friends()[0].id;

        // Told to be a friend as it asked, and none by when it is in.
        let (mut host, mut guest) = meet();
        let known = host.greeted(&guest.greeting()).unwrap();
        for proof in guest.hear(&known).letters {
            let _ = host.hear(&proof);
        }
        let told = host.standing();
        assert_eq!(told.friend.map(|proven| proven.id()), Some(friend));
        sam.forget(friend);
        let mut trusting = Trusting::new(Some(host.let_in("Ada")), told);
        let came = trusting.say(Word::End).unwrap();
        assert_eq!(came.letters, ["gone"]);
        assert_eq!(came.told.map(|(standing, _)| standing.friend), Some(None));
    }

    /// Asks a host to be let in as a player does, and then says what it
    /// likes: its connection, and the stream it speaks on.
    async fn outsider(
        host: &EndpointAddr,
        greets: impl FnOnce(&Connection, EndpointId) -> String,
    ) -> (Endpoint, Connection, SendStream, RecvStream) {
        let endpoint = local(false).await;
        let connection = endpoint.connect(host.clone(), ALPN).await.unwrap();
        let (mut send, recv) = connection.open_bi().await.unwrap();
        let ask = Frame::Ask {
            secret: SECRET,
            name: "Ada".to_owned(),
            sound: true,
            own: false,
            plays: true,
            reacts: true,
            votes: true,
            friends: Some(Sealed(greets(&connection, endpoint.id()))),
            hands: false,
            back: false,
            pass: None,
        };
        send.write_all(&ask.written()).await.unwrap();
        (endpoint, connection, send, recv)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn who_waits_to_be_let_in_says_little_and_none_of_it_makes_a_friend() {
        let folder = tempfile::tempdir().unwrap();
        let endpoint = local(true).await;
        let addr = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let book = test_book(folder.path().join("sam"));
        let mut host = hosting_as(endpoint, invite, Clock::default(), book.clone());
        let _ = host.heard().await;

        let (_endpoint, connection, mut send, _recv) = outsider(&addr, |_, _| "5e".repeat(1024)).await;
        let peer = host.asked("Ada").await;
        let says = |letter: &str| Frame::Friend(Sealed(letter.to_owned())).written();
        // It wishes, says no and shows what is no proof, over and over.
        for letter in ["wish", "no", "gone", "proof 00", "known 00 00", "card a b c"].iter().cycle().take(20) {
            if send.write_all(&says(letter)).await.is_err() {
                break;
            }
        }
        assert_eq!(host.heard().await, Heard::Left(peer));
        assert_eq!(closed_for(&connection).await, Some(TOO_MUCH));
        assert!(book.friends().is_empty());

        // One that sends more in one frame than anyone is read no further,
        // and may be let in or not all the same.
        let (_endpoint, _connection, mut send, mut recv) = outsider(&addr, |_, _| String::new()).await;
        let peer = host.asked("Ada").await;
        send.write_all(&says(&"5".repeat(MOST_ASK))).await.unwrap();
        host.send(Command::Answer { peer, accepted: true });
        let answer = read(&mut recv, wire::MOST_FRAME).await.unwrap();
        assert!(matches!(Frame::read(&answer), Some(Frame::Accepted { friends: true, .. })));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_friend_that_proves_it_late_is_asked_about_and_then_known() {
        let folder = tempfile::tempdir().unwrap();
        let (sam, ada) = (test_book(folder.path().join("sam")), test_book(folder.path().join("ada")));
        {
            let (host, guest, _) = room_of(&sam, &ada).await;
            host.send(Command::Trust { peer: 1, word: Word::Trust });
            guest.send(Command::Trust { peer: HOST_PEER, word: Word::Trust });
            let both = async {
                while sam.friends().is_empty() || ada.friends().is_empty() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            };
            timeout(Duration::from_secs(10), both).await.unwrap();
        }
        let endpoint = local(true).await;
        let addr = endpoint.addr();
        let invite = Invite {
            host: *endpoint.id().as_bytes(),
            secret: SECRET,
        };
        let mut host = hosting_as(endpoint, invite, Clock::default(), sam.clone());
        let _ = host.heard().await;
        let mut meeting = None;
        let (_endpoint, _connection, mut send, mut recv) = outsider(&addr, |connection, me| {
            let met = trust::meeting(&ada, connection, me, Role::Guest, &SECRET, "").unwrap();
            meeting.insert(met).greeting()
        })
        .await;
        let known = read(&mut recv, wire::MOST_FRAME).await.unwrap();
        let Some(Frame::Friend(known)) = Frame::read(&known) else {
            panic!("a friend is not answered");
        };
        // It says nothing for longer than a host waits.
        let peer = match host.heard().await {
            Heard::Asked { peer, standing, .. } => {
                assert_eq!(standing.friend, None);
                peer
            }
            other => panic!("nobody asked: {other:?}"),
        };
        let proof = meeting.unwrap().hear(&known.0).letters;
        send.write_all(&trust::written(proof)).await.unwrap();
        let (standing, _) = stands(&mut host, peer).await;
        assert_eq!(standing.friend.map(|friend| friend.id()), Some(sam.friends()[0].id));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_guest_says_of_trust_reaches_a_host_that_was_slow_to_read() {
        let folder = tempfile::tempdir().unwrap();
        let endpoint = local(true).await;
        let addr = endpoint.addr();
        let hosting = tokio::spawn(async move {
            let connection = endpoint.accept().await.unwrap().await.unwrap();
            let (send, mut recv) = connection.accept_bi().await.unwrap();
            let _ = read(&mut recv, MOST_ASK).await;
            (endpoint, connection, send, recv)
        });
        let book = test_book(folder.path().join("ada"));
        let to = (folder.path().join("arrived"), true);
        let mut ada = visiting_by(&addr, SECRET, "Ada", to, book).await;
        let (_endpoint, _connection, mut send, mut recv) = hosting.await.unwrap();
        let accepted = Frame::Accepted {
            host: "Studio".to_owned(),
            sound: true,
            keeping: true,
            me: Some(1),
            reacts: true,
            friends: true,
            roster: None,
        };
        send.write_all(&accepted.written()).await.unwrap();
        assert!(matches!(ada.heard().await, Heard::Joined(Ok(_))));
        // More than is kept for a host that reads nothing.
        for play in 0..6_000 {
            ada.send(Command::Vote { play, skip: true });
        }
        ada.send(Command::Trust { peer: HOST_PEER, word: Word::Trust });
        assert!(stands(&mut ada, HOST_PEER).await.0.waiting);
        let letter = async {
            let mut votes = 0;
            loop {
                let frame = read(&mut recv, MOST_ASK).await.expect("still connected");
                match Frame::read(&frame) {
                    Some(Frame::Friend(letter)) => return (letter.0, votes),
                    Some(Frame::Vote { .. }) => votes += 1,
                    _ => {}
                }
            }
        };
        let (letter, votes) = timeout(Duration::from_secs(20), letter).await.unwrap();
        assert_eq!(letter, "wish");
        assert!(votes < 6_000, "none was kept back: {votes}");
    }
}
