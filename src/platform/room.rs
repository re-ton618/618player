//! A room, as the rest of the app sees it: the invite its host sends, which
//! lets whoever has it ask to be let in; what the app asks of the room's
//! link ([`Command`]) and what the link tells it ([`Event`]). The link
//! ([`link`]) carries the room between players, and runs only while this
//! player hosts a room, asks to be let into one or is in one.
//!
//! A room has sound: its host sends the file of what plays, and of what
//! follows, to each guest ([`Command::Carry`]), which plays it as it
//! arrives ([`Heard::Offered`]) where the host says the track is
//! ([`Heard::Timed`]). A host tells its guest no name and no place for a
//! file, only its length and its hash; where it is put is the guest's own
//! word ([`Command::Join`]).
//!
//! A guest its host lets ([`Command::Let`]) asks for tracks of its own to
//! be queued in the room ([`Command::Request`]): a track, or a playlist.
//! It tells what they are called and how long their files are; a file is
//! sent only once the host took the request ([`Command::Reply`]) and
//! fetches it ([`Command::Fetch`]), one file at a time, and where it is put
//! is the host's own word.

mod link;
mod wire;

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

use crate::audio::{Arriving, Clock, Timeline};

/// What a written invite starts with: the room's mark, then the version of
/// how one is written. An invite of another version is not read.
const PREFIX: &str = "618room1-";
/// The bytes of a player's key, by which the link finds it.
const KEY_LENGTH: usize = 32;
/// The bytes of an invite's secret: 256 bits, more than can be guessed.
const SECRET_LENGTH: usize = 32;
/// How long the app waits, as it goes, for those in its room to be told.
const LEAVE_PATIENCE: Duration = Duration::from_secs(2);
/// A cover as a room shows it: a JPEG of a square this many pixels a side,
/// and no more bytes of it than this. One that comes in is no larger than
/// [`wire::MOST_COVER_SIDE`] a side.
pub(crate) const COVER_SIDE: u32 = 256;
pub(crate) const MOST_COVER: usize = 64 * 1024;
/// The bytes of a file's hash (SHA-256).
const HASH_LENGTH: usize = 32;
/// The bytes of a track's file a room sends, at most: a host offers no
/// larger one's bytes, and a guest takes none of one that says it is.
pub(crate) const MOST_TRACK: u64 = 256 * 1024 * 1024;
/// The bytes a guest holds of all the files a room sent it, at most: for
/// the next one, those that arrived first make way. Half as many on a
/// phone, which has less room for them.
#[cfg(not(target_os = "android"))]
pub(crate) const MOST_ARRIVED: u64 = 4 * 1024 * 1024 * 1024;
#[cfg(target_os = "android")]
pub(crate) const MOST_ARRIVED: u64 = 2 * 1024 * 1024 * 1024;
/// The tracks of a playlist a guest asks its host to queue, at most; and
/// the requests a guest has with its host at once.
pub(crate) const MOST_LISTED: usize = 500;
pub(crate) const MOST_REQUESTS: usize = 8;

/// Tells the system's log what the link did or what kept it from it:
/// stderr on a computer, the log on a phone, which drops stderr. What is
/// said twice in a row is said once. No invite's secret is ever said.
fn note(said: impl fmt::Display) {
    static LAST: Mutex<String> = Mutex::new(String::new());

    let said = said.to_string();
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if *last != said {
        super::report_error(&format!("Room: {said}"));
        *last = said;
    }
}

/// The invite to a room: the key of its host's player, and a secret of the
/// system's randomness that only who was sent the invite can show.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Invite {
    host: [u8; KEY_LENGTH],
    secret: [u8; SECRET_LENGTH],
}

impl Invite {
    /// The invite that was `written`, as [`fmt::Display`] writes one: the
    /// case of its letters and the spaces a message put around or in it do
    /// not matter. None for anything else, and for a key that is no
    /// player's.
    pub(crate) fn read(written: &str) -> Option<Self> {
        let written: String = written.chars().filter(|c| !c.is_whitespace()).collect();
        let mark = written.get(..PREFIX.len())?;
        if !mark.eq_ignore_ascii_case(PREFIX) {
            return None;
        }
        let digits = written.get(PREFIX.len()..)?;
        if digits.len() != 2 * (KEY_LENGTH + SECRET_LENGTH) || !digits.is_ascii() {
            return None;
        }
        let (host, secret) = digits.split_at(2 * KEY_LENGTH);
        let host = unhex(host)?;
        link::is_key(&host).then_some(Self {
            host,
            secret: unhex(secret)?,
        })
    }
}

