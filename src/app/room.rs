//! A room: one player hosts it, and the friends it lets in see who is in it
//! and hear what plays there, where its host is in it. The host opens the
//! room and sends its invite; whoever has the invite asks to be let in, and
//! is in once the host accepts.
//!
//! A host notices little of its room: it plays its music, and the link
//! sends the file of what plays, and of what follows, to its guests
//! ([`sync`]). A guest's player is taken over by the room: the track the
//! host plays arrives, is heard as soon as enough of it has, and shows in
//! the playback bar as a track of the guest's own would ([`showing`]),
//! under the guest's own volume and equalizer. What a guest's bar does is
//! the guest's alone: pausing stops listening, and playing listens again
//! where the room is by then.
//!
//! What played stays with a guest as a history to look back in, kept from
//! launch to launch. The files themselves are the room's: they go when the
//! guest leaves or the room ends, but for those the guest chose to keep
//! ([`Message::KeepPressed`]), which are copied into the library's first
//! folder under a name made from their own tags ([`kept`]).
//!
//! A host may let a guest have a say in what plays ([`Queueing`]): the
//! guest then asks for a track of its own library, or a playlist of it, to
//! be queued. The host takes or turns down what is asked, or has it taken
//! unasked; what is taken is fetched from the guest a file at a time, put
//! in the host's library beside the tracks it kept, and queued once the
//! library knows it ([`take_in`]): up next, behind what was asked for
//! before it and what the host put up next. A playlist becomes one of the
//! host's.
//!
//! A file is not sent to a player that has the song ([`own`]). A guest
//! whose library holds what the room plays is told what song it is, plays
//! its own file of it where the host is, and takes the host's after all
//! when its own turns out to be gone, changed or unplayable, in the
//! middle of the track too. It is shown by what its own file says, as a
//! file that arrived is, with a word that it is from its library; and
//! there is nothing of it to keep. A host that has what a guest asks it
//! to queue queues its own.
//!
//! The room's link ([`crate::platform::room`]) carries it between players,
//! off the UI thread: an update asks it ([`Command`]) and what it tells
//! comes back ([`Event`]), each room under a session number of its own, so
//! that what an earlier room still tells is passed over.
//!
//! A room goes on when its host does not: another member hosts it then
//! ([`handing`]).
//!
//! Who asked for a track is said wherever the room shows it: the host has
//! it by the queue's entry, which is the same one however the queue is
//! moved about, and tells it with what plays; a guest has it with what
//! played. It stays when who asked leaves, and goes with the room.

mod delay;
mod files;
pub(super) mod getting;
pub(super) mod handing;
mod keeping;
pub(super) mod kept;
mod name;
mod own;
mod played;
mod reacting;
pub(super) mod trusting;
mod voting;

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use nsh_core::prelude::SharedString;

use super::lyrics::Shown;
use super::links::JoinLink;
use super::playback::{Transport, READY_MS};
use super::{Effect, Model, smart};
use crate::audio::{self, Arriving};
use crate::library::received::{About, Received};
use crate::library::{Gains, LibraryCommand, Lyrics, MOST_LINE, MOST_LINES, Track, TrackIdentity};
pub(super) use crate::names::shown as kept;
use crate::platform::room::friends::{FriendId, Proven, PutOut, Word};
use crate::platform::room::{
    Command, Entered, Estate, Event, Heard, Invite, Member, Programme, Reacted, Reaction, Reactions, Reply,
    Requested, Song, Tally, Timing, HOST_PEER, KEY_LENGTH, MOST_LISTED, MOST_PLAYS, MOST_REACTED, MOST_REQUESTS, MOST_TRACK,
};
pub(super) use reacting::Badge;
#[cfg(test)]
pub(super) use reacting::test_badges;
pub(super) use trusting::{Known, Offer, Remark, Trust};
pub(super) use voting::Threshold;

/// The tracks kept of what was played in the rooms this player was in, and
/// the people a room's guests are told of.
const MOST_PLAYED: usize = 200;
const MOST_PEOPLE: usize = 16;
/// The characters kept of what a player calls itself, of a track's name or
/// one of its tags, and of why a room ended.
pub(super) const MOST_NAME: usize = 40;
const MOST_TITLE: usize = 200;
const MOST_SAID: usize = 200;
/// The tracks a guest remembers its host said are too long to be sent: the
/// last of them.
const MOST_REFUSED: usize = 64;
/// The rows a guest has of what it asked its host to queue: for the next,
/// the oldest the host is done with makes way.
const MOST_OWN: usize = 16;
/// The places in a room one friend may take, on as many connections: the one
/// it lost and the one it came back on, while the first is not known to be
/// gone.
const MOST_PLACES: usize = 2;
/// How long a cell that says yes to somebody is where it is before it takes a
/// press.
const SETTLES_AFTER: std::time::Duration = std::time::Duration::from_millis(700);
/// How long that is at most where others keep moving it, and how long after it
/// began it may be again.
const MOST_HELD: std::time::Duration = std::time::Duration::from_millis(1_400);
const HELD_AGAIN: std::time::Duration = std::time::Duration::from_secs(5);
/// How long a guest's row of what it asked for shows the host's last word
/// on it, before the row goes.
const ANSWER_SHOWN: std::time::Duration = std::time::Duration::from_secs(5);
/// The tickets a room's tracks are loaded with start here: far from those
/// of the user's own tracks, so that what the player reports is told
/// apart.
const TICKETS: u64 = 1 << 62;
/// How long the host's word of where a track is counts as late, once this
/// player went on to the track queued behind it by itself: the host says
/// where that one is within moments.
const ADVANCE_PATIENCE: std::time::Duration = std::time::Duration::from_secs(3);
/// A cover read from a room's track: a square this many pixels a side, of
/// no more bytes than this.
pub(super) const COVER_SIDE: u32 = 512;
pub(super) const MOST_COVER: usize = 256 * 1024;

const NOT_AN_INVITE: &str = "That is not a join link or a join code.";
/// What a player that gave no name is called.
const NAMELESS: &str = "Someone";
/// What this player is called where it is the one who asked for a track.
const YOU: &str = "you";
/// What is said of the track that plays in a room.
const NO_SOUND: &str = "This room's host runs an older 618 Player: you see what plays, without \
                        sound.";
const NOT_PLAYABLE: &str = "This track cannot be played here.";
const OWN_MUSIC: &str = "You are listening to your own music.";
const PAUSED_HERE: &str = "Paused here: the room plays on.";
pub(super) const NOTHING_PLAYS: &str = "Nothing is playing.";
const HOST_PAUSED: &str = "The host has paused.";
const WAITING: &str = "Waiting for the room's track to arrive.";
const NOWHERE_TO_KEEP: &str = "Add a folder to your library to keep tracks in.";
const NOWHERE_TO_TAKE: &str = "Add a folder to your library to take tracks in.";
const NOT_QUEUED: &str = "The host could not queue it.";
const NOT_ALL_QUEUED: &str = "The host could not queue all of it.";
const NOTHING_TO_SEND: &str = "None of its tracks can be sent.";
const TOO_MANY: &str = "Too many requests wait for the host.";
/// What a playlist that says no name is called.
const LISTLESS: &str = "Playlist";
/// How far the file of what plays is here, as Song Information says it.
const FILE_ARRIVING: &str = "Arriving";
const FILE_HERE: &str = "Received";
const FILE_OWN: &str = "From your library";
/// The songs a host named whose files this player has not looked for yet,
/// at most: what plays and what follows are two.
const MOST_NAMED: usize = 8;
/// The tracks a guest remembers its host's word on how loud they are, at
/// most: only what plays and what follows is played.
const MOST_LEVELED: usize = 8;
/// How far from where the room is a position the engine tells may be for the
/// track to count as with it, in milliseconds: more than the engine lets it
/// be and what a position takes to be told; and how many in a row that are
/// farther are more than a slip.
const MOST_APART_MS: u64 = 250;
const APART_IN_A_ROW: u8 = 2;
const FILE_WRONG: &str = "Not the file the host said";
const FILE_UNPLAYABLE: &str = "Cannot be played here";
const FILE_REFUSED: &str = "Too large to send";

/// A player in a room that is not this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Person {
    /// What the link calls its connection, while it lasts.
    pub(super) id: u64,
    /// Its number in the room, once it is in.
    member: Option<u64>,
    /// What it calls itself, which the others in the room are told.
    name: String,
    pub(super) trust: Trust,
    /// Its player plays the room's sound: one from before rooms had any
    /// sees what plays, and hears nothing.
    pub(super) sound: bool,
    /// Its player has its user vote on what plays.
    pub(super) votes: bool,
    /// Its player can host the room, or follow it to another host.
    pub(super) hands: bool,
    /// What the host lets it do about the queue.
    pub(super) queueing: Queueing,
}

impl Person {
    /// What it is called on this player's screens.
    pub(super) fn called(&self) -> &str {
        self.trust.called(&self.name)
    }

    /// The friend it proved to be, on the user's list or not.
    fn proven(&self) -> Option<FriendId> {
        self.trust.standing.friend.map(Proven::id)
    }
}

impl Song {
    fn of(track: &Track) -> Self {
        let tag = |tag: &Option<String>| kept(tag.as_deref().unwrap_or_default(), MOST_TITLE);
        Self {
            title: kept(&track.title, MOST_TITLE),
            artist: tag(&track.artist),
            album: tag(&track.album),
            year: track.year,
        }
    }
}

impl Programme {
    /// What another player told, no longer than this one tells.
    fn kept(self) -> Self {
        let song = |song: Song| Song {
            title: kept(&song.title, MOST_TITLE),
            artist: kept(&song.artist, MOST_TITLE),
            album: kept(&song.album, MOST_TITLE),
            year: song.year,
        };
        let member = |member: Member| Member {
            id: member.id,
            name: called(&kept(&member.name, MOST_NAME)),
        };
        Self {
            playing: self.playing.map(song),
            play: self.play,
            by: self.by.map(member),
            votes: self.votes,
            people: self.people.into_iter().take(MOST_PEOPLE).map(member).collect(),
        }
    }
}

/// What the Listen Together tab does, and what the room's link tells.
#[derive(Debug, Clone)]
pub(super) enum Message {
    /// What this player calls itself in a room, as typed.
    Named(String),
    /// A room of this player's is to be opened.
    CreatePressed,
    /// What was pasted has a link to a room or its join code in it, and that
    /// room is to be joined.
    JoinPressed(String),
    /// No room is to be joined after all: why the last was not is read.
    JoinBackPressed,
    /// The room this friend has open, by its word, is to be joined.
    JoinFriend(FriendId, Invite),
    /// The person asking is to be let in.
    AcceptPressed(u64),
    /// The person asking is to be turned away.
    DeclinePressed(u64),
    /// The guest is to be put out of the room.
    RemovePressed(u64),
    /// What was pressed on its way to another row is over, since the people's
    /// rows moved this many times ([`watch_rows`]).
    Settled(u64),
    /// The room is offered to this guest, or to nobody any more.
    OfferPressed(Option<u64>),
    /// The user hosts the room, being asked to, or does not.
    HostAnswered(bool),
    /// Whether they host is not answered now.
    HostPutAway,
    /// The host goes on without those who are out of reach.
    GoOnPressed,
    /// The room of this session began to stand still a while ago.
    StoodStill(u64),
    /// The user says this to a guest, or to the host ([`HOST_PEER`]),
    /// about trusting each other.
    TrustPressed(u64, Word),
    /// This player's room is to be closed, the room it is in left, or the
    /// room it waits for given up. A guest with tracks it did not keep is
    /// asked first ([`Effect::ConfirmRoomLeave`]).
    LeavePressed,
    /// The guest is sure: the room of this session is left, and what was not
    /// kept goes.
    LeaveConfirmed(u64),
    /// What was played in the rooms this player was in is to be forgotten.
    ClearPlayedPressed,
    /// The room's track of this number is to be kept: now when it is here
    /// whole, else once it is.
    KeepPressed(u32),
    /// Every track of the room that can be kept is to be.
    KeepAllPressed,
    /// The room is to be listened to again, by a guest that went on to
    /// music of its own.
    ListenPressed,
    /// Whether the guests of this player's rooms may keep what plays.
    KeepingChosen(bool),
    /// Whether this player, a guest, plays its own copy of what a room
    /// plays when it has one.
    OwnChosen(bool),
    /// What the guest is let do about this player's queue, from now on.
    QueueingChosen(u64, Queueing),
    /// What a guest asked to have queued, the request of this key, is
    /// taken: its tracks are fetched and queued.
    RequestAccepted(u64),
    /// The request of this key is turned down, given up as far as it has
    /// not come, or, having failed, seen: its row goes.
    RequestDismissed(u64),
    /// The file a guest sent of a request's track was put in the library,
    /// at this path; or why it was not.
    RequestFiled {
        session: u64,
        key: u64,
        index: u32,
        filed: Result<PathBuf, String>,
    },
    /// A guest opens what it picks a track of its own from, or a playlist,
    /// to ask the host to queue it.
    PickPressed(Picking),
    /// What the tracks picked from are searched for, as typed.
    PickSearched(String),
    /// What was picked from is closed, with nothing picked.
    PickClosed,
    /// The playlist of this id was picked: the host is asked to queue it.
    /// The app's to take, which knows the playlists
    /// ([`request_playlist`]).
    PlaylistPicked(i64),
    /// What became of what this player asked for as `request` was shown
    /// long enough: its row goes.
    AnswerSeen { session: u64, request: u32 },
    /// This device's output is to be taken for this many milliseconds
    /// later, or sooner, than it was.
    DelayNudged(i32),
    /// The cover of the track of this id was read for the guests of this
    /// player's room: a JPEG as a room shows one, or none.
    CoverRead { track: i64, cover: Option<Vec<u8>> },
    /// What the room's track of this number says of itself was read from
    /// its file; none for a file that tells nothing.
    TrackRead {
        session: u64,
        track: u32,
        read: Option<Box<Received>>,
    },
    /// How many guests it takes to skip what plays in this player's rooms.
    VotesChosen(Threshold),
    /// The play of this number is to be skipped, says this guest, or is
    /// not after all.
    VotePressed { play: u64, skip: bool },
    /// This reaction to the play of this number is added, or taken back.
    ReactPressed { play: u64, reaction: Reaction },
    /// What is had from Mornye of what played ([`getting::update`]).
    Get(getting::Message),
    /// The room's track of this number was copied into the library, or
    /// why it was not.
    TrackKept {
        session: u64,
        track: u32,
        kept: Result<kept::Kept, String>,
    },
    Linked(Event),
}

/// Where this player is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    Outside,
    /// A room of its own is being opened.
    Opening,
    Hosting,
    /// The host of a room is being asked.
    Asking,
    Guest,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Place {
    #[default]
    Outside,
    Opening,
    Hosting {
        invite: Invite,
        /// This player's own number in the room.
        me: u64,
        /// Whom the room goes to, and whether it goes on.
        standing: handing::Standing,
        /// The room was another's, and its queue is not this player's yet.
        taking: Option<handing::Taking>,
        /// How many guests it takes to skip what plays, and whether they may
        /// keep it, in a room that was another's: as that one chose.
        threshold: Option<Threshold>,
        keeping: Option<bool>,
        /// Who showed the invite and waits for the host's word, the first
        /// to ask first.
        asking: Vec<Person>,
        /// Who the host let in, in that order.
        guests: Vec<Person>,
        /// What the link was last given to tell the guests.
        told: Option<Programme>,
        /// The number of what plays among all that played in the room, and
        /// the listen of this player's it is ([`Self::play_of`]).
        play: Option<(u64, u64)>,
        /// The last plays, and what everybody made of them.
        plays: reacting::Plays,
        /// The votes to skip the last of them.
        votes: voting::Votes,
        /// The track whose cover the guests are shown, or will be once
        /// it is read; none while nothing plays.
        covered: Option<i64>,
        /// The files the link was last given to send: of what plays, and
        /// of what follows.
        carried: (Option<PathBuf>, Option<PathBuf>),
        /// The bytes of the file of what plays, when it is too long to be
        /// sent.
        unsent: Option<u64>,
        /// What the guests asked to have queued, the first first, and the
        /// key of the last of them.
        requests: Vec<Asked>,
        last_request: u64,
        /// A file was fetched from a guest: there is a folder to empty.
        fetched: bool,
        /// The queue's entries of what the guests asked for, by their
        /// keys, in the order they were queued in: those still to play.
        upcoming: Vec<u64>,
        /// Who asked for the queue's entries that a guest asked for, by
        /// their keys: those there are at this revision of the queue.
        added: HashMap<u64, Member>,
        added_at: u64,
        /// How loud the link was last told the files are that play and
        /// follow.
        gains: Vec<(PathBuf, Gains)>,
        /// What songs the link was last told the files it sends are.
        named: Vec<(PathBuf, TrackIdentity)>,
        /// What the guests asked to have queued and the library is still
        /// to say what it holds of, the first first: taken once it has.
        sought: Vec<Sought>,
        /// Whom its user turned away or put out, or the host before did: the
        /// user is asked about them, whatever they chose for friends.
        turned_out: PutOut,
    },
    Asking,
    Guest {
        /// What the host calls itself.
        host: String,
        trust: Trust,
        /// The friend whose room this was to be, by its word, and who did
        /// not prove to be its host.
        not_of: Option<FriendId>,
        told: Programme,
        /// The cover the host shows of what plays, as a `data:` URI.
        cover: Option<SharedString>,
        /// The host's number in the room, and the key its invite is to.
        member: u64,
        key: [u8; KEY_LENGTH],
        /// Whether this player's user is asked to host.
        asked: Option<handing::Question>,
        /// What this player takes over when it hosts next, by the host's
        /// last word.
        estate: Option<Estate>,
        /// What this player hears of the room.
        hearing: Hearing,
    },
}

impl Place {
    /// A room of this player's that is open and nobody is in.
    fn hosting(invite: Invite) -> Self {
        Self::Hosting {
            invite,
            me: Member::FIRST,
            standing: handing::Standing::default(),
            taking: None,
            threshold: None,
            keeping: None,
            asking: Vec::new(),
            guests: Vec::new(),
            told: None,
            play: None,
            plays: reacting::Plays::default(),
            votes: voting::Votes::default(),
            covered: None,
            carried: (None, None),
            unsent: None,
            requests: Vec::new(),
            last_request: 0,
            fetched: false,
            upcoming: Vec::new(),
            added: HashMap::new(),
            added_at: 0,
            gains: Vec::new(),
            named: Vec::new(),
            sought: Vec::new(),
            turned_out: PutOut::default(),
        }
    }
}

/// Whether a guest hears the room where its host is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sync {
    /// It does.
    With,
    /// It is to, and does not yet, or no longer.
    Behind,
}

impl Sync {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::With => "In sync with the host",
            Self::Behind => "Catching up with the host",
        }
    }
}

/// What a guest hears of its room, and what it has of the room's tracks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Hearing {
    /// The host's player sends the room's sound.
    sound: bool,
    /// The host lets what plays be kept.
    keeping: bool,
    /// This player's own number in the room, when its host tells members
    /// by theirs.
    me: Option<u64>,
    /// The host takes reactions to its last plays, of which this is the
    /// last.
    reacts: bool,
    last_play: Option<u64>,
    /// The host told of another play, and not yet where it is in it.
    again: bool,
    /// The play this player's user wants skipped: the one that is on.
    voted: Option<u64>,
    /// The host does not know that, being another or on another connection.
    votes_again: bool,
    /// The files the room sent, the first first.
    copies: Vec<Copy>,
    /// The tracks whose files are too long to be sent, and their bytes.
    refused: Vec<(u32, u64)>,
    /// Where what plays is, by the host's word; none while nothing plays.
    timing: Option<Timing>,
    /// The track the host last offered as the one that follows.
    following: Option<u32>,
    /// This player listens to the room, whose track its engine then has;
    /// not once it went on to music of its own.
    tuned: bool,
    /// It paused the room here.
    paused: bool,
    /// The track the engine has, and the one queued behind it.
    loaded: Option<Loaded>,
    queued: Option<Loaded>,
    /// When the engine went on to the queued track by itself, until the
    /// host says the room is in that track.
    advanced: Option<Instant>,
    /// The track of the host before that plays to its end, until the one
    /// that hosts from here on says that something plays.
    plays_out: Option<u32>,
    /// That one did not say yet where the room is: `timing` is of before.
    unsaid: bool,
    /// The track that ended while no host said what comes after it: nothing
    /// plays then, until one does.
    ended: Option<u32>,
    /// Where the engine is in the track it has, and how long that is.
    position_ms: u64,
    duration_ms: Option<u64>,
    /// The engine waits for what has not arrived of the track.
    waiting: bool,
    /// The track was heard since the engine last opened it, and how many
    /// times in a row away from where the room is.
    heard: bool,
    apart: u8,
    /// A file was offered: there is a folder to empty.
    offered: bool,
    /// The host lets this player ask for tracks of its own to be queued.
    lets: bool,
    /// What it asked for, the first first, and the number of the last.
    asked: Vec<Own>,
    last_request: u32,
    /// The songs the host said its tracks are, which this player's
    /// library is still to be looked through for ([`sync`]).
    named: Vec<(u32, TrackIdentity)>,
    /// How loud its tracks are by the host's word, the last of them.
    gains: Vec<(u32, Gains)>,
    /// Whether the host is there.
    host: handing::Host,
    /// This player hosted the room, and hears it once its own song played to
    /// its end.
    tunes_in: bool,
}

impl Hearing {
    /// What the member is called who the host says asked for a track: this
    /// player is told apart by its number, as names may be alike.
    fn called(&self, member: &Member) -> String {
        match member.id {
            Some(id) if self.me == Some(id) => YOU.to_owned(),
            _ => member.name.clone(),
        }
    }

    /// Whether the host still takes reactions to `play`.
    fn takes_reactions_to(&self, play: u64) -> bool {
        let last = self.last_play.filter(|_| self.reacts && self.me.is_some());
        last.and_then(|last| last.checked_sub(play)).is_some_and(|ago| ago < MOST_PLAYS as u64)
    }
}

/// A track that played in a room this player was a guest of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Played {
    /// What names its row, however the rows move.
    key: u64,
    pub(super) song: Song,
    /// What the guest is called that asked for it, while this player is in
    /// that room; none for what its host queued itself.
    pub(super) by: Option<String>,
    /// How long it is, in milliseconds, once its file is gone that said so.
    long: Option<u64>,
    /// The room's number of the time it played, while this player is in
    /// that room: each has a row of its own, and its reactions with it.
    play: Option<u64>,
    /// What everybody made of it, by the host's last word.
    reacted: Vec<Reacted>,
    /// What this player's user makes of it, once it said so: that is on
    /// its way to the host, whose word may be of before.
    mine: Option<Reactions>,
}

/// A row of a track a room plays or played, and what can be done with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) key: u64,
    pub(super) song: Song,
    pub(super) by: Option<String>,
    /// What is said of it while it is what plays in the room.
    pub(super) plays: bool,
    /// The number of the play it can be reacted to by.
    pub(super) reacts: Option<u64>,
    pub(super) badges: Vec<Badge>,
    /// The votes to skip it, while it is what plays and there can be any.
    pub(super) votes: Option<Tally>,
    /// The number of the play this guest can vote to skip, and whether it
    /// did.
    pub(super) skips: Option<(u64, bool)>,
    pub(super) cell: Cell,
    /// How far it is on its way from Mornye, once it was asked for.
    pub(super) got: Option<getting::Got>,
    /// It can be had from Mornye.
    pub(super) gets: bool,
}

/// A room's track in the engine, under the ticket it was loaded with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Loaded {
    track: u32,
    ticket: u64,
    /// What it plays at, in hundredths of a dB ([`level`]).
    level: i32,
    /// What is known of it later comes too late: it was heard, or waits
    /// behind what is about to end.
    settled: bool,
}

impl Loaded {
    /// The room's track `track` as the engine takes a file: as it is.
    fn new(track: u32, ticket: u64) -> Self {
        Self {
            track,
            ticket,
            level: 0,
            settled: false,
        }
    }
}

/// The file of a room's track, as far as it is here.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Copy {
    track: u32,
    source: Arriving,
    arrived: Arrived,
    /// What the host told of the track as it began to play.
    told: Option<Song>,
    /// What the host tells of it since, once that is something else: it
    /// edited the track's tags, and its word is newer than any file's.
    edited: Option<Song>,
    /// What its own tags say of it, its kind, and its cover as a `data:`
    /// URI: once it is here whole and was read.
    read: Option<(Song, Option<&'static str>)>,
    cover: Option<SharedString>,
    /// What else its tags and its stream say of it, once the read of it
    /// came back: nothing, of a file that tells nothing.
    about: Option<About>,
    /// The lyrics in its tags.
    lyrics: Option<Arc<Lyrics>>,
    /// How long it is, in milliseconds, by the host's word or the engine's.
    long: Option<u64>,
    keep: Keep,
    whose: Whose,
    /// The library's track that is this player's own of the song, once it
    /// was looked for: the one played when [`Whose::Mine`].
    own: Option<i64>,
}

/// Whose file of a room's track is played.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Whose {
    /// The room's, as far as it is here.
    Hosts,
    /// The host said what song it is, and whether this player has it is
    /// not known yet: nothing of it is played until it is.
    Asked,
    /// This player's own file of the song, which is played in place of
    /// the room's: nothing of that one arrives then.
    Mine(Arriving),
}

impl Whose {
    /// This player's own file, when that is the one played.
    fn mine(&self) -> Option<&Arriving> {
        match self {
            Self::Mine(mine) => Some(mine),
            Self::Hosts | Self::Asked => None,
        }
    }

    /// Has the room's file played where this player's own was: whether
    /// it was.
    fn give_up_mine(&mut self) -> bool {
        let mine = self.mine().is_some();
        if mine {
            *self = Self::Hosts;
        }
        mine
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrived {
    /// Bytes of it are still to come.
    Arriving,
    /// Every byte the host said it has.
    Whole,
    /// Whole, and not the file the host said: played, never kept.
    Wrong,
    /// The engine cannot play it.
    Unplayable,
}

/// How far a room's track is in being kept.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Keep {
    No,
    /// To be kept once it is here whole and was read.
    Wanted,
    /// Being copied into the library.
    Saving,
    Kept,
    /// Why it was not.
    Failed(String),
}

/// What a row of what played offers of its track's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Cell {
    /// Nothing: it played in an earlier visit, its file is gone, or the
    /// host lets nothing be kept.
    None,
    /// Its file is still arriving, and is not asked to be kept.
    Receiving,
    /// It was played from this player's own library: nothing was sent,
    /// and there is nothing to keep.
    Own,
    /// It can be kept: the room's number of it.
    Keep(u32),
    /// It is kept once it has arrived, or is being copied now.
    Keeping,
    Kept,
    /// Why it could not be kept; it can be tried again.
    Failed(u32, String),
}

/// What a host lets a guest do about the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Queueing {
    /// Nothing: it listens.
    #[default]
    No,
    /// It asks, and the host takes or turns down what it asks for.
    Asks,
    /// A track it asks for is taken unasked; a playlist is the host's to
    /// take.
    Singles,
    /// Whatever it asks for is taken unasked.
    All,
}

impl Queueing {
    pub(super) const ALL: [Self; 4] = [Self::No, Self::Asks, Self::Singles, Self::All];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::No => "No queueing",
            Self::Asks => "Allow queueing",
            Self::Singles => "Auto queue singles",
            Self::All => "Queue all",
        }
    }

    /// Whether what a guest asks for is taken without the host's word: a
    /// playlist (`list`), or a track.
    const fn takes(self, list: bool) -> bool {
        match self {
            Self::No | Self::Asks => false,
            Self::Singles => !list,
            Self::All => true,
        }
    }
}

/// What a guest picks from to ask its host to queue something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Picking {
    /// The tracks of its library.
    Song,
    /// Its playlists.
    Playlist,
}

/// What a guest asks its host to queue, as the link told it, while the
/// library is asked which of its tracks it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sought {
    /// What names the asking to the library, and its answer.
    ticket: u64,
    peer: u64,
    request: u32,
    list: Option<String>,
    tracks: Vec<Requested>,
}

/// The guest whose `request`, of `tracks` tracks, is heard: one of the
/// room's that may have things queued, asking for the first time and for
/// no more than a request may list. Otherwise, what the link is told
/// instead: nothing of a request that is asked or looked for already,
/// and of any other that it is turned down.
///
/// Asked when a request comes, so that nothing is looked for in vain, and
/// again when the library has answered, of the room as it is by then.
fn asking<'a>(
    guests: &'a [Person],
    requests: &[Asked],
    sought: &[Sought],
    (peer, request): (u64, u32),
    tracks: usize,
) -> Result<&'a Person, Vec<Effect>> {
    // Asked once, a request is asked.
    let asked = requests.iter().any(|asked| asked.peer == peer && asked.request == request);
    let looked = sought.iter().any(|sought| sought.peer == peer && sought.request == request);
    if asked || looked {
        return Err(Vec::new());
    }
    let fits = tracks > 0 && tracks <= MOST_LISTED;
    let lets = |guest: &&Person| fits && guest.queueing != Queueing::No;
    let denied = || {
        vec![Effect::Room(Command::Reply {
            peer,
            request,
            reply: Reply::Denied,
        })]
    };
    guests.iter().find(|guest| guest.id == peer).filter(lets).ok_or_else(denied)
}

/// What a guest asked its host to queue, as the host has it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Asked {
    /// What names it here, whoever asked for it.
    key: u64,
    peer: u64,
    /// Its guest's own number for it.
    request: u32,
    /// What the guest was called as it asked, and its number in the room.
    by: String,
    member: Option<u64>,
    /// The playlist it is; none for a track.
    list: Option<String>,
    tracks: Vec<Wanted>,
    progress: Progress,
    /// Why the first of its tracks that failed did.
    why: Option<String>,
}

/// How far a request is with its host.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Progress {
    /// It waits for the host's word.
    Asked,
    /// Taken: its tracks are fetched and queued.
    Taken,
    /// Done with, and not all of it queued: why. It stays to be seen.
    Failed(String),
}

/// A track of a request, and how far it is on its way into the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Wanted {
    song: Song,
    size: u64,
    fate: Fate,
}

