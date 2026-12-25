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
//! A guest that has the song the room plays itself hears its own copy of
//! it, and is sent no file ([`own`](self#a-guests-own-copies)).
//!
//! A guest its host lets ([`Command::Let`]) asks for tracks of its own to
//! be queued in the room ([`Command::Request`]): a track, or a playlist.
//! It tells what they are called and how long their files are; a file is
//! sent only once the host took the request ([`Command::Reply`]) and
//! fetches it ([`Command::Fetch`]), one file at a time, and where it is put
//! is the host's own word.
//!
//! A guest that is a trusted friend of its host is known again as it asks
//! to be let in, and the host as it lets it in ([`Standing`]); and the users
//! of the two may tell each other in the room that they would like to be
//! ([`Command::Trust`]). What that takes is not the link's ([`friends`]).
//!
//! # A guest's own copies
//!
//! A host tells the link what song each file it carries is
//! ([`Command::Name`]), and the link tells that to the guests whose
//! players said they play their own copies ([`Command::Join`]), with the
//! file's offer and nothing of the file itself ([`Heard::Named`]). Such a
//! guest answers each ([`Command::Own`]): it has the song, in a file that
//! is still as its library read it, and plays that; or it wants the
//! host's file, which it may say at any time later as well, in the middle
//! of the track too ([`Heard::Owned`]). A guest's word that it has a song
//! keeps the host from sending that guest that file, and does nothing
//! else. Between a host and a guest one of which is from before this,
//! nothing of it is said, and every file is sent.

pub(crate) mod friends;
mod link;
mod reactions;
pub(crate) mod succession;
mod wire;

pub(super) use link::Pace;
use friends::{Book, News, PutOut, Standing, Word};
pub(crate) use reactions::{Reacted, Reaction, Reactions, MOST_PLAYS, MOST_REACTED};

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

use crate::audio::{Arriving, Clock, Timeline};
use crate::hex;
use crate::library::{Gains, TrackIdentity};

/// What a written invite starts with: the room's mark, then the version of
/// how one is written. An invite of another version is not read.
const PREFIX: &str = "618room1-";
/// The bytes of a player's key, by which the link finds it.
pub(crate) const KEY_LENGTH: usize = 32;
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
    /// Whether it is to a room of the player with this key.
    pub(crate) fn is_to(&self, key: &[u8; KEY_LENGTH]) -> bool {
        self.host == *key
    }

    /// The first invite there is in `text`, which may be a message with
    /// anything else in it, and may have broken it over lines.
    pub(crate) fn find(text: &str) -> Option<Self> {
        let starts = text.char_indices().map(|(at, _)| at).filter(|&at| {
            text.get(at..at + PREFIX.len()).is_some_and(|mark| mark.eq_ignore_ascii_case(PREFIX))
        });
        let length = 2 * (KEY_LENGTH + SECRET_LENGTH);
        starts.into_iter().find_map(|at| {
            let rest = &text[at + PREFIX.len()..];
            let mut digits = rest.char_indices().filter(|(_, c)| !c.is_whitespace());
            let mut written = PREFIX.to_owned();
            let mut end = 0;
            for (at, digit) in digits.by_ref().take(length) {
                written.push(digit);
                end = at + digit.len_utf8();
            }
            // One with more to it is none.
            let more = rest[end..].chars().next().is_some_and(char::is_alphanumeric);
            Self::read(&written).filter(|_| !more)
        })
    }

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

/// Someone in a room. A name is what its player says and may be another's
/// too: who is who is told by the number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Member {
    /// The room's number for them, which nobody else in it gets, not after
    /// they left either, and which they keep whoever hosts: a guest's is given
    /// as it is let in, from 1 on, and who opened the room has
    /// [`Self::FIRST`]. None by a host from before its members had one.
    pub(crate) id: Option<u64>,
    pub(crate) name: String,
}