impl fmt::Display for Invite {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{PREFIX}{}{}", hex(&self.host), hex(&self.secret))
    }
}

/// The secret stays out of what is logged.
impl fmt::Debug for Invite {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Invite(..)")
    }
}

/// A track as a room tells it: what it is called, and the tags that tell
/// it from another. Its cover is shown apart ([`Command::Show`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Song {
    pub(crate) title: String,
    /// Empty when the track does not say.
    pub(crate) artist: String,
    /// Empty when the track does not say.
    pub(crate) album: String,
    pub(crate) year: Option<u32>,
}

/// What a room's host tells its guests: what plays there, and who listens.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Programme {
    pub(crate) playing: Option<Song>,
    /// What each guest is called, the first let in first.
    pub(crate) people: Vec<String>,
}

/// A track of its own a guest asks its host to queue: what it is called,
/// and the bytes of its file, which is sent only once the host fetches it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Requested {
    pub(crate) song: Song,
    pub(crate) size: u64,
}

/// A host's word on what a guest asked it to queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reply {
    /// Turned down, or given up: nothing more of it is fetched.
    Denied,
    /// Taken: its files are fetched, one after another.
    Accepted,
    /// All of it is in the host's queue.
    Queued,
    /// Not all of it could be queued.
    Failed,
}

/// What the app asks of the link. `session` names the room opened or
/// joined: every [`Event`] of it carries the same, so that what a room
/// left behind is told apart from the next one's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    /// Opens a room of this player's, which its guests know as `name`, and
    /// may keep what plays in when `keeping`. Its invite comes back as
    /// [`Heard::Opened`].
    Open {
        session: u64,
        name: String,
        keeping: bool,
    },
    /// Shows the invite to its host, as `name`, and waits to be let in:
    /// what came of it comes back as [`Heard::Joined`]. The files the room
    /// sends are put in `folder`, which is this player's to make and to
    /// empty.
    Join {
        session: u64,
        invite: Invite,
        name: String,
        folder: PathBuf,
    },
    /// The host's word on who asked: let in, or turned away.
    Answer { peer: u64, accepted: bool },
    /// Puts a guest out of this player's room.
    Remove(u64),
    /// What plays in this player's room now and who is in it, for its
    /// guests: those in it and those let in later.
    Tell(Programme),
    /// The cover of what plays in this player's room now, a JPEG no larger
    /// than a room shows one ([`COVER_SIDE`], [`MOST_COVER`]), or that it
    /// has none: for its guests, those in it and those let in later. The
    /// cover of a track is shown once the track is told.
    Show(Option<Vec<u8>>),
    /// The files of what plays in this player's room now and of what
    /// follows it, for its guests to hear: sent to those in it and those
    /// let in later, the one that plays first. Where the track is comes
    /// from what the engine tells is heard.
    Carry {
        playing: Option<PathBuf>,
        next: Option<PathBuf>,
    },
    /// Whether this player's guests may keep what plays, from now on.
    Keeping(bool),
    /// Whether the guest `peer` of this player's room may ask for tracks of
    /// its own to be queued, from now on.
    Let { peer: u64, requests: bool },
    /// Asks the host of the room this player is in to queue tracks of its
    /// own: one, or `list`, the playlist they make up, each with where its
    /// file is. `request` names it in what follows: the host's word comes
    /// back as [`Heard::Replied`]. A file is sent once the host fetches it.
    Request {
        request: u32,
        list: Option<String>,
        tracks: Vec<(Requested, PathBuf)>,
    },
    /// The host's word on what its guest `peer` asked for as `request`.
    /// But for [`Reply::Accepted`] it is the last word: the request is
    /// done with, and what was being fetched of it is fetched no more.
    Reply { peer: u64, request: u32, reply: Reply },
    /// Fetches the file of track `index` of a request this player took
    /// from its guest into `to`, where no file is yet: what came of it
    /// comes back as [`Heard::Fetched`]. A guest is asked for one file at
    /// a time.
    Fetch {
        peer: u64,
        request: u32,
        index: u32,
        to: PathBuf,
    },
    /// Closes this player's room, or leaves the one it asks or is in.
    Leave,
}

