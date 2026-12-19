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
//! The room's link ([`crate::platform::room`]) carries it between players,
//! off the UI thread: an update asks it ([`Command`]) and what it tells
//! comes back ([`Event`]), each room under a session number of its own, so
//! that what an earlier room still tells is passed over.

mod delay;
mod files;
mod keeping;
pub(super) mod kept;
mod name;
mod played;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use nsh_core::prelude::SharedString;

use super::lyrics::Shown;
use super::playback::Transport;
use super::{Effect, Model};
use crate::audio::{self, Arriving};
use crate::library::received::{About, Received};
use crate::library::{Lyrics, Track};
use crate::platform::room::{
    Command, Entered, Event, Heard, Invite, Programme, Song, Timing, MOST_TRACK,
};

/// The tracks kept of what was played in the rooms this player was in, and
/// the people a room's guests are told of.
const MOST_PLAYED: usize = 200;
const MOST_PEOPLE: usize = 16;
/// The characters kept of what a player calls itself, of a track's name or
/// one of its tags, and of why a room ended.
const MOST_NAME: usize = 40;
const MOST_TITLE: usize = 200;
const MOST_SAID: usize = 200;
/// The lines kept of a track's lyrics, and the characters of each.
const MOST_LINES: usize = 2_000;
const MOST_LINE: usize = 400;
/// The tracks a guest remembers its host said are too long to be sent: the
/// last of them.
const MOST_REFUSED: usize = 64;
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

const NOT_AN_INVITE: &str = "That is not a join code.";
/// What a player that gave no name is called.
const NAMELESS: &str = "Someone";
const NO_SOUND: &str = "This room's host runs an older 618 Player: you see what plays, without \
                        sound.";
const NOT_PLAYABLE: &str = "This track cannot be played here.";
const OWN_MUSIC: &str = "You are listening to your own music.";
const PAUSED_HERE: &str = "Paused here: the room plays on.";
const HOST_PAUSED: &str = "The host has paused.";
const WAITING: &str = "Waiting for the room's track to arrive.";
const NOWHERE_TO_KEEP: &str = "Add a folder to your library to keep tracks in.";
/// How far the file of what plays is here, as Song Information says it.
const FILE_ARRIVING: &str = "Arriving";
const FILE_HERE: &str = "Received";
const FILE_WRONG: &str = "Not the file the host said";
const FILE_UNPLAYABLE: &str = "Cannot be played here";
const FILE_REFUSED: &str = "Too large to send";

/// A player in a room that is not this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Person {
    /// What the link calls its connection, while it lasts.
    pub(super) id: u64,
    pub(super) name: String,
    /// Its player plays the room's sound: one from before rooms had any
    /// sees what plays, and hears nothing.
    pub(super) sound: bool,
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
        let people = self.people.iter().take(MOST_PEOPLE);
        Self {
            playing: self.playing.map(song),
            people: people.map(|name| called(&kept(name, MOST_NAME))).collect(),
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
    /// What was pasted is to be read as an invite, and its room joined.
    JoinPressed(String),
    /// The person asking is to be let in.
    AcceptPressed(u64),
    /// The person asking is to be turned away.
    DeclinePressed(u64),
    /// The guest is to be put out of the room.
    RemovePressed(u64),
    /// This player's room is to be closed, the room it is in left, or the
    /// room it waits for given up. A guest with tracks it did not keep is
    /// asked first ([`Effect::ConfirmRoomLeave`]).
    LeavePressed,
    /// The guest is sure: the room is left, and what was not kept goes.
    LeaveConfirmed,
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
        /// Who showed the invite and waits for the host's word, the first
        /// to ask first.
        asking: Vec<Person>,
        /// Who the host let in, in that order.
        guests: Vec<Person>,
        /// What the link was last given to tell the guests.
        told: Option<Programme>,
        /// The track whose cover the guests are shown, or will be once
        /// it is read; none while nothing plays.
        covered: Option<i64>,
        /// The files the link was last given to send: of what plays, and
        /// of what follows.
        carried: (Option<PathBuf>, Option<PathBuf>),
        /// The bytes of the file of what plays, when it is too long to be
        /// sent.
        unsent: Option<u64>,
    },
    Asking,
    Guest {
        /// What the host is called.
        host: String,
        told: Programme,
        /// The cover the host shows of what plays, as a `data:` URI.
        cover: Option<SharedString>,
        /// What this player hears of the room.
        hearing: Hearing,
    },
}