/// Where what a guest asked for is to be queued from, once it is here.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Here {
    /// The file the guest sent, in the library's folder.
    Filed(PathBuf),
    /// The track of this id, which the library had.
    Held(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Fate {
    /// Its file is not fetched yet.
    Waiting,
    /// The library has the song, as this track of it: that is queued,
    /// and nothing is fetched.
    Held(i64),
    Fetching,
    /// Its file is here, and is being put in the library.
    Filing,
    /// Its file is in the library's folder, at this path, until the
    /// library knows it.
    Filed(PathBuf),
    /// In the queue, as the library's track of this id.
    Queued(i64),
    Failed,
}

impl Asked {
    /// What it is called: the playlist's name, or the track's.
    fn title(&self) -> &str {
        let track = self.tracks.first().map(|track| track.song.title.as_str());
        self.list.as_deref().or(track).unwrap_or_default()
    }

    /// Where the file of its track `index` is fetched to, among the files
    /// of the room `session` names.
    fn fetched_to(&self, session: u64, index: usize) -> PathBuf {
        files::folder(session).join(format!("asked-{}-{index}", self.key))
    }

    /// What is said of it once it is done with and not all of it is
    /// queued, `why` being what kept the first of its tracks that failed.
    fn failure(&self, why: &str) -> String {
        let (title, by) = (self.title(), &self.by);
        let missed = self.tracks.iter().filter(|track| track.fate == Fate::Failed).count();
        match self.list {
            Some(_) => format!(
                "{missed} of the {} tracks of \u{201c}{title}\u{201d} from {by} could not be \
                 queued. {why}",
                self.tracks.len()
            ),
            None => format!("\u{201c}{title}\u{201d} from {by} could not be queued. {why}"),
        }
    }

    /// What its row shows of it.
    fn row(&self) -> Request {
        let megabytes = |bytes: u64| bytes.div_ceil(1024 * 1024);
        // Who asks comes first: a narrow row cuts off the end, and the rest
        // is the guest's own word.
        let from = format!("from {}", self.by);
        let byline = match (&self.list, self.tracks.first()) {
            (Some(_), _) => {
                let size = self.tracks.iter().map(|track| track.size).sum();
                let tracks = match self.tracks.len() {
                    1 => "1 track".to_owned(),
                    tracks => format!("{tracks} tracks"),
                };
                format!("{from} \u{b7} Playlist \u{b7} {tracks} \u{b7} {} MB", megabytes(size))
            }
            (None, Some(track)) if !track.song.artist.is_empty() => {
                format!("{from} \u{b7} {}", track.song.artist)
            }
            _ => from,
        };
        let line = |track: &Wanted| match track.song.artist.as_str() {
            "" => track.song.title.clone(),
            artist => format!("{} \u{2014} {artist}", track.song.title),
        };
        let settled = |track: &&Wanted| matches!(track.fate, Fate::Queued(_) | Fate::Failed);
        let here = |track: &Wanted| {
            matches!(track.fate, Fate::Filing | Fate::Filed(_) | Fate::Held(_))
        };
        let standing = match &self.progress {
            Progress::Asked => Standing::Asked,
            Progress::Failed(said) => Standing::Failed(said.clone()),
            Progress::Taken if self.list.is_some() => Standing::Coming(format!(
                "Receiving {} of {}",
                (self.tracks.iter().filter(settled).count() + 1).min(self.tracks.len()),
                self.tracks.len()
            )),
            Progress::Taken => Standing::Coming(match self.tracks.iter().any(here) {
                true => "Adding".to_owned(),
                false => "Receiving".to_owned(),
            }),
        };
        Request {
            key: self.key,
            title: self.title().to_owned(),
            byline,
            tracks: match self.list {
                Some(_) => self.tracks.iter().map(line).collect(),
                None => Vec::new(),
            },
            standing,
        }
    }
}

/// A row of what the guests of this player's room asked to have queued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Request {
    pub(super) key: u64,
    /// The track's name, or the playlist's.
    pub(super) title: String,
    /// Who the track is by, or what the playlist holds; and who asked.
    pub(super) byline: String,
    /// A playlist's tracks, a line each; none of a track's.
    pub(super) tracks: Vec<String>,
    pub(super) standing: Standing,
}

/// What a request's row offers, or tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Standing {
    /// It is the host's to take or turn down.
    Asked,
    /// Taken: how far it is.
    Coming(String),
    /// Why it was not queued, or not all of it.
    Failed(String),
}

/// What this player asked its host to queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Own {
    request: u32,
    /// The track's name, or the playlist's.
    pub(super) title: String,
    /// Who the track is by, or what the playlist holds.
    pub(super) byline: String,
    /// How many tracks it has.
    tracks: usize,
    pub(super) answer: Answer,
}

/// What became of what this player asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answer {
    /// The host has not said.
    Asked,
    /// Taken: the host fetches the file of this track of it.
    Sending(u32),
    Queued,
    Denied,
    /// Why it was not asked for, or not queued: what its row says under
    /// its name.
    Failed(String),
}

impl Own {
    /// What its row says of it, at its end.
    pub(super) fn says(&self) -> String {
        match &self.answer {
            Answer::Asked => "Asked".to_owned(),
            Answer::Sending(_) if self.tracks <= 1 => "Sending".to_owned(),
            Answer::Sending(index) => format!("Sending {} of {}", index + 1, self.tracks),
            Answer::Queued => "Queued".to_owned(),
            Answer::Denied => "Denied".to_owned(),
            Answer::Failed(_) => "Failed".to_owned(),
        }
    }

    /// Whether the host said its last word on it.
    fn is_done(&self) -> bool {
        matches!(self.answer, Answer::Queued | Answer::Denied | Answer::Failed(_))
    }
}

/// Where a person's rows are in the list of the room's people, as far as
/// tells whether they moved.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Placed {
    peer: u64,
    /// The rows themselves, and all that is over them with them.
    own: u64,
    at: u64,
    /// Their yes takes no press until this turn is over; and since when it
    /// took none, or did last.
    held: Option<u64>,
    since: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct State {
    place: Place,
    /// The invite of the room this player last asked to be let into.
    joined: Option<Invite>,
    /// The friend that had it open, when it was joined as that one's.
    through: Option<FriendId>,
    /// Where the rows of the people in the room were last, how many times any
    /// were held for it, and whether the user pressed what moves them since.
    placed: Vec<Placed>,
    turn: u64,
    pressed: bool,
    /// The user put away the question whether they host: it waits for its
    /// answer in the room's tab.
    put_away: bool,
    /// Why this player is outside: what kept the last room from being
    /// opened or joined, or ended it.
    said: Option<String>,
    /// What names the room last opened or joined to the link.
    session: u64,
    /// What this player calls itself in a room, as typed.
    name: String,
    /// The name the next launch starts with.
    saved_name: String,
    /// What played in the rooms this player was a guest of, the last
    /// first: what its hosts told, a track once however long it played.
    played: Vec<Played>,
    /// The key of the last row of what played.
    last_played: u64,
    /// Those of them that are being had from Mornye, and what came of it.
    getting: getting::State,
    /// The row of a song heard while there was no host to say that it plays.
    unnamed: Option<u64>,
    /// Whether what played changed since it was given out to be kept.
    played_changed: bool,
    /// Whether the guests of this player's rooms may keep what plays.
    keeping: bool,
    /// How many of them it takes to skip what plays.
    threshold: Threshold,
    /// Where kept tracks go: a folder in the library's first.
    keep_in: Option<PathBuf>,
    /// How late this device's output is, in milliseconds, as its user set
    /// it: a room's track is played that much sooner.
    delay_ms: i32,
    /// The last ticket a room's track was loaded with.
    last_ticket: u64,
    /// What a guest picks from to ask its host to queue something, while
    /// that is open over the window; and what its tracks are searched for.
    picking: Option<Picking>,
    pick_query: String,
    /// Whether this player, a guest, plays its own copy of what a room
    /// plays when it has one.
    own: bool,
    /// The last ticket the library was asked with what it holds of a
    /// guest's request: none is given twice, whatever the room.
    last_sought: u64,
}

/// Outside, with no name: one whose guests only listen to what plays, and
/// that plays its own copies.
impl Default for State {
    fn default() -> Self {
        Self {
            place: Place::Outside,
            joined: None,
            through: None,
            placed: Vec::new(),
            turn: 0,
            pressed: false,
            put_away: false,
            said: None,
            session: 0,
            name: String::new(),
            saved_name: String::new(),
            played: Vec::new(),
            last_played: 0,
            getting: getting::State::default(),
            unnamed: None,
            played_changed: false,
            keeping: false,
            threshold: Threshold::default(),
            keep_in: None,
            delay_ms: 0,
            last_ticket: 0,
            picking: None,
            pick_query: String::new(),
            own: true,
            last_sought: 0,
        }
    }
}

impl State {
    /// Outside, under the name the last run had and with what had played
    /// in the rooms it was in.
    pub(super) fn restored() -> Self {
        let name = name::saved();
        let played = played::saved().into_iter().zip(1..);
        let played = played.map(|(song, key)| Played {
            key,
            song,
            by: None,
            long: None,
            play: None,
            reacted: Vec::new(),
            mine: None,
        });
        let played: Vec<Played> = played.collect();
        Self {
            session: files::first_session(),
            last_played: played.len() as u64,
            saved_name: name.clone(),
            name,
            played,
            keeping: keeping::saved(),
            threshold: voting::saved(),
            delay_ms: delay::saved(),
            own: own::saved(),
            ..Self::default()
        }
    }

    /// Which room this is among those of this run: another for each that is
    /// opened or joined.
    pub(super) fn session(&self) -> u64 {
        self.session
    }

    pub(super) fn stage(&self) -> Stage {
        match self.place {
            Place::Outside => Stage::Outside,
            Place::Opening => Stage::Opening,
            Place::Hosting { .. } => Stage::Hosting,
            Place::Asking => Stage::Asking,
            Place::Guest { .. } => Stage::Guest,
        }
    }

    /// Whether `invite` is to the room this player hosts, is in or waits to
    /// be let into.
    pub(super) fn is_in(&self, invite: &Invite) -> bool {
        match &self.place {
            Place::Hosting { invite: own, .. } => own == invite,
            Place::Guest { key, .. } => self.joined.as_ref() == Some(invite) || invite.is_to(key),
            Place::Asking => self.joined.as_ref() == Some(invite),
            Place::Outside | Place::Opening => false,
        }
    }

    /// The link a host shares its room by.
    pub(super) fn link(&self) -> Option<JoinLink> {
        self.invite().map(|invite| JoinLink::new(invite.clone(), &self.name))
    }

    /// Whether this player hosts a room or is a guest of one.
    pub(super) fn in_a_room(&self) -> bool {
        matches!(self.stage(), Stage::Hosting | Stage::Guest)
    }

    pub(super) fn said(&self) -> Option<&str> {
        self.said.as_deref()
    }