/// What the link tells of the room `session` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Event {
    pub(crate) session: u64,
    pub(crate) heard: Heard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Heard {
    /// This player's room is open and can be reached: its invite. Or why
    /// it is not.
    Opened(Result<Invite, String>),
    /// The host let this player in. Or why this player is not in.
    Joined(Result<Entered, String>),
    /// To the host: `peer` showed the room's invite and asks to be let in;
    /// whether its player plays a room's sound.
    Asked { peer: u64, name: String, sound: bool },
    /// To the host: the file of what plays now is this long, and whether
    /// its guests are sent it (one longer than [`MOST_TRACK`] is not).
    Carrying { size: u64, sent: bool },
    /// To the host: someone asking, or a guest, is gone.
    Left(u64),
    /// To a guest: what plays in the room now, and who is in it.
    Told(Programme),
    /// To a guest: the cover of what plays in the room now, or that what
    /// plays has none: a JPEG as a room shows one ([`COVER_SIDE`],
    /// [`MOST_COVER`]), written here from the pixels of the one the host
    /// sent, none of whose own bytes are passed on.
    Shown(Option<Vec<u8>>),
    /// To a guest: the host has the file of a track for it, the one that
    /// plays or, `next`, the one that follows, and here is what arrives
    /// of it. `track` names it in what follows.
    Offered {
        track: u32,
        source: Arriving,
        next: bool,
    },
    /// To a guest: the file of a track is too long to be sent
    /// ([`MOST_TRACK`]): its bytes.
    Refused { track: u32, size: u64 },
    /// To a guest: every byte of a track's file arrived, and whether they
    /// are the ones the host said it has (their hash).
    Received { track: u32, whole: bool },
    /// To a guest: what arrived of a track's file is gone, as the host
    /// moved on before it was whole, or to make way for another.
    Withdrawn(u32),
    /// To a guest: where what plays in the room is, by this player's own
    /// clock; none when nothing plays.
    Timed(Option<Timing>),
    /// To a guest: the host lets what plays be kept, or no longer does.
    Keeping(bool),
    /// To a guest: the host lets it ask for tracks of its own to be queued,
    /// or no longer does.
    Lets(bool),
    /// To the host: its guest `peer` asks for tracks of its own to be
    /// queued: one, or the playlist `list` names. `request` is the guest's
    /// name for it. No track is longer than a room sends
    /// ([`MOST_TRACK`]), and there are no more than [`MOST_LISTED`].
    Requested {
        peer: u64,
        request: u32,
        list: Option<String>,
        tracks: Vec<Requested>,
    },
    /// To the host: the file of track `index` of a request is where it was
    /// to go, every byte of it and the ones its guest said it has; or why
    /// it is not.
    Fetched {
        peer: u64,
        request: u32,
        index: u32,
        fetched: Result<(), String>,
    },
    /// To a guest: the host's word on what it asked for as `request`.
    Replied { request: u32, reply: Reply },
    /// To a guest: the host fetches the file of track `index` of its
    /// request.
    Fetching { request: u32, index: u32 },
    /// To a guest: it is no longer in the room, and why.
    Ended(String),
}

/// What a guest that was let in knows of the room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entered {
    /// What the host is called.
    pub(crate) host: String,
    /// The host's player sends the room's sound: one from before rooms had
    /// it only tells what plays.
    pub(crate) sound: bool,
    /// The host lets what plays be kept.
    pub(crate) keeping: bool,
}

#[cfg(test)]
impl Entered {
    /// Let into a room whose host is called `host`, has sound and lets
    /// what plays be kept.
    pub(crate) fn test(host: &str) -> Self {
        Self {
            host: host.to_owned(),
            sound: true,
            keeping: true,
        }
    }
}

/// Where a track of the room is, by this player's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Timing {
    pub(crate) track: u32,
    pub(crate) timeline: Timeline,
}

/// Whether the link carries a room, and the word that it no longer does.
#[derive(Default)]
struct Carrying {
    is: Mutex<bool>,
    changed: Condvar,
}

impl Carrying {
    fn set(&self, is: bool) {
        *self.is.lock().unwrap_or_else(PoisonError::into_inner) = is;
        self.changed.notify_all();
    }

    /// Waits until the link carries no room, `patience` at most.
    fn wait_until_none(&self, patience: Duration) {
        let is = self.is.lock().unwrap_or_else(PoisonError::into_inner);
        drop(self.changed.wait_timeout_while(is, patience, |is| *is));
    }
}

/// The handle of the link's thread, which ends when this is dropped.
pub(crate) struct Link {
    commands: UnboundedSender<Command>,
    carrying: Arc<Carrying>,
}

impl Link {
    /// Starts the link, which reports through `emit` until it returns
    /// false (nobody listens any more). It waits, and reaches for no
    /// network, until a room is opened or joined. A host tells its guests
    /// where what plays is by what `clock` says is heard.
    pub(crate) fn spawn(clock: Clock, emit: impl FnMut(Event) -> bool + Send + 'static) -> Self {
        let (commands, receiver) = unbounded_channel();
        let carrying = Arc::new(Carrying::default());
        let carried = Arc::clone(&carrying);
        if let Err(error) = std::thread::Builder::new()
            .name("room".to_owned())
            .spawn(move || link::run(receiver, emit, &carried, &clock))
        {
            note(format_args!("the link's thread did not start: {error}"));
        }
        Self { commands, carrying }
    }