/// What a guest hears of its room, and what it has of the room's tracks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Hearing {
    /// The host's player sends the room's sound.
    sound: bool,
    /// The host lets what plays be kept.
    keeping: bool,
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
    /// Where the engine is in the track it has, and how long that is.
    position_ms: u64,
    duration_ms: Option<u64>,
    /// The engine waits for what has not arrived of the track.
    waiting: bool,
    /// A file was offered: there is a folder to empty.
    offered: bool,
}

/// A room's track in the engine, under the ticket it was loaded with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Loaded {
    track: u32,
    ticket: u64,
}

/// The file of a room's track, as far as it is here.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Copy {
    track: u32,
    source: Arriving,
    arrived: Arrived,
    /// What the host told of the track as it began to play.
    told: Option<Song>,
    /// What its own tags say of it, its kind, and its cover as a `data:`
    /// URI: once it is here whole and was read.
    read: Option<(Song, Option<&'static str>)>,
    cover: Option<SharedString>,
    /// What else its tags and its stream say of it, once the read of it
    /// came back: nothing, of a file that tells nothing.
    about: Option<About>,
    /// The lyrics in its tags.
    lyrics: Option<Arc<Lyrics>>,
    keep: Keep,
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
    /// It can be kept: the room's number of it.
    Keep(u32),
    /// It is kept once it has arrived, or is being copied now.
    Keeping,
    Kept,
    /// Why it could not be kept; it can be tried again.
    Failed(u32, String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct State {
    place: Place,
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
    played: Vec<Song>,
    /// Whether what played changed since it was given out to be kept.
    played_changed: bool,
    /// Whether the guests of this player's rooms may keep what plays.
    keeping: bool,
    /// Where kept tracks go: a folder in the library's first.
    keep_in: Option<PathBuf>,
    /// How late this device's output is, in milliseconds, as its user set
    /// it: a room's track is played that much sooner.
    delay_ms: i32,
    /// The last ticket a room's track was loaded with.
    last_ticket: u64,
}

/// Outside, with no name: one whose guests may keep what plays.
impl Default for State {
    fn default() -> Self {
        Self {
            place: Place::Outside,
            said: None,
            session: 0,
            name: String::new(),
            saved_name: String::new(),
            played: Vec::new(),
            played_changed: false,
            keeping: true,
            keep_in: None,
            delay_ms: 0,
            last_ticket: 0,
        }
    }
}

impl State {
    /// Outside, under the name the last run had and with what had played
    /// in the rooms it was in.
    pub(super) fn restored() -> Self {
        let name = name::saved();
        Self {
            saved_name: name.clone(),
            name,
            played: played::saved(),
            keeping: keeping::saved(),
            delay_ms: delay::saved(),
            ..Self::default()
        }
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

    /// Whether this player hosts a room or is a guest of one.
    pub(super) fn in_a_room(&self) -> bool {
        matches!(self.stage(), Stage::Hosting | Stage::Guest)
    }

    pub(super) fn said(&self) -> Option<&str> {
        self.said.as_deref()
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// Whether the guests of this player's rooms may keep what plays.
    pub(super) fn keeping(&self) -> bool {
        self.keeping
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

    /// What the host of the room this player is a guest of is called.
    pub(super) fn host(&self) -> Option<&str> {
        match &self.place {
            Place::Guest { host, .. } => Some(host),
            _ => None,
        }
    }

    /// What the guests of the room this player is a guest of are called,
    /// itself among them.
    pub(super) fn listeners(&self) -> &[String] {
        match &self.place {
            Place::Guest { told, .. } => &told.people,
            _ => &[],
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
    /// first, each with what is said of them; nobody outside a room.
    pub(super) fn people(&self) -> Vec<(String, &'static str)> {
        match &self.place {
            Place::Hosting { asking, guests, .. } => {
                let host = [("You".to_owned(), "Host")];
                let asking = asking.iter().map(|person| (person.name.clone(), "Asks to join"));
                let guests = guests.iter().map(|person| {
                    let said = if person.sound { "" } else { "No sound" };
                    (person.name.clone(), said)
                });
                host.into_iter().chain(asking).chain(guests).collect()
            }
            Place::Guest { host, told, .. } => {
                let host = [(host.clone(), "Host")];
                let guests = told.people.iter().map(|name| (name.clone(), ""));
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
        let told = told.playing.as_ref()?;
        let read = hearing.playing().and_then(|copy| copy.read.as_ref());
        Some(read.map_or(told, |(song, _)| song))
    }

    /// The cover of what plays in the room this player is a guest of, as a
    /// `data:` URI: the one in its file once that is here, the one the
    /// host shows before; none until then, and for a track without.
    pub(super) fn cover(&self) -> Option<&SharedString> {
        let Place::Guest { cover, hearing, .. } = &self.place else {
            return None;
        };
        let read = hearing.playing().and_then(|copy| copy.cover.as_ref());
        read.or(cover.as_ref())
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
        Some(match hearing.copy(track)?.arrived {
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
    pub(super) fn played(&self) -> &[Song] {
        &self.played
    }

    /// What each row of what played offers of its track's file, in the
    /// rows' order.
    pub(super) fn cells(&self) -> Vec<Cell> {
        let hearing = self.hearing();
        let cell = |song: &Song| {
            let Some(hearing) = hearing.filter(|hearing| hearing.keeping) else {
                return Cell::None;
            };
            // The last file of that track the room sent.
            let copy = hearing.copies.iter().rev().find(|copy| copy.is(song));
            copy.map_or(Cell::None, Copy::cell)
        };
        self.played.iter().map(cell).collect()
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

    /// Whether a guest that went on to music of its own can listen to the
    /// room again.
    pub(super) fn can_listen(&self) -> bool {
        self.hearing()
            .is_some_and(|hearing| hearing.sound && !hearing.tuned)
    }

    /// Whether the engine has a track of the room.
    pub(super) fn holds_engine(&self) -> bool {
        self.hearing().is_some_and(|hearing| hearing.loaded.is_some())
    }

    /// Whether `ticket` is one a room's track was loaded with.
    pub(super) fn owns(ticket: u64) -> bool {
        ticket > TICKETS
    }

    /// Where what plays in the room is, in milliseconds, and how long it
    /// is, as the engine has it; where the host said, while it has not.
    pub(super) fn position_ms(&self) -> u64 {
        self.hearing().map_or(0, |hearing| hearing.position_ms)
    }

    pub(super) fn duration_ms(&self) -> Option<u64> {
        self.hearing().and_then(|hearing| hearing.duration_ms)
    }

    /// What a guest is to know of how it hears the room, when that is not
    /// simply the room.
    pub(super) fn note(&self) -> Option<String> {
        let hearing = self.hearing()?;
        if !hearing.sound {
            return Some(NO_SOUND.to_owned());
        }
        if !hearing.tuned {
            return Some(OWN_MUSIC.to_owned());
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
        } else if !timing.timeline.playing {
            HOST_PAUSED
        } else if hearing.waiting || hearing.loaded.is_none() {
            WAITING
        } else {
            return None;
        };
        Some(said.to_owned())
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
        if std::mem::take(&mut self.played_changed) {
            effects.push(Effect::SaveRoomPlayed(self.played.clone()));
        }
        effects
    }

    fn handle(&mut self, message: Message) -> Vec<Effect> {
        let answer = |peer, accepted| vec![Effect::Room(Command::Answer { peer, accepted })];
        let unkept = self.unkept();
        match (message, &mut self.place) {
            (Message::Named(typed), _) => self.name = kept(&typed, MOST_NAME),
            (Message::CreatePressed, Place::Outside) => {
                self.place = Place::Opening;
                let keeping = self.keeping;
                return self.enter(|session, name| Command::Open {
                    session,
                    name,
                    keeping,
                });
            }
            (Message::JoinPressed(pasted), Place::Outside) => match Invite::read(&pasted) {
                Some(invite) => {
                    self.place = Place::Asking;
                    return self.enter(|session, name| Command::Join {
                        session,
                        invite,
                        name,
                        folder: files::folder(session),
                    });
                }
                None => self.said = Some(NOT_AN_INVITE.to_owned()),
            },
            // What a guest did not keep goes with the room: it is asked.
            (Message::LeavePressed, Place::Guest { .. }) if unkept > 0 => {
                return vec![Effect::ConfirmRoomLeave { unkept }];
            }
            (
                Message::LeavePressed | Message::LeaveConfirmed,
                Place::Opening | Place::Hosting { .. } | Place::Asking | Place::Guest { .. },
            ) => {
                let mut effects = vec![Effect::Room(Command::Leave)];
                effects.extend(self.leave(None));
                return effects;
            }
            (Message::AcceptPressed(peer), Place::Hosting { asking, guests, .. }) => {
                if let Some(index) = asking.iter().position(|person| person.id == peer) {
                    guests.push(asking.remove(index));
                    return answer(peer, true);
                }
            }
            (Message::DeclinePressed(peer), Place::Hosting { asking, .. }) => {
                if let Some(index) = asking.iter().position(|person| person.id == peer) {
                    asking.remove(index);
                    return answer(peer, false);
                }
            }
            (Message::RemovePressed(peer), Place::Hosting { guests, .. }) => {
                if let Some(index) = guests.iter().position(|person| person.id == peer) {
                    guests.remove(index);
                    return vec![Effect::Room(Command::Remove(peer))];
                }
            }
            (Message::ClearPlayedPressed, place) => {
                // What plays now has not played out: it stays.
                let playing = match place {
                    Place::Guest { told, .. } => told.playing.clone(),
                    _ => None,
                };
                let playing = playing.map(|told| self.shown(&told));
                let left: Vec<Song> = playing.into_iter().collect();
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
            (Message::ListenPressed, Place::Guest { hearing, .. }) => {
                if hearing.sound && !hearing.tuned {
                    hearing.tuned = true;
                    hearing.paused = false;
                    return self.drive();
                }
            }
            (Message::KeepingChosen(keeping), place) => {
                if self.keeping == keeping {
                    return Vec::new();
                }
                self.keeping = keeping;
                let mut effects = vec![Effect::SaveRoomKeeping(keeping)];
                if matches!(place, Place::Hosting { .. }) {
                    effects.push(Effect::Room(Command::Keeping(keeping)));
                }
                return effects;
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

    /// What the link tells of this session's room. An answer counts only
    /// while it is waited for, and what a room tells only in it.
    fn hear(&mut self, heard: Heard) -> Vec<Effect> {
        match (heard, &mut self.place) {
            (Heard::Opened(Ok(invite)), Place::Opening) => {
                self.place = Place::Hosting {
                    invite,
                    asking: Vec::new(),
                    guests: Vec::new(),
                    told: None,
                    covered: None,
                    carried: (None, None),
                    unsent: None,
                };
            }
            (Heard::Joined(Ok(entered)), Place::Asking) => {
                let Entered {
                    host,
                    sound,
                    keeping,
                } = entered;
                self.place = Place::Guest {
                    host: called(&kept(&host, MOST_NAME)),
                    told: Programme::default(),
                    cover: None,
                    hearing: Hearing {
                        sound,
                        keeping,
                        // The room takes the player over.
                        tuned: sound,
                        ..Hearing::default()
                    },
                };
            }
            (Heard::Opened(Err(why)), Place::Opening)
            | (Heard::Joined(Err(why)), Place::Asking)
            | (Heard::Ended(why), Place::Guest { .. }) => {
                return self.leave(Some(kept(&why, MOST_SAID)));
            }
            (
                Heard::Asked { peer, name, sound },
                Place::Hosting { asking, guests, .. },
            ) => {
                let known = |known: &Person| known.id == peer;
                if !asking.iter().any(known) && !guests.iter().any(known) {
                    asking.push(Person {
                        id: peer,
                        name: called(&kept(&name, MOST_NAME)),
                        sound,
                    });
                }
            }
            (Heard::Left(peer), Place::Hosting { asking, guests, .. }) => {
                asking.retain(|person| person.id != peer);
                guests.retain(|person| person.id != peer);
            }
            (Heard::Carrying { size, sent }, Place::Hosting { unsent, .. }) => {
                *unsent = (!sent).then_some(size);
            }
            (Heard::Shown(shown), Place::Guest { cover, .. }) => {
                let uri = |jpeg: Vec<u8>| crate::library::jpeg_data_uri(&jpeg).into();
                *cover = shown.map(uri);
            }
            (Heard::Told(programme), Place::Guest { told, cover, .. }) => {
                let programme = programme.kept();
                // The cover was the last track's: the next one's is shown
                // once this one is told.
                if programme.playing != told.playing {
                    *cover = None;
                }
                *told = programme;
                // What plays joins what was played as it starts.
                if let Some(song) = told.playing.clone() {
                    let shown = self.shown(&song);
                    if self.played.first() != Some(&shown) {
                        self.played.insert(0, shown);
                        self.played.truncate(MOST_PLAYED);
                        self.played_changed = true;
                    }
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
                    hearing.copies.push(Copy {
                        track,
                        source,
                        arrived: Arrived::Arriving,
                        told: None,
                        read: None,
                        cover: None,
                        about: None,
                        lyrics: None,
                        keep: Keep::No,
                    });
                }
                return self.drive();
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
                if whole {
                    return vec![Effect::ReadRoomTrack {
                        session: self.session,
                        track,
                        path: copy.source.path().to_path_buf(),
                    }];
                }
            }
            (Heard::Withdrawn(track), Place::Guest { hearing, .. }) => {
                hearing.copies.retain(|copy| copy.track != track);
                return self.drive();
            }
            (Heard::Timed(timing), Place::Guest { told, hearing, .. }) => {
                hearing.timing = timing;
                // The track that plays is the one the host last told of.
                if let (Some(timing), Some(song)) = (timing, &told.playing)
                    && let Some(copy) = hearing.copy_mut(timing.track)
                    && copy.told.is_none()
                {
                    copy.told = Some(song.clone());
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
            read.find_map(|copy| copy.read.as_ref())
        });
        read.map_or_else(|| told.clone(), |(song, _)| song.clone())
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
            // A file without a name goes by the one the host told.
            title: match (&told, title.is_empty()) {
                (Some(told), true) => told.title.clone(),
                _ => title,
            },
            artist: tag(read.artist),
            album: tag(read.album),
            year: read.year,
        };
        copy.cover = read
            .cover
            .map(|jpeg| crate::library::jpeg_data_uri(&jpeg).into());
        copy.read = Some((song.clone(), read.extension));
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
        if let Some(told) = told.filter(|told| *told != song) {
            for row in self.played.iter_mut().filter(|row| **row == told) {
                *row = song.clone();
                self.played_changed = true;
            }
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
        if matches!(copy.keep, Keep::Saving | Keep::Kept) {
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
        };
        if !hearing.sound || !hearing.tuned {
            return effects;
        }
        // An output that is late is given the track that much sooner.
        let sooner = |timeline: audio::Timeline| {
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
        };
        let timing = hearing.timing.map(|timing| Timing {
            timeline: sooner(timing.timeline),
            ..timing
        });
        let Some(Timing { track, timeline }) = timing else {
            // Nothing plays in the room.
            drop_loaded(hearing, &mut effects);
            hearing.position_ms = 0;
            hearing.duration_ms = None;
            return effects;
        };
        let playable = |copy: &&Copy| copy.arrived != Arrived::Unplayable;
        // The engine went on to the queued track as the one before ran
        // out, and the host's word is still of that one: it is late, and
        // nothing is loaded for it.
        let ahead = hearing.loaded.filter(|loaded| loaded.track != track);
        let late = hearing
            .advanced
            .is_some_and(|since| since.elapsed() < ADVANCE_PATIENCE);
        if ahead.is_none() || !late {
            hearing.advanced = None;
        }
        if let Some(loaded) = ahead.filter(|_| hearing.advanced.is_some()) {
            return self.queue_following(loaded.track, ticket, effects);
        }
        let Some(source) = hearing.copy(track).filter(playable).map(|copy| copy.source.clone())
        else {
            // Its file is not offered, too long to be sent, or cannot be
            // played: shown where the host says it is, and not heard.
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
                hearing.loaded = Some(Loaded {
                    track,
                    ticket: TICKETS + ticket,
                });
                hearing.queued = None;
                hearing.waiting = false;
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
        let playable = |copy: &&Copy| copy.arrived != Arrived::Unplayable;
        let following = hearing.following.filter(|&next| next != track);
        let queued = hearing.queued.map(|queued| queued.track);
        if following != queued {
            let source = following
                .and_then(|next| hearing.copy(next).filter(playable))
                .map(|copy| copy.source.clone());
            match (following, source) {
                (Some(next), Some(source)) => {
                    ticket += 1;
                    hearing.queued = Some(Loaded {
                        track: next,
                        ticket: TICKETS + ticket,
                    });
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

    /// Takes what the engine reported of a room's track.
    pub(super) fn report(&mut self, event: audio::Event) -> Vec<Effect> {
        let Some(hearing) = self.hearing_mut() else {
            return Vec::new();
        };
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
                }
            }
            audio::Event::Position { ticket, position } if loaded(hearing, ticket) => {
                hearing.position_ms = millis(position);
            }
            audio::Event::Waiting { ticket, waiting } if loaded(hearing, ticket) => {
                hearing.waiting = waiting;
            }
            audio::Event::Failed { ticket, error } if loaded(hearing, ticket) => {
                crate::platform::report_error(&format!("A room's track failed: {error}"));
                let track = hearing.loaded.take().map(|loaded| loaded.track);
                hearing.queued = None;
                hearing.waiting = false;
                if let Some(copy) = track.and_then(|track| hearing.copy_mut(track)) {
                    copy.arrived = Arrived::Unplayable;
                }
            }
            _ => {}
        }
        Vec::new()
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
            hearing.paused = false;
            hearing.loaded = None;
            hearing.queued = None;
            hearing.advanced = None;
            hearing.waiting = false;
        }
    }

    /// Outside again: the files the room sent go with it.
    fn leave(&mut self, said: Option<String>) -> Vec<Effect> {
        let offered = self.hearing().is_some_and(|hearing| hearing.offered);
        self.place = Place::Outside;
        self.said = said;
        if offered {
            vec![Effect::ClearRoomFiles(files::folder(self.session))]
        } else {
            Vec::new()
        }
    }

    /// The app is about to go: the room this player opens, hosts, asks to
    /// be let into or is in is left, so that the link tells the others now.
    pub(super) fn close(&mut self) -> Vec<Effect> {
        self.update(Message::LeaveConfirmed)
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

    /// Has the link send the guests the files of what plays and of what
    /// follows, when this player hosts and they are not the ones the link
    /// was last given.
    fn carry(&mut self, playing: Option<PathBuf>, next: Option<PathBuf>) -> Option<Effect> {
        let Place::Hosting {
            carried, unsent, ..
        } = &mut self.place
        else {
            return None;
        };
        if carried.0 == playing && carried.1 == next {
            return None;
        }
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

    /// The file of what plays in the room now.
    fn playing(&self) -> Option<&Copy> {
        self.copy(self.timing?.track)
    }
}

impl Copy {
    /// Whether this is the file of the track a row shows as `song`: one
    /// that played, as a file that only waits to follow has no row.
    fn is(&self, song: &Song) -> bool {
        let read = self.read.as_ref().is_some_and(|(read, _)| read == song);
        self.told.is_some() && (self.told.as_ref() == Some(song) || read)
    }

    /// What a row of what played offers of this file.
    fn cell(&self) -> Cell {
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
    model.room.keep_in = model
        .folders
        .first()
        .map(|folder| folder.path.join(kept::FOLDER));
    if model.room.stage() != Stage::Hosting {
        return Vec::new();
    }
    let guests = model.room.guests().iter();
    let now = Programme {
        playing: model.current_track().map(Song::of),
        people: guests.map(|guest| guest.name.clone()).collect(),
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
    let playing = model.current_track().map(|track| track.path.clone());
    let next = model.playback.queued().map(|(_, path)| path.to_path_buf());
    effects.extend(model.room.carry(playing, next));
    effects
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

/// Keeps whether the guests of this player's rooms may keep what plays.
pub(super) fn save_keeping(keeping: bool) {
    keeping::save(keeping);
}

/// Keeps how late this device's output is taken to be.
pub(super) fn save_delay(delay_ms: i32) {
    delay::save(delay_ms);
}

/// How far a press moves the delay of this device's output.
pub(super) const DELAY_STEP: i32 = delay::STEP;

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

/// What a player wrote, as this one shows it: on one line, read the way it
/// is written, and no longer than `most` characters.
fn kept(written: &str, most: usize) -> String {
    written
        .chars()
        .filter(|c| !c.is_control() && !steers(*c))
        .take(most)
        .collect()
}

/// Whether `c` is a mark that turns the way the text after it is read
/// (those that embed, override or isolate a direction): a name with one
/// reads as another than the one that was written.
fn steers(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// What a player that calls itself `name` is called: [`NAMELESS`] when
/// that is nothing.
fn called(name: &str) -> String {
    match name.trim() {
        "" => NAMELESS.to_owned(),
        name => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::room::{test_invite as invite, Entered};

    fn open(session: u64, name: &str) -> Effect {
        Effect::Room(Command::Open {
            session,
            name: name.to_owned(),
            keeping: true,
        })
    }

    fn join(session: u64, name: &str) -> Effect {
        Effect::Room(Command::Join {
            session,
            invite: invite(),
            name: name.to_owned(),
            folder: files::folder(session),
        })
    }

    /// What the link tells of the room `session` names.
    fn linked(session: u64, heard: Heard) -> Message {
        Message::Linked(Event { session, heard })
    }

    /// Tells `room` what the link heard of its session, which asks nothing
    /// of the link: at most, what played is kept.
    fn hear(room: &mut State, heard: Heard) {
        let session = room.session;
        let effects = room.update(linked(session, heard));
        let kept = |effect: &Effect| matches!(effect, Effect::SaveRoomPlayed(_));
        assert!(effects.iter().all(kept), "{effects:?}");
    }

    /// What `effects` keep of what played, by name.
    fn kept_titles(effects: &[Effect]) -> Option<Vec<&str>> {
        effects.iter().find_map(|effect| match effect {
            Effect::SaveRoomPlayed(played) => Some(titles(played)),
            _ => None,
        })
    }

    fn asked(peer: u64, name: &str) -> Heard {
        Heard::Asked {
            peer,
            name: name.to_owned(),
            sound: true,
        }
    }

    fn hosting() -> State {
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
            people: people.iter().map(|&name| name.to_owned()).collect(),
        }
    }

    fn titles(songs: &[Song]) -> Vec<&str> {
        songs.iter().map(|song| song.title.as_str()).collect()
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
            people: vec!["Ada".to_owned(); MOST_PEOPLE + 1],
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
            playing: None,
            people: vec!["Ada".to_owned()],
        };
        hear(&mut room, Heard::Told(nothing));
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        assert_eq!(titles(room.played()), ["One", "Two", "One"]);
        assert_eq!(room.played()[0], song("One"));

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
        assert_eq!((room.position_ms(), room.duration_ms()), (0, Some(100_000)));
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
        let asks = [Effect::ConfirmRoomLeave { unkept: 1 }];
        assert_eq!(room.update(Message::LeavePressed), asks);
        assert_eq!(room.stage(), Stage::Guest);

        // Sure, it leaves, and the room's files go; what played stays,
        // with nothing left to keep.
        let left = [
            Effect::Room(Command::Leave),
            Effect::ClearRoomFiles(files::folder(session)),
        ];
        assert_eq!(room.update(Message::LeaveConfirmed), left);
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(titles(room.played()), ["Two", "One (remaster)"]);
        assert_eq!(room.cells(), [Cell::None, Cell::None]);
        assert_eq!(room.update(Message::KeepPressed(1)), []);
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

        let mut room = hosting();
        assert_eq!(room.carry(None, None), None);
        assert_eq!(room.carry(path("one"), None), carry(path("one"), None));
        assert_eq!(room.carry(path("one"), None), None);
        assert_eq!(room.carry(path("one"), path("two")), carry(path("one"), path("two")));
        // One too long to send is said until another plays.
        hear(&mut room, Heard::Carrying { size: 300 * 1024 * 1024, sent: false });
        assert!(room.host_note().is_some_and(|note| note.contains("300 MB")));
        assert_eq!(room.carry(path("two"), None), carry(path("two"), None));
        assert_eq!(room.host_note(), None);

        // The choice is kept, and told the link while there is a room.
        assert!(room.keeping());
        let chosen = [
            Effect::SaveRoomKeeping(false),
            Effect::Room(Command::Keeping(false)),
        ];
        assert_eq!(room.update(Message::KeepingChosen(false)), chosen);
        assert_eq!(room.update(Message::KeepingChosen(false)), []);
        let _ = room.update(Message::LeavePressed);
        assert_eq!(room.update(Message::KeepingChosen(true)), [Effect::SaveRoomKeeping(true)]);
        // And the next room opens with it.
        let _ = room.update(Message::KeepingChosen(false));
        let opened = Effect::Room(Command::Open {
            session: 2,
            name: NAMELESS.to_owned(),
            keeping: false,
        });
        assert_eq!(room.update(Message::CreatePressed), [opened]);

        // A guest whose player has no sound is known as one.
        let mut room = hosting();
        let silent = Heard::Asked {
            peer: 1,
            name: "Ada".to_owned(),
            sound: false,
        };
        hear(&mut room, silent);
        assert!(!room.asking()[0].sound);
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
}