impl Member {
    /// The number of who opened the room, its host until another is.
    pub(crate) const FIRST: u64 = 0;
}

#[cfg(test)]
impl Member {
    /// One a host from before members had a number tells of.
    pub(crate) fn unnumbered(name: &str) -> Self {
        Self {
            id: None,
            name: name.to_owned(),
        }
    }
}

/// What a guest's app and link call its host where they call a host's guests
/// by their connections: no connection to a host is ever called so.
pub(crate) const HOST_PEER: u64 = 0;

/// What a room's host tells its guests: what plays there, and who listens.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Programme {
    pub(crate) playing: Option<Song>,
    /// The number of this time that plays, among all the times a track
    /// plays in the room: another each time, of the same file too, so that
    /// what a guest says of it is never taken to be of the next. None while
    /// nothing plays, or what does was stopped and only shows, and by a host
    /// from before plays had one.
    pub(crate) play: Option<u64>,
    /// The guest that asked for what plays, as it was called then: it may
    /// have left since. None for what the host queued itself.
    pub(crate) by: Option<Member>,
    /// The guests, the first let in first.
    pub(crate) people: Vec<Member>,
    /// How many of them want what plays skipped; none while nobody can
    /// vote on it, and by a host from before votes.
    pub(crate) votes: Option<Tally>,
}

/// The votes to skip what plays: how many there are, and how many it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tally {
    pub(crate) has: u32,
    pub(crate) needs: u32,
}

/// What the next host of a room takes over, as its host tells the guests
/// while there is one: it cannot when it is gone.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Estate {
    /// The songs the host has queued, [`MOST_DUE`] at most: what plays when
    /// anything does, and then what follows.
    pub(crate) songs: Vec<Due>,
    pub(crate) playing: bool,
    /// The number of the last play ([`Programme::play`]).
    pub(crate) play: u64,
    /// What each guest, by its number, may have queued: as the app counts it.
    pub(crate) rights: Vec<(u64, u8)>,
    /// How many votes it takes to skip, as the app counts it. The votes there
    /// are each guest says again itself.
    pub(crate) threshold: u8,
    pub(crate) keeping: bool,
    /// Whom the host put out, for whoever hosts next to know them by.
    pub(crate) out: PutOut,
    /// The highest number any member was given: the link's to say.
    pub(crate) given: u64,
}

/// A song that is queued in a room, and who asked for it when a guest did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Due {
    pub(crate) song: TrackIdentity,
    pub(crate) by: Option<Member>,
}

/// The queued songs a host tells of, at most.
pub(crate) const MOST_DUE: usize = 100;

/// What is known of who hosts a room, while that is a question. Each is told
/// by its number in the room ([`Member::id`]), or as its host's link calls its
/// connection (`peer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hands {
    /// To a guest: nothing is heard of the host, which is waited for.
    Waiting,
    /// To a guest: the host is there, and the room stands still, as too many
    /// others are out of its reach.
    StandsStill,
    /// To a guest: the host is there again, and the room goes on.
    Back,
    /// To a guest: this member is asked whether it hosts.
    Asking(u64),
    /// To a guest: its user is asked whether to host in the lost host's place,
    /// or offered the room by the host; or no longer, which it also hears
    /// after it said yes: that of an offer says that it came to nothing.
    AskMe,
    OfferedMe,
    AskedNoMore,
    OfferedNoMore,
    /// To the host: the guest it offered the room to does not take it; or
    /// is not heard of any more; or would, and too many others could not
    /// follow it.
    NotTaken(u64),
    Vanished(u64),
    NotGiven(u64),
    /// To the host: the guest has the room from here on, once it is there.
    Gave(u64),
    /// To the host: the room stands still, as too many are out of reach; or
    /// goes on. What the host plays itself is no matter of this.
    Paused,
    GoesOn,
}