    /// Says to the user, who is in no room, what became of the last.
    pub(super) fn say(&mut self, said: &str) {
        self.said = Some(said.to_owned());
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// Whether the guests of this player's rooms may keep what plays.
    pub(super) fn keeping(&self) -> bool {
        match self.place {
            Place::Hosting { keeping: Some(keeping), .. } => keeping,
            _ => self.keeping,
        }
    }

    /// How many guests it takes to skip what plays in this player's rooms.
    pub(super) fn threshold(&self) -> Threshold {
        match self.place {
            Place::Hosting { threshold: Some(threshold), .. } => threshold,
            _ => self.threshold,
        }
    }

    /// Whether this player, a guest, plays its own copy of what a room
    /// plays when it has one.
    pub(super) fn plays_own(&self) -> bool {
        self.own
    }

    /// How late this device's output is taken to be, in milliseconds.
    pub(super) fn delay_ms(&self) -> i32 {
        self.delay_ms
    }

    /// The invite to the room this player hosts.
    pub(super) fn invite(&self) -> Option<&Invite> {
        match &self.place {
            Place::Hosting { invite, .. } => Some(invite),
            _ => None,
        }
    }

    /// Who asks to be let into the room this player hosts.
    pub(super) fn asking(&self) -> &[Person] {
        match &self.place {
            Place::Hosting { asking, .. } => asking,
            _ => &[],
        }
    }

    /// Who is in the room this player hosts.
    pub(super) fn guests(&self) -> &[Person] {
        match &self.place {
            Place::Hosting { guests, .. } => guests,
            _ => &[],
        }
    }

    /// The room last asked for, whatever came of it.
    pub(super) fn joined(&self) -> Option<&Invite> {
        self.joined.as_ref()
    }

    /// What the host of the room this player is a guest of is called here.
    pub(super) fn host(&self) -> Option<&str> {
        match &self.place {
            Place::Guest { host, trust, .. } => Some(trust.called(host)),
            _ => None,
        }
    }

    /// How this player's user and that host stand.
    pub(super) fn host_trust(&self) -> Option<&Trust> {
        match &self.place {
            Place::Guest { trust, .. } => Some(trust),
            _ => None,
        }
    }

    /// The friend this player joined the room of, when its host is another,
    /// or cannot be told to be that one.
    pub(super) fn not_of(&self) -> Option<FriendId> {
        match &self.place {
            // They may have come to trust each other in the room.
            Place::Guest { not_of, trust, .. } => {
                let proven = trust.standing.friend.map(Proven::id);
                not_of.filter(|friend| proven != Some(*friend))
            }
            _ => None,
        }
    }

    /// The person in this player's room, or the host of the one it is in,
    /// who is this friend: how the link names them.
    pub(super) fn peer_of(&self, friend: FriendId) -> Option<u64> {
        let is = |trust: &Trust| trust.standing.friend.is_some_and(|proven| proven.id() == friend);
        match &self.place {
            Place::Hosting { guests, .. } => {
                guests.iter().find(|guest| is(&guest.trust)).map(|guest| guest.id)
            }
            Place::Guest { trust, .. } if is(trust) => Some(HOST_PEER),
            _ => None,
        }
    }

    /// Takes everybody out of the room this player hosts whom `goes` is true
    /// of: who asks is turned away, and who is in is put out.
    fn put_out(&mut self, goes: impl Fn(&Person) -> bool) -> Vec<Effect> {
        let Place::Hosting { asking, guests, .. } = &mut self.place else {
            return Vec::new();
        };
        let ids = |people: &mut Vec<Person>| -> Vec<u64> {
            people.extract_if(.., |person| goes(person)).map(|person| person.id).collect()
        };
        let (declined, removed) = (ids(asking), ids(guests));
        let decline = |peer| Effect::Room(Command::Answer { peer, accepted: false });
        let mut effects: Vec<Effect> = declined.into_iter().map(decline).collect();
        for peer in removed {
            if let Place::Hosting { standing, .. } = &mut self.place {
                standing.forgets(peer);
            }
            effects.push(Effect::Room(Command::Remove(peer)));
            effects.extend(self.gone(peer));
        }
        effects
    }

    /// The host wants the person of this connection out: on every other one
    /// they are the same friend on as well, and not in again unasked.
    fn turn_out(&mut self, peer: u64) -> Vec<Effect> {
        let Place::Hosting { asking, guests, turned_out, .. } = &mut self.place else {
            return Vec::new();
        };
        let friend = asking.iter().chain(&*guests).find(|person| person.id == peer);
        let friend = friend.and_then(Person::proven);
        if let Some(friend) = friend {
            turned_out.add(friend);
        }
        self.put_out(|person| person.id == peer || friend.is_some() && person.proven() == friend)
    }

    /// Has the friend `peer` proved to be take no more places than one may:
    /// its oldest connections go, which are the ones it lost.
    fn thin_out(&mut self, peer: u64) -> Vec<Effect> {
        let Place::Hosting { asking, guests, .. } = &self.place else {
            return Vec::new();
        };
        let people = || asking.iter().chain(guests);
        let friend = people().find(|person| person.id == peer).and_then(Person::proven);
        let Some(friend) = friend else {
            return Vec::new();
        };
        let same = people().filter(|person| person.proven() == Some(friend));
        let mut same: Vec<u64> = same.map(|person| person.id).collect();
        same.sort_unstable();
        same.truncate(same.len().saturating_sub(MOST_PLACES));
        self.put_out(|person| same.contains(&person.id))
    }

    /// Whether who asks proved to be a friend that is in the room already, on
    /// another connection.
    pub(super) fn asks_again(&self, person: &Person) -> bool {
        let friend = person.proven();
        friend.is_some() && self.guests().iter().any(|guest| guest.proven() == friend)
    }

    /// Lets in who asks on this connection.
    pub(super) fn let_in(&mut self, peer: u64) -> Vec<Effect> {
        let Place::Hosting { asking, guests, .. } = &mut self.place else {
            return Vec::new();
        };
        let Some(index) = asking.iter().position(|person| person.id == peer) else {
            return Vec::new();
        };
        guests.push(asking.remove(index));
        vec![Effect::Room(Command::Answer { peer, accepted: true })]
    }

    /// Whether the cells of `peer`'s rows that say yes take a press: they
    /// were where they are for a moment.
    pub(super) fn is_settled(&self, peer: u64) -> bool {
        !self.placed.iter().any(|row| row.peer == peer && row.held.is_some())
    }

    /// Has the yes to what this player's user is asked take no press for a
    /// moment: the app is in front of them only now.
    pub(super) fn asks_anew(&mut self) -> Option<Effect> {
        self.host_question()?;
        let row = self.placed.iter_mut().find(|row| row.peer == HOST_PEER)?;
        self.turn += 1;
        row.held = Some(self.turn);
        Some(Effect::SettleRoom {
            turn: self.turn,
            after: SETTLES_AFTER,
        })
    }

    /// `peer` is answered where no row moves.
    pub(super) fn settled(&mut self, peer: u64) {
        for row in self.placed.iter_mut().filter(|row| row.peer == peer) {
            row.held = None;
        }
    }

    /// Has the yes of whoever's rows are elsewhere than they were take no
    /// press for a moment: one that was on its way to another is not theirs.
    /// `above` is what stands over the people and moves them all. Rows that
    /// others keep moving are not held for longer than [`MOST_HELD`], and then
    /// not again for as long as [`HELD_AGAIN`]: nobody keeps the user from
    /// answering anybody else.
    fn watch_rows(&mut self, above: impl Hash, now: Instant) -> Option<Effect> {
        let by_user = std::mem::take(&mut self.pressed);
        let turn = self.turn + 1;
        let mut held = false;
        let mut places = DefaultHasher::new();
        above.hash(&mut places);
        let mut rows: Vec<Placed> = Vec::new();
        let mut place = |peer: u64, asks: bool, trust: &Trust, name: &str| {
            // What a row is as tall as.
            let mut own = DefaultHasher::new();
            (peer, asks, trust.called(name), trust.is_friend()).hash(&mut own);
            (trust.remarks(name).len(), trust.standing.wished).hash(&mut own);
            let own = own.finish();
            own.hash(&mut places);
            let at = places.finish();
            let had = self.placed.iter().find(|row| row.peer == peer);
            let mut row = had.cloned().unwrap_or(Placed {
                peer,
                own,
                at,
                held: None,
                since: now,
            });
            let others = had.is_some_and(|had| had.own == own) && !by_user;
            let moved = had.is_none_or(|had| had.at != at);
            let ago = now.saturating_duration_since(row.since);
            let holds = match (moved, others, row.held) {
                (false, ..) => false,
                (true, false, _) => true,
                (true, true, Some(_)) => ago + SETTLES_AFTER <= MOST_HELD,
                (true, true, None) => ago >= HELD_AGAIN,
            };
            if holds {
                if !others || row.held.is_none() {
                    row.since = now;
                }
                row.held = Some(turn);
                held = true;
            }
            (row.own, row.at) = (own, at);
            rows.push(row);
        };
        match &self.place {
            Place::Hosting { asking, guests, .. } => {
                for person in asking {
                    place(person.id, true, &person.trust, &person.name);
                }
                for person in guests {
                    place(person.id, false, &person.trust, &person.name);
                }
            }
            // With what the user is asked over it, which moves it.
            Place::Guest { trust, host, asked, .. } => {
                let asked = asked.is_some();
                place(HOST_PEER, asked, trust, host);
            }
            _ => {}
        }
        self.placed = rows;
        if !held {
            return None;
        }
        self.turn = turn;
        Some(Effect::SettleRoom {
            turn,
            after: SETTLES_AFTER,
        })
    }

    /// Whether the user turned the friend away from the room they have open,
    /// or put it out: it is not let in there again without their word.
    pub(super) fn turned_out(&self, friend: FriendId) -> bool {
        matches!(&self.place, Place::Hosting { turned_out, .. } if turned_out.has(friend))
    }

    /// Has everybody in the room looked at anew, `known` telling who it is
    /// that proved to be a friend, or proved nothing and calls itself this.
    pub(super) fn recognise(&mut self, known: impl Fn(Option<Proven>, &str) -> trusting::Known) {
        let people = match &mut self.place {
            Place::Hosting { asking, guests, .. } => asking.iter_mut().chain(guests),
            Place::Guest { host, trust, .. } => {
                trust.known = known(trust.standing.friend, host);
                return;
            }
            _ => return,
        };
        for Person { name, trust, .. } in people {
            trust.known = known(trust.standing.friend, name);
        }
    }

    /// What a member of the room is called here: one who is not known by its
    /// connection, or has left, as it calls itself.
    fn called(&self, member: &Member) -> String {
        let known = match (&self.place, member.id) {
            (Place::Hosting { guests, .. }, Some(id)) => {
                guests.iter().find(|guest| guest.member == Some(id)).map(Person::called)
            }
            (Place::Guest { member, .. }, Some(id)) if id == *member => self.host(),
            _ => None,
        };
        known.unwrap_or(&member.name).to_owned()
    }

    /// What the guests of the room this player is a guest of are called,
    /// itself among them.
    pub(super) fn listeners(&self) -> Vec<String> {
        match &self.place {
            Place::Guest { told, .. } => {
                told.people.iter().map(|member| member.name.clone()).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The same without this player, which a newer host tells apart by its
    /// number.
    pub(super) fn others(&self) -> Vec<String> {
        let me = self.hearing().and_then(|hearing| hearing.me);
        match &self.place {
            Place::Guest { told, .. } => (told.people.iter())
                .filter(|member| me.is_none() || member.id != me)
                .map(|member| member.name.clone())
                .collect(),
            _ => Vec::new(),
        }
    }

    fn hearing(&self) -> Option<&Hearing> {
        match &self.place {
            Place::Guest { hearing, .. } => Some(hearing),
            _ => None,
        }
    }

    fn hearing_mut(&mut self) -> Option<&mut Hearing> {
        match &mut self.place {
            Place::Guest { hearing, .. } => Some(hearing),
            _ => None,
        }
    }

    /// Who is in the room this player hosts or is a guest of, the host
    /// first, each with what is said of them; nobody outside a room. Not who
    /// asks to be let in, which is a question ([`super::room_shade::questions`]).
    pub(super) fn people(&self) -> Vec<(String, &'static str)> {
        match &self.place {
            Place::Hosting { guests, .. } => {
                let host = [("You".to_owned(), "Host")];
                let guests = guests.iter().map(|person| {
                    let said = if person.sound { "" } else { "No sound" };
                    (person.called().to_owned(), said)
                });
                host.into_iter().chain(guests).collect()
            }
            Place::Guest { host, trust, told, .. } => {
                let host = [(trust.called(host).to_owned(), "Host")];
                let guests = told.people.iter().map(|member| (member.name.clone(), ""));
                host.into_iter().chain(guests).collect()
            }
            _ => Vec::new(),
        }
    }

    /// What plays in the room this player is a guest of: by its file's
    /// own tags once that is here and read, by the host's word before.
    pub(super) fn playing(&self) -> Option<&Song> {
        let Place::Guest { told, hearing, .. } = &self.place else {
            return None;
        };
        if hearing.ended.is_some() {
            return None;
        }
        hearing.ahead_as().or_else(|| {
            let told = told.playing.as_ref()?;
            let heard = hearing.playing().filter(|_| !hearing.is_ahead());
            Some(heard.and_then(Copy::song).unwrap_or(told))
        })
    }

    /// The cover of what plays in the room this player is a guest of, as a
    /// `data:` URI: the one in its file once that is here, the one the
    /// host shows before; none until then, and for a track without.
    pub(super) fn cover(&self) -> Option<&SharedString> {
        let Place::Guest { cover, hearing, .. } = &self.place else {
            return None;
        };
        if hearing.ended.is_some() {
            return None;
        }
        let read = hearing.playing().and_then(|copy| copy.cover.as_ref());
        // What the host shows is of what it plays.
        read.or(cover.as_ref().filter(|_| !hearing.is_ahead()))
    }

    /// What the file of what plays in the room this player is a guest of
    /// says of itself beyond what it is called: once it is here and read.
    pub(super) fn about(&self) -> Option<&About> {
        self.hearing()?.playing()?.about.as_ref()
    }

    /// How far the file of what plays in the room is here, in a word; none
    /// in a room without sound, and until the host says what plays.
    pub(super) fn file(&self) -> Option<&'static str> {
        let hearing = self.hearing().filter(|hearing| hearing.sound)?;
        let track = hearing.timing?.track;
        if hearing.refused.iter().any(|(refused, _)| *refused == track) {
            return Some(FILE_REFUSED);
        }
        let copy = hearing.copy(track)?;
        if copy.whose.mine().is_some() {
            return Some(FILE_OWN);
        }
        Some(match copy.arrived {
            Arrived::Arriving => FILE_ARRIVING,
            Arrived::Whole => FILE_HERE,
            Arrived::Wrong => FILE_WRONG,
            Arrived::Unplayable => FILE_UNPLAYABLE,
        })
    }

    /// The lyrics of what plays in the room this player is a guest of:
    /// those in its file, once that is here and read. A room without
    /// sound sends no file, and one too long is not sent.
    pub(super) fn lyrics(&self) -> Shown {
        let (Some(hearing), Some(_)) = (self.hearing(), self.playing()) else {
            return Shown::Nothing;
        };
        let Some(copy) = hearing.playing() else {
            let refused = hearing.timing.is_some_and(|timing| {
                hearing.refused.iter().any(|(track, _)| *track == timing.track)
            });
            return if hearing.sound && !refused {
                Shown::Reading
            } else {
                Shown::Unsent
            };
        };
        match (&copy.lyrics, &copy.about, copy.arrived) {
            (Some(lyrics), _, _) => Shown::Ready(Arc::clone(lyrics)),
            (None, None, Arrived::Arriving | Arrived::Whole) => Shown::Reading,
            _ => Shown::Unsent,
        }
    }

    /// The line of them sung where the room's track is.
    pub(super) fn lyrics_line(&self) -> Option<usize> {
        let copy = self.hearing()?.playing()?;
        copy.lyrics.as_ref()?.line_at(self.position_ms())
    }

    /// What played in the rooms this player was a guest of, the last first.
    pub(super) fn played(&self) -> &[Played] {
        &self.played
    }

    /// What each row of what played offers of its track's file, in the
    /// rows' order.
    pub(super) fn cells(&self) -> Vec<Cell> {
        let hearing = self.hearing();
        let cell = |song: &Song| {
            // The last file of that track the room sent, or this player
            // had: its own is said whether or not anything may be kept.
            let copy = hearing?.copies.iter().rev().find(|copy| copy.is(song))?;
            let cell = copy.cell();
            (cell == Cell::Own || hearing?.keeping).then_some(cell)
        };
        let cell = |song: &Song| cell(song).unwrap_or(Cell::None);
        self.played.iter().map(|played| cell(&played.song)).collect()
    }

    /// How long the track of the row of this key is, in milliseconds, as
    /// far as is known: its file says, or who plays it.
    fn length(&self, row: u64) -> Option<u64> {
        let played = self.played.iter().find(|played| played.key == row)?;
        played.long.or_else(|| self.hearing()?.length(&played.song))
    }

    /// Has the rows of what played remember how long their tracks are, as
    /// files that say so are about to go.
    fn remember_lengths(&mut self) {
        let Place::Guest { hearing, .. } = &self.place else {
            return;
        };
        for played in self.played.iter_mut().filter(|played| played.long.is_none()) {
            played.long = hearing.length(&played.song);
        }
    }

    /// Whether the host of the room this player is a guest of lets what
    /// plays be kept; none where there is nothing to keep, as the room has
    /// no sound.
    pub(super) fn keeps(&self) -> Option<bool> {
        let hearing = self.hearing().filter(|hearing| hearing.sound)?;
        Some(hearing.keeping)
    }

    /// The tracks of the room that played, are here and are not kept:
    /// what leaving takes away of what could have been kept.
    pub(super) fn unkept(&self) -> usize {
        let Some(hearing) = self.hearing().filter(|hearing| hearing.keeping) else {
            return 0;
        };
        let unkept = |copy: &&Copy| {
            copy.told.is_some()
                && copy.arrived == Arrived::Whole
                && !matches!(copy.keep, Keep::Kept | Keep::Saving)
        };
        hearing.copies.iter().filter(unkept).count()
    }

    /// Whether this player, a guest, listens to its room: its bar is the
    /// room's then.
    pub(super) fn tuned(&self) -> bool {
        self.hearing().is_some_and(|hearing| hearing.tuned)
    }

    /// Whether it does and has not paused the room here.
    pub(super) fn listening(&self) -> bool {
        self.hearing()
            .is_some_and(|hearing| hearing.tuned && !hearing.paused)
    }

    /// Whether the host of the room a guest is in plays, as far as it said.
    pub(super) fn host_plays(&self) -> bool {
        self.hearing().is_none_or(|hearing| {
            hearing.plays_out.is_some() || hearing.timing.is_none_or(|timing| timing.timeline.playing)
        })
    }

    /// Whether what plays there goes on, and is not paused. A room without sound
    /// says nothing of that.
    fn goes_on(&self) -> bool {
        self.hearing().is_some_and(|hearing| {
            !hearing.sound
                || hearing.plays_out.is_some()
                || hearing.away() && hearing.is_ahead()
                || hearing.timing.is_some_and(|timing| timing.timeline.playing)
        })
    }

    /// Has what is heard while there is no host be the last that played: the
    /// player went on to the next song by itself, and nobody says so.
    fn row_what_is_heard(&mut self) {
        let row = self.played.first().filter(|row| Some(row.key) == self.unnamed);
        let Place::Guest { hearing, told, .. } = &self.place else {
            self.unnamed = None;
            return;
        };
        let ahead = hearing.is_ahead();
        let heard = hearing.ahead_as().filter(|_| hearing.away());
        if let Some(song) = heard.filter(|&song| row.is_none_or(|row| row.song != *song)) {
            self.last_played += 1;
            let played = Played {
                key: self.last_played,
                song: song.clone(),
                by: None,
                long: None,
                play: None,
                reacted: Vec::new(),
                mine: None,
            };
            self.unnamed = Some(played.key);
            self.played.insert(0, played);
            self.played.truncate(MOST_PLAYED);
            self.played_changed = true;
        } else if let Some(row) = row
            && !hearing.away()
            && !ahead
            && !hearing.unsaid
        {
            // The room is not in it after all.
            if told.playing.as_ref() != Some(&row.song) {
                self.played.remove(0);
                self.played_changed = true;
            }
            self.unnamed = None;
        }
    }

    /// Whether a guest that went on to music of its own can listen to the
    /// room again.
    pub(super) fn can_listen(&self) -> bool {
        self.hearing()
            .is_some_and(|hearing| hearing.sound && !hearing.tuned)
    }

    /// Whether the host of the room this player is in lets it ask for
    /// tracks of its own to be queued.
    pub(super) fn may_ask(&self) -> bool {
        self.hearing().is_some_and(|hearing| hearing.lets)
    }

    /// What this player asked its host to queue, the first first.
    pub(super) fn asked_for(&self) -> &[Own] {
        self.hearing().map_or(&[], |hearing| &hearing.asked)
    }

    /// What a guest picks from, while that is open over the window.
    pub(super) fn picking(&self) -> Option<Picking> {
        self.picking
    }

    /// What the tracks a guest picks from are searched for.
    pub(super) fn pick_query(&self) -> &str {
        &self.pick_query
    }

    /// Whether the guests of the room this player hosts asked for anything
    /// that still has a row.
    pub(super) fn has_requests(&self) -> bool {
        matches!(&self.place, Place::Hosting { requests, .. } if !requests.is_empty())
    }

    /// What the guests of the room this player hosts asked to have queued,
    /// a row each, the first first.
    pub(super) fn requests(&self) -> Vec<Request> {
        match &self.place {
            Place::Hosting { requests, .. } => requests.iter().map(Asked::row).collect(),
            _ => Vec::new(),
        }
    }

    /// What a host is to know of the last request that was not queued, or
    /// not all of it, while its row is there.
    pub(super) fn unqueued(&self) -> Option<String> {
        let Place::Hosting { requests, .. } = &self.place else {
            return None;
        };
        requests.iter().rev().find_map(|asked| match &asked.progress {
            Progress::Failed(said) => Some(said.clone()),
            _ => None,
        })
    }

    /// Whether the engine has a track of the room.
    pub(super) fn holds_engine(&self) -> bool {
        self.takes_over_sounding() || self.hearing().is_some_and(|hearing| hearing.loaded.is_some())
    }

    /// Whether `ticket` is one a room's track was loaded with.
    pub(super) fn owns(ticket: u64) -> bool {
        ticket > TICKETS
    }

    /// What the engine plays the room's track at, in hundredths of a dB.
    pub(super) fn level(&self) -> i32 {
        let loaded = self.hearing().and_then(|hearing| hearing.loaded);
        loaded.map_or(0, |loaded| loaded.level)
    }

    /// Where what plays in the room is, in milliseconds, and how long it
    /// is, as the engine has it; where the host said, while it has not.
    /// None of a track that is not the one shown ([`Self::playing`]).
    pub(super) fn position_ms(&self) -> u64 {
        self.timed().map_or(0, |hearing| hearing.position_ms)
    }

    pub(super) fn duration_ms(&self) -> Option<u64> {
        // The engine says nothing of a track it has paused from its start.
        self.timed().and_then(|hearing| hearing.duration_ms.or_else(|| hearing.playing()?.length()))
    }

    fn timed(&self) -> Option<&Hearing> {
        self.hearing().filter(|hearing| !hearing.is_ahead() || hearing.ahead_as().is_some())
    }

    /// Whether this player listens to its room and nothing plays there: its
    /// bar is empty then, and shows no song of its own.
    pub(super) fn silent(&self) -> bool {
        let said = matches!(&self.place, Place::Guest { told, .. } if *told != Programme::default());
        let none = |hearing: &Hearing| hearing.ended.is_some() || hearing.timing.is_none();
        self.tuned() && said && self.hearing().is_some_and(none) && self.playing().is_none()
    }

    /// What a guest is to know of how it hears the room, when that is not
    /// simply the room.
    pub(super) fn note(&self) -> Option<String> {
        let hearing = self.hearing()?;
        if !hearing.sound {
            return Some(NO_SOUND.to_owned());
        }
        if hearing.tunes_in {
            return Some(handing::TUNES_IN.to_owned());
        }
        if !hearing.tuned {
            return Some(OWN_MUSIC.to_owned());
        }
        // What is said then is that there is no host.
        if hearing.away() {
            return None;
        }
        let nothing = matches!(&self.place, Place::Guest { told, .. }
            if *told != Programme::default() && told.playing.is_none());
        if hearing.ended.is_some() || (nothing && hearing.timing.is_none() && hearing.loaded.is_none()) {
            return Some(NOTHING_PLAYS.to_owned());
        }
        let timing = hearing.timing?;
        let megabytes = |bytes: u64| bytes.div_ceil(1024 * 1024);
        if let Some((_, size)) = hearing.refused.iter().find(|(track, _)| *track == timing.track) {
            return Some(format!(
                "This track is too large to send: {} MB, and a room sends up to {}.",
                megabytes(*size),
                megabytes(MOST_TRACK)
            ));
        }
        let unplayable = hearing
            .playing()
            .is_some_and(|copy| copy.arrived == Arrived::Unplayable);
        let said = if unplayable {
            NOT_PLAYABLE
        } else if hearing.paused {
            PAUSED_HERE
        } else if !timing.timeline.playing && hearing.plays_out.is_none() {
            HOST_PAUSED
        } else if hearing.waiting || hearing.loaded.is_none() {
            WAITING
        } else {
            return None;
        };
        Some(said.to_owned())
    }

    /// Whether the guest hears the room where its host is: none to a host,
    /// and while a guest is not to hear the room at all, as either paused
    /// or it is on music of its own.
    pub(super) fn sync(&self) -> Option<Sync> {
        let hearing = self.hearing()?;
        let plays = hearing.timing.is_some_and(|timing| timing.timeline.playing);
        if !hearing.sound || !hearing.tuned || hearing.paused || !plays || hearing.away() || hearing.plays_out.is_some() {
            return None;
        }
        // One that cannot be heard here is not caught up with.
        let can = hearing.playing().is_none_or(|copy| copy.arrived != Arrived::Unplayable);
        let refused = |timing: &Timing| hearing.refused.iter().any(|(track, _)| *track == timing.track);
        if !can || hearing.timing.as_ref().is_some_and(refused) {
            return None;
        }
        let with = hearing.loaded.is_some()
            && hearing.heard
            && !hearing.waiting
            && hearing.apart < APART_IN_A_ROW;
        Some(if with { Sync::With } else { Sync::Behind })
    }

    /// What a host is to know of what its guests are sent, when that is
    /// not simply what plays.
    pub(super) fn host_note(&self) -> Option<String> {
        let Place::Hosting { unsent, .. } = &self.place else {
            return None;
        };
        let megabytes = |bytes: u64| bytes.div_ceil(1024 * 1024);
        unsent.map(|size| {
            format!(
                "This track is too large to send ({} MB; a room sends up to {}): your guests \
                 see it, without sound.",
                megabytes(size),
                megabytes(MOST_TRACK)
            )
        })
    }

    /// Takes `message`. What is pressed counts where the tab shows it;
    /// anything else is too late and changes nothing. What played is given
    /// out to be kept for the next launch whenever it changed.
    pub(super) fn update(&mut self, message: Message) -> Vec<Effect> {
        let mut effects = self.handle(message);
        self.row_what_is_heard();
        if std::mem::take(&mut self.played_changed) {
            let songs = self.played.iter().map(|played| played.song.clone());
            effects.push(Effect::SaveRoomPlayed(songs.collect()));
        }
        effects
    }

    fn handle(&mut self, message: Message) -> Vec<Effect> {
        // A yes is one to whoever's row it was meant for. That of a menu is:
        // it slides under no finger.
        let asked = |peer: u64| match &self.place {
            Place::Hosting { guests, .. } => {
                guests.iter().any(|guest| guest.id == peer && guest.trust.standing.wished)
            }
            Place::Guest { trust, .. } => trust.standing.wished,
            _ => false,
        };
        let slides = match &message {
            Message::HostAnswered(true) => Some(HOST_PEER),
            Message::AcceptPressed(peer) => Some(*peer),
            Message::TrustPressed(peer, Word::Trust) => Some(*peer).filter(|&peer| asked(peer)),
            _ => None,
        };
        if slides.is_some_and(|peer| !self.is_settled(peer)) {
            return Vec::new();
        }
        self.pressed |= matches!(
            message,
            Message::AcceptPressed(_)
                | Message::DeclinePressed(_)
                | Message::RemovePressed(_)
                | Message::HostAnswered(_)
                | Message::TrustPressed(..)
        );
        let unkept = self.unkept();
        let (keeps, votes) = (self.keeping(), self.threshold());
        match (message, &mut self.place) {
            (Message::Named(typed), _) => self.name = kept(&typed, MOST_NAME),
            (Message::CreatePressed, Place::Outside) => {
                self.place = Place::Opening;
                let (keeping, own) = (self.keeping, self.own);
                return self.enter(|session, name| Command::Open {
                    session,
                    name,
                    keeping,
                    folder: files::folder(session),
                    own,
                });
            }
            (Message::JoinPressed(pasted), Place::Outside) => match super::links::pasted(&pasted) {
                Ok(invite) => return self.ask_in(invite, None),
                Err(refusal) => {
                    let why = refusal.map(|refusal| refusal.to_string());
                    self.said = Some(why.unwrap_or_else(|| NOT_AN_INVITE.to_owned()));
                }
            },
            (Message::JoinBackPressed, _) => self.said = None,
            (Message::JoinFriend(friend, invite), Place::Outside) => {
                return self.ask_in(invite, Some(friend));
            }
            // What a guest did not keep goes with the room: it is asked.
            (Message::LeavePressed, Place::Guest { .. }) if unkept > 0 => {
                return vec![Effect::ConfirmRoomLeave {
                    session: self.session,
                    unkept,
                }];
            }
            // The room it was asked about is gone already.
            (Message::LeaveConfirmed(session), _) if session != self.session => {}
            (
                Message::LeavePressed | Message::LeaveConfirmed(_),
                Place::Opening | Place::Hosting { .. } | Place::Asking | Place::Guest { .. },
            ) => {
                let mut effects = vec![Effect::Room(Command::Leave)];
                effects.extend(self.leave(None));
                return effects;
            }
            (Message::AcceptPressed(peer), Place::Hosting { .. }) => {
                return self.let_in(peer);
            }
            (Message::DeclinePressed(peer), Place::Hosting { asking, .. })
                if asking.iter().any(|person| person.id == peer) =>
            {
                return self.turn_out(peer);
            }
            (Message::RemovePressed(peer), Place::Hosting { guests, .. })
                if guests.iter().any(|person| person.id == peer) =>
            {
                return self.turn_out(peer);
            }
            (Message::Settled(turn), _) => {
                for row in &mut self.placed {
                    row.held.take_if(|held| *held == turn);
                }
            }
            (Message::OfferPressed(to), _) => return self.offer(to),
            (Message::HostPutAway, _) => self.put_away = true,
            (Message::HostAnswered(yes), _) => return self.answer_host(yes),
            (Message::GoOnPressed, _) => return self.go_on_without(),
            (Message::StoodStill(session), _) if session == self.session => self.stands_long(),
            (Message::TrustPressed(peer, word), place) => {
                let trust = match place {
                    Place::Hosting { guests, .. } => {
                        guests.iter_mut().find(|guest| guest.id == peer).map(|guest| &mut guest.trust)
                    }
                    Place::Guest { trust, .. } if peer == HOST_PEER => Some(trust),
                    _ => None,
                };
                if let Some(trust) = trust.filter(|trust| trust.standing.knows) {
                    trust.news = None;
                    return vec![Effect::Room(Command::Trust { peer, word })];
                }
            }
            (
                Message::QueueingChosen(peer, queueing),
                Place::Hosting {
                    guests, requests, ..
                },
            ) => {
                // A player from before rooms had sound asks for nothing.
                let guest = guests.iter_mut().find(|guest| guest.id == peer && guest.sound);
                let Some(guest) = guest.filter(|guest| guest.queueing != queueing) else {
                    return Vec::new();
                };
                let lets = |queueing: Queueing| queueing != Queueing::No;
                let news = lets(guest.queueing) != lets(queueing);
                guest.queueing = queueing;
                let mut effects = Vec::new();
                if news {
                    effects.push(Effect::Room(Command::Let {
                        peer,
                        requests: lets(queueing),
                    }));
                }
                // What it asked for and waits is taken, where the like is
                // taken unasked from now on.
                let taken = |asked: &&Asked| {
                    asked.peer == peer
                        && asked.progress == Progress::Asked
                        && queueing.takes(asked.list.is_some())
                };
                let taken = requests.iter().filter(taken).map(|asked| asked.key);
                for key in taken.collect::<Vec<u64>>() {
                    effects.extend(self.take(key));
                }
                return effects;
            }
            (Message::RequestAccepted(key), Place::Hosting { .. }) => return self.take(key),
            (Message::RequestDismissed(key), Place::Hosting { requests, .. }) => {
                let Some(index) = requests.iter().position(|asked| asked.key == key) else {
                    return Vec::new();
                };
                let asked = requests.remove(index);
                // One that failed had the host's last word already.
                if !matches!(asked.progress, Progress::Failed(_)) {
                    let mut effects = vec![Effect::Room(Command::Reply {
                        peer: asked.peer,
                        request: asked.request,
                        reply: Reply::Denied,
                    })];
                    effects.extend(self.fetch());
                    return effects;
                }
            }
            (
                Message::RequestFiled {
                    session,
                    key,
                    index,
                    filed,
                },
                Place::Hosting { requests, .. },
            ) if session == self.session => {
                // Dismissed meanwhile, its file stays where it was put.
                let Some(asked) = requests.iter_mut().find(|asked| asked.key == key) else {
                    return Vec::new();
                };
                let track = asked.tracks.get_mut(index as usize);
                let Some(track) = track.filter(|track| track.fate == Fate::Filing) else {
                    return Vec::new();
                };
                let mut effects = Vec::new();
                match filed {
                    Ok(path) => {
                        track.fate = Fate::Filed(path);
                        effects.push(Effect::RoomTrackKept);
                    }
                    Err(why) => {
                        track.fate = Fate::Failed;
                        asked.why.get_or_insert(kept(&why, MOST_SAID));
                    }
                }
                effects.extend(self.settle());
                return effects;
            }
            (Message::PickPressed(picking), Place::Guest { hearing, .. }) if hearing.lets => {
                self.picking = Some(picking);
                self.pick_query.clear();
            }
            (Message::PickSearched(typed), _) => self.pick_query = kept(&typed, MOST_TITLE),
            (Message::PickClosed, _) => self.picking = None,
            (Message::AnswerSeen { session, request }, Place::Guest { hearing, .. })
                if session == self.session =>
            {
                hearing.asked.retain(|own| own.request != request || !own.is_done());
            }
            (Message::ClearPlayedPressed, place) => {
                // What plays now has not played out: it stays.
                let playing = matches!(place, Place::Guest { told, .. } if told.playing.is_some());
                let left: Vec<Played> = self.played.iter().take(usize::from(playing)).cloned().collect();
                self.played_changed = self.played != left;
                self.played = left;
            }
            (Message::KeepPressed(track), Place::Guest { .. }) => return self.keep(track),
            (Message::KeepAllPressed, Place::Guest { .. }) => {
                let tracks: Vec<u32> = self
                    .cells()
                    .into_iter()
                    .filter_map(|cell| match cell {
                        Cell::Keep(track) | Cell::Failed(track, _) => Some(track),
                        _ => None,
                    })
                    .collect();
                return tracks.into_iter().flat_map(|track| self.keep(track)).collect();
            }
            (Message::ReactPressed { play, reaction }, Place::Hosting { plays, me, .. }) => {
                let Some(by) = plays.of(play) else {
                    return Vec::new();
                };
                let me = Some(*me);
                let member = Member {
                    id: me,
                    name: called(&self.name),
                };
                let reactions = reacting::of(by, me).toggled(reaction);
                let told = plays.react(play, member, reactions);
                return told
                    .map(|by| Effect::Room(Command::Reacted { play, by }))
                    .into_iter()
                    .collect();
            }
            (Message::ReactPressed { play, reaction }, Place::Guest { hearing, .. }) => {
                let row = self.played.iter_mut().find(|row| row.play == Some(play));
                if let Some(row) = row.filter(|_| hearing.takes_reactions_to(play)) {
                    let now = row.mine.unwrap_or_else(|| reacting::of(&row.reacted, hearing.me));
                    let reactions = now.toggled(reaction);
                    row.mine = Some(reactions);
                    return vec![Effect::Room(Command::React { play, reactions })];
                }
            }
            (Message::ListenPressed, Place::Guest { hearing, .. }) => {
                if hearing.sound && !hearing.tuned {
                    hearing.tuned = true;
                    hearing.tunes_in = false;
                    hearing.paused = false;
                    return self.drive();
                }
            }
            (Message::KeepingChosen(keeping), _) if keeps == keeping => {}
            (Message::KeepingChosen(keeping), place) => {
                self.keeping = keeping;
                if let Place::Hosting { keeping, .. } = place {
                    *keeping = None;
                }
                let mut effects = vec![Effect::SaveRoomKeeping(keeping)];
                if matches!(place, Place::Hosting { .. }) {
                    effects.push(Effect::Room(Command::Keeping(keeping)));
                }
                return effects;
            }
            (Message::VotesChosen(threshold), _) if votes == threshold => {}
            (Message::VotesChosen(threshold), place) => {
                self.threshold = threshold;
                if let Place::Hosting { threshold, .. } = place {
                    *threshold = None;
                }
                // Where nobody votes, no vote is kept for later.
                if let (Threshold::Off, Place::Hosting { votes, .. }) = (threshold, place) {
                    *votes = voting::Votes::default();
                }
                return vec![Effect::SaveRoomVotes(threshold)];
            }
            (Message::VotePressed { play, skip }, Place::Guest { told, hearing, .. }) => {
                let votes = told.votes.is_some() && hearing.me.is_some();
                if votes && told.play == Some(play) {
                    hearing.voted = skip.then_some(play);
                    return vec![Effect::Room(Command::Vote { play, skip })];
                }
            }
            // Heard from the next room on: this one was entered as it was.
            (Message::OwnChosen(own), _) => {
                if self.own != own {
                    self.own = own;
                    return vec![Effect::SaveRoomOwn(own)];
                }
            }
            (Message::DelayNudged(by), _) => {
                let delay = (self.delay_ms + by).clamp(-delay::MOST, delay::MOST);
                if delay == self.delay_ms {
                    return Vec::new();
                }
                self.delay_ms = delay;
                // Heard where the room is by the new reckoning, at once:
                // the track is loaded anew, as it is set by ear.
                if let Some(hearing) = self.hearing_mut() {
                    hearing.loaded = None;
                    hearing.queued = None;
                }
                let mut effects = vec![Effect::SaveRoomDelay(delay)];
                effects.extend(self.drive());
                return effects;
            }
            (Message::CoverRead { track, cover }, Place::Hosting { covered, .. }) => {
                // Read for a track that plays no more, it is nobody's; and
                // a track without one has had its last one taken down.
                if *covered == Some(track) && cover.is_some() {
                    return vec![Effect::Room(Command::Show(cover))];
                }
            }
            (
                Message::TrackRead {
                    session,
                    track,
                    read,
                },
                Place::Guest { .. },
            ) if session == self.session => return self.read(track, read.map(|read| *read)),
            (
                Message::TrackKept {
                    session,
                    track,
                    kept,
                },
                Place::Guest { hearing, .. },
            ) if session == self.session => {
                let Some(copy) = hearing.copy_mut(track) else {
                    return Vec::new();
                };
                match kept {
                    Ok(_) => {
                        copy.keep = Keep::Kept;
                        return vec![Effect::RoomTrackKept];
                    }
                    Err(error) => copy.keep = Keep::Failed(self::kept(&error, MOST_SAID)),
                }
            }
            (Message::Linked(Event { session, heard }), _) if session == self.session => {
                return self.hear(heard);
            }
            _ => {}
        }
        Vec::new()
    }

    /// Starts the next session, with what was said of the last one gone
    /// and this player's name kept for the next launch when it changed:
    /// what `command` asks of the link under the session's number and the
    /// name.
    fn enter(&mut self, command: impl FnOnce(u64, String) -> Command) -> Vec<Effect> {
        self.said = None;
        self.session += 1;
        let mut effects = Vec::new();
        if self.name != self.saved_name {
            self.saved_name.clone_from(&self.name);
            effects.push(Effect::SaveRoomName(self.name.clone()));
        }
        effects.push(Effect::Room(command(self.session, called(&self.name))));
        effects
    }

    /// Asks the host of the room `invite` is to to be let in; `through` the
    /// friend that has it open, when that is how this player knows of it.
    fn ask_in(&mut self, invite: Invite, through: Option<FriendId>) -> Vec<Effect> {
        self.place = Place::Asking;
        self.joined = Some(invite.clone());
        self.through = through;
        let own = self.own;
        self.enter(|session, name| Command::Join {
            session,
            invite,
            name,
            folder: files::folder(session),
            own,
        })
    }

    /// What the link tells of this session's room. An answer counts only
    /// while it is waited for, and what a room tells only in it.
    fn hear(&mut self, heard: Heard) -> Vec<Effect> {
        match (heard, &mut self.place) {
            (Heard::Opened(Ok(invite)), Place::Opening) => {
                self.place = Place::hosting(invite);
            }
            (Heard::Joined(Ok(entered)), Place::Asking) => {
                let Entered {
                    host,
                    sound,
                    keeping,
                    me,
                    reacts,
                    standing,
                    member,
                    key,
                    hands: _,
                } = entered;
                let proven = standing.friend.map(Proven::id);
                self.place = Place::Guest {
                    host: called(&kept(&host, MOST_NAME)),
                    trust: Trust::new(standing),
                    not_of: self.through.filter(|friend| proven != Some(*friend)),
                    told: Programme::default(),
                    cover: None,
                    member,
                    key,
                    asked: None,
                    estate: None,
                    hearing: Hearing {
                        sound,
                        keeping,
                        me,
                        reacts,
                        // The room takes the player over.
                        tuned: sound,
                        ..Hearing::default()
                    },
                };
                // The user may be looking elsewhere: they are in.
                return vec![Effect::Chime(audio::Chime::JoinRequest)];
            }
            (Heard::Opened(Err(why)), Place::Opening)
            | (Heard::Joined(Err(why)), Place::Asking)
            | (Heard::Ended(why), Place::Guest { .. } | Place::Hosting { .. }) => {
                return self.leave(Some(kept(&why, MOST_SAID)));
            }
            (
                Heard::Asked {
                    peer,
                    name,
                    sound,
                    votes,
                    hands,
                    standing,
                },
                Place::Hosting { asking, guests, .. },
            ) => {
                let known = |known: &Person| known.id == peer;
                if !asking.iter().any(known) && !guests.iter().any(known) {
                    asking.push(Person {
                        id: peer,
                        member: None,
                        name: called(&kept(&name, MOST_NAME)),
                        trust: Trust::new(standing),
                        sound,
                        votes,
                        hands,
                        queueing: Queueing::No,
                    });
                    let mut effects = self.thin_out(peer);
                    // The host may be looking elsewhere: it is to answer.
                    effects.push(Effect::Chime(audio::Chime::JoinRequest));
                    return effects;
                }
            }
            (Heard::LetIn { peer, member }, _) => self.is_member(peer, member),
            (
                Heard::Returned {
                    peer,
                    member,
                    was,
                    name,
                    sound,
                    votes,
                    hands,
                    standing,
                },
                _,
            ) => {
                let person = Person {
                    id: peer,
                    member: Some(member),
                    name: called(&kept(&name, MOST_NAME)),
                    trust: Trust::new(standing),
                    sound,
                    votes,
                    hands,
                    queueing: Queueing::No,
                };
                return self.returned(person, was);
            }
            (Heard::Hands(news), _) => return self.hands(news),
            (Heard::Followed(entered), _) => return self.followed(entered),
            (Heard::Estate(told), Place::Guest { estate, .. }) => *estate = Some(told),
            (Heard::Hosts(invite), _) => return self.hosts(invite),
            (Heard::Reopened(opened), _) => return self.reopened(opened),
            (Heard::Trust { peer, standing, news }, place) => {
                let trust = match place {
                    Place::Hosting { asking, guests, .. } => {
                        let mut people = asking.iter_mut().chain(guests);
                        people.find(|person| person.id == peer).map(|person| &mut person.trust)
                    }
                    Place::Guest { trust, .. } if peer == HOST_PEER => Some(trust),
                    _ => None,
                };
                if let Some(trust) = trust {
                    (trust.standing, trust.news) = (standing, news);
                }
                return self.thin_out(peer);
            }
            (Heard::Left(peer), Place::Hosting { asking, guests, standing, .. }) => {
                standing.forgets(peer);
                asking.retain(|person| person.id != peer);
                let before = guests.len();
                guests.retain(|person| person.id != peer);
                // A guest the host removed is gone already, and unheard.
                let was_in = guests.len() != before;
                let mut effects = self.gone(peer);
                if was_in {
                    effects.insert(0, Effect::Chime(audio::Chime::Left));
                }
                return effects;
            }
            (
                Heard::Requested {
                    peer,
                    request,
                    list,
                    tracks,
                },
                Place::Hosting {
                    guests,
                    requests,
                    sought,
                    ..
                },
            ) => {
                // What is not heard anyway is looked for in no library.
                let asks = (peer, request);
                if let Err(effects) = asking(guests, requests, sought, asks, tracks.len()) {
                    return effects;
                }
                // Looking a library through for hundreds of songs is its
                // own thread's work: the request is taken once it has
                // answered ([`Self::held`]).
                let asked = |track: &Requested| own::asked(&track.song, &track.recording);
                let songs = tracks.iter().map(asked).collect();
                self.last_sought += 1;
                let ticket = self.last_sought;
                sought.push(Sought {
                    ticket,
                    peer,
                    request,
                    list,
                    tracks,
                });
                return vec![Effect::Library(LibraryCommand::FindHeld { ticket, songs })];
            }
            (
                Heard::Fetched {
                    peer,
                    request,
                    index,
                    fetched,
                },
                Place::Hosting { .. },
            ) => return self.fetched(peer, request, index, fetched),
            (Heard::Lets(lets), Place::Guest { hearing, .. }) => {
                hearing.lets = lets;
                // What it picked from is of no use any more.
                if !lets {
                    self.picking = None;
                }
            }
            (Heard::Replied { request, reply }, Place::Guest { hearing, .. }) => {
                let waits = |own: &&mut Own| own.request == request && !own.is_done();
                if let Some(own) = hearing.asked.iter_mut().find(waits) {
                    let missed = match own.tracks {
                        0 | 1 => NOT_QUEUED,
                        _ => NOT_ALL_QUEUED,
                    };
                    own.answer = match reply {
                        Reply::Denied => Answer::Denied,
                        Reply::Accepted => Answer::Sending(0),
                        Reply::Queued => Answer::Queued,
                        Reply::Failed => Answer::Failed(missed.to_owned()),
                    };
                    // The host's last word shows for a while, and then
                    // its row goes.
                    if own.is_done() {
                        return vec![Effect::ForgetRoomAnswer {
                            session: self.session,
                            request,
                            after: ANSWER_SHOWN,
                        }];
                    }
                }
            }
            (Heard::Fetching { request, index }, Place::Guest { hearing, .. }) => {
                let sends = |own: &&mut Own| {
                    own.request == request && matches!(own.answer, Answer::Sending(_))
                };
                if let Some(own) = hearing.asked.iter_mut().find(sends) {
                    own.answer = Answer::Sending(index);
                }
            }
            (Heard::Carrying { size, sent }, Place::Hosting { unsent, .. }) => {
                *unsent = (!sent).then_some(size);
            }
            (Heard::Shown(shown), Place::Guest { cover, .. }) => {
                let uri = |jpeg: Vec<u8>| crate::library::jpeg_data_uri(&jpeg).into();
                *cover = shown.map(uri);
            }
            (
                Heard::Told(programme),
                Place::Guest {
                    told,
                    cover,
                    hearing,
                    ..
                },
            ) => {
                let programme = programme.kept();
                // The cover was the last track's: the next one's is shown
                // once this one is told.
                if programme.playing != told.playing {
                    *cover = None;
                }
                // Let in as what played last still plays, it is the same
                // row; asked for by another, or played again, it is one
                // more.
                let entering = *told == Programme::default();
                let before = std::mem::replace(told, programme);
                let play = told.play;
                // The tags of what plays were edited at the host's: its file
                // goes by what it is called now. One that is still the play
                // before's by its timing is left as it is.
                if let (Some(song), Some(was)) = (&told.playing, &before.playing)
                    && play.is_some()
                    && play == before.play
                    && let Some(timing) = hearing.timing
                    && let Some(copy) = hearing.copy_mut(timing.track)
                    && copy.edited.as_ref().or(copy.told.as_ref()) == Some(was)
                {
                    copy.hear(song);
                }
                hearing.again = play.is_some() && play != hearing.last_play;
                hearing.last_play = play.or(hearing.last_play);
                let counts = told.votes.is_some();
                let voted = hearing.voted.filter(|&voted| Some(voted) == play);
                hearing.voted = voted.filter(|_| counts || hearing.votes_again);
                // Said again as soon as this host takes votes.
                let again = hearing.voted.filter(|_| counts && hearing.votes_again);
                hearing.votes_again &= hearing.voted.is_some() && again.is_none();
                let votes = again.map(|play| Effect::Room(Command::Vote { play, skip: true }));
                let by = told.by.as_ref().map(|by| hearing.called(by));
                // What plays joins what was played as it starts.
                if let Some(song) = told.playing.clone() {
                    let song = self.shown(&song);
                    let both = |last: &Played| play.zip(last.play);
                    let again = |last: &Played| both(last).is_some_and(|(play, last)| play != last);
                    // Its tags changed at the host's as it plays: it is
                    // one play all the same, and what was made of it with
                    // it.
                    let same = |last: &Played| both(last).is_some_and(|(play, last)| play == last);
                    match self.played.first_mut() {
                        Some(last)
                            if same(last)
                                || self.unnamed == Some(last.key) && last.song == song
                                || last.song == song
                                    && (entering || last.by == by)
                                    && !again(last) =>
                        {
                            if last.song != song {
                                self.getting.renamed(&last.song, &song);
                                last.song = song;
                                self.played_changed = true;
                            }
                            last.by = by;
                            last.play = play.or(last.play);
                        }
                        _ => {
                            self.last_played += 1;
                            let key = self.last_played;
                            let played = Played {
                                key,
                                song,
                                by,
                                long: None,
                                play,
                                reacted: Vec::new(),
                                mine: None,
                            };
                            self.played.insert(0, played);
                            self.played.truncate(MOST_PLAYED);
                            self.played_changed = true;
                        }
                    }
                }
                return votes.into_iter().collect();
            }
            (
                Heard::Reacted {
                    peer,
                    play,
                    reactions,
                },
                Place::Hosting { guests, plays, .. },
            ) => {
                // Who it is, is the connection's word and not the guest's.
                if let Some(guest) = guests.iter().find(|guest| guest.id == peer && guest.member.is_some()) {
                    let member = Member {
                        id: guest.member,
                        name: guest.name.clone(),
                    };
                    let told = plays.react(play, member, reactions);
                    return told
                        .map(|by| Effect::Room(Command::Reacted { play, by }))
                        .into_iter()
                        .collect();
                }
            }
            (
                Heard::Voted { peer, play, skip },
                Place::Hosting {
                    guests,
                    told: Some(told),
                    ..
                },
            ) => {
                // On what plays, and by who can: a vote that comes as the
                // track changes is on none.
                let guest = guests.iter().any(|guest| guest.id == peer && guest.votes);
                let play = told.play == Some(play);
                if play && guest && self.threshold() != Threshold::Off
                    && let Place::Hosting { votes, .. } = &mut self.place
                {
                    votes.cast(peer, skip);
                }
            }
            (Heard::Reactions { play, by }, Place::Guest { .. }) => {
                let row = self.played.iter_mut().find(|row| row.play == Some(play));
                if let Some(row) = row {
                    let known = by.into_iter().take(MOST_REACTED).map(|reacted| Reacted {
                        member: Member {
                            id: reacted.member.id,
                            name: called(&kept(&reacted.member.name, MOST_NAME)),
                        },
                        ..reacted
                    });
                    row.reacted = known.collect();
                }
            }
            (Heard::Keeping(keeping), Place::Guest { hearing, .. }) => hearing.keeping = keeping,
            (
                Heard::Offered {
                    track,
                    source,
                    next,
                },
                Place::Guest { hearing, .. },
            ) => {
                hearing.offered = true;
                if next {
                    hearing.following = Some(track);
                }
                if hearing.copy(track).is_none() {
                    let named = hearing.named.iter().find(|(named, _)| *named == track);
                    hearing.copies.push(Copy {
                        track,
                        source,
                        arrived: Arrived::Arriving,
                        told: None,
                        edited: None,
                        read: None,
                        cover: None,
                        about: None,
                        lyrics: None,
                        long: named.and_then(|(_, song)| song.duration_ms),
                        keep: Keep::No,
                        // Until the library was looked through for it.
                        whose: match named {
                            Some(_) => Whose::Asked,
                            None => Whose::Hosts,
                        },
                        own: None,
                    });
                }
                return self.drive();
            }
            (Heard::Follows(next), Place::Guest { hearing, .. }) => {
                hearing.following = next;
                return self.drive();
            }
            (Heard::Gains { track, gains }, Place::Guest { hearing, .. }) => {
                hearing.gains.retain(|(of, _)| *of != track);
                // Not that of what is played, or is about to be.
                let plays = hearing.timing.map(|timing| timing.track);
                let held = [hearing.loaded, hearing.queued].map(|held| held.map(|held| held.track));
                let spare = |(of, _): &(u32, Gains)| plays != Some(*of) && !held.contains(&Some(*of));
                if hearing.gains.len() >= MOST_LEVELED
                    && let Some(oldest) = hearing.gains.iter().position(spare)
                {
                    hearing.gains.remove(oldest);
                }
                hearing.gains.push((track, gains));
            }
            (Heard::Named { track, song }, Place::Guest { hearing, .. }) => {
                // A song said before its file is offered, and once: the
                // library is looked through for it once it is ([`sync`]).
                if hearing.copy(track).is_none()
                    && hearing.named.iter().all(|(named, _)| *named != track)
                {
                    if hearing.named.len() >= MOST_NAMED {
                        hearing.named.remove(0);
                    }
                    hearing.named.push((track, song));
                }
            }
            (Heard::Owned { track, source }, Place::Guest { hearing, .. }) => {
                let session = self.session;
                let Some(copy) = hearing.copy_mut(track) else {
                    return Vec::new();
                };
                // What the room sent whole is what it has.
                let source = source.filter(|_| copy.arrived == Arrived::Arriving);
                let was = std::mem::replace(&mut copy.whose, source.map_or(Whose::Hosts, Whose::Mine));
                let mut effects = Vec::new();
                if was.mine() != copy.whose.mine() {
                    // It says of itself what its own file says, as one
                    // that arrived does.
                    effects.extend(copy.whose.mine().map(|source| Effect::ReadRoomTrack {
                        session,
                        track,
                        path: source.path().to_path_buf(),
                    }));
                    // The engine has the other file of it: this one is
                    // given to it in its place.
                    if hearing.loaded.is_some_and(|loaded| loaded.track == track) {
                        hearing.loaded = None;
                    }
                    if hearing.queued.is_some_and(|queued| queued.track == track) {
                        hearing.queued = None;
                    }
                }
                effects.extend(self.drive());
                return effects;
            }
            (Heard::Refused { track, size }, Place::Guest { hearing, .. }) => {
                if hearing.refused.len() >= MOST_REFUSED {
                    hearing.refused.remove(0);
                }
                hearing.refused.push((track, size));
                return self.drive();
            }
            (Heard::Received { track, whole }, Place::Guest { hearing, .. }) => {
                let Some(copy) = hearing.copy_mut(track) else {
                    return Vec::new();
                };
                if copy.arrived == Arrived::Arriving {
                    copy.arrived = if whole { Arrived::Whole } else { Arrived::Wrong };
                }
                // The room's file is the one it has from here on.
                let mine = std::mem::replace(&mut copy.whose, Whose::Hosts).mine().is_some();
                if whole {
                    // What its own file said of it is not what this one
                    // does.
                    if mine {
                        copy.about = None;
                    }
                    return vec![Effect::ReadRoomTrack {
                        session: self.session,
                        track,
                        path: copy.source.path().to_path_buf(),
                    }];
                }
            }
            (Heard::Withdrawn(track), Place::Guest { .. }) => {
                self.remember_lengths();
                let mut effects = Vec::new();
                if let Some(hearing) = self.hearing_mut() {
                    // The host that sent it is not there to send the rest.
                    if hearing.plays_out == Some(track) {
                        hearing.end();
                        effects.push(Effect::Player(audio::Command::Stop));
                    }
                    hearing.copies.retain(|copy| copy.track != track);
                }
                effects.extend(self.drive());
                return effects;
            }
            (Heard::Timed(timing), Place::Guest { told, hearing, .. }) => {
                let was = std::mem::replace(&mut hearing.timing, timing);
                // The first word of another host is behind only when it is of
                // the song this player just heard the end of.
                if std::mem::take(&mut hearing.unsaid) {
                    let left = hearing.timing.and_then(|timing| hearing.copy(timing.track));
                    let left = left.and_then(|copy| copy.song().or(copy.told.as_ref()));
                    if left.is_none() || left != told.playing.as_ref() {
                        hearing.advanced = None;
                    }
                }
                if timing.is_some() {
                    hearing.ended = None;
                }
                let begins = hearing.again || was.map(|was| was.track) != timing.map(|timing| timing.track);
                // The same track from its start, once more: it is as good as
                // loaded anew, and plays at what is known of it by now.
                if std::mem::take(&mut hearing.again)
                    && let (Some(timing), Some(loaded)) = (timing, &mut hearing.loaded)
                    && loaded.track == timing.track
                    && millis(timing.timeline.position_at(Instant::now())) < READY_MS
                {
                    loaded.settled = false;
                }
                // The track that plays is the one the host last told of.
                if let (Some(timing), Some(song)) = (timing, &told.playing)
                    && let Some(copy) = hearing.copy_mut(timing.track)
                    && (begins || copy.told.is_none())
                {
                    copy.hear(song);
                }
                return self.drive();
            }
            _ => {}
        }
        Vec::new()
    }

    /// The song a row of what played shows for the track the host told
    /// as `told`: what its file's tags say, once that was read.
    fn shown(&self, told: &Song) -> Song {
        let read = self.hearing().and_then(|hearing| {
            let copies = hearing.copies.iter().rev();
            let mut read = copies.filter(|copy| copy.told.as_ref() == Some(told));
            read.find_map(|copy| copy.song().filter(|_| copy.edited.is_none()))
        });
        read.unwrap_or(told).clone()
    }

    /// What a room's track says of itself was read from its file: it is
    /// shown by that from here on, and kept now when that was asked.
    fn read(&mut self, track: u32, read: Option<Received>) -> Vec<Effect> {
        let Some(copy) = self.hearing_mut().and_then(|hearing| hearing.copy_mut(track)) else {
            return Vec::new();
        };
        let Some(read) = read else {
            copy.about = Some(About::default());
            // A file that tells nothing of itself is not kept.
            if copy.keep == Keep::Wanted {
                copy.keep = Keep::Failed(NOT_PLAYABLE.to_owned());
            }
            return Vec::new();
        };
        let told = copy.told.clone();
        let tag = |tag: Option<String>| kept(tag.as_deref().unwrap_or_default(), MOST_TITLE);
        let title = tag(read.title);
        let song = Song {
            title,
            artist: tag(read.artist),
            album: tag(read.album),
            year: read.year,
        };
        copy.cover = read
            .cover
            .map(|jpeg| crate::library::jpeg_data_uri(&jpeg).into());
        copy.read = Some((song, read.extension));
        copy.name();
        // The rest is another player's word as much as its names are.
        let more = |tag: Option<String>| {
            let tag = kept(tag.as_deref().unwrap_or_default(), MOST_TITLE);
            Some(tag).filter(|tag| !tag.is_empty())
        };
        copy.about = Some(About {
            album_artist: more(read.about.album_artist),
            genre: more(read.about.genre),
            composer: more(read.about.composer),
            ..read.about
        });
        copy.lyrics = read.lyrics.map(|mut lyrics| {
            lyrics.lines.truncate(MOST_LINES);
            for line in &mut lyrics.lines {
                line.text = kept(&line.text, MOST_LINE);
            }
            Arc::new(lyrics)
        });
        let wanted = copy.keep == Keep::Wanted;
        // Its rows of what played show what the file says.
        let song = copy.read.as_ref().map(|(song, _)| song.clone());
        if let (Some(told), Some(song)) = (told, song)
            && told != song
        {
            for row in self.played.iter_mut().filter(|row| row.song == told) {
                row.song = song.clone();
                self.played_changed = true;
            }
            self.getting.renamed(&told, &song);
        }
        if wanted {
            return self.keep(track);
        }
        Vec::new()
    }

    /// Keeps a room's track: copied into the library now when its file is
    /// here whole and was read, else once it is.
    fn keep(&mut self, track: u32) -> Vec<Effect> {
        let (session, folder) = (self.session, self.keep_in.clone());
        let Some(hearing) = self.hearing_mut().filter(|hearing| hearing.keeping) else {
            return Vec::new();
        };
        let Some(copy) = hearing.copy_mut(track) else {
            return Vec::new();
        };
        // Its own file is in the library already: nothing is kept of it.
        if matches!(copy.keep, Keep::Saving | Keep::Kept) || copy.whose.mine().is_some() {
            return Vec::new();
        }
        match (copy.arrived, &copy.read) {
            (Arrived::Arriving, _) | (Arrived::Whole, None) => copy.keep = Keep::Wanted,
            (Arrived::Whole, Some((song, Some(extension)))) => {
                let Some(folder) = folder else {
                    copy.keep = Keep::Failed(NOWHERE_TO_KEEP.to_owned());
                    return Vec::new();
                };
                copy.keep = Keep::Saving;
                return vec![Effect::KeepRoomTrack {
                    session,
                    track,
                    from: copy.source.path().to_path_buf(),
                    folder,
                    name: kept::file_name(&song.artist, &song.title),
                    extension,
                }];
            }
            // Not the file the host said, or of no kind the library takes.
            _ => copy.keep = Keep::Failed(NOT_PLAYABLE.to_owned()),
        }
        Vec::new()
    }

    /// Has the engine follow the room: the track the host plays is loaded
    /// where the host has it, the one that follows queued behind it, and
    /// what the engine has of a track that plays no more is dropped.
    fn drive(&mut self) -> Vec<Effect> {
        let (mut ticket, delay_ms) = (self.last_ticket, self.delay_ms);
        let Some(hearing) = self.hearing_mut() else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        let drop_loaded = |hearing: &mut Hearing, effects: &mut Vec<Effect>| {
            if hearing.loaded.take().is_some() {
                effects.push(Effect::Player(audio::Command::Stop));
            }
            hearing.queued = None;
            hearing.waiting = false;
            hearing.heard = false;
        };
        if !hearing.sound || !hearing.tuned || hearing.ended.is_some() {
            return effects;
        }
        if let Some(out) = hearing.plays_out
            && hearing.loaded.is_some_and(|loaded| loaded.track == out)
        {
            // One that is paused elsewhere cuts no song short, and one whose
            // file is still looked for leaves no silence.
            let ready = |timing: Timing| {
                let copy = hearing.copy(timing.track);
                timing.track == out
                    || timing.timeline.playing
                        && copy.is_some_and(|copy| copy.arrived != Arrived::Unplayable && copy.whose != Whose::Asked)
            };
            if hearing.unsaid || !hearing.timing.is_some_and(ready) {
                return effects;
            }
        }
        hearing.plays_out = None;
        let timing = hearing.timing.map(|timing| Timing {
            timeline: sooner(timing.timeline, delay_ms),
            ..timing
        });
        let Some(Timing { track, timeline }) = timing else {
            // Nothing plays in the room.
            drop_loaded(hearing, &mut effects);
            hearing.position_ms = 0;
            hearing.duration_ms = None;
            return effects;
        };
        let playable = |copy: &&Copy| copy.arrived != Arrived::Unplayable && copy.whose != Whose::Asked;
        // The engine went on to the queued track as the one before ran
        // out, and the host's word is still of that one: it is late, and
        // nothing is loaded for it.
        let ahead = hearing.loaded.filter(|loaded| loaded.track != track);
        let late = hearing
            .advanced
            .is_some_and(|since| since.elapsed() < ADVANCE_PATIENCE);
        // There is no word of a host that is gone.
        let late = late || hearing.away();
        if ahead.is_none() || !late {
            hearing.advanced = None;
        }
        if let Some(loaded) = ahead.filter(|_| hearing.advanced.is_some() || hearing.away()) {
            return self.queue_following(loaded.track, ticket, effects);
        }
        let Some(source) = hearing.copy(track).filter(playable).map(Copy::played) else {
            // Its file is not offered, too long to be sent, cannot be
            // played, or may be one this player has itself, which is
            // known in a moment: shown where the host says it is, and
            // not heard.
            drop_loaded(hearing, &mut effects);
            hearing.position_ms = millis(timeline.position_at(Instant::now()));
            return effects;
        };
        match (hearing.loaded, hearing.queued) {
            (Some(loaded), _) if loaded.track == track => {
                let ticket = loaded.ticket;
                effects.push(Effect::Player(audio::Command::Follow { ticket, timeline }));
            }
            // The host went on to the track that was queued: so does the
            // engine, by itself or told now.
            (_, Some(queued)) if queued.track == track => {
                hearing.loaded = Some(queued);
                hearing.queued = None;
                hearing.position_ms = 0;
                hearing.duration_ms = None;
                let ticket = queued.ticket;
                effects.push(Effect::Player(audio::Command::Follow { ticket, timeline }));
            }
            _ => {
                ticket += 1;
                hearing.loaded = Some(Loaded::new(track, TICKETS + ticket));
                hearing.queued = None;
                hearing.waiting = false;
                (hearing.heard, hearing.apart) = (false, 0);
                hearing.position_ms = millis(timeline.position_at(Instant::now()));
                hearing.duration_ms = None;
                effects.push(Effect::Player(audio::Command::Stream {
                    ticket: TICKETS + ticket,
                    source,
                    timeline,
                }));
                if hearing.paused {
                    effects.push(Effect::Player(audio::Command::Pause));
                }
            }
        }
        self.queue_following(track, ticket, effects)
    }

    /// Has the engine hold, behind the room's track `track` that it has,
    /// the one the host offered as what follows, once its file is offered;
    /// `ticket` is the last one given out, and `effects` what the engine
    /// is asked already.
    fn queue_following(&mut self, track: u32, mut ticket: u64, mut effects: Vec<Effect>) -> Vec<Effect> {
        let Some(hearing) = self.hearing_mut() else {
            return effects;
        };
        let playable = |copy: &&Copy| copy.arrived != Arrived::Unplayable && copy.whose != Whose::Asked;
        let following = hearing.following.filter(|&next| next != track);
        let queued = hearing.queued.map(|queued| queued.track);
        // The host is in another play, and says what follows that one before
        // where it is: what is queued here may be that play, a moment before
        // the engine goes on to it without a gap.
        if following != queued && !(hearing.again && queued.is_some()) {
            let source = following
                .and_then(|next| hearing.copy(next).filter(playable))
                .map(Copy::played);
            match (following, source) {
                (Some(next), Some(source)) => {
                    ticket += 1;
                    hearing.queued = Some(Loaded::new(next, TICKETS + ticket));
                    effects.push(Effect::Player(audio::Command::QueueStream {
                        ticket: TICKETS + ticket,
                        source,
                    }));
                }
                _ if queued.is_some() => {
                    hearing.queued = None;
                    effects.push(Effect::Player(audio::Command::Unqueue));
                }
                _ => {}
            }
        }
        self.last_ticket = ticket;
        effects
    }

    /// Takes what the engine reported of a room's track. A file of this
    /// player's own that fails, at its start or in the middle of it, is
    /// given up for the room's: the host is asked for that, and it is
    /// played from where the room is once enough of it is here.
    pub(super) fn report(&mut self, event: audio::Event) -> Vec<Effect> {
        let effects = self.hear_engine(event);
        self.row_what_is_heard();
        effects
    }

    fn hear_engine(&mut self, event: audio::Event) -> Vec<Effect> {
        let delay_ms = self.delay_ms;
        let Some(hearing) = self.hearing_mut() else {
            return Vec::new();
        };
        let mut failed = None;
        let loaded = |hearing: &Hearing, ticket: u64| {
            hearing.loaded.is_some_and(|loaded| loaded.ticket == ticket)
        };
        match event {
            audio::Event::Started { ticket, duration } => {
                // The engine went on to the queued track by itself.
                if let Some(queued) = hearing.queued.filter(|queued| queued.ticket == ticket) {
                    hearing.loaded = Some(queued);
                    hearing.queued = None;
                    hearing.position_ms = 0;
                    hearing.advanced = Some(Instant::now());
                }
                if loaded(hearing, ticket) {
                    hearing.duration_ms = duration.map(millis);
                    let track = hearing.loaded.map(|loaded| loaded.track);
                    if let Some(copy) = track.and_then(|track| hearing.copy_mut(track))
                        && duration.is_some()
                    {
                        copy.long = duration.map(millis);
                    }
                }
            }
            audio::Event::Position { ticket, position } if loaded(hearing, ticket) => {
                hearing.position_ms = millis(position);
                if let Some(loaded) = &mut hearing.loaded {
                    loaded.settled = true;
                }
                hearing.heard = true;
                // Where the room is in this track; not while the host's word
                // is still of the one before.
                let track = hearing.loaded.map(|loaded| loaded.track);
                let timing = hearing.timing.filter(|timing| Some(timing.track) == track);
                let apart = timing.is_some_and(|timing| {
                    let room = sooner(timing.timeline, delay_ms).position_at(Instant::now());
                    millis(room).abs_diff(hearing.position_ms) > MOST_APART_MS
                });
                hearing.apart = if apart { hearing.apart.saturating_add(1) } else { 0 };
            }
            // The rest of it does not come any more.
            audio::Event::Waiting { ticket, waiting: true }
                if loaded(hearing, ticket)
                    && hearing.plays_out.and_then(|track| hearing.copy(track)).is_some_and(|copy| {
                        copy.whose.mine().is_none() && copy.arrived == Arrived::Arriving
                    }) =>
            {
                hearing.end();
                let mut effects = vec![Effect::Player(audio::Command::Stop)];
                effects.extend(self.drive());
                return effects;
            }
            audio::Event::Waiting { ticket, waiting } if loaded(hearing, ticket) => {
                hearing.waiting = waiting;
            }
            // No host says what comes after it.
            audio::Event::Finished { ticket }
                if loaded(hearing, ticket) && (hearing.plays_out.is_some() || hearing.away()) =>
            {
                hearing.end();
                return self.drive();
            }
            audio::Event::Failed { ticket, error } if loaded(hearing, ticket) => {
                let track = hearing.loaded.take().map(|loaded| loaded.track);
                hearing.queued = None;
                hearing.waiting = false;
                if let Some(copy) = track.and_then(|track| hearing.copy_mut(track)) {
                    if copy.whose.give_up_mine() {
                        crate::platform::report_error(&format!(
                            "An own copy of a room's track failed: {error}"
                        ));
                        copy.clear_read();
                        failed = track;
                    } else {
                        crate::platform::report_error(&format!("A room's track failed: {error}"));
                        copy.arrived = Arrived::Unplayable;
                    }
                }
            }
            // The file queued behind what plays, which only one of this
            // player's own is said to have failed.
            audio::Event::Failed { ticket, error }
                if hearing.queued.is_some_and(|queued| queued.ticket == ticket) =>
            {
                let track = hearing.queued.take().map(|queued| queued.track);
                if let Some(copy) = track.and_then(|track| hearing.copy_mut(track))
                    && copy.whose.give_up_mine()
                {
                    crate::platform::report_error(&format!(
                        "An own copy of a room's track failed: {error}"
                    ));
                    copy.clear_read();
                    failed = track;
                }
            }
            _ => {}
        }
        let Some(track) = failed else {
            return Vec::new();
        };
        // Its rows of what played go by what the host told again, until
        // the host's file says what it is.
        let copy = hearing.copy_mut(track);
        if let Some((Some((read, _)), Some(told))) = copy.map(|copy| (copy.read.take(), copy.told.clone()))
            && read != told
        {
            for row in self.played.iter_mut().filter(|row| row.song == read) {
                row.song = told.clone();
                self.played_changed = true;
            }
            self.getting.renamed(&read, &told);
        }
        let mut effects = vec![Effect::Room(Command::Own { track, mine: None })];
        effects.extend(self.drive());
        effects
    }

    /// The bar's play and pause, for a guest that listens to its room:
    /// pausing stops hearing it here, and playing hears it again where it
    /// is by then. None when the bar is not the room's.
    pub(super) fn toggle(&mut self) -> Option<Vec<Effect>> {
        let hearing = self.hearing_mut().filter(|hearing| hearing.tuned)?;
        hearing.paused = !hearing.paused;
        let command = if hearing.paused {
            audio::Command::Pause
        } else {
            audio::Command::Play
        };
        let loaded = hearing.loaded.is_some();
        Some(loaded.then_some(Effect::Player(command)).into_iter().collect())
    }

    /// The guest went on to music of its own: the engine is that music's.
    pub(super) fn tune_out(&mut self) {
        if let Some(hearing) = self.hearing_mut() {
            hearing.tuned = false;
            hearing.tunes_in = false;
            hearing.paused = false;
            hearing.loaded = None;
            hearing.queued = None;
            hearing.advanced = None;
            hearing.waiting = false;
            (hearing.plays_out, hearing.ended, hearing.unsaid) = (None, None, false);
        }
    }

    /// The library answered what it was asked under `ticket`: the request
    /// of a guest that waited for it is heard now, with `holds` the
    /// library's own track of each track asked for, where it has one;
    /// those are queued as the host's own, and not fetched.
    ///
    /// Whatever the link told meanwhile came before it, so it is heard by
    /// the room as that is now ([`asking`]): turned down when its guest
    /// left or is let no more, and not at all when the room it was asked
    /// in is no more.
    pub(super) fn held(&mut self, ticket: u64, holds: Vec<Option<i64>>) -> Vec<Effect> {
        let Place::Hosting {
            guests,
            requests,
            last_request,
            sought,
            ..
        } = &mut self.place
        else {
            return Vec::new();
        };
        let Some(at) = sought.iter().position(|sought| sought.ticket == ticket) else {
            return Vec::new();
        };
        let Sought {
            peer,
            request,
            list,
            tracks,
            ..
        } = sought.remove(at);
        let guest = match asking(guests, requests, sought, (peer, request), tracks.len()) {
            Ok(guest) => guest,
            Err(effects) => return effects,
        };
        *last_request += 1;
        let key = *last_request;
        // One for each track, in the order asked; a track it said
        // nothing of is fetched as one it has not.
        let mut holds = holds.into_iter();
        // Another player's word, as its name is.
        let mut wanted = |track: Requested| Wanted {
            song: Song {
                title: kept(&track.song.title, MOST_TITLE),
                artist: kept(&track.song.artist, MOST_TITLE),
                album: kept(&track.song.album, MOST_TITLE),
                year: track.song.year,
            },
            size: track.size,
            fate: holds.next().flatten().map_or(Fate::Waiting, Fate::Held),
        };
        let list = list.map(|name| match kept(name.trim(), MOST_TITLE) {
            name if name.is_empty() => LISTLESS.to_owned(),
            name => name,
        });
        let takes = guest.queueing.takes(list.is_some());
        requests.push(Asked {
            key,
            peer,
            request,
            by: guest.called().to_owned(),
            member: guest.member,
            list,
            tracks: tracks.into_iter().map(&mut wanted).collect(),
            progress: Progress::Asked,
            why: None,
        });
        if takes {
            return self.take(key);
        }
        Vec::new()
    }

    /// Takes the request of `key`, which waits for the host's word: its
    /// guest is told, and its files are fetched, the first of them now.
    /// Without a folder to take them in, it fails.
    fn take(&mut self, key: u64) -> Vec<Effect> {
        // What the library has all of needs none.
        let held = |asked: &Asked| asked.tracks.iter().all(|track| matches!(track.fate, Fate::Held(_)));
        let folder = self.keep_in.is_some();
        let Place::Hosting { requests, .. } = &mut self.place else {
            return Vec::new();
        };
        let waits = |asked: &&mut Asked| asked.key == key && asked.progress == Progress::Asked;
        let Some(asked) = requests.iter_mut().find(waits) else {
            return Vec::new();
        };
        let reply = |asked: &Asked, reply| {
            Effect::Room(Command::Reply {
                peer: asked.peer,
                request: asked.request,
                reply,
            })
        };
        if !folder && !held(asked) {
            for track in &mut asked.tracks {
                track.fate = Fate::Failed;
            }
            asked.progress = Progress::Failed(asked.failure(NOWHERE_TO_TAKE));
            return vec![reply(asked, Reply::Denied)];
        }
        asked.progress = Progress::Taken;
        let mut effects = vec![reply(asked, Reply::Accepted)];
        effects.extend(self.fetch());
        effects
    }

    /// Has the link fetch the next file of what was taken, from every
    /// guest it fetches none from: a guest sends one file at a time.
    fn fetch(&mut self) -> Vec<Effect> {
        let session = self.session;
        let Place::Hosting {
            requests, fetched, ..
        } = &mut self.place
        else {
            return Vec::new();
        };
        let fetching = |asked: &&Asked| {
            asked.tracks.iter().any(|track| track.fate == Fate::Fetching)
        };
        let mut busy: Vec<u64> = requests.iter().filter(fetching).map(|asked| asked.peer).collect();
        let mut effects = Vec::new();
        for asked in requests.iter_mut().filter(|asked| asked.progress == Progress::Taken) {
            if busy.contains(&asked.peer) {
                continue;
            }
            let next = asked.tracks.iter().position(|track| track.fate == Fate::Waiting);
            let next = next.and_then(|index| Some((index, u32::try_from(index).ok()?)));
            let Some((index, told)) = next else {
                continue;
            };
            asked.tracks[index].fate = Fate::Fetching;
            busy.push(asked.peer);
            *fetched = true;
            effects.push(Effect::Room(Command::Fetch {
                peer: asked.peer,
                request: asked.request,
                index: told,
                to: asked.fetched_to(session, index),
            }));
        }
        effects
    }

    /// What came of fetching the file of a request's track: here, it is
    /// put in the library; and the next file is fetched either way.
    fn fetched(
        &mut self,
        peer: u64,
        request: u32,
        index: u32,
        fetched: Result<(), String>,
    ) -> Vec<Effect> {
        let (session, folder) = (self.session, self.keep_in.clone());
        let Place::Hosting { requests, .. } = &mut self.place else {
            return Vec::new();
        };
        // Dismissed meanwhile, what came of it goes with the room's files.
        let asked = |asked: &&mut Asked| asked.peer == peer && asked.request == request;
        let Some(asked) = requests.iter_mut().find(asked) else {
            return Vec::new();
        };
        let at = index as usize;
        let from = asked.fetched_to(session, at);
        let key = asked.key;
        let track = asked.tracks.get_mut(at);
        let Some(track) = track.filter(|track| track.fate == Fate::Fetching) else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        match (fetched, folder) {
            (Ok(()), Some(folder)) => {
                track.fate = Fate::Filing;
                effects.push(Effect::FileRoomRequest {
                    session,
                    key,
                    index,
                    from,
                    folder,
                    title: track.song.title.clone(),
                });
            }
            (Ok(()), None) => {
                track.fate = Fate::Failed;
                asked.why.get_or_insert(NOWHERE_TO_TAKE.to_owned());
            }
            (Err(why), _) => {
                track.fate = Fate::Failed;
                asked.why.get_or_insert(kept(&why, MOST_SAID));
            }
        }
        effects.extend(self.fetch());
        effects.extend(self.settle());
        effects
    }

    /// The guest `peer` is in the room no more: what it asked for and the
    /// host had not taken goes, and what was taken is done with as far as
    /// it came.
    fn gone(&mut self, peer: u64) -> Vec<Effect> {
        let Place::Hosting {
            requests, votes, ..
        } = &mut self.place
        else {
            return Vec::new();
        };
        votes.cast(peer, false);
        requests.retain(|asked| asked.peer != peer || asked.progress != Progress::Asked);
        let cut = |asked: &&mut Asked| asked.peer == peer && asked.progress == Progress::Taken;
        for asked in requests.iter_mut().filter(cut) {
            let left = format!("{} left the room.", asked.by);
            for track in &mut asked.tracks {
                if matches!(track.fate, Fate::Waiting | Fate::Fetching) {
                    track.fate = Fate::Failed;
                    asked.why.get_or_insert_with(|| left.clone());
                }
            }
        }
        self.settle()
    }

    /// The files a guest sent that are in the library's folder and wait for
    /// the library to know them, and the tracks the library had all along
    /// of what was taken, each with its request's key and its place in
    /// it: those before which all of their request is queued or failed, as
    /// a request's tracks are queued in their order.
    fn filed(&self) -> Vec<(u64, usize, Here)> {
        let Place::Hosting { requests, .. } = &self.place else {
            return Vec::new();
        };
        let settled = |track: &(usize, &Wanted)| {
            matches!(track.1.fate, Fate::Queued(_) | Fate::Failed)
        };
        let filed = |asked: &Asked| {
            let tracks = asked.tracks.iter().enumerate().skip_while(settled);
            let filed = tracks.map_while(|(index, track)| match &track.fate {
                Fate::Filed(path) => Some((asked.key, index, Here::Filed(path.clone()))),
                Fate::Held(id) => Some((asked.key, index, Here::Held(*id))),
                _ => None,
            });
            filed.collect::<Vec<_>>()
        };
        let taken = requests.iter().filter(|asked| asked.progress == Progress::Taken);
        taken.flat_map(filed).collect()
    }

    /// The library has the track of `key` at `index` no more: its file is
    /// fetched from the guest who asked for it after all.
    fn unheld(&mut self, key: u64, index: usize) {
        let folder = self.keep_in.is_some();
        let Place::Hosting { requests, .. } = &mut self.place else {
            return;
        };
        let Some(asked) = requests.iter_mut().find(|asked| asked.key == key) else {
            return;
        };
        let Some(track) = asked.tracks.get_mut(index) else {
            return;
        };
        // Which takes a folder to put it in, as any file of a guest's.
        if folder {
            track.fate = Fate::Waiting;
        } else {
            track.fate = Fate::Failed;
            asked.why.get_or_insert(NOWHERE_TO_TAKE.to_owned());
        }
    }

    /// Has the link tell the guests that may have them what songs the
    /// files it sends are, when this player hosts and they are not what
    /// it was last told.
    fn tell_songs(&mut self, now: Vec<(PathBuf, TrackIdentity)>) -> Option<Effect> {
        let Place::Hosting { named, .. } = &mut self.place else {
            return None;
        };
        if *named == now {
            return None;
        }
        named.clone_from(&now);
        Some(Effect::Room(Command::Name(now)))
    }

    /// The file of track `index` of the request of `key` is the library's
    /// track `id`, and in the queue.
    fn queued(&mut self, key: u64, index: usize, id: i64) {
        let Place::Hosting { requests, .. } = &mut self.place else {
            return;
        };
        let asked = requests.iter_mut().find(|asked| asked.key == key);
        if let Some(track) = asked.and_then(|asked| asked.tracks.get_mut(index)) {
            track.fate = Fate::Queued(id);
        }
    }

    /// Is done with the requests every track of which is queued or failed:
    /// its guest is told, and a playlist is made the host's own of the
    /// tracks of it that came. One all of which is queued has no row any
    /// more; one that is not stays, and says why.
    fn settle(&mut self) -> Vec<Effect> {
        let Place::Hosting { requests, .. } = &mut self.place else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        requests.retain_mut(|asked| {
            let settled = |track: &Wanted| matches!(track.fate, Fate::Queued(_) | Fate::Failed);
            if asked.progress != Progress::Taken || !asked.tracks.iter().all(settled) {
                return true;
            }
            // A track that is in it twice is in the playlist once.
            let mut queued: Vec<i64> = Vec::new();
            for track in &asked.tracks {
                if let Fate::Queued(id) = track.fate
                    && !queued.contains(&id)
                {
                    queued.push(id);
                }
            }
            let whole = asked.tracks.iter().all(|track| track.fate != Fate::Failed);
            if let Some(name) = asked.list.clone().filter(|_| !queued.is_empty()) {
                effects.push(Effect::Library(LibraryCommand::CreatePlaylist {
                    name,
                    tracks: queued,
                }));
            }
            effects.push(Effect::Room(Command::Reply {
                peer: asked.peer,
                request: asked.request,
                reply: if whole { Reply::Queued } else { Reply::Failed },
            }));
            if !whole {
                let why = asked.why.take().unwrap_or_else(|| NOT_QUEUED.to_owned());
                asked.progress = Progress::Failed(asked.failure(&why));
            }
            !whole
        });
        effects
    }

    /// Asks the host to queue `tracks` of this player's, each with where
    /// its file is, as the playlist `list` when one is named; or, when
    /// they cannot be sent, says why, for as long as a host's last word
    /// shows. Its row shows it as `title` over `byline`. What it was picked
    /// from closes.
    fn ask(
        &mut self,
        (title, byline): (String, String),
        list: Option<String>,
        tracks: Result<Vec<(Requested, PathBuf)>, String>,
    ) -> Vec<Effect> {
        self.picking = None;
        let session = self.session;
        let Some(hearing) = self.hearing_mut().filter(|hearing| hearing.lets) else {
            return Vec::new();
        };
        // The oldest row the host is done with makes way.
        while hearing.asked.len() >= MOST_OWN {
            let Some(done) = hearing.asked.iter().position(Own::is_done) else {
                break;
            };
            hearing.asked.remove(done);
        }
        let waiting = hearing.asked.iter().filter(|own| !own.is_done()).count();
        let tracks = tracks.and_then(|tracks| match waiting < MOST_REQUESTS {
            true => Ok(tracks),
            false => Err(TOO_MANY.to_owned()),
        });
        hearing.last_request += 1;
        let request = hearing.last_request;
        let own = |tracks: usize, answer| Own {
            request,
            title,
            byline,
            tracks,
            answer,
        };
        match tracks {
            Ok(tracks) => {
                hearing.asked.push(own(tracks.len(), Answer::Asked));
                vec![Effect::Room(Command::Request {
                    request,
                    list,
                    tracks,
                })]
            }
            Err(why) => {
                hearing.asked.push(own(0, Answer::Failed(why)));
                vec![Effect::ForgetRoomAnswer {
                    session,
                    request,
                    after: ANSWER_SHOWN,
                }]
            }
        }
    }

    /// Outside again: the files the room sent go with it.
    fn leave(&mut self, said: Option<String>) -> Vec<Effect> {
        let offered = self.hearing().is_some_and(|hearing| hearing.offered);
        let offered = offered || matches!(self.place, Place::Hosting { fetched: true, .. });
        self.remember_lengths();
        self.place = Place::Outside;
        self.picking = None;
        self.said = said;
        // Who asked for what, and what was made of it, goes with the room.
        for played in &mut self.played {
            played.by = None;
            played.play = None;
            played.reacted.clear();
            played.mine = None;
        }
        if offered {
            vec![Effect::ClearRoomFiles(files::folder(self.session))]
        } else {
            Vec::new()
        }
    }

    /// The app is about to go: the room this player opens, hosts, asks to
    /// be let into or is in is left, so that the link tells the others now.
    pub(super) fn close(&mut self) -> Vec<Effect> {
        self.update(Message::LeaveConfirmed(self.session))
    }

    /// Has the link tell the guests `now`, when this player hosts and it
    /// is not what the link was last given.
    fn tell(&mut self, now: Programme) -> Option<Effect> {
        let Place::Hosting { told, .. } = &mut self.place else {
            return None;
        };
        if told.as_ref() == Some(&now) {
            return None;
        }
        *told = Some(now.clone());
        Some(Effect::Room(Command::Tell(now)))
    }

    /// Who asked for the queue's entry of this key, when that is a guest of
    /// the room this player hosts, in it still or not.
    pub(super) fn adder(&self, entry: u64) -> Option<&Member> {
        match &self.place {
            Place::Hosting { added, .. } => added.get(&entry),
            _ => None,
        }
    }

    /// What that guest is called here.
    pub(super) fn added(&self, entry: u64) -> Option<String> {
        self.adder(entry).map(|member| self.called(member))
    }

    /// Whether anything in the queue was asked for by a guest of the room
    /// this player hosts.
    pub(super) fn has_added(&self) -> bool {
        matches!(&self.place, Place::Hosting { added, .. } if !added.is_empty())
    }

    /// Forgets who asked for the entries that are in `queue` no more, when
    /// it changed since that was last looked at.
    fn settle_added(&mut self, queue: &super::queue::State) {
        let Place::Hosting { added, added_at, .. } = &mut self.place else {
            return;
        };
        if added.is_empty() || *added_at == queue.revision() {
            return;
        }
        *added_at = queue.revision();
        let queued = queue.entries().iter().map(|entry| entry.key);
        let queued: HashSet<u64> = queued.filter(|key| added.contains_key(key)).collect();
        added.retain(|key, _| queued.contains(key));
    }

    /// The number of what plays in the room this player hosts, `listen`
    /// naming it among this player's own listens
    /// ([`super::playback::State::listen`]): the next one, when it is
    /// another than the last.
    fn play_of(&mut self, listen: u64) -> Option<u64> {
        let Place::Hosting {
            play,
            plays,
            votes,
            ..
        } = &mut self.place
        else {
            return None;
        };
        match play {
            Some((last, number)) if *last == listen => Some(*number),
            _ => {
                let number = play.map_or(1, |(_, number)| number + 1);
                *play = Some((listen, number));
                plays.begins(number);
                *votes = voting::Votes::default();
                Some(number)
            }
        }
    }

    /// How many of the guests that can vote want what plays skipped, and
    /// how many it takes: none while nobody can.
    fn tally(&self) -> Option<Tally> {
        let Place::Hosting { guests, votes, .. } = &self.place else {
            return None;
        };
        votes.tally(self.threshold(), voters(guests))
    }

    /// Takes `track` to be the one whose cover the guests are shown, when
    /// this player hosts: whether it was another, or none, until now.
    fn show(&mut self, track: Option<i64>) -> bool {
        match &mut self.place {
            Place::Hosting { covered, .. } if *covered != track => {
                *covered = track;
                true
            }
            _ => false,
        }
    }

    /// Whether these are the files the link was last given to send, of
    /// what plays and of what follows: none are, of a player that hosts
    /// no room.
    fn carries(&self, playing: Option<&std::path::Path>, next: Option<&std::path::Path>) -> bool {
        match &self.place {
            Place::Hosting { carried, .. } => {
                carried.0.as_deref() == playing && carried.1.as_deref() == next
            }
            _ => false,
        }
    }

    /// Has the link send the guests the files of what plays and of what
    /// follows, when this player hosts. Whether they are the ones the
    /// link was last given is asked first, by whoever has them carried
    /// ([`Self::carries`]).
    fn carry(&mut self, playing: Option<PathBuf>, next: Option<PathBuf>) -> Option<Effect> {
        let Place::Hosting {
            carried, unsent, ..
        } = &mut self.place
        else {
            return None;
        };
        if carried.0 != playing {
            // Whether it is sent is told once the link has looked at it.
            *unsent = None;
        }
        *carried = (playing.clone(), next.clone());
        Some(Effect::Room(Command::Carry { playing, next }))
    }
}

impl Hearing {
    fn copy(&self, track: u32) -> Option<&Copy> {
        self.copies.iter().find(|copy| copy.track == track)
    }

    fn copy_mut(&mut self, track: u32) -> Option<&mut Copy> {
        self.copies.iter_mut().find(|copy| copy.track == track)
    }

    /// The file of what plays in the room now: of what is heard of it, which
    /// the host's word may be behind.
    fn playing(&self) -> Option<&Copy> {
        let heard = self.loaded.filter(|_| self.tuned).map(|loaded| loaded.track);
        self.copy(heard.or(self.timing.map(|timing| timing.track))?)
    }

    /// Whether what is heard is not the track the host last said where it
    /// is in.
    fn is_ahead(&self) -> bool {
        let said = self.timing.map(|timing| timing.track);
        self.tuned && self.loaded.is_some_and(|loaded| Some(loaded.track) != said)
    }

    /// What that track is called, when it is known here.
    fn ahead_as(&self) -> Option<&Song> {
        let copy = self.playing().filter(|_| self.is_ahead())?;
        copy.song().or(copy.told.as_ref())
    }

    /// What the engine had ended, and nothing comes after it.
    fn end(&mut self) {
        let ended = self.loaded.take().map(|loaded| loaded.track);
        // The host that is there plays already, which is not here yet.
        let goes_on = !self.away() && !self.unsaid && self.timing.is_some();
        self.ended = ended.filter(|_| !goes_on);
        (self.queued, self.plays_out, self.advanced) = (None, None, None);
        (self.waiting, self.heard) = (false, false);
        (self.position_ms, self.duration_ms) = (0, None);
    }

    /// How long the track a row shows as `song` is, in milliseconds.
    fn length(&self, song: &Song) -> Option<u64> {
        let copy = self.copies.iter().rev().find(|copy| copy.is(song))?;
        copy.length()
    }
}

impl Copy {
    /// Whether this is the file of the track a row shows as `song`: one
    /// that played, as a file that only waits to follow has no row.
    fn is(&self, song: &Song) -> bool {
        self.told.is_some() && (self.told.as_ref() == Some(song) || self.song() == Some(song))
    }

    /// How long the track is, in milliseconds, once that is known.
    fn length(&self) -> Option<u64> {
        let read = self.about.as_ref().and_then(|about| about.duration_ms);
        crate::library::known_ms(read.or(self.long))
    }

    /// What the track is called, when that is not simply what the host told
    /// as it began: by the host's newer word, or by its file's own tags.
    fn song(&self) -> Option<&Song> {
        self.edited.as_ref().or(self.read.as_ref().map(|(read, _)| read))
    }

    /// The host says the track that plays, this one, is `song`.
    fn hear(&mut self, song: &Song) {
        match &self.told {
            Some(told) => self.edited = Some(song).filter(|song| *song != told).cloned(),
            None => self.told = Some(song.clone()),
        }
        self.name();
    }

    /// Has a file without a name go by the one the host told.
    fn name(&mut self) {
        if let (Some((read, _)), Some(told)) = (&mut self.read, &self.told)
            && read.title.is_empty()
        {
            read.title.clone_from(&told.title);
        }
    }

    /// The file of it that is played: this player's own, when it has one.
    fn played(&self) -> Arriving {
        self.whose.mine().unwrap_or(&self.source).clone()
    }

    /// Forgets what a file of it said of itself, but for its name, which
    /// its rows of what played go by: another one is played.
    fn clear_read(&mut self) {
        self.cover = None;
        self.about = None;
        self.lyrics = None;
    }

    /// What a row of what played offers of this file.
    fn cell(&self) -> Cell {
        if self.whose.mine().is_some() {
            return Cell::Own;
        }
        match (&self.keep, self.arrived) {
            (Keep::Kept, _) => Cell::Kept,
            (Keep::Wanted | Keep::Saving, _) => Cell::Keeping,
            (Keep::Failed(why), Arrived::Whole) => Cell::Failed(self.track, why.clone()),
            (Keep::No, Arrived::Arriving) => Cell::Receiving,
            (Keep::No, Arrived::Whole) => Cell::Keep(self.track),
            _ => Cell::None,
        }
    }
}

fn millis(time: std::time::Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

/// Has the room this player hosts told what plays now and who is in it,
/// when either changed: the link tells who is in, and who is let in later.
/// When what plays is another track, the cover of the last one is taken
/// down at once and its own read for the guests ([`Message::CoverRead`]),
/// and the link is given the file of what plays, and of what follows, to
/// send them.
pub(super) fn sync(model: &mut Model) -> Vec<Effect> {
    // Kept tracks go in the first folder the library was made of.
    model.room.keep_in = super::access::home(model.folders.iter(), None)
        .map(|folder| folder.join(kept::FOLDER));
    if model.room.stage() == Stage::Guest {
        let mut effects = answer(model);
        effects.extend(level(model));
        return effects;
    }
    // What this player's library plays is not the room's while that is on
    // its way.
    if model.room.stage() != Stage::Hosting || model.room.takes_over() {
        return Vec::new();
    }
    model.room.settle_added(&model.queue);
    let playing = model.current_track().map(Song::of);
    let current = model.queue.current().filter(|_| playing.is_some());
    let by = current.and_then(|entry| model.room.adder(entry.key)).cloned();
    let listen = model.playback.listen().filter(|_| playing.is_some());
    let play = listen.and_then(|listen| model.room.play_of(listen));
    // One that is only there, paused, makes nothing old news.
    if let Some(play) = play.filter(|_| model.playback.transport() == Transport::Playing)
        && let Place::Hosting { standing, .. } = &mut model.room.place
    {
        standing.plays(play);
    }
    let guests = model.room.guests().iter();
    let now = Programme {
        playing,
        play,
        by,
        votes: play.and_then(|_| model.room.tally()),
        people: guests
            .map(|guest| Member {
                id: guest.member,
                name: guest.name.clone(),
            })
            .collect(),
    };
    // What plays is told before its cover is shown.
    let mut effects: Vec<Effect> = model.room.tell(now).into_iter().collect();
    let track = model.current_track().map(|track| track.id);
    if model.room.show(track) {
        effects.push(Effect::Room(Command::Show(None)));
        effects.extend(model.current_track().map(|track| Effect::LoadRoomCover {
            track: track.id,
            path: track.path.clone(),
        }));
    }
    effects.extend(handing::estate(model));
    // How loud they are is told before their files are given to send.
    effects.extend(tell_gains(model));
    let playing = model.current_track().map(|track| track.path.as_path());
    let next = model.playback.queued().map(|(_, path)| path);
    // Nearly every time, the link has these files already: nothing is
    // made of them then, nor of what songs they are.
    if model.room.carries(playing, next) {
        return effects;
    }
    let playing = playing.map(|path| path.to_path_buf());
    let next = next.map(|path| path.to_path_buf());
    // What songs they are is told before their files are given to send.
    let following = model.playback.queued().and_then(|(entry, _)| {
        let index = model.queue.index_of(entry)?;
        let id = model.queue.entries().get(index)?.track_id;
        Some(&model.tracks[model.playable(id)?])
    });
    let songs = [model.current_track(), following].into_iter().flatten();
    let named = |track: &Track| Some((track.path.clone(), own::named(track)?));
    let carried = |path: &PathBuf| playing.as_ref() == Some(path) || next.as_ref() == Some(path);
    let named: Vec<_> = songs.filter_map(named).filter(|(path, _)| carried(path)).collect();
    effects.extend(model.room.tell_songs(named));
    effects.extend(model.room.carry(playing, next));
    effects
}

/// Says, of each track the host of the room this player is in named,
/// whether this player has the song: its own file of it, when its library
/// holds one that may stand in for the host's ([`own::copy`]) and it plays
/// its own copies at all, or that it has none.
fn answer(model: &mut Model) -> Vec<Effect> {
    let own = model.room.own;
    let Some(hearing) = model.room.hearing_mut().filter(|hearing| !hearing.named.is_empty())
    else {
        return Vec::new();
    };
    // Those whose files are offered: a song is the song of a file.
    let offered = |hearing: &Hearing, track: u32| hearing.copy(track).is_some();
    let (named, waits): (Vec<_>, Vec<_>) = std::mem::take(&mut hearing.named)
        .into_iter()
        .partition(|(track, _)| offered(hearing, *track));
    hearing.named = waits;
    let answer = |(track, song): (u32, TrackIdentity)| {
        let mine = own.then(|| own::copy(&model.tracks, &song)).flatten();
        if let Some(copy) = hearing.copy_mut(track) {
            copy.own = mine.map(|mine| mine.id);
        }
        Effect::Room(Command::Own {
            track,
            mine: mine.map(own::mine),
        })
    };
    named.into_iter().map(answer).collect()
}

/// Has the engine play the room's tracks it has at their levels, as this
/// player's user chose to have songs evened out: its own file by what its
/// library knows of it, the room's by its host's word. What is known by the
/// time one is first heard is what it plays at to its end, as another level
/// is heard as a break; for the one that waits behind, by the time the one
/// before it is about to end. A choice just made is heard at once.
fn level(model: &mut Model) -> Vec<Effect> {
    let leveling = &model.playback.leveling;
    let (at_once, chosen) = (leveling.is_at_once(), leveling.chosen());
    let (tracks, positions) = (&model.tracks, &model.track_positions);
    let Some(hearing) = model.room.hearing_mut() else {
        return Vec::new();
    };
    // How near the end is of one that does not say how long it is, nobody
    // knows.
    let ending = hearing
        .duration_ms
        .is_none_or(|end| end.saturating_sub(hearing.position_ms) < READY_MS);
    let of = |track: u32| {
        let own = hearing.copy(track).filter(|copy| copy.whose.mine().is_some());
        let own = own.and_then(|copy| positions.get(&copy.own?));
        let own = own.map(|&position| leveling.gains(&tracks[position]));
        let told = || hearing.gains.iter().find(|(of, _)| *of == track).map(|&(_, gains)| gains);
        let gains = own.filter(|gains| *gains != Gains::default()).or_else(told);
        gains.unwrap_or_default().level(chosen)
    };
    let mut effects = Vec::new();
    let mut settle = |held: Option<Loaded>, open: bool| {
        let held = held?;
        if held.settled && !open && !at_once {
            return Some(held);
        }
        let level = of(held.track);
        if level != held.level {
            effects.push(Effect::Player(audio::Command::Level {
                ticket: held.ticket,
                level,
            }));
        }
        Some(Loaded { level, ..held })
    };
    let loaded = settle(hearing.loaded, false);
    let queued = settle(hearing.queued, !ending).map(|queued| Loaded {
        settled: true,
        ..queued
    });
    (hearing.loaded, hearing.queued) = (loaded, queued);
    effects
}

/// Has the link tell the guests how loud what plays and what follows are,
/// as soon as this player knows, and the library measure those tracks: the
/// guests even songs out by their own choice, whatever this player's is.
fn tell_gains(model: &mut Model) -> Vec<Effect> {
    let mut effects: Vec<Effect> = super::leveling::measure_first(model).into_iter().collect();
    let held = model.playback.held_tracks();
    let held = held.iter().filter_map(|id| model.track_positions.get(id));
    let held = held.map(|&position| &model.tracks[position]);
    let Place::Hosting { gains, .. } = &mut model.room.place else {
        return effects;
    };
    let now = held.filter_map(|track| {
        let known = model.playback.leveling.gains(track);
        // What was measured is forgotten as this player's own choice is
        // turned off, until the library tells it again: it is as loud as
        // it was all the same.
        let told = gains.iter().find(|(path, _)| *path == track.path).map(|&(_, told)| told);
        let told = told.filter(|told| {
            (told.track.is_some() && known.track.is_none())
                || (told.album.is_some() && known.album.is_none())
        });
        let known = told.unwrap_or(known);
        (known != Gains::default()).then(|| (track.path.clone(), known))
    });
    let now: Vec<(PathBuf, Gains)> = now.collect();
    if now != *gains {
        gains.clone_from(&now);
        effects.push(Effect::Room(Command::Gains(now)));
    }
    effects
}

/// Queues what the guests of the room this player hosts sent, once the
/// library knows the files that were put in its folder: a request's
/// tracks in their order ([`enqueue`]). Called when the library tells of
/// tracks and when the room does of a file.
pub(super) fn take_in(model: &mut Model) -> Vec<Effect> {
    let filed = model.room.filed();
    if filed.is_empty() {
        return Vec::new();
    }
    // The requests one of whose tracks the library does not know yet: the
    // tracks behind it wait with it.
    let mut waits: Vec<u64> = Vec::new();
    let mut unheld = false;
    for (key, index, here) in filed {
        if waits.contains(&key) {
            continue;
        }
        let known = match &here {
            Here::Filed(path) => {
                let known = |track: &&Track| track.present && track.path == *path;
                model.tracks.iter().find(known).map(|track| track.id)
            }
            Here::Held(id) => model.playable(*id).map(|_| *id),
        };
        match (known, here) {
            (Some(id), _) => {
                enqueue(model, key, id);
                model.room.queued(key, index, id);
            }
            (None, Here::Filed(_)) => waits.push(key),
            // Gone from the library since it was asked for: fetched.
            (None, Here::Held(_)) => {
                model.room.unheld(key, index);
                unheld = true;
                waits.push(key);
            }
        }
    }
    let mut effects = if unheld { model.room.fetch() } else { Vec::new() };
    effects.extend(model.room.settle());
    effects
}

/// Queues the library's track `id` for the guest who asked for it with the
/// request of `key`, who is said to have added it from then on: up
/// next, behind what the guests asked for before it and has not played
/// yet, and behind what the host itself put up next. Behind everything
/// queued it would not be heard: a track that is pressed has the whole of
/// its list queued behind it.
fn enqueue(model: &mut Model, key: u64, id: i64) {
    let Place::Hosting {
        upcoming,
        added,
        requests,
        ..
    } = &mut model.room.place
    else {
        return;
    };
    let queue = &mut model.queue;
    let current = queue.current_index();
    upcoming.retain(|&key| {
        let index = queue.index_of(key);
        index.is_some_and(|index| current.is_none_or(|current| index > current))
    });
    let entry = queue.play_behind(upcoming, id);
    upcoming.push(entry.key);
    if let Some(asked) = requests.iter().find(|asked| asked.key == key) {
        let member = Member {
            id: asked.member,
            name: asked.by.clone(),
        };
        added.insert(entry.key, member);
    }
}

/// Asks the host of the room this player is in to queue the track of its
/// library that `track_id` names: one whose file is there, and no longer
/// than a room sends.
pub(super) fn request_track(model: &mut Model, track_id: i64) -> Vec<Effect> {
    let Some(track) = model.playable(track_id).map(|position| &model.tracks[position]) else {
        return Vec::new();
    };
    let song = Song::of(track);
    let megabytes = |bytes: u64| bytes.div_ceil(1024 * 1024);
    let tracks = if sendable(track) {
        let requested = Requested {
            song: song.clone(),
            size: track.size,
            recording: own::recording(track),
        };
        Ok(vec![(requested, track.path.clone())])
    } else {
        Err(format!(
            "This track is too large to send: {} MB, and a room sends up to {}.",
            megabytes(track.size),
            megabytes(MOST_TRACK)
        ))
    };
    model.room.ask((song.title, song.artist), None, tracks)
}

/// Asks the host of the room this player is in to queue the playlist of
/// this id: the tracks of it whose files are there and can be sent, in
/// its order, no more of them than a room takes at once.
pub(super) fn request_playlist(model: &mut Model, playlist: i64) -> Vec<Effect> {
    smart::fill(model, playlist);
    let Some(playlist) = model.playlists.find(playlist) else {
        return Vec::new();
    };
    let name = match kept(playlist.name.trim(), MOST_TITLE) {
        name if name.is_empty() => LISTLESS.to_owned(),
        name => name,
    };
    let there = playlist.tracks.iter().filter_map(|&id| model.playable(id));
    let tracks: Vec<(Requested, PathBuf)> = there
        .map(|position| &model.tracks[position])
        .filter(|track| sendable(track))
        .take(MOST_LISTED)
        .map(|track| {
            let requested = Requested {
                song: Song::of(track),
                size: track.size,
                recording: own::recording(track),
            };
            (requested, track.path.clone())
        })
        .collect();
    let byline = match tracks.len() {
        1 => "Playlist \u{b7} 1 track".to_owned(),
        tracks => format!("Playlist \u{b7} {tracks} tracks"),
    };
    let tracks = match tracks.is_empty() {
        true => Err(NOTHING_TO_SEND.to_owned()),
        false => Ok(tracks),
    };
    model.room.ask((name.clone(), byline), Some(name), tracks)
}

/// Whether the file of `track` is one a room sends.
fn sendable(track: &Track) -> bool {
    (1..=MOST_TRACK).contains(&track.size)
}

/// Puts the file at `from`, which a guest sent for a track it called
/// `title`, in the library: read for what kind of file it is and what it
/// says of itself, it is copied into `folder` under a name made of its own
/// tags, as a kept track is ([`kept`]), and the file it arrived as goes.
/// Where it is now; or why it is not there.
pub(super) fn file(
    from: &std::path::Path,
    folder: &std::path::Path,
    title: &str,
) -> Result<PathBuf, String> {
    let read = crate::library::received::read(from, COVER_SIDE, MOST_COVER);
    let filed = read.and_then(|read| {
        let extension = read.extension.ok_or_else(|| NOT_PLAYABLE.to_owned())?;
        let artist = read.artist.as_deref().unwrap_or_default();
        // A file without a name goes by the one its guest told.
        let name = kept::file_name(artist, read.title.as_deref().unwrap_or(title));
        kept::keep(from, folder, &name, extension).map(|kept| kept.path)
    });
    let _ = std::fs::remove_file(from);
    filed
}

/// Where the room is for an output that is `delay_ms` late, which is given
/// the track that much sooner.
fn sooner(timeline: audio::Timeline, delay_ms: i32) -> audio::Timeline {
    let by = std::time::Duration::from_millis(u64::from(delay_ms.unsigned_abs()));
    let at = if delay_ms >= 0 {
        timeline.at.checked_sub(by)
    } else {
        timeline.at.checked_add(by)
    };
    audio::Timeline {
        at: at.unwrap_or(timeline.at),
        ..timeline
    }
}

/// What plays in the room this player is a guest of, when its playback bar
/// is the room's: while it listens to the room, and in a room without
/// sound while it plays nothing of its own. Its cover is [`State::cover`].
pub(super) fn showing(model: &Model) -> Option<&Song> {
    let hearing = model.room.hearing()?;
    let own = model.playback.transport() == Transport::Playing;
    if hearing.tuned || (!hearing.sound && !own) {
        model.room.playing()
    } else {
        None
    }
}

/// Whether the playback bar shows this player's own track, or that it has
/// none: not while it listens to its room, whether or not anything plays
/// there, once its host said so.
pub(super) fn shows_own(model: &Model) -> bool {
    !model.room.silent() && showing(model).is_none()
}

/// The library's track that the playback bar shows: this player's own, or
/// its own copy of what its room plays, while that is the file played. None
/// for the host's file.
pub(super) fn library_track(model: &Model) -> Option<i64> {
    if shows_own(model) {
        return model.current_track().map(|track| track.id);
    }
    showing(model)?;
    let copy = model.room.hearing()?.playing()?;
    copy.own.filter(|&id| copy.whose.mine().is_some() && model.playable(id).is_some())
}

/// After any message: has whoever's rows moved take no yes for a moment. All
/// that comes and goes over the people counts, but for what a guest could make
/// come and go to keep the host from answering.
pub(super) fn watch_rows(model: &mut Model) -> Option<Effect> {
    if !model.room.in_a_room() {
        return None;
    }
    let open = model.friends.open().filter_map(|friend| model.friends.invite(friend.id));
    let above = (
        open.filter(|invite| !model.room.is_in(invite)).count(),
        model.friends.unwritten().is_empty(),
        model.room.not_of().is_some(),
        model.room.has_requests(),
        model.room.host_note().is_some(),
        (model.room.note().is_some(), model.room.host_away().is_some()),
        matches!(&model.room.place, Place::Hosting { told: Some(told), .. } if told.playing.is_some()),
    );
    model.room.watch_rows(above, Instant::now())
}

/// What played in the rooms this player was a guest of, the last first: a
/// row a track, with what can be done with it.
pub(super) fn rows(model: &Model) -> Vec<Row> {
    let playing = model.room.playing();
    let me = model.room.hearing().and_then(|hearing| hearing.me);
    let takes = |play| model.room.hearing().is_some_and(|hearing| hearing.takes_reactions_to(play));
    let (votes, skips, voted) = match &model.room.place {
        Place::Guest { told, hearing, .. } => {
            let skips = told.play.filter(|_| told.votes.is_some() && hearing.me.is_some());
            (told.votes.filter(|_| playing.is_some()), skips, hearing.voted)
        }
        _ => (None, None, None),
    };
    // What the host before played is still heard, for a moment, once the next
    // one said what it plays.
    let at = model.room.played().iter().take(2).position(|played| playing == Some(&played.song));
    let played = model.room.played().iter().zip(model.room.cells()).enumerate();
    let row = |(index, (played, cell)): (usize, (&Played, Cell))| {
        let got = model.room.getting.of(&played.song);
        Row {
            key: played.key,
            song: played.song.clone(),
            by: played.by.clone(),
            plays: at == Some(index) && model.room.goes_on(),
            reacts: played.play.filter(|&play| takes(play)),
            badges: reacting::badges(&played.reacted, me, played.mine, |member| model.room.called(member)),
            votes: votes.filter(|_| index == 0),
            skips: played.play.filter(|&play| index == 0 && skips == Some(play)).map(|play| (play, voted == Some(play))),
            gets: getting::offered(model, &cell, got.as_ref()),
            got,
            cell,
        }
    };
    played.map(row).collect()
}

/// Whether songs are being had from Mornye, which is then asked how far
/// they are.
pub(super) fn getting(model: &Model) -> bool {
    model.room.getting.under_way()
}

/// What plays in the room this player hosts, as its guests are told, with
/// the guest who asked for it and what everybody made of it; none while
/// nothing plays, and to a player that hosts none.
pub(super) fn hosted(model: &Model) -> Option<Row> {
    let Place::Hosting { told, plays, me, .. } = &model.room.place else {
        return None;
    };
    let told = told.as_ref()?;
    // Stopped, it is no play any more.
    let play = told.play.and_then(|play| Some((play, plays.of(play)?)));
    Some(Row {
        // Another each time something plays: what is open over a row is
        // about what it showed as it was opened.
        key: play.map_or(0, |(play, _)| play),
        song: told.playing.clone()?,
        by: told.by.as_ref().map(|by| model.room.called(by)),
        plays: sounding(model),
        reacts: play.map(|(play, _)| play),
        badges: play.map_or_else(Vec::new, |(_, by)| {
            reacting::badges(by, Some(*me), None, |member| model.room.called(member))
        }),
        votes: told.votes,
        skips: None,
        cell: Cell::None,
        got: None,
        gets: false,
    })
}

/// What the guest is called that asked for what the playback bar shows, in
/// the room this player hosts or is a guest of; none for what its host
/// queued itself, and for a track of a guest's own.
pub(super) fn added_by(model: &Model) -> Option<String> {
    if !shows_own(model) {
        let Place::Guest { told, hearing, .. } = &model.room.place else {
            return None;
        };
        // The host's word is of the track it plays.
        if hearing.ended.is_some() || hearing.is_ahead() {
            return None;
        }
        return told.by.as_ref().map(|by| hearing.called(by));
    }
    model.current_track()?;
    let entry = model.queue.current()?;
    model.room.added(entry.key)
}

/// Whether what the playback bar shows sounds: the room's track for a
/// guest that listens to its room and has not paused it here, else the
/// user's own.
pub(super) fn sounding(model: &Model) -> bool {
    if model.room.tuned() {
        model.room.listening()
    } else {
        model.playback.transport() == Transport::Playing
    }
}

/// Keeps what this player calls itself for the next launch.
pub(super) fn save_name(name: &str) {
    name::save(name);
}

/// Keeps what played in the rooms this player was in for the next launch.
pub(super) fn save_played(played: &[Song]) {
    played::save(played);
}

/// Whether the guests of the room this player hosts have voted what plays
/// away, and there is something to skip to: with nothing after it, as soon
/// as there is, by the votes there are then. Only while it sounds: paused
/// by its user or for a phone call, it is skipped once it plays on, and
/// what is not the track they voted on never is.
pub(super) fn voted_out(model: &Model) -> bool {
    let Place::Hosting {
        guests,
        play,
        votes,
        ..
    } = &model.room.place
    else {
        return false;
    };
    let listen = model.playback.listen();
    votes.pass(model.room.threshold(), voters(guests))
        && model.playback.transport() == Transport::Playing
        && play.is_some_and(|(voted, _)| listen == Some(voted))
        && model.queue.following(|id| model.can_play(id)).is_some()
}

/// How many of `guests` can vote.
fn voters(guests: &[Person]) -> usize {
    guests.iter().filter(|guest| guest.votes).count()
}

/// Keeps how many guests it takes to skip what plays in this player's
/// rooms.
pub(super) fn save_votes(threshold: Threshold) {
    voting::save(threshold);
}

/// Keeps whether the guests of this player's rooms may keep what plays.
pub(super) fn save_keeping(keeping: bool) {
    keeping::save(keeping);
}

/// Keeps whether this player plays its own copy of what a room plays.
pub(super) fn save_own(own: bool) {
    own::save(own);
}

/// Keeps how late this device's output is taken to be.
pub(super) fn save_delay(delay_ms: i32) {
    delay::save(delay_ms);
}

/// How far a press moves the delay of this device's output.
pub(super) const DELAY_STEP: i32 = delay::STEP;

/// Where the files rooms send are, this run's and any other's.
#[cfg(test)]
pub(super) fn files_root() -> PathBuf {
    files::root().to_path_buf()
}

/// Where the files of the room of this session are.
#[cfg(test)]
pub(super) fn files_folder(session: u64) -> PathBuf {
    files::folder(session)
}

/// Whether the file at `path` is one a room sent here: it goes when the
/// room does, and is nobody's to change.
pub(super) fn holds_file(path: &std::path::Path) -> bool {
    path.starts_with(files::root())
}

/// Removes what the runs before this one left of their rooms' files.
pub(super) fn sweep_files() {
    files::sweep();
}

/// Makes this run's folder for a room's files, and holds it.
pub(super) fn hold_files() {
    files::hold();
}

/// Removes the files of a room that was left.
pub(super) fn clear_files(folder: &std::path::Path) {
    files::clear(folder);
}

/// What a player that calls itself `name` is called: [`NAMELESS`] when
/// that is nothing, or what only the player reading it is called ([`YOU`]).
fn called(name: &str) -> String {
    match name.trim() {
        name if name.is_empty() || name.to_lowercase() == YOU => NAMELESS.to_owned(),
        name => name.to_owned(),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::platform::room::{test_invite as invite, Entered};

    fn open(session: u64, name: &str) -> Effect {
        Effect::Room(Command::Open {
            session,
            name: name.to_owned(),
            keeping: false,
            folder: files::folder(session),
            own: true,
        })
    }

    fn join(session: u64, name: &str) -> Effect {
        Effect::Room(Command::Join {
            session,
            invite: invite(),
            name: name.to_owned(),
            folder: files::folder(session),
            own: true,
        })
    }

    /// What the link tells of the room `session` names.
    fn linked(session: u64, heard: Heard) -> Message {
        Message::Linked(Event { session, heard })
    }

    /// Tells `room` what the link heard of its session, which asks nothing
    /// of the link: at most, what played is kept, or a sound is played.
    fn hear(room: &mut State, heard: Heard) {
        let session = room.session;
        let effects = room.update(linked(session, heard));
        let kept = |effect: &Effect| matches!(effect, Effect::SaveRoomPlayed(_) | Effect::Chime(_));
        assert!(effects.iter().all(kept), "{effects:?}");
    }

    /// What `effects` keep of what played, by name.
    fn kept_titles(effects: &[Effect]) -> Option<Vec<&str>> {
        effects.iter().find_map(|effect| match effect {
            Effect::SaveRoomPlayed(played) => {
                Some(played.iter().map(|song| song.title.as_str()).collect())
            }
            _ => None,
        })
    }

    fn asked(peer: u64, name: &str) -> Heard {
        Heard::Asked {
            peer,
            name: name.to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: crate::platform::room::friends::Standing::default(),
        }
    }

    pub(in crate::app) fn hosting() -> State {
        let mut room = State::default();
        assert_eq!(room.update(Message::CreatePressed), [open(1, NAMELESS)]);
        hear(&mut room, Heard::Opened(Ok(invite())));
        room
    }

    fn guest() -> State {
        let mut room = State::default();
        let _ = room.update(Message::JoinPressed(invite().to_string()));
        hear(&mut room, Heard::Joined(Ok(Entered::test("Studio"))));
        room
    }

    fn names(people: &[Person]) -> Vec<&str> {
        people.iter().map(|person| person.name.as_str()).collect()
    }

    fn song(title: &str) -> Song {
        Song {
            title: title.to_owned(),
            artist: "Someone".to_owned(),
            album: "Songs".to_owned(),
            year: Some(1997),
        }
    }

    fn programme(playing: &str, people: &[&str]) -> Programme {
        Programme {
            playing: Some(song(playing)),
            play: None,
            by: None,
            people: people.iter().map(|name| Member::unnumbered(name)).collect(),
            votes: None,
        }
    }

    fn titles(played: &[Played]) -> Vec<&str> {
        played.iter().map(|played| played.song.title.as_str()).collect()
    }

    fn told(room: &State) -> Programme {
        match &room.place {
            Place::Guest { told, .. } => told.clone(),
            _ => panic!("not a guest"),
        }
    }

    #[test]
    fn a_room_is_opened_once_and_closed_by_its_host() {
        let mut room = State::default();
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.update(Message::CreatePressed), [open(1, NAMELESS)]);
        assert_eq!(room.stage(), Stage::Opening);
        // Pressed again, or an invite pasted, while it opens.
        assert_eq!(room.update(Message::CreatePressed), []);
        assert_eq!(room.update(Message::JoinPressed(invite().to_string())), []);
        assert_eq!(room.stage(), Stage::Opening);

        hear(&mut room, Heard::Opened(Ok(invite())));
        assert_eq!(room.stage(), Stage::Hosting);
        assert_eq!(room.invite(), Some(&invite()));

        let left = [Effect::Room(Command::Leave)];
        assert_eq!(room.update(Message::LeavePressed), left);
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.invite(), None);
        assert_eq!(room.said(), None);
        // Nothing is left to leave.
        assert_eq!(room.update(Message::LeavePressed), []);
    }

    #[test]
    fn a_room_that_did_not_open_says_why_until_the_next_is_asked_for() {
        let mut room = State::default();
        let _ = room.update(Message::CreatePressed);
        hear(&mut room, Heard::Opened(Err("No network.".to_owned())));
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.said(), Some("No network."));

        assert_eq!(room.update(Message::CreatePressed), [open(2, NAMELESS)]);
        assert_eq!(room.said(), None);
        // The wait for it is given up: the link is told, and its answer
        // then is no longer waited for.
        let left = [Effect::Room(Command::Leave)];
        assert_eq!(room.update(Message::LeavePressed), left);
        hear(&mut room, Heard::Opened(Ok(invite())));
        assert_eq!(room.stage(), Stage::Outside);
    }

    #[test]
    fn what_an_earlier_room_still_tells_is_passed_over() {
        let mut room = hosting();
        let _ = room.update(Message::LeavePressed);
        assert_eq!(room.update(Message::CreatePressed), [open(2, NAMELESS)]);

        // The first room's, late: its answer, and someone at its door.
        assert_eq!(room.update(linked(1, Heard::Opened(Ok(invite())))), []);
        assert_eq!(room.stage(), Stage::Opening);
        hear(&mut room, Heard::Opened(Ok(invite())));
        assert_eq!(room.update(linked(1, asked(1, "Ada"))), []);
        assert!(room.asking().is_empty());
        hear(&mut room, asked(1, "Bo"));
        assert_eq!(names(room.asking()), ["Bo"]);
    }

    #[test]
    fn whoever_shows_the_invite_waits_for_the_host_to_accept_or_decline() {
        let answer = |peer, accepted| [Effect::Room(Command::Answer { peer, accepted })];

        let mut room = hosting();
        hear(&mut room, asked(1, "Ada"));
        hear(&mut room, asked(2, "Bo"));
        // Asked twice over one connection.
        hear(&mut room, asked(1, "Ada"));
        assert_eq!(names(room.asking()), ["Ada", "Bo"]);
        assert!(room.guests().is_empty());

        assert_eq!(room.update(Message::AcceptPressed(2)), answer(2, true));
        assert_eq!(names(room.asking()), ["Ada"]);
        assert_eq!(names(room.guests()), ["Bo"]);
        // Who is in does not ask again, and nobody is let in unasked or
        // twice.
        hear(&mut room, asked(2, "Bo"));
        assert_eq!(room.update(Message::AcceptPressed(7)), []);
        assert_eq!(room.update(Message::AcceptPressed(2)), []);
        assert_eq!(names(room.asking()), ["Ada"]);
        assert_eq!(names(room.guests()), ["Bo"]);

        assert_eq!(room.update(Message::DeclinePressed(1)), answer(1, false));
        assert_eq!(room.update(Message::DeclinePressed(1)), []);
        assert!(room.asking().is_empty());
        assert_eq!(names(room.guests()), ["Bo"]);
    }

    #[test]
    fn a_host_hears_who_asks_to_join_and_which_guest_leaves() {
        let chime = |chime| vec![Effect::Chime(chime)];
        let mut room = hosting();
        let session = room.session;
        let heard = |room: &mut State, heard| room.update(linked(session, heard));

        assert_eq!(heard(&mut room, asked(1, "Ada")), chime(audio::Chime::JoinRequest));
        // Asked again, or by who is in, it is not told twice.
        assert_eq!(heard(&mut room, asked(1, "Ada")), []);
        let _ = room.update(Message::AcceptPressed(1));
        assert_eq!(heard(&mut room, asked(1, "Ada")), []);
        assert_eq!(heard(&mut room, asked(2, "Bo")), chime(audio::Chime::JoinRequest));
        assert_eq!(heard(&mut room, asked(3, "Cy")), chime(audio::Chime::JoinRequest));
        let _ = room.update(Message::AcceptPressed(3));

        // Who only asked, or was removed, goes unheard.
        assert_eq!(heard(&mut room, Heard::Left(2)), []);
        let _ = room.update(Message::RemovePressed(3));
        assert_eq!(heard(&mut room, Heard::Left(3)), []);
        assert_eq!(heard(&mut room, Heard::Left(1)), chime(audio::Chime::Left));
    }

    #[test]
    fn a_guest_goes_when_removed_or_gone_and_everyone_with_the_room() {
        let mut room = hosting();
        for (peer, name) in [(1, "Ada"), (2, "Bo"), (3, "Cy")] {
            hear(&mut room, asked(peer, name));
        }
        let _ = room.update(Message::AcceptPressed(1));
        let _ = room.update(Message::AcceptPressed(2));

        let removed = [Effect::Room(Command::Remove(1))];
        assert_eq!(room.update(Message::RemovePressed(1)), removed);
        // Only a guest is removed: who asks is declined.
        assert_eq!(room.update(Message::RemovePressed(3)), []);
        assert_eq!(names(room.guests()), ["Bo"]);
        hear(&mut room, Heard::Left(2));
        hear(&mut room, Heard::Left(3));
        assert!(room.guests().is_empty());
        assert!(room.asking().is_empty());

        hear(&mut room, asked(4, "Di"));
        let _ = room.update(Message::LeavePressed);
        assert!(room.asking().is_empty());
        // Too late: the room is closed.
        hear(&mut room, asked(5, "Ed"));
        assert_eq!(room.stage(), Stage::Outside);
        assert!(room.asking().is_empty());
    }

    #[test]
    fn what_another_player_calls_itself_is_shown_short_and_on_one_line() {
        let mut room = hosting();
        hear(&mut room, asked(1, &"a\n".repeat(100)));
        hear(&mut room, asked(2, " \n"));
        assert_eq!(room.asking()[0].name, "a".repeat(MOST_NAME));
        assert_eq!(room.asking()[1].name, NAMELESS);
        // Nor is it what a player calls its own user.
        hear(&mut room, asked(4, "You"));
        assert_eq!(room.asking().last().unwrap().name, NAMELESS);
        let _ = room.update(Message::DeclinePressed(4));
        // Nor does it read the other way round than it was written.
        hear(&mut room, asked(3, "\u{202e}adA\u{202c} \u{2066}Eve\u{2069}"));
        assert_eq!(room.asking()[2].name, "adA Eve");
    }

    #[test]
    fn a_player_goes_by_the_name_it_typed_which_is_kept_when_it_changed() {
        let mut room = State::default();
        assert_eq!(room.update(Message::Named(" Ada\n ".to_owned())), []);
        assert_eq!(room.name(), " Ada ");
        let kept = Effect::SaveRoomName(" Ada ".to_owned());
        assert_eq!(room.update(Message::CreatePressed), [kept, open(1, "Ada")]);

        // The same name is not kept again.
        let _ = room.update(Message::LeavePressed);
        let pasted = Message::JoinPressed(invite().to_string());
        assert_eq!(room.update(pasted), [join(2, "Ada")]);
    }

    #[test]
    fn only_an_invite_asks_a_host_and_its_answer_decides() {
        let mut room = State::default();
        assert_eq!(room.update(Message::JoinPressed("hello".to_owned())), []);
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.said(), Some(NOT_AN_INVITE));

        let pasted = format!(" {}\n", invite());
        assert_eq!(
            room.update(Message::JoinPressed(pasted.clone())),
            [join(1, NAMELESS)]
        );
        assert_eq!(room.stage(), Stage::Asking);
        assert_eq!(room.said(), None);
        assert_eq!(room.update(Message::CreatePressed), []);

        hear(&mut room, Heard::Joined(Err("The host declined.".to_owned())));
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.said(), Some("The host declined."));

        assert_eq!(room.update(Message::JoinPressed(pasted)), [join(2, NAMELESS)]);
        hear(&mut room, Heard::Joined(Ok(Entered::test("Studio"))));
        assert_eq!(room.stage(), Stage::Guest);
        assert_eq!(room.host(), Some("Studio"));
        // An answer nobody waits for.
        hear(&mut room, Heard::Joined(Err("Late.".to_owned())));
        assert_eq!(room.stage(), Stage::Guest);
    }