    pub(crate) fn send(&self, command: Command) {
        // The link only goes away with the app.
        let _ = self.commands.send(command);
    }

    /// Waits, [`LEAVE_PATIENCE`] at most, until the link carries no room:
    /// for when the app is about to go, having told the link to leave
    /// ([`Command::Leave`]). Those in the room are told at once then, where
    /// a link cut short would leave them to find out by the silence.
    pub(crate) fn wait_until_left(&self) {
        self.carrying.wait_until_none(LEAVE_PATIENCE);
    }
}

/// An invite to no room, of a player there is: what a test pastes.
#[cfg(test)]
pub(crate) fn test_invite() -> Invite {
    Invite {
        host: link::test_key(),
        secret: [0x5e; SECRET_LENGTH],
    }
}

fn hex(bytes: &[u8]) -> String {
    use fmt::Write as _;

    bytes.iter().fold(String::new(), |mut written, byte| {
        let _ = write!(written, "{byte:02x}");
        written
    })
}

/// The `N` bytes `digits` write, two digits a byte; none for anything else.
fn unhex<const N: usize>(digits: &str) -> Option<[u8; N]> {
    unhex_all(digits)?.try_into().ok()
}

/// The bytes `digits` write, two digits a byte; none for anything else.
fn unhex_all(digits: &str) -> Option<Vec<u8>> {
    let (pairs, rest) = digits.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let byte = |[high, low]: &[u8; 2]| {
        let high = char::from(*high).to_digit(16)?;
        let low = char::from(*low).to_digit(16)?;
        u8::try_from(high * 16 + low).ok()
    };
    pairs.iter().map(byte).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invite_is_read_as_it_was_written_whatever_a_message_did_to_it() {
        let invite = test_invite();
        let written = invite.to_string();
        assert_eq!(
            written.len(),
            PREFIX.len() + 2 * (KEY_LENGTH + SECRET_LENGTH)
        );
        assert_eq!(Invite::read(&written), Some(invite.clone()));

        let (first, rest) = written.split_at(40);
        let mangled = format!("  {}\n{} ", first.to_uppercase(), rest);
        assert_eq!(Invite::read(&mangled), Some(invite));
    }

    #[test]
    fn what_is_not_an_invite_is_not_read() {
        let written = test_invite().to_string();
        let digits = &written[PREFIX.len()..];

        assert_eq!(Invite::read(""), None);
        assert_eq!(Invite::read(PREFIX), None);
        // Another version, digits too few or too many, and what is no
        // digit.
        assert_eq!(Invite::read(&format!("618room2-{digits}")), None);
        assert_eq!(Invite::read(&written[..written.len() - 2]), None);
        assert_eq!(Invite::read(&format!("{written}ab")), None);
        assert_eq!(Invite::read(&format!("{PREFIX}+{}", &digits[1..])), None);
        assert_eq!(Invite::read(&format!("{PREFIX}{}é", &digits[2..])), None);
        assert_eq!(Invite::read("é18room1-"), None);
    }

    #[test]
    fn an_invite_keeps_its_secret_out_of_what_is_logged() {
        assert_eq!(format!("{:?}", test_invite()), "Invite(..)");
    }

    /// The whole way, as two players go it: each a link on a thread of its
    /// own, the room found by what its invite writes and nothing else, and
    /// the file of what plays there sent from the one to the other.
    #[test]
    #[ignore = "needs the network: n0's lookup and its relays"]
    fn two_links_meet_over_the_network_by_an_invite_alone() {
        use std::sync::mpsc::{channel, Receiver};
        use std::time::{Duration, Instant};

        use crate::audio::Heard as Clocked;

        fn link(clock: Clock) -> (Link, Receiver<Event>) {
            let (events, hears) = channel();
            (Link::spawn(clock, move |event| events.send(event).is_ok()), hears)
        }
        let heard = |hears: &Receiver<Event>| {
            let event = hears.recv_timeout(Duration::from_secs(60));
            event.expect("told in time").heard
        };

        // What plays: a file of a megabyte and a half that is not all the
        // same, forty seconds in by the host's engine.
        let folder = tempfile::tempdir().unwrap();
        let track = folder.path().join("one.flac");
        let bytes: Vec<u8> = (0..1_500_000_u32).map(|byte| (byte % 251) as u8).collect();
        std::fs::write(&track, &bytes).unwrap();
        let clock = Clock::default();
        clock.set(Some(Clocked {
            path: Some(track.as_path().into()),
            timeline: Timeline {
                position: Duration::from_secs(40),
                at: Instant::now(),
                playing: true,
            },
        }));

        let (host, host_hears) = link(clock);
        host.send(Command::Open {
            session: 1,
            name: "Studio".to_owned(),
            keeping: true,
        });
        let invite = match heard(&host_hears) {
            Heard::Opened(Ok(invite)) => invite,
            other => panic!("the room did not open: {other:?}"),
        };
        let programme = Programme {
            playing: Some(Song {
                title: "One".to_owned(),
                artist: "Someone".to_owned(),
                album: "Songs".to_owned(),
                year: Some(1997),
            }),
            people: vec!["Ada".to_owned()],
        };
        host.send(Command::Tell(programme.clone()));
        host.send(Command::Carry {
            playing: Some(track),
            next: None,
        });
        let carrying = Heard::Carrying {
            size: bytes.len() as u64,
            sent: true,
        };
        assert_eq!(heard(&host_hears), carrying);

        let (guest, guest_hears) = link(Clock::default());
        guest.send(Command::Join {
            session: 5,
            invite: Invite::read(&invite.to_string()).unwrap(),
            name: "Ada".to_owned(),
            folder: folder.path().join("arrived"),
        });
        let peer = match heard(&host_hears) {
            Heard::Asked {
                peer,
                name,
                sound: true,
            } if name == "Ada" => peer,
            other => panic!("Ada did not ask: {other:?}"),
        };
        host.send(Command::Answer {
            peer,
            accepted: true,
        });
        assert_eq!(heard(&guest_hears), Heard::Joined(Ok(Entered::test("Studio"))));

        // Told what plays, offered its file, told where it is, and sent
        // every byte of it: in whatever order the last three come.
        let (mut told, mut source, mut timed, mut received) = (None, None, None, None);
        while received.is_none() || timed.is_none() {
            match heard(&guest_hears) {
                Heard::Told(programme) => told = Some(programme),
                Heard::Offered { track: 1, source: offered, next: false } => source = Some(offered),
                Heard::Timed(Some(timing)) => timed = Some(timing),
                Heard::Received { track: 1, whole } => received = Some(whole),
                Heard::Keeping(true) => {}
                other => panic!("not what a guest is told: {other:?}"),
            }
        }
        assert_eq!(told, Some(programme));
        assert_eq!(received, Some(true));
        let source = source.expect("offered before it was received");
        assert!(source.path().starts_with(folder.path().join("arrived")));
        assert_eq!(std::fs::read(source.path()).unwrap(), bytes);
        // The track is where the host's engine has it, by the guest's clock:
        // within what the way between the two can be off by.
        let timing = timed.unwrap();
        assert_eq!(timing.track, 1);
        let position = timing.timeline.seconds_at(Instant::now());
        assert!(timing.timeline.playing && (40.0..50.0).contains(&position), "{position}");

        host.send(Command::Leave);
        loop {
            match heard(&guest_hears) {
                Heard::Ended(_) => break,
                Heard::Timed(_) => {}
                other => panic!("the room did not end: {other:?}"),
            }
        }
    }

    #[test]
    fn the_app_waits_for_a_room_to_be_left_only_while_there_is_one() {
        use std::time::Instant;

        let carrying = Arc::new(Carrying::default());
        let began = Instant::now();
        carrying.wait_until_none(Duration::from_secs(5));
        assert!(began.elapsed() < Duration::from_secs(1));

        carrying.set(true);
        let carried = Arc::clone(&carrying);
        let left = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            carried.set(false);
        });
        carrying.wait_until_none(Duration::from_secs(5));
        assert!(began.elapsed() < Duration::from_secs(2));
        left.join().unwrap();

        // A room that is not left in time is not waited for.
        carrying.set(true);
        carrying.wait_until_none(Duration::from_millis(20));
        assert!(began.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn bytes_are_written_two_digits_each_and_read_back() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
        assert_eq!(unhex::<4>("000FA5ff"), Some([0x00, 0x0f, 0xa5, 0xff]));
        assert_eq!(unhex::<4>("000fa5"), None);
        assert_eq!(unhex::<2>("00g0"), None);

        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(unhex_all(&hex(&bytes)), Some(bytes));
        assert_eq!(unhex_all(""), Some(Vec::new()));
        assert_eq!(unhex_all("0"), None);
        assert_eq!(unhex_all("0é"), None);
    }
}
