//! A room, as the rest of the app sees it: the invite its host sends, which
//! lets whoever has it ask to be let in; what the app asks of the room's
//! link ([`Command`]) and what the link tells it ([`Event`]). The link
//! ([`link`]) carries the room between players, and runs only while this
//! player hosts a room, asks to be let into one or is in one. What it did
//! and what kept it from it is in its log ([`log`]), for a tester to send.

mod link;
mod wire;

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

/// What a written invite starts with: the room's mark, then the version of
/// how one is written. An invite of another version is not read.
const PREFIX: &str = "618room1-";
/// The bytes of a player's key, by which the link finds it.
const KEY_LENGTH: usize = 32;
/// The bytes of an invite's secret: 256 bits, more than can be guessed.
const SECRET_LENGTH: usize = 32;
/// The lines kept of what the link noted: the last of them.
const MOST_NOTES: usize = 200;
/// How long the app waits, as it goes, for those in its room to be told.
const LEAVE_PATIENCE: Duration = Duration::from_secs(2);

/// What the link noted since the app started, the last [`MOST_NOTES`]
/// lines of it: what kept a room from being opened, reached or stayed in.
/// The Room tab copies it for a tester to send: a phone drops stderr, and a
/// windowed app has none on Windows.
static NOTES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// Keeps `said` in the log, under the time it is said (UTC), and tells the
/// system's own log. What is said twice in a row is kept once. No invite's
/// secret is ever said.
fn note(said: impl fmt::Display) {
    let said = said.to_string();
    let mut notes = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
    let again = |last: &String| last.split_once(' ').is_some_and(|(_, last)| last == said);
    if notes.back().is_some_and(again) {
        return;
    }
    super::report_error(&format!("Room: {said}"));
    if notes.len() == MOST_NOTES {
        notes.pop_front();
    }
    let time = chrono::Utc::now().format("%H:%M:%S");
    notes.push_back(format!("{time} {said}"));
}

/// The link's log, as a tester sends it: what runs and where, then a line
/// for each thing noted, the last one last.
pub(crate) fn log() -> String {
    let notes = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut log = format!(
        "618 Player {} on {} {}: the room's log, times in UTC\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    if notes.is_empty() {
        log.push_str("Nothing was noted.\n");
    }
    for line in notes.iter() {
        log.push_str(line);
        log.push('\n');
    }
    log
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
/// it from another. Its cover is not told.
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

/// What the app asks of the link. `session` names the room opened or
/// joined: every [`Event`] of it carries the same, so that what a room
/// left behind is told apart from the next one's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    /// Opens a room of this player's, which its guests know as `name`. Its
    /// invite comes back as [`Heard::Opened`].
    Open { session: u64, name: String },
    /// Shows the invite to its host, as `name`, and waits to be let in:
    /// what came of it comes back as [`Heard::Joined`].
    Join {
        session: u64,
        invite: Invite,
        name: String,
    },
    /// The host's word on who asked: let in, or turned away.
    Answer { peer: u64, accepted: bool },
    /// Puts a guest out of this player's room.
    Remove(u64),
    /// What plays in this player's room now and who is in it, for its
    /// guests: those in it and those let in later.
    Tell(Programme),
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
    /// The host let this player in: what the host is called. Or why this
    /// player is not in.
    Joined(Result<String, String>),
    /// To the host: `peer` showed the room's invite and asks to be let in.
    Asked { peer: u64, name: String },
    /// To the host: someone asking, or a guest, is gone.
    Left(u64),
    /// To a guest: what plays in the room now, and who is in it.
    Told(Programme),
    /// To a guest: it is no longer in the room, and why.
    Ended(String),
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
    /// network, until a room is opened or joined.
    pub(crate) fn spawn(emit: impl FnMut(Event) -> bool + Send + 'static) -> Self {
        let (commands, receiver) = unbounded_channel();
        let carrying = Arc::new(Carrying::default());
        let carried = Arc::clone(&carrying);
        if let Err(error) = std::thread::Builder::new()
            .name("room".to_owned())
            .spawn(move || link::run(receiver, emit, &carried))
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
    let digits = digits.as_bytes();
    if digits.len() != 2 * N {
        return None;
    }
    let mut bytes = [0; N];
    for (byte, [high, low]) in bytes.iter_mut().zip(digits.as_chunks::<2>().0) {
        let high = char::from(*high).to_digit(16)?;
        let low = char::from(*low).to_digit(16)?;
        *byte = u8::try_from(high * 16 + low).ok()?;
    }
    Some(bytes)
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
    /// own, the room found by what its invite writes and nothing else.
    #[test]
    #[ignore = "needs the network: n0's lookup and its relays"]
    fn two_links_meet_over_the_network_by_an_invite_alone() {
        use std::sync::mpsc::{channel, Receiver};
        use std::time::Duration;

        fn link() -> (Link, Receiver<Event>) {
            let (events, hears) = channel();
            (Link::spawn(move |event| events.send(event).is_ok()), hears)
        }
        let heard = |hears: &Receiver<Event>| {
            let event = hears.recv_timeout(Duration::from_secs(60));
            event.expect("told in time").heard
        };

        let (host, host_hears) = link();
        host.send(Command::Open {
            session: 1,
            name: "Studio".to_owned(),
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

        let (guest, guest_hears) = link();
        guest.send(Command::Join {
            session: 5,
            invite: Invite::read(&invite.to_string()).unwrap(),
            name: "Ada".to_owned(),
        });
        let peer = match heard(&host_hears) {
            Heard::Asked { peer, name } if name == "Ada" => peer,
            other => panic!("Ada did not ask: {other:?}"),
        };
        host.send(Command::Answer {
            peer,
            accepted: true,
        });
        assert_eq!(heard(&guest_hears), Heard::Joined(Ok("Studio".to_owned())));
        assert_eq!(heard(&guest_hears), Heard::Told(programme));

        host.send(Command::Leave);
        assert!(matches!(heard(&guest_hears), Heard::Ended(_)));
    }

    #[test]
    fn the_log_tells_what_runs_and_keeps_the_last_of_what_was_noted() {
        for number in 0..MOST_NOTES + 5 {
            note(format_args!("a test's line {number}"));
        }
        note("a test's last line");
        note("a test's last line");
        let log = log();
        let version = env!("CARGO_PKG_VERSION");
        assert!(log.starts_with(&format!("618 Player {version} on ")));
        assert!(log.lines().count() <= MOST_NOTES + 1);
        // The links of the other tests note as this one does: theirs may
        // come between these, never before the first of them is gone.
        assert!(log.contains("a test's last line\n"));
        assert!(!log.contains("a test's line 0\n"));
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
    }
}