    #[test]
    fn a_guest_is_told_who_is_in_and_what_plays_until_it_leaves_or_the_room_ends() {
        let mut room = guest();
        assert_eq!(told(&room), Programme::default());
        assert_eq!(room.playing(), None);
        assert!(room.listeners().is_empty());

        hear(&mut room, Heard::Told(programme("One", &["Ada", " \n"])));
        assert_eq!(room.playing(), Some(&song("One")));
        assert_eq!(room.listeners(), ["Ada", NAMELESS]);

        // No more of it is kept than this player would tell.
        let long = Programme {
            playing: Some(Song {
                album: "y".repeat(MOST_TITLE + 1),
                ..song(&"x".repeat(MOST_TITLE + 1))
            }),
            people: vec![Member::unnumbered("Ada"); MOST_PEOPLE + 1],
            ..Programme::default()
        };
        hear(&mut room, Heard::Told(long));
        let playing = room.playing().unwrap();
        assert_eq!(playing.title, "x".repeat(MOST_TITLE));
        assert_eq!(playing.album, "y".repeat(MOST_TITLE));
        assert_eq!(room.listeners().len(), MOST_PEOPLE);

        hear(&mut room, Heard::Ended("The host closed the room.".to_owned()));
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.said(), Some("The host closed the room."));
        assert!(room.listeners().is_empty());
        // Nothing is told to who is outside.
        hear(&mut room, Heard::Told(programme("Late", &[])));
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.played().len(), 2);

        let mut room = guest();
        let left = [Effect::Room(Command::Leave)];
        assert_eq!(room.update(Message::LeavePressed), left);
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.said(), None);
    }

    #[test]
    fn what_played_in_a_room_stays_to_look_back_in_until_it_is_cleared() {
        let mut room = guest();
        assert!(room.played().is_empty());
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        // Someone came in while it played: the same track, once.
        hear(&mut room, Heard::Told(programme("One", &["Ada", "Bo"])));
        hear(&mut room, Heard::Told(programme("Two", &["Ada", "Bo"])));
        // Nothing plays for a while, then what played before plays again.
        let nothing = Programme {
            people: vec![Member::unnumbered("Ada")],
            ..Programme::default()
        };
        hear(&mut room, Heard::Told(nothing));
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        assert_eq!(titles(room.played()), ["One", "Two", "One"]);
        assert_eq!(room.played()[0].song, song("One"));

        // It stays through the room's end, and into the next room.
        hear(&mut room, Heard::Ended("The host closed the room.".to_owned()));
        assert_eq!(titles(room.played()), ["One", "Two", "One"]);
        let _ = room.update(Message::JoinPressed(invite().to_string()));
        hear(&mut room, Heard::Joined(Ok(Entered::test("Den"))));
        hear(&mut room, Heard::Told(programme("Three", &["Ada"])));
        assert_eq!(titles(room.played()), ["Three", "One", "Two", "One"]);

        // No more of it than is kept. Cleared, only what plays now stays,
        // once however often the host tells it again; and outside a room,
        // nothing.
        for number in 0..MOST_PLAYED + 5 {
            hear(&mut room, Heard::Told(programme(&number.to_string(), &[])));
        }
        assert_eq!(room.played().len(), MOST_PLAYED);
        let last = (MOST_PLAYED + 4).to_string();
        let effects = room.update(Message::ClearPlayedPressed);
        assert_eq!(kept_titles(&effects), Some(vec![last.as_str()]));
        assert_eq!(titles(room.played()), [last.as_str()]);
        assert_eq!(room.stage(), Stage::Guest);
        hear(&mut room, Heard::Told(programme(&last, &["Ada"])));
        assert_eq!(titles(room.played()), [last.as_str()]);

        hear(&mut room, Heard::Ended("The host closed the room.".to_owned()));
        let effects = room.update(Message::ClearPlayedPressed);
        assert_eq!(kept_titles(&effects), Some(Vec::new()));
        assert!(room.played().is_empty());
    }

    /// A model that hosts a room with Ada (1) and Bo (2) in it, whose track
    /// `play` plays.
    fn hosts(play: u64) -> Model {
        let mut model = Model {
            room: hosting(),
            ..Model::default()
        };
        for (peer, name) in [(1, "Ada"), (2, "Bo")] {
            hear(&mut model.room, asked(peer, name));
            let _ = model.room.update(Message::AcceptPressed(peer));
            hear(&mut model.room, Heard::LetIn { peer, member: peer });
        }
        plays(&mut model, play);
        model
    }

    /// The host's next listen begins, and its guests are told.
    fn plays(model: &mut Model, listen: u64) {
        let play = model.room.play_of(listen);
        let _ = model.room.tell(Programme {
            play,
            ..programme("One", &["Ada", "Bo"])
        });
    }

    fn badges_of(row: &Row) -> Vec<(Reaction, String, bool)> {
        let badges = row.badges.iter();
        badges.map(|badge| (badge.reaction, badge.says(), badge.mine)).collect()
    }

    fn one(reaction: Reaction) -> Reactions {
        Reactions::default().toggled(reaction)
    }

    #[test]
    fn a_host_takes_what_everybody_makes_of_its_last_plays_and_tells_the_whole_of_it() {
        let mut model = hosts(1);
        let react = |model: &mut Model, peer, play, reactions| {
            let reacted = Heard::Reacted { peer, play, reactions };
            let effects = model.room.update(linked(model.room.session, reacted));
            match &effects[..] {
                [] => None,
                [Effect::Room(Command::Reacted { play, by })] => {
                    let who = by.iter().map(|reacted| (reacted.member.id, reacted.reactions));
                    Some((*play, who.collect::<Vec<_>>()))
                }
                other => panic!("not told: {other:?}"),
            }
        };
        let (fire, love) = (one(Reaction::Fire), one(Reaction::Love));
        let press = |play, reaction| Message::ReactPressed { play, reaction };
        assert_eq!(hosted(&model).unwrap().reacts, Some(1));

        // Each once, however often it is said; the host's own among them.
        assert_eq!(react(&mut model, 1, 1, fire), Some((1, vec![(Some(1), fire)])));
        assert_eq!(react(&mut model, 1, 1, fire), None);
        let effects = model.room.update(press(1, Reaction::Fire));
        let [Effect::Room(Command::Reacted { play: 1, by })] = &effects[..] else {
            panic!("not told: {effects:?}");
        };
        assert_eq!(by[1].member, Member { id: Some(Member::FIRST), name: NAMELESS.to_owned() });
        let both = fire.toggled(Reaction::Love);
        let _ = react(&mut model, 2, 1, both);
        let row = hosted(&model).unwrap();
        let shown = [
            (Reaction::Love, "Bo".to_owned(), false),
            (Reaction::Fire, "You, Ada and Bo".to_owned(), true),
        ];
        assert_eq!(badges_of(&row), shown);
        // Taken back, by a press and by a guest; and nobody who is not in
        // the room is heard.
        let _ = model.room.update(press(1, Reaction::Fire));
        assert_eq!(react(&mut model, 2, 1, Reactions::default()), Some((1, vec![(Some(1), fire)])));
        assert_eq!(react(&mut model, 9, 1, fire), None);

        // Who leaves stays on what it reacted to.
        hear(&mut model.room, Heard::Left(1));
        assert_eq!(badges_of(&hosted(&model).unwrap()), [(Reaction::Fire, "Ada".to_owned(), false)]);

        // The same track again is another play, with none of them; what
        // comes just after the change still counts for its own.
        plays(&mut model, 2);
        assert_eq!(badges_of(&hosted(&model).unwrap()), []);
        let late = react(&mut model, 2, 1, love);
        assert_eq!(late, Some((1, vec![(Some(1), fire), (Some(2), love)])));
        assert_ne!(hosted(&model).unwrap().key, row.key);
        assert_eq!(badges_of(&hosted(&model).unwrap()), []);
        // Not for one that never was, nor for one long gone.
        assert_eq!(react(&mut model, 2, 3, love), None);
        for listen in 3..=MOST_PLAYS as u64 + 1 {
            plays(&mut model, listen);
        }
        assert_eq!(react(&mut model, 2, 1, fire), None);
        assert!(react(&mut model, 2, 2, fire).is_some());

        // No more people than are told of.
        for peer in 10..10 + MOST_REACTED as u64 + 5 {
            hear(&mut model.room, asked(peer, "Eve"));
            let _ = model.room.update(Message::AcceptPressed(peer));
            hear(&mut model.room, Heard::LetIn { peer, member: peer });
            let _ = react(&mut model, peer, 2, love);
            hear(&mut model.room, Heard::Left(peer));
        }
        let (_, who) = react(&mut model, 2, 2, love).unwrap();
        assert_eq!(who.len(), MOST_REACTED);

        // Stopped, it is no play; and a room that is left takes nothing.
        let _ = model.room.tell(programme("One", &[]));
        let row = hosted(&model).unwrap();
        assert_eq!((row.reacts, badges_of(&row)), (None, Vec::new()));
        let _ = model.room.update(Message::LeavePressed);
        assert_eq!(model.room.update(press(2, Reaction::Fire)), []);
    }

    #[test]
    fn a_guest_reacts_to_a_play_and_sees_what_everybody_made_of_each() {
        let mut model = Model {
            room: guest(),
            ..Model::default()
        };
        let told = |play| {
            Heard::Told(Programme {
                play: Some(play),
                ..programme("One", &["Ada", "Bo"])
            })
        };
        let by = |id, name: &str, reactions| Reacted {
            member: Member {
                id: Some(id),
                name: name.to_owned(),
            },
            reactions,
        };
        let (fire, love) = (one(Reaction::Fire), one(Reaction::Love));
        let sends = |play, reactions| [Effect::Room(Command::React { play, reactions })];
        let press = |play, reaction| Message::ReactPressed { play, reaction };
        let shown = |model: &Model| rows(model).iter().map(badges_of).collect::<Vec<_>>();
        hear(&mut model.room, told(5));
        assert_eq!(rows(&model)[0].reacts, Some(5));

        // Shown at once; pressed again before the host said anything of
        // it, neither press is lost.
        assert_eq!(model.room.update(press(5, Reaction::Fire)), sends(5, fire));
        assert_eq!(shown(&model), [[(Reaction::Fire, "You".to_owned(), true)]]);
        let both = fire.toggled(Reaction::Love);
        assert_eq!(model.room.update(press(5, Reaction::Love)), sends(5, both));
        // The host's word of the first press does not take the second back.
        let everybody = vec![by(2, "Bo", fire), by(1, "Ada", fire)];
        hear(&mut model.room, Heard::Reactions { play: 5, by: everybody });
        let now = [
            (Reaction::Love, "You".to_owned(), true),
            (Reaction::Fire, "You and Bo".to_owned(), true),
        ];
        assert_eq!(shown(&model), [now.to_vec()]);

        // Its tags changed as it plays, it is the same row, under its new
        // name: what is pressed is added to what the user said before.
        let renamed = Programme {
            play: Some(5),
            ..programme("One (Live)", &["Ada", "Bo"])
        };
        hear(&mut model.room, Heard::Told(renamed));
        assert_eq!((shown(&model), rows(&model)[0].song.title.as_str()), (vec![now.to_vec()], "One (Live)"));
        let more = both.toggled(Reaction::Like);
        assert_eq!(model.room.update(press(5, Reaction::Like)), sends(5, more));
        assert_eq!(model.room.update(press(5, Reaction::Like)), sends(5, both));

        // The same track played again by the same one is a row of its own,
        // with reactions of its own; one that comes late is the first's.
        hear(&mut model.room, told(6));
        assert_eq!(shown(&model), [Vec::new(), now.to_vec()]);
        hear(&mut model.room, Heard::Reactions { play: 5, by: vec![by(2, "\u{202e}Bo\n", love)] });
        let late = vec![(Reaction::Love, "You and Bo".to_owned(), true), (Reaction::Fire, "You".to_owned(), true)];
        assert_eq!(shown(&model), [Vec::new(), late]);
        // Of a play it has no row of, nothing comes.
        hear(&mut model.room, Heard::Reactions { play: 99, by: vec![by(2, "Bo", love)] });
        assert_eq!(shown(&model)[0], []);
        assert_eq!(model.room.update(press(99, Reaction::Fire)), []);

        // A row the host takes no more for is shown, and not pressed.
        hear(&mut model.room, told(5 + MOST_PLAYS as u64));
        let last = rows(&model).pop().unwrap();
        assert_eq!((last.reacts, last.badges.len()), (None, 2));
        assert_eq!(model.room.update(press(5, Reaction::Fire)), []);
        assert_eq!(rows(&model)[1].reacts, Some(6));

        // It goes with the room.
        hear(&mut model.room, Heard::Ended("The host closed the room.".to_owned()));
        assert!(rows(&model).iter().all(|row| row.badges.is_empty() && row.reacts.is_none()));
    }

    #[test]
    fn a_guest_votes_on_what_plays_and_sees_how_many_do() {
        let mut model = Model {
            room: guest(),
            ..Model::default()
        };
        let told = |play, votes: Option<(u32, u32)>| {
            Heard::Told(Programme {
                play: Some(play),
                votes: votes.map(|(has, needs)| Tally { has, needs }),
                ..programme("One", &["Ada", "Bo"])
            })
        };
        let press = |play, skip| Message::VotePressed { play, skip };
        let sends = |play, skip| [Effect::Room(Command::Vote { play, skip })];
        let first = |model: &Model| {
            let row = rows(model).remove(0);
            (row.skips, row.votes.map(|votes| (votes.has, votes.needs)))
        };
        // By a host whose guests do not vote, or from before they could.
        hear(&mut model.room, told(5, None));
        assert_eq!(first(&model), (None, None));
        assert_eq!(model.room.update(press(5, true)), []);

        hear(&mut model.room, told(5, Some((0, 2))));
        assert_eq!(first(&model), (Some((5, false)), Some((0, 2))));
        assert_eq!(model.room.update(press(4, true)), []);
        assert_eq!(model.room.update(press(5, true)), sends(5, true));
        assert_eq!(first(&model).0, Some((5, true)));
        hear(&mut model.room, told(5, Some((1, 2))));
        assert_eq!(first(&model), (Some((5, true)), Some((1, 2))));
        assert_eq!(model.room.update(press(5, false)), sends(5, false));
        assert_eq!(first(&model).0, Some((5, false)));

        // Only what plays is voted on, and the vote goes with it.
        let _ = model.room.update(press(5, true));
        hear(&mut model.room, told(6, Some((0, 2))));
        assert_eq!(first(&model), (Some((6, false)), Some((0, 2))));
        let before = rows(&model).remove(1);
        assert_eq!((before.skips, before.votes), (None, None));
        // Turned off and on, the host knows of none.
        let _ = model.room.update(press(6, true));
        hear(&mut model.room, told(6, None));
        hear(&mut model.room, told(6, Some((0, 2))));
        assert_eq!(first(&model).0, Some((6, false)));
    }

    #[test]
    fn a_host_from_before_reactions_is_told_none_and_offers_none() {
        let mut model = Model::default();
        let _ = model.room.update(Message::JoinPressed(invite().to_string()));
        let entered = Entered {
            reacts: false,
            ..Entered::test("Studio")
        };
        hear(&mut model.room, Heard::Joined(Ok(entered)));
        let told = Programme {
            play: Some(5),
            ..programme("One", &["Ada"])
        };
        hear(&mut model.room, Heard::Told(told));
        assert_eq!(rows(&model)[0].reacts, None);
        let press = Message::ReactPressed {
            play: 5,
            reaction: Reaction::Fire,
        };
        assert_eq!(model.room.update(press), []);
        assert!(rows(&model)[0].badges.is_empty());
    }

    #[test]
    fn a_row_of_what_played_is_the_same_one_as_others_come_over_it() {
        let mut model = Model {
            room: guest(),
            ..Model::default()
        };
        let shown = |model: &Model| -> Vec<(u64, String, bool)> {
            let rows = rows(model).into_iter();
            rows.map(|row| (row.key, row.song.title, row.plays)).collect()
        };
        let row = |key, title: &str, playing| (key, title.to_owned(), playing);
        hear(&mut model.room, Heard::Told(programme("One", &[])));
        // The room plays, and its own row says so.
        let _ = heard(&mut model.room, timed(1, 0, true));
        hear(&mut model.room, Heard::Told(programme("Two", &[])));
        hear(&mut model.room, Heard::Told(programme("One", &[])));
        let all = [row(3, "One", true), row(2, "Two", false), row(1, "One", false)];
        assert_eq!(shown(&model), all);
        let _ = model.room.update(Message::ClearPlayedPressed);
        assert_eq!(shown(&model), [row(3, "One", true)]);
        hear(&mut model.room, Heard::Told(programme("Two", &[])));
        assert_eq!(shown(&model), [row(4, "Two", true), row(3, "One", false)]);
    }

    #[test]
    fn a_guest_sees_who_asked_for_what_played_while_it_is_in_the_room() {
        fn by(room: &State) -> Vec<(&str, Option<&str>)> {
            let played = room.played().iter();
            played.map(|played| (played.song.title.as_str(), played.by.as_deref())).collect()
        }
        let told = |playing: &str, by: Option<(u64, &str)>| {
            Heard::Told(Programme {
                by: by.map(|(id, name)| Member {
                    id: Some(id),
                    name: name.to_owned(),
                }),
                ..programme(playing, &["Ada", "Ada"])
            })
        };
        let mut room = guest();
        // The host's own is nobody's. This player is the room's first
        // guest: another of its name is not it.
        hear(&mut room, told("One", None));
        hear(&mut room, told("Two", Some((1, "Ada"))));
        hear(&mut room, told("Two", Some((2, "Ada"))));
        // Told again as someone came in, it is the same row.
        hear(&mut room, told("Two", Some((2, "Ada"))));
        let shown = [("Two", Some("Ada")), ("Two", Some("you")), ("One", None)];
        assert_eq!(by(&room), shown);

        // Cleared, what plays now still says whose it is.
        let _ = room.update(Message::ClearPlayedPressed);
        assert_eq!(by(&room), [("Two", Some("Ada"))]);

        // The name is another player's word: no longer than a name is, and
        // one line.
        let long = format!("\u{202e}B\no{}", "o".repeat(MOST_NAME));
        hear(&mut room, told("Three", Some((3, &long))));
        assert_eq!(by(&room)[0].1, Some(format!("B{}", "o".repeat(MOST_NAME - 1)).as_str()));
        // One that is no name, or passes for this player's own, is none.
        for (track, name) in [("Four", " "), ("Five", "you"), ("Six", " YOU ")] {
            hear(&mut room, told(track, Some((3, name))));
            assert_eq!(by(&room)[0], (track, Some(NAMELESS)));
        }
        hear(&mut room, told("Three", Some((3, "Yousef"))));
        assert_eq!(by(&room)[0].1, Some("Yousef"));

        // It goes with the room. Let in again while that still plays, it
        // says so again, on the row there is.
        let before = room.played().len();
        hear(&mut room, Heard::Ended("The host closed the room.".to_owned()));
        assert!(by(&room).iter().all(|(_, by)| by.is_none()));
        let _ = room.update(Message::JoinPressed(invite().to_string()));
        hear(&mut room, Heard::Joined(Ok(Entered::test("Studio"))));
        hear(&mut room, told("Three", Some((3, "Bo"))));
        assert_eq!((room.played().len(), by(&room)[0]), (before, ("Three", Some("Bo"))));

        // By a host from before members had a number, nobody asked.
        let mut room = guest();
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        assert_eq!(by(&room), [("One", None)]);
    }

    #[test]
    fn what_played_is_kept_for_the_next_launch_whenever_it_changed() {
        let told = |room: &mut State, programme| {
            let session = room.session;
            room.update(linked(session, Heard::Told(programme)))
        };
        let mut room = guest();
        let effects = told(&mut room, programme("One", &["Ada"]));
        assert_eq!(effects, [Effect::SaveRoomPlayed(vec![song("One")])]);
        // Who is in changed, not what played.
        assert_eq!(told(&mut room, programme("One", &["Ada", "Bo"])), []);
        let effects = told(&mut room, programme("Two", &["Ada", "Bo"]));
        assert_eq!(kept_titles(&effects), Some(vec!["Two", "One"]));

        // Leaving changes nothing of it, and clearing nothing clears nothing.
        assert_eq!(room.update(Message::LeavePressed), [Effect::Room(Command::Leave)]);
        let effects = room.update(Message::ClearPlayedPressed);
        assert_eq!(kept_titles(&effects), Some(Vec::new()));
        assert_eq!(room.update(Message::ClearPlayedPressed), []);
    }

    #[test]
    fn an_app_that_goes_leaves_the_room_it_is_in() {
        let left = [Effect::Room(Command::Leave)];
        assert_eq!(State::default().close(), []);

        let mut room = hosting();
        assert_eq!(room.close(), left);
        assert_eq!(room.stage(), Stage::Outside);
        let mut room = guest();
        assert_eq!(room.close(), left);
        assert_eq!(room.stage(), Stage::Outside);
        // One that is still being opened, or asked for.
        let mut room = State::default();
        let _ = room.update(Message::CreatePressed);
        assert_eq!(room.close(), left);
        let mut room = State::default();
        let _ = room.update(Message::JoinPressed(invite().to_string()));
        assert_eq!(room.close(), left);
        assert_eq!(room.close(), []);
    }

    #[test]
    fn a_host_shows_the_cover_of_what_plays_and_of_nothing_else() {
        let read = |track, cover| Message::CoverRead { track, cover };
        let shown = |cover: &[u8]| [Effect::Room(Command::Show(Some(cover.to_vec())))];

        let mut room = hosting();
        assert!(!room.show(None));
        assert!(room.show(Some(7)));
        assert!(!room.show(Some(7)));
        assert_eq!(room.update(read(7, Some(vec![1, 2]))), shown(&[1, 2]));
        // A track without a cover; and a cover read for a track that plays
        // no more.
        assert_eq!(room.update(read(7, None)), []);
        assert!(room.show(Some(8)));
        assert_eq!(room.update(read(7, Some(vec![1, 2]))), []);
        assert!(room.show(None));
        assert_eq!(room.update(read(8, Some(vec![3]))), []);

        // Nobody hosts: nobody is shown anything.
        assert!(!State::default().show(Some(7)));
        assert!(!guest().show(Some(7)));
        assert_eq!(guest().update(read(7, Some(vec![1]))), []);
    }

    #[test]
    fn a_guest_sees_the_cover_the_host_shows_until_another_track_plays() {
        let jpeg = || Some(vec![0xff, 0xd8]);
        let mut room = guest();
        assert_eq!(room.cover(), None);
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        hear(&mut room, Heard::Shown(jpeg()));
        let cover = room.cover().cloned().expect("a cover is shown");
        assert!(cover.starts_with("data:image/jpeg;base64,"));

        // Someone came in: the same track, under the same cover.
        hear(&mut room, Heard::Told(programme("One", &["Ada", "Bo"])));
        assert_eq!(room.cover(), Some(&cover));
        // Another track has none until the host shows it; nor one that
        // the host says is without.
        hear(&mut room, Heard::Told(programme("Two", &["Ada", "Bo"])));
        assert_eq!(room.cover(), None);
        hear(&mut room, Heard::Shown(jpeg()));
        assert_eq!(room.cover(), Some(&cover));
        hear(&mut room, Heard::Shown(None));
        assert_eq!(room.cover(), None);

        // Outside, nothing is shown.
        hear(&mut room, Heard::Shown(jpeg()));
        hear(&mut room, Heard::Ended("The host closed the room.".to_owned()));
        assert_eq!(room.cover(), None);
        hear(&mut room, Heard::Shown(jpeg()));
        assert_eq!(room.cover(), None);
    }

    #[test]
    fn a_hosted_room_is_told_what_plays_only_when_it_changed() {
        let programme = programme("One", &["Ada"]);
        let tell = |programme: &Programme| Some(Effect::Room(Command::Tell(programme.clone())));

        // Nobody hosts: nobody is told.
        assert_eq!(State::default().tell(programme.clone()), None);
        assert_eq!(guest().tell(programme.clone()), None);

        let mut room = hosting();
        assert_eq!(room.tell(programme.clone()), tell(&programme));
        assert_eq!(room.tell(programme.clone()), None);
        let nothing = Programme::default();
        assert_eq!(room.tell(nothing.clone()), tell(&nothing));
    }

    /// A file of a room's track, of which nothing has arrived, somewhere
    /// that goes with what this returns first.
    fn arriving() -> (tempfile::TempDir, Arriving) {
        let folder = tempfile::tempdir().unwrap();
        let source = Arriving::create(folder.path().join("1"), 1_000).unwrap();
        (folder, source)
    }

    fn timed(track: u32, seconds: u64, playing: bool) -> Heard {
        Heard::Timed(Some(Timing {
            track,
            timeline: audio::Timeline {
                position: std::time::Duration::from_secs(seconds),
                at: Instant::now(),
                playing,
            },
        }))
    }

    /// What `effects` ask of the player.
    fn commands(effects: &[Effect]) -> Vec<&audio::Command> {
        let mut commands = Vec::new();
        for effect in effects {
            if let Effect::Player(command) = effect {
                commands.push(command);
            }
        }
        commands
    }

    /// Tells `room` what the link heard of its session.
    fn heard(room: &mut State, heard: Heard) -> Vec<Effect> {
        let session = room.session;
        room.update(linked(session, heard))
    }

    fn read(title: &str, extension: Option<&'static str>) -> Option<Box<Received>> {
        Some(Box::new(Received {
            title: Some(title.to_owned()),
            artist: Some("Someone".to_owned()),
            album: Some("Songs".to_owned()),
            year: Some(1997),
            extension,
            cover: Some(vec![0xff, 0xd8]),
            ..Received::default()
        }))
    }

    #[test]
    fn a_guests_player_follows_the_room_from_track_to_track() {
        let (_folder, one) = arriving();
        let (_other, two) = arriving();
        let mut room = guest();
        assert!(room.tuned() && room.listening() && !room.holds_engine());
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));

        // Offered, a track is not loaded before the host says where it is.
        let offered = |track, source: &Arriving, next| Heard::Offered {
            track,
            source: source.clone(),
            next,
        };
        assert_eq!(heard(&mut room, offered(1, &one, false)), []);
        assert_eq!(room.note().as_deref(), None);
        let effects = heard(&mut room, timed(1, 30, true));
        let [audio::Command::Stream { ticket, source, timeline }] = commands(&effects)[..] else {
            panic!("not loaded: {effects:?}");
        };
        assert!(State::owns(*ticket) && !State::owns(7));
        assert_eq!(source, &one);
        assert_eq!(timeline.position, std::time::Duration::from_secs(30));
        assert!(room.holds_engine());
        assert_eq!(room.position_ms(), 30_000);
        assert_eq!(room.note().as_deref(), None);
        let first = *ticket;

        // Where it is said again, the engine is told, and loads nothing.
        let effects = heard(&mut room, timed(1, 32, true));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Follow { ticket, .. }] if *ticket == first
        ));

        // What follows is queued behind it once it is offered.
        let effects = heard(&mut room, offered(2, &two, true));
        let [audio::Command::Follow { .. }, audio::Command::QueueStream { ticket, source }] =
            commands(&effects)[..]
        else {
            panic!("not queued: {effects:?}");
        };
        assert_eq!(source, &two);
        let second = *ticket;
        assert_ne!(second, first);

        // What the engine tells of the track is what the bar shows.
        let report = |room: &mut State, event| assert_eq!(room.report(event), []);
        let seconds = std::time::Duration::from_secs;
        report(&mut room, audio::Event::Started { ticket: first, duration: Some(seconds(200)) });
        report(&mut room, audio::Event::Position { ticket: first, position: seconds(33) });
        assert_eq!((room.position_ms(), room.duration_ms()), (33_000, Some(200_000)));
        report(&mut room, audio::Event::Waiting { ticket: first, waiting: true });
        assert_eq!(room.note().as_deref(), Some(WAITING));
        report(&mut room, audio::Event::Waiting { ticket: first, waiting: false });

        // The engine goes on to the queued track by itself, and the host
        // then says where that is: followed, not loaded again.
        report(&mut room, audio::Event::Started { ticket: second, duration: Some(seconds(100)) });
        // Not of the one before, which is the last its host named.
        assert_eq!((room.position_ms(), room.duration_ms()), (0, None));
        // The host's word of the track before, late: nothing is loaded for
        // it, and what follows the track the engine went on to is queued
        // behind that one.
        assert_eq!(heard(&mut room, timed(1, 199, true)), []);
        let (_third, three) = arriving();
        let effects = heard(&mut room, offered(3, &three, true));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::QueueStream { source, .. }] if source == &three
        ));
        hear(&mut room, Heard::Told(programme("Two", &["Ada"])));
        let effects = heard(&mut room, timed(2, 0, true));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Follow { ticket, .. }] if *ticket == second
        ));
        // What the engine still tells of the track before is passed over.
        report(&mut room, audio::Event::Position { ticket: first, position: seconds(199) });
        assert_eq!(room.position_ms(), 0);

        // The host pauses: said, and followed.
        let effects = heard(&mut room, timed(2, 10, false));
        assert_eq!(commands(&effects).len(), 1);
        assert_eq!(room.note().as_deref(), Some(HOST_PAUSED));

        // Nothing plays in the room: the engine drops what it has.
        let effects = heard(&mut room, Heard::Timed(None));
        assert_eq!(commands(&effects), [&audio::Command::Stop]);
        assert!(!room.holds_engine());
        assert_eq!(heard(&mut room, Heard::Timed(None)), []);
    }

    #[test]
    fn a_guest_whose_host_goes_back_a_song_hears_the_right_one_after_it() {
        let folder = tempfile::tempdir().unwrap();
        let source = |name: &str| Arriving::create(folder.path().join(name), 1_000).unwrap();
        let (one, two, three) = (source("1"), source("2"), source("3"));
        let mut room = guest();
        hear(&mut room, Heard::Told(programme("Two", &["Ada"])));
        let offered = |track, source: &Arriving, next| Heard::Offered { track, source: source.clone(), next };
        let _ = heard(&mut room, offered(2, &two, false));
        let _ = heard(&mut room, offered(3, &three, true));
        let _ = heard(&mut room, timed(2, 5, true));
        // Back to the one before, as the link tells it.
        let _ = heard(&mut room, Heard::Follows(None));
        let _ = heard(&mut room, offered(4, &one, false));
        let _ = heard(&mut room, Heard::Follows(Some(2)));
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        let effects = heard(&mut room, timed(4, 0, true));
        let [
            audio::Command::Stream { source: plays, .. },
            audio::Command::QueueStream { source: follows, ticket },
        ] = commands(&effects)[..]
        else {
            panic!("not both: {effects:?}");
        };
        assert_eq!((plays, follows), (&one, &two));
        // The engine goes on to it by itself, and nothing is loaded for it.
        let ticket = *ticket;
        let started = audio::Event::Started { ticket, duration: None };
        assert_eq!(room.report(started), []);
        let effects = heard(&mut room, timed(2, 0, true));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Follow { ticket: follows, .. }] if *follows == ticket
        ));
    }

    #[test]
    fn a_guest_whose_host_is_a_moment_ahead_goes_on_to_the_next_song_without_a_gap() {
        let folder = tempfile::tempdir().unwrap();
        let source = |name: &str| Arriving::create(folder.path().join(name), 1_000).unwrap();
        let mut room = guest();
        let told = |title: &str, play| Heard::Told(Programme { play: Some(play), ..programme(title, &["Ada"]) });
        let offered = |track: u32, next| Heard::Offered { track, source: source(&track.to_string()), next };
        hear(&mut room, told("One", 1));
        let _ = heard(&mut room, offered(1, false));
        let _ = heard(&mut room, offered(2, true));
        let effects = heard(&mut room, timed(1, 24, true));
        let Some(audio::Command::QueueStream { ticket, .. }) = commands(&effects).last() else {
            panic!("not queued: {effects:?}");
        };
        let second = *ticket;
        // The host is in the second already, and here the first still ends.
        hear(&mut room, told("Two", 2));
        let effects = heard(&mut room, offered(3, true));
        assert!(matches!(commands(&effects)[..], [audio::Command::Follow { .. }]), "{effects:?}");
        let started = audio::Event::Started { ticket: second, duration: None };
        assert_eq!(room.report(started), []);
        let effects = heard(&mut room, timed(2, 0, true));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Follow { ticket, .. }, audio::Command::QueueStream { .. }] if *ticket == second
        ));
    }

    #[test]
    fn a_guest_stops_and_starts_listening_and_goes_on_to_music_of_its_own() {
        let (_folder, one) = arriving();
        let mut room = guest();
        // Nothing to pause yet: the choice is kept for when there is.
        assert_eq!(room.toggle(), Some(Vec::new()));
        assert!(!room.listening());
        let offered = Heard::Offered {
            track: 1,
            source: one,
            next: false,
        };
        let _ = heard(&mut room, offered);
        let effects = heard(&mut room, timed(1, 5, true));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Stream { .. }, audio::Command::Pause]
        ));
        assert_eq!(room.note().as_deref(), Some(PAUSED_HERE));
        assert_eq!(room.toggle(), Some(vec![Effect::Player(audio::Command::Play)]));
        assert_eq!(room.toggle(), Some(vec![Effect::Player(audio::Command::Pause)]));
        let _ = room.toggle();

        // Music of its own: the room is listened to no more, and what the
        // host says moves nothing in the player.
        room.tune_out();
        assert!(!room.tuned() && !room.holds_engine() && room.can_listen());
        assert_eq!(room.toggle(), None);
        assert_eq!(room.note().as_deref(), Some(OWN_MUSIC));
        assert_eq!(heard(&mut room, timed(1, 9, true)), []);
        // Until it listens again: loaded where the room is by then.
        let effects = room.update(Message::ListenPressed);
        assert!(matches!(commands(&effects)[..], [audio::Command::Stream { .. }]));
        assert!(room.tuned() && !room.can_listen());
        assert_eq!(room.update(Message::ListenPressed), []);

        // A host from before rooms had sound has nothing to listen to.
        let mut silent = State::default();
        let _ = silent.update(Message::JoinPressed(invite().to_string()));
        let entered = Entered {
            sound: false,
            ..Entered::test("Studio")
        };
        hear(&mut silent, Heard::Joined(Ok(entered)));
        assert!(!silent.tuned() && !silent.can_listen());
        assert_eq!(silent.toggle(), None);
        assert_eq!(silent.note().as_deref(), Some(NO_SOUND));
        assert_eq!(silent.keeps(), None);
    }

    #[test]
    fn a_guest_remembers_only_the_last_tracks_its_host_said_are_too_long() {
        let mut room = guest();
        let said = MOST_REFUSED as u32 + 10;
        for track in 1..=said {
            let size = 300 * 1024 * 1024;
            hear(&mut room, Heard::Refused { track, size });
        }
        let refused = &room.hearing().unwrap().refused;
        assert_eq!(refused.len(), MOST_REFUSED);
        assert_eq!(refused.first().map(|(track, _)| *track), Some(11));
        assert_eq!(refused.last().map(|(track, _)| *track), Some(said));
    }

    #[test]
    fn a_track_too_long_or_that_cannot_be_played_is_shown_and_not_heard() {
        let (_folder, one) = arriving();
        let mut room = guest();
        let refused = Heard::Refused {
            track: 1,
            size: 300 * 1024 * 1024,
        };
        assert_eq!(heard(&mut room, refused), []);
        assert_eq!(heard(&mut room, timed(1, 30, true)), []);
        assert!(!room.holds_engine());
        // Where the host says it is, all the same.
        assert_eq!(room.position_ms(), 30_000);
        let note = room.note().unwrap();
        assert!(note.contains("300 MB") && note.contains("256"), "{note}");

        // One the engine gives up on is not loaded again.
        let offered = Heard::Offered {
            track: 2,
            source: one,
            next: false,
        };
        let _ = heard(&mut room, offered);
        let effects = heard(&mut room, timed(2, 0, true));
        let [audio::Command::Stream { ticket, .. }] = commands(&effects)[..] else {
            panic!("not loaded: {effects:?}");
        };
        let failed = audio::Event::Failed {
            ticket: *ticket,
            error: "no codec".to_owned(),
        };
        assert_eq!(room.report(failed), []);
        assert!(!room.holds_engine());
        assert_eq!(room.note().as_deref(), Some(NOT_PLAYABLE));
        assert_eq!(heard(&mut room, timed(2, 2, true)), []);

        // What arrived of a track the host moved on from is gone.
        assert_eq!(heard(&mut room, Heard::Withdrawn(2)), []);
        assert_eq!(room.cells(), []);
    }

    #[test]
    fn a_guest_keeps_the_tracks_it_chooses_and_is_asked_before_the_rest_go() {
        let (folder, one) = arriving();
        let (_other, two) = arriving();
        let mut room = guest();
        room.keep_in = Some(folder.path().join("Music").join(kept::FOLDER));
        let session = room.session;
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        assert_eq!(room.cells(), [Cell::None]);

        let offered = |track, source: &Arriving| Heard::Offered {
            track,
            source: source.clone(),
            next: false,
        };
        let _ = heard(&mut room, offered(1, &one));
        let _ = heard(&mut room, timed(1, 0, true));
        // Arriving: it can be asked to be kept, and is once it is here.
        assert_eq!(room.cells(), [Cell::Receiving]);
        assert_eq!(room.unkept(), 0);
        assert_eq!(room.update(Message::KeepPressed(1)), []);
        assert_eq!(room.cells(), [Cell::Keeping]);

        // Whole, it is read for what it says of itself.
        let effects = heard(&mut room, Heard::Received { track: 1, whole: true });
        let reads = Effect::ReadRoomTrack {
            session,
            track: 1,
            path: one.path().to_path_buf(),
        };
        assert_eq!(effects, [reads]);
        // Read, it goes by its own tags, under its own cover, and is kept
        // under a name made of them.
        let was_read = |track, read| Message::TrackRead { session, track, read };
        let effects = room.update(was_read(1, read("One (remaster)", Some("flac"))));
        let keeps = Effect::KeepRoomTrack {
            session,
            track: 1,
            from: one.path().to_path_buf(),
            folder: folder.path().join("Music").join(kept::FOLDER),
            name: "Someone - One (remaster)".to_owned(),
            extension: "flac",
        };
        assert_eq!(kept_titles(&effects), Some(vec!["One (remaster)"]));
        assert!(effects.contains(&keeps));
        assert_eq!(room.playing().map(|song| song.title.as_str()), Some("One (remaster)"));
        assert!(room.cover().is_some_and(|cover| cover.starts_with("data:image/jpeg")));
        assert_eq!(room.cells(), [Cell::Keeping]);
        // Told again by the host, it is the same row.
        hear(&mut room, Heard::Told(programme("One", &["Ada", "Bo"])));
        assert_eq!(room.played().len(), 1);
        let was_kept = |track, kept| Message::TrackKept { session, track, kept };
        let kept = kept::Kept {
            path: folder.path().join("kept.flac"),
            already: false,
        };
        assert_eq!(room.update(was_kept(1, Ok(kept))), [Effect::RoomTrackKept]);
        assert_eq!(room.cells(), [Cell::Kept]);
        assert_eq!(room.update(Message::KeepPressed(1)), []);

        // The next one is here whole and not kept: leaving asks first.
        hear(&mut room, Heard::Told(programme("Two", &["Ada"])));
        let _ = heard(&mut room, offered(2, &two));
        let _ = heard(&mut room, timed(2, 0, true));
        let _ = heard(&mut room, Heard::Received { track: 2, whole: true });
        // Of no kind the library takes, it is not kept.
        let _ = room.update(was_read(2, read("Two", None)));
        assert_eq!(room.cells(), [Cell::Keep(2), Cell::Kept]);
        assert_eq!(room.update(Message::KeepPressed(2)), []);
        assert_eq!(room.cells(), [Cell::Failed(2, NOT_PLAYABLE.to_owned()), Cell::Kept]);
        // Read again as a file it takes, it is: every track at once.
        let _ = room.update(was_read(2, read("Two", Some("mp3"))));
        let effects = room.update(Message::KeepAllPressed);
        assert!(matches!(
            &effects[..],
            [Effect::KeepRoomTrack { track: 2, name, extension: "mp3", .. }] if name == "Someone - Two"
        ));
        assert_eq!(room.update(was_kept(2, Err("disk full".to_owned()))), []);
        assert_eq!(room.cells(), [Cell::Failed(2, "disk full".to_owned()), Cell::Kept]);
        assert_eq!(room.unkept(), 1);
        let asks = [Effect::ConfirmRoomLeave { session, unkept: 1 }];
        assert_eq!(room.update(Message::LeavePressed), asks);
        assert_eq!(room.stage(), Stage::Guest);

        // Sure, it leaves, and the room's files go; what played stays,
        // with nothing left to keep.
        let left = [
            Effect::Room(Command::Leave),
            Effect::ClearRoomFiles(files::folder(session)),
        ];
        assert_eq!(room.update(Message::LeaveConfirmed(session + 1)), []);
        assert_eq!(room.stage(), Stage::Guest);
        assert_eq!(room.update(Message::LeaveConfirmed(session)), left);
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(titles(room.played()), ["Two", "One (remaster)"]);
        assert_eq!(room.cells(), [Cell::None, Cell::None]);
        assert_eq!(room.update(Message::KeepPressed(1)), []);
    }

    /// The song the host says its track is, before it offers its file.
    fn named(track: u32, title: &str) -> Heard {
        Heard::Named {
            track,
            song: TrackIdentity {
                title: title.to_owned(),
                artist: Some("Someone".to_owned()),
                duration_ms: Some(215_000),
                ..TrackIdentity::default()
            },
        }
    }

    /// A file of this player's own library, as the link opened it.
    fn own_file(folder: &std::path::Path, name: &str) -> Arriving {
        let path = folder.join(name);
        std::fs::write(&path, [7; 64]).unwrap();
        Arriving::whole(path).unwrap()
    }

    #[test]
    fn a_guest_that_has_the_rooms_track_plays_its_own_file_of_it_where_the_room_is() {
        let (folder, one) = arriving();
        let (_other, two) = arriving();
        let own = own_file(folder.path(), "own.flac");
        let mut room = guest();
        room.keep_in = Some(folder.path().join("Music").join(kept::FOLDER));
        let session = room.session;
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        let offered = |track, source: &Arriving, next| Heard::Offered {
            track,
            source: source.clone(),
            next,
        };

        // Named and offered, the track waits for its library to be looked
        // through: nothing of the host's is played meanwhile.
        hear(&mut room, named(1, "One"));
        assert_eq!(heard(&mut room, offered(1, &one, false)), []);
        assert_eq!(heard(&mut room, timed(1, 30, true)), []);
        assert!(!room.holds_engine());

        // Its own file is what the engine is given, where the room is,
        // and what is read for what the track says of itself.
        let owned = |track, source: Option<&Arriving>| Heard::Owned {
            track,
            source: source.cloned(),
        };
        let effects = heard(&mut room, owned(1, Some(&own)));
        let reads = |source: &Arriving| Effect::ReadRoomTrack {
            session,
            track: 1,
            path: source.path().to_path_buf(),
        };
        assert!(effects.contains(&reads(&own)), "{effects:?}");
        let [audio::Command::Stream { ticket, source, timeline }] = commands(&effects)[..] else {
            panic!("not loaded: {effects:?}");
        };
        assert_eq!(source, &own);
        assert_eq!(timeline.position, std::time::Duration::from_secs(30));
        let first = *ticket;
        assert!(State::owns(first) && room.holds_engine());

        // It is the room's track still: shown in the bar, by what its own
        // file says, and said to be from this player's library.
        assert_eq!(room.playing().map(|song| song.title.as_str()), Some("One"));
        assert_eq!(room.file(), Some(FILE_OWN));
        assert_eq!(room.cells(), [Cell::Own]);
        let was_read = |track, read| Message::TrackRead { session, track, read };
        let _ = room.update(was_read(1, read("One (my rip)", Some("flac"))));
        assert_eq!(room.playing().map(|song| song.title.as_str()), Some("One (my rip)"));
        assert_eq!(titles(room.played()), ["One (my rip)"]);
        assert!(room.cover().is_some());

        // There is nothing to keep of it: it is in the library already,
        // and leaving takes nothing away.
        assert_eq!(room.update(Message::KeepPressed(1)), []);
        assert_eq!(room.update(Message::KeepAllPressed), []);
        assert_eq!(room.cells(), [Cell::Own]);
        assert_eq!(room.unkept(), 0);
        // Said so where the host lets nothing be kept, too.
        hear(&mut room, Heard::Keeping(false));
        assert_eq!(room.cells(), [Cell::Own]);
        hear(&mut room, Heard::Keeping(true));

        // The host goes on telling where the track is: followed.
        let effects = heard(&mut room, timed(1, 32, true));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Follow { ticket, .. }] if *ticket == first
        ));

        // What follows is its own as well, queued behind the first.
        hear(&mut room, named(2, "Two"));
        let _ = heard(&mut room, offered(2, &two, true));
        let own_two = own_file(folder.path(), "own-two.flac");
        let effects = heard(&mut room, owned(2, Some(&own_two)));
        let Some(audio::Command::QueueStream { ticket, source }) = commands(&effects).last() else {
            panic!("not queued: {effects:?}");
        };
        assert_eq!(source, &own_two);
        let second = *ticket;

        // The queued file cannot be opened: the host's is wanted, and
        // queued in its place, with what plays not touched.
        let failed = |ticket| audio::Event::Failed {
            ticket,
            error: "no sound in it".to_owned(),
        };
        let effects = room.report(failed(second));
        let wants = |track| Effect::Room(Command::Own { track, mine: None });
        assert_eq!(effects.first(), Some(&wants(2)));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Follow { ticket, .. }, audio::Command::QueueStream { source, .. }]
                if *ticket == first && source == &two
        ), "{effects:?}");
        assert_eq!(room.file(), Some(FILE_OWN));

        // The file that plays breaks off in the middle of the track: the
        // host's is wanted, and played where the room is, as a file that
        // is still arriving.
        let effects = room.report(failed(first));
        assert_eq!(effects.first(), Some(&wants(1)));
        let Some(audio::Command::Stream { ticket, source, .. }) = commands(&effects).first() else {
            panic!("the host's file is not loaded: {effects:?}");
        };
        assert_eq!(source, &one);
        let third = *ticket;
        assert_ne!(third, first);
        assert_eq!(room.file(), Some("Arriving"));
        assert_eq!(room.cells(), [Cell::Receiving]);
        // It goes by what the host told again, until its file is read.
        assert_eq!(room.playing().map(|song| song.title.as_str()), Some("One"));
        assert!(room.cover().is_none());
        // What the link says came of it changes nothing more.
        let effects = heard(&mut room, owned(1, None));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Follow { ticket, .. }] if *ticket == third
        ));
        assert_eq!(titles(room.played()), ["One"]);

        // Here whole, it is a track of the room as any: read, and kept
        // when asked.
        let effects = heard(&mut room, Heard::Received { track: 1, whole: true });
        assert_eq!(effects, [reads(&one)]);
        assert_eq!(room.file(), Some("Received"));
        assert_eq!(room.cells(), [Cell::Keep(1)]);
        assert_eq!(room.unkept(), 1);
        // And the host's file failing is the end of it, as it was.
        assert_eq!(room.report(failed(third)), []);
        assert_eq!(room.note().as_deref(), Some(NOT_PLAYABLE));
    }

    #[test]
    fn a_guest_plays_the_hosts_file_of_a_track_it_has_no_file_of_its_own_for() {
        let (folder, one) = arriving();
        let mut room = guest();
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        let offered = Heard::Offered {
            track: 1,
            source: one.clone(),
            next: false,
        };
        hear(&mut room, named(1, "One"));
        let _ = heard(&mut room, offered);
        assert_eq!(heard(&mut room, timed(1, 30, true)), []);

        // It has none, or its own was not there as its library read it:
        // the host's is played as it arrives.
        let none = Heard::Owned { track: 1, source: None };
        let effects = heard(&mut room, none);
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Stream { source, .. }] if source == &one
        ));
        assert_eq!(room.file(), Some("Arriving"));
        assert_eq!(room.cells(), [Cell::Receiving]);

        // An own file said late, for a track that is here whole by then,
        // is not played: the room's is the one it has.
        let _ = heard(&mut room, Heard::Received { track: 1, whole: true });
        let late = Heard::Owned {
            track: 1,
            source: Some(own_file(folder.path(), "own.flac")),
        };
        let effects = heard(&mut room, late);
        assert!(matches!(commands(&effects)[..], [audio::Command::Follow { .. }]), "{effects:?}");
        assert_eq!(effects.len(), 1);
        assert_eq!(room.file(), Some("Received"));
        // And one for a track the room does not offer is nothing.
        let stray = Heard::Owned {
            track: 9,
            source: Some(own_file(folder.path(), "stray.flac")),
        };
        assert_eq!(heard(&mut room, stray), []);

        // No more songs are held to be looked for than a room names.
        for track in 10..40 {
            hear(&mut room, named(track, "Song"));
        }
        let Place::Guest { hearing, .. } = &room.place else {
            panic!("not a guest");
        };
        assert_eq!(hearing.named.len(), MOST_NAMED);
    }

    #[test]
    fn whether_its_own_copies_are_played_is_kept_and_said_when_a_room_is_joined() {
        let mut room = State::default();
        assert!(room.plays_own());
        assert_eq!(room.update(Message::OwnChosen(false)), [Effect::SaveRoomOwn(false)]);
        assert!(!room.plays_own());
        let effects = room.update(Message::JoinPressed(invite().to_string()));
        assert!(matches!(
            &effects[..],
            [Effect::Room(Command::Join { own: false, .. })]
        ));
    }

    #[test]
    fn nothing_is_kept_where_the_host_does_not_let_it_or_there_is_nowhere_to() {
        let (_folder, one) = arriving();
        let mut room = guest();
        let session = room.session;
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        let offered = Heard::Offered {
            track: 1,
            source: one,
            next: false,
        };
        let _ = heard(&mut room, offered);
        let _ = heard(&mut room, timed(1, 0, true));
        let _ = heard(&mut room, Heard::Received { track: 1, whole: true });
        let _ = room.update(Message::TrackRead { session, track: 1, read: read("One", Some("flac")) });
        assert_eq!(room.keeps(), Some(true));

        // No folder in the library: said, and it can be tried again.
        assert_eq!(room.update(Message::KeepPressed(1)), []);
        assert_eq!(room.cells(), [Cell::Failed(1, NOWHERE_TO_KEEP.to_owned())]);

        // The host lets nothing be kept from now on.
        assert_eq!(heard(&mut room, Heard::Keeping(false)), []);
        assert_eq!(room.keeps(), Some(false));
        assert_eq!(room.cells(), [Cell::None]);
        assert_eq!(room.update(Message::KeepPressed(1)), []);
        // Nothing is asked before leaving then, and the files go.
        assert_eq!(room.unkept(), 0);
        let left = [
            Effect::Room(Command::Leave),
            Effect::ClearRoomFiles(files::folder(session)),
        ];
        assert_eq!(room.update(Message::LeavePressed), left);

        // A file that is not the one the host said is played, never kept.
        let (_folder, wrong) = arriving();
        let mut room = guest();
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        let offered = Heard::Offered {
            track: 1,
            source: wrong,
            next: false,
        };
        let _ = heard(&mut room, offered);
        let _ = heard(&mut room, timed(1, 0, true));
        assert_eq!(heard(&mut room, Heard::Received { track: 1, whole: false }), []);
        assert_eq!(room.cells(), [Cell::None]);
        assert_eq!(room.update(Message::KeepPressed(1)), []);
        assert_eq!(room.unkept(), 0);
    }

    #[test]
    fn a_host_has_its_guests_sent_what_plays_and_chooses_whether_they_keep_it() {
        let path = |name: &str| Some(PathBuf::from(name));
        let carry = |playing: Option<PathBuf>, next: Option<PathBuf>| {
            Some(Effect::Room(Command::Carry { playing, next }))
        };
        // Nobody hosts: nothing is sent.
        assert_eq!(State::default().carry(path("one"), None), None);
        assert_eq!(guest().carry(path("one"), None), None);

        // Nor again what the link was last given, which at first is
        // nothing.
        let mut room = hosting();
        assert!(room.carries(None, None));
        assert!(!room.carries(path("one").as_deref(), None));
        assert_eq!(room.carry(path("one"), None), carry(path("one"), None));
        assert!(room.carries(path("one").as_deref(), None));
        assert!(!room.carries(path("one").as_deref(), path("two").as_deref()));
        assert_eq!(room.carry(path("one"), path("two")), carry(path("one"), path("two")));
        // One too long to send is said until another plays.
        hear(&mut room, Heard::Carrying { size: 300 * 1024 * 1024, sent: false });
        assert!(room.host_note().is_some_and(|note| note.contains("300 MB")));
        assert_eq!(room.carry(path("two"), None), carry(path("two"), None));
        assert_eq!(room.host_note(), None);

        // The choice is kept, and told the link while there is a room.
        assert!(!room.keeping());
        let chosen = [
            Effect::SaveRoomKeeping(true),
            Effect::Room(Command::Keeping(true)),
        ];
        assert_eq!(room.update(Message::KeepingChosen(true)), chosen);
        assert_eq!(room.update(Message::KeepingChosen(true)), []);
        let _ = room.update(Message::LeavePressed);
        assert_eq!(room.update(Message::KeepingChosen(false)), [Effect::SaveRoomKeeping(false)]);
        // And the next room opens with it.
        let _ = room.update(Message::KeepingChosen(true));
        let opened = Effect::Room(Command::Open {
            session: 2,
            name: NAMELESS.to_owned(),
            keeping: true,
            folder: files::folder(2),
            own: true,
        });
        assert_eq!(room.update(Message::CreatePressed), [opened]);

        // A guest whose player has no sound is known as one.
        let mut room = hosting();
        let silent = Heard::Asked {
            peer: 1,
            name: "Ada".to_owned(),
            sound: false,
            votes: false,
            hands: true,
            standing: crate::platform::room::friends::Standing::default(),
        };
        hear(&mut room, silent);
        assert!(!room.asking()[0].sound);
    }

    /// What the file of a room's track says of itself: that it is called this
    /// (nothing, when it has no tags).
    fn says(room: &mut State, track: u32, title: Option<&str>) {
        let read = Received {
            title: title.map(str::to_owned),
            extension: Some("flac"),
            ..Received::default()
        };
        let session = room.session;
        let _ = room.update(Message::TrackRead { session, track, read: Some(Box::new(read)) });
    }

    /// The host tells that `title` plays, as the play of this number.
    fn hears_play(room: &mut State, title: &str, play: u64) {
        let programme = Programme { play: Some(play), ..programme(title, &["Ada"]) };
        let _ = heard(room, Heard::Told(programme));
    }

    /// What the guest's bar and the first row of what played call the track.
    fn shows(room: &State) -> [&str; 2] {
        [&room.playing().unwrap().title, &room.played()[0].song.title]
    }

    #[test]
    fn a_song_without_tags_goes_by_the_name_its_host_sees() {
        let (_folder, one) = arriving();
        let mut room = guest();
        hears_play(&mut room, "First", 1);
        let _ = heard(&mut room, timed(7, 1, true));
        // Here and read before it plays, as what follows is.
        let _ = heard(&mut room, Heard::Offered { track: 1, source: one, next: true });
        says(&mut room, 1, None);
        hears_play(&mut room, "untitled recording", 2);
        assert_eq!(shows(&room)[1], "untitled recording");
        let _ = heard(&mut room, timed(1, 0, true));
        // Told once more, as somebody comes in; and played a second time.
        hears_play(&mut room, "untitled recording", 2);
        assert_eq!(shows(&room), ["untitled recording"; 2]);
        hears_play(&mut room, "untitled recording", 3);
        let _ = heard(&mut room, timed(1, 0, true));
        assert_eq!(shows(&room), ["untitled recording"; 2]);
        assert!(room.played().iter().all(|played| !played.song.title.is_empty()));
    }

    #[test]
    fn a_song_whose_host_edits_its_tags_as_it_plays_has_one_name_everywhere() {
        let (_folder, one) = arriving();
        let mut room = guest();
        hears_play(&mut room, "Two", 1);
        let _ = heard(&mut room, Heard::Offered { track: 1, source: one, next: false });
        let _ = heard(&mut room, timed(1, 5, true));
        // Its file calls it something else than the host did.
        says(&mut room, 1, Some("Two (Live)"));
        assert_eq!(shows(&room), ["Two (Live)"; 2]);

        hears_play(&mut room, "Second", 1);
        assert_eq!(shows(&room), ["Second"; 2]);
        assert_eq!(room.played().len(), 1);
        let copy = room.hearing().unwrap().playing().unwrap();
        assert!(copy.is(&room.played()[0].song), "the row is still that file's");
        // Undone, it is as it was.
        hears_play(&mut room, "Two", 1);
        assert_eq!(shows(&room), ["Two (Live)"; 2]);

        // Edited once more, and what plays next is none of that.
        hears_play(&mut room, "Third", 1);
        hears_play(&mut room, "Else", 2);
        hears_play(&mut room, "Else", 2);
        assert_eq!(room.played()[1].song.title, "Third");
        let _ = heard(&mut room, timed(2, 0, true));
        assert_eq!(shows(&room), ["Else"; 2]);
        // Played again as it is called by now.
        hears_play(&mut room, "Third", 3);
        let _ = heard(&mut room, timed(1, 0, true));
        assert_eq!(shows(&room), ["Third"; 2]);
    }

    #[test]
    fn why_no_room_was_joined_goes_as_the_user_goes_back() {
        let mut room = State::default();
        let _ = room.update(Message::JoinPressed("hello".to_owned()));
        assert_eq!(room.said(), Some(NOT_AN_INVITE));
        assert_eq!(room.update(Message::JoinBackPressed), []);
        assert_eq!(room.said(), None);
        // The link its host shares is as good as the code.
        let link = JoinLink::new(invite(), "Sam").to_string();
        assert_eq!(room.update(Message::JoinPressed(link)), [join(1, NAMELESS)]);
    }

    #[test]
    fn rows_that_others_keep_moving_are_soon_answered_all_the_same() {
        let mut room = hosting();
        let _ = room.hear(asked(1, "Ada"));
        let start = Instant::now();
        let at = |millis| start + std::time::Duration::from_millis(millis);
        // What is over her comes and goes twice a second, and each hold ends
        // as its time is up.
        let mut ends: Vec<(u64, u64)> = Vec::new();
        let (mut since, mut longest, mut held) = (0, 0, 0);
        for now in (0..20_000).step_by(100) {
            for (_, turn) in ends.extract_if(.., |(end, _)| *end <= now) {
                let _ = room.update(Message::Settled(turn));
            }
            if let Some(Effect::SettleRoom { turn, after }) = room.watch_rows(now / 500, at(now)) {
                ends.push((now + millis(after), turn));
            }
            if room.is_settled(1) {
                since = now + 100;
            } else {
                held += 100;
                longest = longest.max(now + 100 - since);
            }
        }
        assert!((700..=1_500).contains(&longest), "{longest}");
        assert!(held <= 20_000 / 3, "{held}");
        // What the user does moves her for another moment, always.
        let _ = room.update(Message::DeclinePressed(9));
        assert!(room.watch_rows(99, at(20_000)).is_some());
        assert!(!room.is_settled(1));
    }

    #[test]
    fn a_guest_is_told_whether_it_is_where_the_room_is() {
        let seconds = std::time::Duration::from_secs;
        assert_eq!(hosting().sync(), None);
        let mut room = guest();
        assert_eq!(room.sync(), None, "nothing plays");
        let _ = heard(&mut room, timed(1, 30, true));
        assert_eq!(room.sync(), Some(Sync::Behind), "its file is not here");
        let (_folder, source) = arriving();
        let _ = heard(&mut room, Heard::Offered { track: 1, source, next: false });
        assert_eq!(room.sync(), Some(Sync::Behind), "it is not heard yet");
        let ticket = room.hearing().unwrap().loaded.unwrap().ticket;
        let at = |room: &mut State, position| {
            let _ = room.report(audio::Event::Position { ticket, position: seconds(position) });
            room.sync()
        };
        assert_eq!(at(&mut room, 30), Some(Sync::With));
        // One measure may be off; two are not where the room is.
        assert_eq!(at(&mut room, 33), Some(Sync::With));
        assert_eq!(at(&mut room, 33), Some(Sync::Behind));
        assert_eq!(at(&mut room, 30), Some(Sync::With));

        let _ = room.report(audio::Event::Waiting { ticket, waiting: true });
        assert_eq!(room.sync(), Some(Sync::Behind));
        let _ = room.report(audio::Event::Waiting { ticket, waiting: false });
        // Where nothing is to be heard, there is nothing to be in step with.
        let _ = room.toggle();
        assert_eq!(room.sync(), None, "paused here");
        let _ = room.toggle();
        let _ = heard(&mut room, timed(1, 31, false));
        assert_eq!(room.sync(), None, "the host paused");
    }

    #[test]
    fn an_output_that_is_late_is_given_the_rooms_track_that_much_sooner() {
        let (_folder, one) = arriving();
        let mut room = guest();
        assert_eq!(room.delay_ms(), 0);
        let kept = |delay| Effect::SaveRoomDelay(delay);
        // Set before anything plays, it is only kept.
        assert_eq!(room.update(Message::DelayNudged(150)), [kept(150)]);
        let offered = Heard::Offered {
            track: 1,
            source: one,
            next: false,
        };
        let _ = heard(&mut room, offered);
        let at = Instant::now();
        let timing = Timing {
            track: 1,
            timeline: audio::Timeline {
                position: std::time::Duration::from_secs(30),
                at,
                playing: true,
            },
        };
        let effects = heard(&mut room, Heard::Timed(Some(timing)));
        let [audio::Command::Stream { timeline, .. }] = commands(&effects)[..] else {
            panic!("not loaded: {effects:?}");
        };
        assert_eq!(timeline.at, at - std::time::Duration::from_millis(150));

        // Moved while it plays, the track is loaded anew where it is by
        // the new reckoning; and it goes no further than it can be set.
        let effects = room.update(Message::DelayNudged(-200));
        assert_eq!(effects[0], kept(-50));
        let [audio::Command::Stream { timeline, .. }] = commands(&effects)[..] else {
            panic!("not loaded anew: {effects:?}");
        };
        assert_eq!(timeline.at, at + std::time::Duration::from_millis(50));
        assert_eq!(room.update(Message::DelayNudged(-1_000))[0], kept(-delay::MOST));
        assert_eq!(room.update(Message::DelayNudged(-10)), []);
    }

    /// A room this player hosts with the guest Ada, peer 1, in it, and a
    /// folder to take tracks in.
    fn hosting_ada() -> State {
        let mut room = hosting();
        room.keep_in = Some(PathBuf::from("/music/Listen Together"));
        hear(&mut room, asked(1, "Ada"));
        let _ = room.update(Message::AcceptPressed(1));
        room
    }

    /// What Ada asks for as `request`: a track, or the playlist `list` of
    /// them.
    fn request(request: u32, list: Option<&str>, titles: &[&str]) -> Heard {
        let requested = |title: &&str| Requested {
            song: song(title),
            size: 9,
            recording: crate::platform::room::Recording::default(),
        };
        Heard::Requested {
            peer: 1,
            request,
            list: list.map(str::to_owned),
            tracks: titles.iter().map(requested).collect(),
        }
    }

    fn reply(request: u32, reply: Reply) -> Effect {
        Effect::Room(Command::Reply {
            peer: 1,
            request,
            reply,
        })
    }

    /// Where the file of track `index` of the request of `key` is fetched
    /// to.
    fn fetched_to(room: &State, key: u64, index: u32) -> PathBuf {
        files::folder(room.session).join(format!("asked-{key}-{index}"))
    }

    fn fetch(room: &State, key: u64, request: u32, index: u32) -> Effect {
        Effect::Room(Command::Fetch {
            peer: 1,
            request,
            index,
            to: fetched_to(room, key, index),
        })
    }

    /// Tells `room` what a guest asks for: the ticket its library is
    /// asked under, and the songs it is asked whether it holds.
    fn seeks(room: &mut State, asked: Heard) -> (u64, Vec<TrackIdentity>) {
        match heard(room, asked).as_slice() {
            [Effect::Library(LibraryCommand::FindHeld { ticket, songs })] => {
                (*ticket, songs.clone())
            }
            effects => panic!("the library is not asked: {effects:?}"),
        }
    }

    /// What comes of what a guest asks for: at once where the library is
    /// not asked, else once it has said it holds none of it.
    fn sought(room: &mut State, asked: Heard) -> Vec<Effect> {
        let effects = heard(room, asked);
        match effects.as_slice() {
            [Effect::Library(LibraryCommand::FindHeld { ticket, songs })] => {
                room.held(*ticket, vec![None; songs.len()])
            }
            _ => effects,
        }
    }

    #[test]
    fn what_a_guest_asks_for_is_heard_once_the_library_said_what_it_holds_of_it() {
        let mut room = hosting_ada();
        let _ = room.update(Message::QueueingChosen(1, Queueing::All));

        // The library is asked for the songs as the guest named them,
        // and until it answers nothing is known of the request.
        let (ticket, songs) = seeks(&mut room, request(1, Some("Mix"), &["One", "Two"]));
        let titles: Vec<&str> = songs.iter().map(|song| song.title.as_str()).collect();
        assert_eq!(titles, ["One", "Two"]);
        assert_eq!(songs[0].artist.as_deref(), Some("Someone"));
        assert!(!room.has_requests());
        // What it holds is queued from the library, and only the rest
        // is fetched.
        let effects = room.held(ticket, vec![Some(7), None]);
        let key = room.requests()[0].key;
        assert_eq!(effects, [reply(1, Reply::Accepted), fetch(&room, key, 1, 1)]);
        assert_eq!(room.filed(), [(key, 0, Here::Held(7))]);
        // It answers once.
        assert_eq!(room.held(ticket, vec![Some(7), None]), []);
        assert_eq!(room.requests().len(), 1);

        // What is not heard anyway is turned down as it comes, with
        // nothing asked of the library: more than a request may list or
        // nothing at all, and whatever a guest that is not let or not in
        // the room asks for. As much as may be listed is looked for.
        let many = vec!["One"; MOST_LISTED + 1];
        assert_eq!(heard(&mut room, request(2, Some("All"), &many)), [reply(2, Reply::Denied)]);
        assert_eq!(heard(&mut room, request(3, Some("None"), &[])), [reply(3, Reply::Denied)]);
        let (_, songs) = seeks(&mut room, request(4, Some("Most"), &many[1..]));
        assert_eq!(songs.len(), MOST_LISTED);
        let _ = room.update(Message::QueueingChosen(1, Queueing::No));
        assert_eq!(heard(&mut room, request(5, None, &["One"])), [reply(5, Reply::Denied)]);
        let _ = room.update(Message::QueueingChosen(1, Queueing::All));
        let _ = heard(&mut room, Heard::Left(1));
        assert_eq!(heard(&mut room, request(6, None, &["One"])), [reply(6, Reply::Denied)]);

        // Only a room's host hears of requests, and only of its room's.
        assert_eq!(heard(&mut guest(), request(1, None, &["One"])), []);
        let stale = linked(room.session + 1, request(7, None, &["One"]));
        assert_eq!(room.update(stale), []);
    }

    #[test]
    fn a_request_is_heard_by_the_room_as_it_is_when_the_library_answers() {
        // Its guest left meanwhile: turned down as a request from nobody
        // in the room is, whatever the library holds.
        let mut room = hosting_ada();
        let _ = room.update(Message::QueueingChosen(1, Queueing::All));
        let (ticket, _) = seeks(&mut room, request(1, None, &["One"]));
        assert_eq!(heard(&mut room, Heard::Left(1)), [Effect::Chime(audio::Chime::Left)]);
        assert_eq!(room.held(ticket, vec![Some(7)]), [reply(1, Reply::Denied)]);
        assert!(!room.has_requests());

        // Requests are heard in the order the library answers them,
        // which is the order they came in; one told twice is looked for
        // once and asked once; and a guest let no more by then is turned
        // down.
        let mut room = hosting_ada();
        let _ = room.update(Message::QueueingChosen(1, Queueing::Asks));
        let first = seeks(&mut room, request(1, None, &["One"])).0;
        assert_eq!(heard(&mut room, request(1, None, &["One"])), []);
        let second = seeks(&mut room, request(2, None, &["Two"])).0;
        let late = seeks(&mut room, request(3, None, &["Three"])).0;
        assert_eq!(room.held(first, vec![None]), []);
        assert_eq!(heard(&mut room, request(1, None, &["One"])), []);
        assert_eq!(room.held(second, vec![Some(7)]), []);
        let titles: Vec<String> = room.requests().into_iter().map(|row| row.title).collect();
        assert_eq!(titles, ["One", "Two"]);
        let _ = room.update(Message::QueueingChosen(1, Queueing::No));
        assert_eq!(room.held(late, vec![None]), [reply(3, Reply::Denied)]);
        assert_eq!(room.requests().len(), 2);

        // The room closed meanwhile: nothing comes of it, nor in the
        // next room, whose own requests are answered for themselves.
        let mut room = hosting_ada();
        let _ = room.update(Message::QueueingChosen(1, Queueing::All));
        let (closed, _) = seeks(&mut room, request(1, None, &["One"]));
        let _ = room.update(Message::LeavePressed);
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.held(closed, vec![Some(7)]), []);
        let _ = room.update(Message::CreatePressed);
        hear(&mut room, Heard::Opened(Ok(invite())));
        hear(&mut room, asked(1, "Ada"));
        let _ = room.update(Message::AcceptPressed(1));
        let _ = room.update(Message::QueueingChosen(1, Queueing::All));
        let (ticket, _) = seeks(&mut room, request(1, None, &["Two"]));
        assert_eq!(room.held(closed, vec![Some(7)]), []);
        assert!(!room.has_requests());
        let effects = room.held(ticket, vec![None]);
        let key = room.requests()[0].key;
        assert_eq!(effects, [reply(1, Reply::Accepted), fetch(&room, key, 1, 0)]);
    }

    #[test]
    fn a_host_takes_what_a_guest_asks_for_as_it_lets_that_guest() {
        let mut room = hosting_ada();
        let lets = |requests| Effect::Room(Command::Let { peer: 1, requests });
        let chosen = |queueing| Message::QueueingChosen(1, queueing);

        // A guest the host does not let is turned down unasked.
        assert_eq!(sought(&mut room, request(1, None, &["One"])), [reply(1, Reply::Denied)]);
        assert!(!room.has_requests());

        // Let, what it asks for waits for the host's word; told twice, it
        // is asked once.
        assert_eq!(room.update(chosen(Queueing::Asks)), [lets(true)]);
        assert_eq!(room.update(chosen(Queueing::Asks)), []);
        assert_eq!(sought(&mut room, request(2, None, &["One"])), []);
        assert_eq!(sought(&mut room, request(2, None, &["One"])), []);
        let rows = room.requests();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "One");
        assert_eq!(rows[0].byline, "from Ada \u{b7} Someone");
        assert_eq!(rows[0].standing, Standing::Asked);
        assert!(rows[0].tracks.is_empty());

        // Turned down, its row goes and its guest is told.
        let denied = [reply(2, Reply::Denied)];
        assert_eq!(room.update(Message::RequestDismissed(rows[0].key)), denied);
        assert!(!room.has_requests());

        // Taken, its file is fetched.
        let _ = sought(&mut room, request(3, None, &["Two"]));
        let key = room.requests()[0].key;
        let effects = room.update(Message::RequestAccepted(key));
        assert_eq!(effects, [reply(3, Reply::Accepted), fetch(&room, key, 3, 0)]);
        assert_eq!(room.update(Message::RequestAccepted(key)), []);
        let receiving = Standing::Coming("Receiving".to_owned());
        assert_eq!(room.requests()[0].standing, receiving);

        // A track is taken unasked where the host said so, its file
        // fetched once the guest sends no other; a playlist is still the
        // host's to take.
        assert_eq!(room.update(chosen(Queueing::Singles)), []);
        let taken = [reply(4, Reply::Accepted)];
        assert_eq!(sought(&mut room, request(4, None, &["Three"])), taken);
        assert_eq!(sought(&mut room, request(5, Some("Mix"), &["Four", "Five"])), []);
        let rows = room.requests();
        assert_eq!(rows[1].standing, receiving);
        assert_eq!(rows[2].standing, Standing::Asked);
        assert_eq!(rows[2].title, "Mix");
        assert_eq!(rows[2].byline, "from Ada \u{b7} Playlist \u{b7} 2 tracks \u{b7} 1 MB");
        assert_eq!(rows[2].tracks, ["Four \u{2014} Someone", "Five \u{2014} Someone"]);

        // Whatever it asks for is taken where the host said that: what
        // waited, too.
        assert_eq!(room.update(chosen(Queueing::All)), [reply(5, Reply::Accepted)]);
        let coming = Standing::Coming("Receiving 1 of 2".to_owned());
        assert_eq!(room.requests()[2].standing, coming);

        // No longer let, it is told so, and what the host took is still
        // fetched.
        assert_eq!(room.update(chosen(Queueing::No)), [lets(false)]);
        assert_eq!(room.requests().len(), 3);
        assert_eq!(sought(&mut room, request(6, None, &["Six"])), [reply(6, Reply::Denied)]);
    }

    #[test]
    fn nothing_is_taken_without_a_folder_to_take_it_in() {
        let mut room = hosting_ada();
        room.keep_in = None;
        let _ = room.update(Message::QueueingChosen(1, Queueing::All));
        assert_eq!(sought(&mut room, request(1, None, &["One"])), [reply(1, Reply::Denied)]);
        let rows = room.requests();
        let said = format!("\u{201c}One\u{201d} from Ada could not be queued. {NOWHERE_TO_TAKE}");
        assert_eq!(rows[0].standing, Standing::Failed(said.clone()));
        assert_eq!(room.unqueued(), Some(said));

        // Seen, its row goes: its guest was told already.
        assert_eq!(room.update(Message::RequestDismissed(rows[0].key)), []);
        assert_eq!(room.unqueued(), None);
    }

    #[test]
    fn the_files_of_a_request_are_fetched_one_at_a_time_and_queued_in_their_order() {
        let mut room = hosting_ada();
        let _ = room.update(Message::QueueingChosen(1, Queueing::All));
        let effects = sought(&mut room, request(1, Some("Mix"), &["One", "Two", "Three"]));
        let key = room.requests()[0].key;
        assert_eq!(effects, [reply(1, Reply::Accepted), fetch(&room, key, 1, 0)]);
        let fetched = |index, fetched| Heard::Fetched {
            peer: 1,
            request: 1,
            index,
            fetched,
        };
        let filing = |room: &State, index: u32, title: &str| Effect::FileRoomRequest {
            session: room.session,
            key,
            index,
            from: fetched_to(room, key, index),
            folder: PathBuf::from("/music/Listen Together"),
            title: title.to_owned(),
        };
        let filed = |room: &State, index: u32, at: &str| Message::RequestFiled {
            session: room.session,
            key,
            index,
            filed: Ok(PathBuf::from(at)),
        };
        let waits = |room: &State| -> Vec<(usize, PathBuf)> {
            let filed = room.filed().into_iter();
            let at = |(_, index, here)| match here {
                Here::Filed(path) => Some((index, path)),
                Here::Held(_) => None,
            };
            filed.filter_map(at).collect()
        };

        // Here, a file is put in the library, and the next one fetched;
        // one that did not come is passed over.
        let effects = heard(&mut room, fetched(0, Ok(())));
        assert_eq!(effects, [filing(&room, 0, "One"), fetch(&room, key, 1, 1)]);
        let coming = Standing::Coming("Receiving 1 of 3".to_owned());
        assert_eq!(room.requests()[0].standing, coming);
        let lost = "The track stopped arriving.";
        let effects = heard(&mut room, fetched(1, Err(lost.to_owned())));
        assert_eq!(effects, [fetch(&room, key, 1, 2)]);
        let effects = heard(&mut room, fetched(2, Ok(())));
        assert_eq!(effects, [filing(&room, 2, "Three")]);
        // What the link tells twice counts once.
        assert_eq!(heard(&mut room, fetched(2, Ok(()))), []);

        // The last is in the library's folder first: it waits for the one
        // before it, as a request's tracks are queued in their order.
        let (one, three) = ("/music/Listen Together/One.flac", "/music/Listen Together/Three.flac");
        let message = filed(&room, 2, three);
        assert_eq!(room.update(message), [Effect::RoomTrackKept]);
        assert_eq!(waits(&room), []);
        let message = filed(&room, 0, one);
        assert_eq!(room.update(message), [Effect::RoomTrackKept]);
        assert_eq!(waits(&room), [(0, PathBuf::from(one))]);
        room.queued(key, 0, 11);
        assert_eq!(room.settle(), []);
        assert_eq!(waits(&room), [(2, PathBuf::from(three))]);

        // Every track of it queued or failed, the tracks that came are a
        // playlist of the host's, its guest is told that not all of it
        // came, and its row stays to say why.
        room.queued(key, 2, 12);
        let made = Effect::Library(LibraryCommand::CreatePlaylist {
            name: "Mix".to_owned(),
            tracks: vec![11, 12],
        });
        assert_eq!(room.settle(), [made, reply(1, Reply::Failed)]);
        let said = format!(
            "1 of the 3 tracks of \u{201c}Mix\u{201d} from Ada could not be queued. {lost}"
        );
        assert_eq!(room.requests()[0].standing, Standing::Failed(said.clone()));
        assert_eq!(room.unqueued(), Some(said));
        assert_eq!(room.settle(), []);
        assert_eq!(room.update(Message::RequestDismissed(key)), []);
        assert!(!room.has_requests());
    }

    #[test]
    fn what_the_guests_ask_for_keeps_its_order_whatever_the_host_puts_up_next() {
        let queued = |model: &Model| -> Vec<i64> {
            model.queue.entries().iter().map(|entry| entry.track_id).collect()
        };
        let mut model = Model {
            room: hosting(),
            ..Model::default()
        };
        model.queue.replace([10, 20, 30], 0);

        // Without the host putting anything up next.
        for id in [1, 2, 3] {
            enqueue(&mut model, 0, id);
        }
        assert_eq!(queued(&model), [10, 1, 2, 3, 20, 30]);

        // What the host puts there is ahead of the guests', in its order.
        model.queue.play_next([100]);
        enqueue(&mut model, 0, 4);
        model.queue.play_next([101]);
        assert_eq!(queued(&model), [10, 100, 101, 1, 2, 3, 4, 20, 30]);

        // One that played or was removed is waited behind no more.
        model.queue.go_to(6);
        enqueue(&mut model, 0, 5);
        assert_eq!(queued(&model)[6..], [4, 5, 20, 30]);
        let five = model.queue.entries()[7].key;
        model.queue.remove(five);
        model.queue.play_next([102]);
        enqueue(&mut model, 0, 6);
        enqueue(&mut model, 0, 7);
        assert_eq!(queued(&model)[6..], [4, 102, 6, 7, 20, 30]);
    }

    #[test]
    fn what_a_guest_asked_for_goes_with_it_as_far_as_it_had_not_come() {
        let mut room = hosting_ada();
        let _ = room.update(Message::QueueingChosen(1, Queueing::Asks));
        let _ = sought(&mut room, request(1, None, &["One"]));
        let _ = sought(&mut room, request(2, Some("Mix"), &["Two", "Three"]));
        let key = room.requests()[1].key;
        let _ = room.update(Message::RequestAccepted(key));
        let fetched = Heard::Fetched {
            peer: 1,
            request: 2,
            index: 0,
            fetched: Ok(()),
        };
        let _ = heard(&mut room, fetched);

        // Gone, what waited for the host's word goes; of what was taken,
        // the file that is here is still queued, and no other comes.
        assert_eq!(heard(&mut room, Heard::Left(1)), [Effect::Chime(audio::Chime::Left)]);
        assert_eq!(room.requests().len(), 1);
        let filed = Message::RequestFiled {
            session: room.session,
            key,
            index: 0,
            filed: Ok(PathBuf::from("/music/Listen Together/Two.flac")),
        };
        assert_eq!(room.update(filed), [Effect::RoomTrackKept]);
        room.queued(key, 0, 7);
        let made = Effect::Library(LibraryCommand::CreatePlaylist {
            name: "Mix".to_owned(),
            tracks: vec![7],
        });
        assert_eq!(room.settle(), [made, reply(2, Reply::Failed)]);
        let said = "1 of the 2 tracks of \u{201c}Mix\u{201d} from Ada could not be queued. Ada left \
                    the room.";
        assert_eq!(room.unqueued().as_deref(), Some(said));

        // What was fetched goes with the room.
        let effects = room.update(Message::LeavePressed);
        assert!(effects.contains(&Effect::ClearRoomFiles(files::folder(1))));
    }

    #[test]
    fn a_guest_asks_for_what_its_host_lets_it_and_is_told_what_became_of_it() {
        let mut room = guest();
        let track = |title: &str| {
            let requested = Requested {
                song: song(title),
                size: 9,
                recording: crate::platform::room::Recording::default(),
            };
            (requested, PathBuf::from(format!("/music/{title}.flac")))
        };
        let shown = |title: &str| (title.to_owned(), "Someone".to_owned());
        let says = |room: &State| -> Vec<String> { room.asked_for().iter().map(Own::says).collect() };

        // Not let, it picks from nothing and asks for nothing.
        assert!(!room.may_ask());
        let _ = room.update(Message::PickPressed(Picking::Song));
        assert_eq!(room.picking(), None);
        assert_eq!(room.ask(shown("One"), None, Ok(vec![track("One")])), []);
        assert!(room.asked_for().is_empty());

        // Let, what it picked is asked for, and what it picked from
        // closes.
        hear(&mut room, Heard::Lets(true));
        assert!(room.may_ask());
        let _ = room.update(Message::PickPressed(Picking::Song));
        let _ = room.update(Message::PickSearched("on".to_owned()));
        assert_eq!((room.picking(), room.pick_query()), (Some(Picking::Song), "on"));
        let asked = Effect::Room(Command::Request {
            request: 1,
            list: None,
            tracks: vec![track("One")],
        });
        assert_eq!(room.ask(shown("One"), None, Ok(vec![track("One")])), [asked]);
        assert_eq!(room.picking(), None);
        assert_eq!(says(&room), ["Asked"]);

        // The host's word, as it comes: its last shows for a while.
        let replied = |request, reply| Heard::Replied { request, reply };
        let forgets = |request| {
            [Effect::ForgetRoomAnswer {
                session: 1,
                request,
                after: ANSWER_SHOWN,
            }]
        };
        hear(&mut room, replied(1, Reply::Accepted));
        assert_eq!(says(&room), ["Sending"]);
        assert_eq!(heard(&mut room, replied(1, Reply::Queued)), forgets(1));
        assert_eq!(says(&room), ["Queued"]);
        // Its last word is its last.
        hear(&mut room, replied(1, Reply::Denied));
        assert_eq!(says(&room), ["Queued"]);

        // A playlist says which of its tracks the host fetches.
        let list = vec![track("Two"), track("Three")];
        let _ = room.ask(shown("Mix"), Some("Mix".to_owned()), Ok(list));
        hear(&mut room, replied(2, Reply::Accepted));
        hear(&mut room, Heard::Fetching { request: 2, index: 1 });
        assert_eq!(says(&room), ["Queued", "Sending 2 of 2"]);
        assert_eq!(heard(&mut room, replied(2, Reply::Failed)), forgets(2));
        assert_eq!(room.asked_for()[1].answer, Answer::Failed(NOT_ALL_QUEUED.to_owned()));

        // What cannot be sent is not asked for, and says why; and what
        // the host turns down says so.
        let unsent = room.ask(shown("Four"), None, Err("Too large.".to_owned()));
        assert_eq!(unsent, forgets(3));
        let _ = room.ask(shown("Five"), None, Ok(vec![track("Five")]));
        assert_eq!(heard(&mut room, replied(4, Reply::Denied)), forgets(4));
        assert_eq!(says(&room), ["Queued", "Failed", "Failed", "Denied"]);

        // Shown long enough, a row the host is done with goes; one it is
        // not done with stays, and so does every row of another room's.
        let _ = room.ask(shown("Six"), None, Ok(vec![track("Six")]));
        let seen = |session, request| Message::AnswerSeen { session, request };
        assert_eq!(room.update(seen(1, 1)), []);
        assert_eq!(room.update(seen(1, 5)), []);
        assert_eq!(room.update(seen(9, 2)), []);
        assert_eq!(says(&room), ["Failed", "Failed", "Denied", "Asked"]);
        for request in 2..=4 {
            let _ = room.update(seen(1, request));
        }
        assert_eq!(says(&room), ["Asked"]);

        // No longer let, what it picks from closes.
        let _ = room.update(Message::PickPressed(Picking::Playlist));
        assert_eq!(room.picking(), Some(Picking::Playlist));
        hear(&mut room, Heard::Lets(false));
        assert_eq!(room.picking(), None);
        assert!(!room.may_ask());
    }
}