/// A track of its own a guest asks its host to queue: what it is called,
/// and the bytes of its file, which is sent only once the host fetches it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Requested {
    pub(crate) song: Song,
    pub(crate) size: u64,
    /// What tells its recording, for a host that may have it already.
    pub(crate) recording: Recording,
}

/// What tells the recording a track is of beyond the names it shows, as
/// far as the track says: for whoever is told to see whether it has the
/// same one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Recording {
    pub(crate) isrc: Option<String>,
    /// Its MusicBrainz recording id.
    pub(crate) recording_id: Option<String>,
    pub(crate) duration_ms: Option<u64>,
    /// The artist it is matched by, of a track that shows none: its
    /// album's ([`TrackIdentity::artist`]).
    pub(crate) artist: Option<String>,
}

/// A file of this player's own library that is the song a room plays: as
/// the library read it, by which it is told whether it changed since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mine {
    pub(crate) path: PathBuf,
    pub(crate) size: u64,
    /// When it was last written ([`crate::library::modified_ns`]).
    pub(crate) modified_ns: i64,
}

impl Mine {
    /// The file, to be read where the room's would be; or why it is not:
    /// it is gone, cannot be read, or is no longer the file the library
    /// read, as long and last written when it was then.
    fn open(&self) -> io::Result<Arriving> {
        Arriving::whole_if(self.path.clone(), |metadata| {
            let read = metadata.is_file()
                && self.size > 0
                && metadata.len() == self.size
                && crate::library::modified_ns(metadata) == self.modified_ns;
            match read {
                true => Ok(()),
                false => Err(io::Error::other("it is not the file the library read")),
            }
        })
    }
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
    /// [`Heard::Opened`]. Should another host it later, this player is a
    /// guest there: `folder` and `own` are as for [`Self::Join`].
    Open {
        session: u64,
        name: String,
        keeping: bool,
        folder: PathBuf,
        own: bool,
    },
    /// Shows the invite to its host, as `name`, and waits to be let in:
    /// what came of it comes back as [`Heard::Joined`]. The files the room
    /// sends are put in `folder`, which is this player's to make and to
    /// empty. With `own`, the host is told that this player plays its own
    /// copy of what the room plays when it has one: it is then told what
    /// song each file is ([`Heard::Named`]).
    Join {
        session: u64,
        invite: Invite,
        name: String,
        folder: PathBuf,
        own: bool,
    },
    /// The host's word on who asked: let in, or turned away.
    Answer { peer: u64, accepted: bool },
    /// Puts a guest out of this player's room.
    Remove(u64),
    /// What this player's user says about trusting `peer`: a guest of this
    /// player's room, or [`HOST_PEER`], the host of the one it is in. What
    /// came of it comes back as [`Heard::Trust`].
    Trust { peer: u64, word: Word },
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
    /// What songs the files this player's room carries from now on are,
    /// each by where its file is: told, with the file's offer, to the
    /// guests that may play their own copy of it. A file that is carried
    /// already stays as it was told.
    Name(Vec<(PathBuf, TrackIdentity)>),
    /// This player's word on a track the room it is in named
    /// ([`Heard::Named`]): it has the song in this file of its own (`mine`),
    /// which is played when it is still the file the library read, the
    /// host being told to send nothing of its own; or it has none, or
    /// none that plays any more, and wants the host's file, which then
    /// arrives as any other does, in the middle of the track too. What
    /// came of it comes back as [`Heard::Owned`].
    Own { track: u32, mine: Option<Mine> },
    /// What everybody in this player's room made of the play of this
    /// number, all of it, for the guests whose players know of reactions.
    Reacted { play: u64, by: Vec<Reacted> },
    /// What this player's user makes of the play of this number in the room
    /// it is in, all of it.
    React { play: u64, reactions: Reactions },
    /// As the host: how loud the files are that the link has or is given
    /// next, those of them that is known of.
    Gains(Vec<(PathBuf, Gains)>),
    /// As a guest: whether this player wants the play of this number
    /// skipped.
    Vote { play: u64, skip: bool },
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
    /// Offers the room to this guest, or to nobody any more. What comes of it
    /// comes back as [`Heard::Hands`], and at last as [`Heard::Followed`].
    Offer(Option<u64>),
    /// As a guest: whether its user hosts, being asked or offered the room.
    /// When it comes to that, [`Heard::Hosts`] follows.
    Host(bool),
    /// What the next host takes over, whenever that changes.
    Estate(Estate),
    /// As the host of a room that stands still: opens another in its place,
    /// under a new invite, and takes along the guests who are there. It comes
    /// back as [`Heard::Reopened`].
    Reopen,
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
    /// whether its player plays a room's sound, and has its user vote on
    /// what plays; and whether it proved to be a trusted friend.
    Asked {
        peer: u64,
        name: String,
        sound: bool,
        votes: bool,
        /// It can go to another host, or be one.
        hands: bool,
        standing: Standing,
    },
    /// How this player's user and `peer`'s stand has changed, or there is
    /// news of it: of a guest or one who asks, to the host, and of
    /// [`HOST_PEER`], to a guest.
    Trust {
        peer: u64,
        standing: Standing,
        news: Option<News>,
    },
    /// To the host: `peer` is let in, and is this member of the room.
    LetIn { peer: u64, member: u64 },
    /// To the host: a member of the room is there on another connection than
    /// before: it was out of reach, or followed the room to this player. It
    /// is in, and nobody is asked. What it was told over the one before, and
    /// asked for, is gone with that.
    Returned {
        peer: u64,
        member: u64,
        /// The number it had before: another when this room is in place of
        /// one that stood still.
        was: u64,
        name: String,
        sound: bool,
        votes: bool,
        hands: bool,
        standing: Standing,
    },
    /// What is known of who hosts the room.
    Hands(Hands),
    /// This guest is with its host again, or with another that hosts the room
    /// from here on; or, having hosted it, is a guest from here on.
    Followed(Entered),
    /// To a guest: what the next host takes over.
    Estate(Estate),
    /// To a guest: this player hosts the room from here on, whose invite is
    /// this.
    Hosts(Invite),
    /// To the host: the room that was opened in place of the one that stood
    /// still, or why none was.
    Reopened(Result<Invite, String>),
    /// To the host: the file of what plays now is this long, and whether
    /// its guests are sent it (one longer than [`MOST_TRACK`] is not).
    Carrying { size: u64, sent: bool },
    /// To the host: someone asking, or a guest, is gone.
    Left(u64),
    /// To the host: what its guest `peer` makes of the play of this number,
    /// all of it.
    Reacted {
        peer: u64,
        play: u64,
        reactions: Reactions,
    },
    /// To the host: whether its guest `peer` wants the play of this number
    /// skipped.
    Voted { peer: u64, play: u64, skip: bool },
    /// To a guest: what everybody in the room made of the play of this
    /// number, all of it.
    Reactions { play: u64, by: Vec<Reacted> },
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
    /// To a guest: what follows what plays is this track now, which was
    /// offered before, or nothing any more.
    Follows(Option<u32>),
    /// To a guest: how loud a track is, by the host's word: before it is
    /// offered, and again when its host knows more.
    Gains { track: u32, gains: Gains },
    /// To a guest: what song the track is that is offered next, by the
    /// host's word: nothing of its file comes until this player says
    /// whether it has the song ([`Command::Own`]), or has said nothing
    /// for a moment.
    Named { track: u32, song: TrackIdentity },
    /// To a guest: what came of its word on a named track
    /// ([`Command::Own`]). Its own file of the song, all of it here, which
    /// the host sends nothing of; or none, as it has none or its file is
    /// not the one its library read, and the host's file is wanted.
    Owned { track: u32, source: Option<Arriving> },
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

impl Heard {
    /// Whether it says that the room asked for or joined is not there, or
    /// cannot be come into.
    pub(crate) fn is_gone(&self) -> bool {
        match self {
            Self::Joined(Err(_)) => true,
            Self::Ended(why) => why == link::HOST_CLOSED || why == link::NOBODY_HOSTS,
            _ => false,
        }
    }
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
    /// This player's own number in the room ([`Member::id`]). None by a
    /// host from before its members had one.
    pub(crate) me: Option<u64>,
    /// The host takes reactions to what plays.
    pub(crate) reacts: bool,
    /// Whether the host proved to be a trusted friend.
    pub(crate) standing: Standing,
    /// The host's own number in the room.
    pub(crate) member: u64,
    /// The room can go to another host, as this one's player knows how.
    pub(crate) hands: bool,
    /// The key an invite of this host's is to ([`Invite`]).
    pub(crate) key: [u8; KEY_LENGTH],
}

#[cfg(test)]
impl Entered {
    /// Let as its first guest into a room whose host is called `host`, has
    /// sound and lets what plays be kept.
    pub(crate) fn test(host: &str) -> Self {
        Self {
            host: host.to_owned(),
            sound: true,
            keeping: true,
            me: Some(1),
            reacts: true,
            standing: Standing {
                knows: true,
                ..Standing::default()
            },
            member: Member::FIRST,
            hands: true,
            key: [0; KEY_LENGTH],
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
    /// where what plays is by what `clock` says is heard. It knows trusted
    /// friends by the list in `book`.
    pub(crate) fn spawn(
        clock: Clock,
        book: Book,
        emit: impl FnMut(Event) -> bool + Send + 'static,
    ) -> Self {
        let (commands, receiver) = unbounded_channel();
        let carrying = Arc::new(Carrying::default());
        let carried = Arc::clone(&carrying);
        if let Err(error) = std::thread::Builder::new()
            .name("room".to_owned())
            .spawn(move || link::run(receiver, emit, &carried, &clock, &book))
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

/// The `N` bytes `digits` write, two digits a byte; none for anything else.
pub(super) fn unhex<const N: usize>(digits: &str) -> Option<[u8; N]> {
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
            let nobody = friends::test_book(std::env::temp_dir().join("618player-tests/nobody"));
            (Link::spawn(clock, nobody, move |event| events.send(event).is_ok()), hears)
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
            folder: folder.path().join("host"),
            own: true,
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
            play: Some(1),
            by: None,
            people: vec![Member {
                id: Some(1),
                name: "Ada".to_owned(),
            }],
            votes: Some(Tally { has: 0, needs: 1 }),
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
            own: true,
        });
        let peer = match heard(&host_hears) {
            Heard::Asked {
                peer,
                name,
                sound: true,
                votes: true,
                hands: true,
                standing: _,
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

    /// Two players as they run, each an engine on this computer's output
    /// and a link on a thread of its own, met over the network by an
    /// invite: the guest has the song the host plays, and plays its own
    /// file of it in step with the host; that file is then cut short
    /// under it, and it goes on with the host's, sent late.
    /// `cargo test -- --ignored --nocapture smoke_a_guest_plays_its_own`.
    #[test]
    #[ignore = "needs an audio output, and the network: n0's lookup and its relays"]
    fn smoke_a_guest_plays_its_own_file_in_step_and_the_hosts_when_its_own_breaks_off() {
        use std::sync::mpsc::{channel, Receiver};
        use std::time::{Duration, Instant};

        use crate::audio::{self, Player};
        use crate::library::{modified_ns, TrackIdentity};

        /// Two minutes of a quiet tone of `pitch`, as a WAV file.
        fn wav(path: &std::path::Path, pitch: f64) -> u64 {
            let (rate, frames) = (44_100_u32, 44_100_u32 * 120);
            let samples: Vec<i16> = (0..frames)
                .map(|frame| {
                    let phase = f64::from(frame) * pitch * std::f64::consts::TAU / f64::from(rate);
                    (phase.sin() * 600.0) as i16
                })
                .collect();
            let bytes = audio::test_wav(rate, &samples);
            std::fs::write(path, &bytes).unwrap();
            bytes.len() as u64
        }
        fn link(clock: Clock) -> (Link, Receiver<Event>) {
            let (events, hears) = channel();
            let nobody = friends::test_book(std::env::temp_dir().join("618player-tests/nobody"));
            (Link::spawn(clock, nobody, move |event| events.send(event).is_ok()), hears)
        }
        fn player() -> (Player, Receiver<audio::Event>) {
            let (events, hears) = channel();
            let player = Player::spawn(move |event| events.send(event).is_ok());
            player.send(audio::Command::Volume(0));
            (player, hears)
        }
        let heard = |hears: &Receiver<Event>| {
            let event = hears.recv_timeout(Duration::from_secs(60));
            event.expect("told in time").heard
        };

        let folder = tempfile::tempdir().unwrap();
        let (hosts, own) = (folder.path().join("hosts.wav"), folder.path().join("own.wav"));
        let size = wav(&hosts, 440.0);
        wav(&own, 330.0);
        assert_ne!(std::fs::read(&hosts).unwrap(), std::fs::read(&own).unwrap());
        let song = TrackIdentity {
            title: "One".to_owned(),
            artist: Some("Someone".to_owned()),
            album: Some("Songs".to_owned()),
            duration_ms: Some(120_000),
            ..TrackIdentity::default()
        };

        // The host plays its file, and hosts a room that names it.
        let (host_player, host_plays) = player();
        host_player.send(audio::Command::Load {
            ticket: 1,
            path: hosts.clone(),
            level: 0,
        });
        let started = |event: audio::Event| matches!(event, audio::Event::Started { .. });
        assert!(started(host_plays.recv_timeout(Duration::from_secs(10)).unwrap()));
        let clock = host_player.clock();
        let (host, host_hears) = link(clock.clone());
        host.send(Command::Open {
            session: 1,
            name: "Studio".to_owned(),
            keeping: true,
            folder: folder.path().join("host"),
            own: true,
        });
        let invite = match heard(&host_hears) {
            Heard::Opened(Ok(invite)) => invite,
            other => panic!("the room did not open: {other:?}"),
        };
        host.send(Command::Name(vec![(hosts.clone(), song.clone())]));
        host.send(Command::Carry {
            playing: Some(hosts.clone()),
            next: None,
        });
        assert_eq!(heard(&host_hears), Heard::Carrying { size, sent: true });

        // The guest joins, is told the song, and says it has it.
        let (guest_player, guest_plays) = player();
        let (guest, guest_hears) = link(Clock::default());
        guest.send(Command::Join {
            session: 5,
            invite: Invite::read(&invite.to_string()).unwrap(),
            name: "Ada".to_owned(),
            folder: folder.path().join("arrived"),
            own: true,
        });
        let peer = match heard(&host_hears) {
            Heard::Asked { peer, .. } => peer,
            other => panic!("Ada did not ask: {other:?}"),
        };
        host.send(Command::Answer {
            peer,
            accepted: true,
        });
        let (mut offered, mut played, mut timing) = (None, None, None);
        while played.is_none() || timing.is_none() {
            match heard(&guest_hears) {
                Heard::Named { track: 1, song: told } => {
                    assert_eq!(told, song);
                    let metadata = std::fs::metadata(&own).unwrap();
                    let mine = Mine {
                        path: own.clone(),
                        size: metadata.len(),
                        modified_ns: modified_ns(&metadata),
                    };
                    guest.send(Command::Own {
                        track: 1,
                        mine: Some(mine),
                    });
                }
                Heard::Offered { track: 1, source, .. } => offered = Some(source),
                Heard::Owned { track: 1, source } => played = Some(source.expect("its own file")),
                Heard::Timed(Some(timed)) => timing = Some(timed),
                Heard::Joined(Ok(_)) | Heard::Keeping(_) | Heard::Told(_) | Heard::Shown(_) => {}
                other => panic!("not what a guest is told: {other:?}"),
            }
        }
        let (offered, played) = (offered.unwrap(), played.unwrap());
        assert_eq!(played.path(), own);
        guest_player.send(audio::Command::Stream {
            ticket: 7,
            source: played,
            timeline: timing.unwrap().timeline,
        });

        // How far the guest's engine is from the host's, in milliseconds,
        // by what each says it is at: the guest goes on being told where
        // the host is, as its player follows it.
        let apart = |ticket: u64, since: Instant, wait: Duration| {
            let mut worst = 0.0_f64;
            let mut told = 0;
            while since.elapsed() < wait {
                while let Ok(event) = guest_hears.try_recv() {
                    if let Heard::Timed(Some(timed)) = event.heard {
                        let timeline = timed.timeline;
                        guest_player.send(audio::Command::Follow { ticket, timeline });
                    }
                }
                match guest_plays.recv_timeout(Duration::from_millis(200)) {
                    Ok(audio::Event::Position { ticket: of, position }) if of == ticket => {
                        let hosts = clock.heard().expect("the host plays");
                        let hosts = hosts.timeline.seconds_at(Instant::now());
                        // Settled, some seconds in.
                        if since.elapsed() > wait / 2 {
                            worst = worst.max((position.as_secs_f64() - hosts).abs() * 1000.0);
                            told += 1;
                        }
                    }
                    Ok(audio::Event::Failed { error, .. }) => panic!("it failed: {error}"),
                    _ => {}
                }
            }
            assert!(told > 0, "the guest's engine said nothing of where it is");
            worst
        };
        let own_apart = apart(7, Instant::now(), Duration::from_secs(12));
        eprintln!("its own file: at most {own_apart:.0} ms from where the host says it is");
        // Not a byte of the host's file came meanwhile.
        assert_eq!(offered.gap(0), Some((0, size)));
        assert!(own_apart < 1_000.0, "{own_apart}");

        // Its own file is cut short under it: the engine says so, the
        // host's file is wanted, late, and played where the room is.
        let whole = std::fs::read(&own).unwrap();
        std::fs::write(&own, &whole[..whole.len() / 4]).unwrap();
        let cut = Instant::now();
        loop {
            match guest_plays.recv_timeout(Duration::from_secs(60)).expect("it is said") {
                audio::Event::Failed { ticket: 7, error } => {
                    eprintln!("its own file failed {:?} after it was cut: {error}", cut.elapsed());
                    break;
                }
                audio::Event::Finished { .. } => panic!("it ended as if it were whole"),
                _ => {}
            }
        }
        guest.send(Command::Own { track: 1, mine: None });
        let timeline = clock.heard().expect("the host plays").timeline;
        guest_player.send(audio::Command::Stream {
            ticket: 8,
            source: offered.clone(),
            timeline,
        });
        let wanted = Instant::now();
        loop {
            match heard(&guest_hears) {
                Heard::Received { track: 1, whole } => {
                    assert!(whole);
                    break;
                }
                Heard::Owned { track: 1, source: None } | Heard::Timed(_) => {}
                other => panic!("not what a guest is told: {other:?}"),
            }
        }
        eprintln!("the host's file came whole {:?} after it was wanted", wanted.elapsed());
        assert_eq!(std::fs::read(offered.path()).unwrap(), std::fs::read(&hosts).unwrap());
        let hosts_apart = apart(8, Instant::now(), Duration::from_secs(10));
        eprintln!("the host's file: at most {hosts_apart:.0} ms from where the host says it is");
        assert!(hosts_apart < 1_000.0, "{hosts_apart}");
        host.send(Command::Leave);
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
