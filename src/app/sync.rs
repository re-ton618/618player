//! Syncing with another device of the user's own, as the Sync tab has it.
//!
//! The device its user sits at asks another for its library
//! ([`letters::Word::Ask`]), compares the two and has the user choose what
//! goes either way ([`choice::Choice`]); the other only waits, and both do
//! what was chosen ([`going::Going`]). The link that carries it is
//! [`crate::platform::sync`]'s; the letters are this module's. Nothing is
//! deleted or replaced on either: songs are put beside what is there,
//! playlists grow at their end, of a favourite or a rating the later word
//! holds, and plays that are lacking are written down too.
//!
//! Neither device writes down what it was at: whatever cuts a sync short,
//! comparing again finds what is left of it, and the files go on from where
//! they were. What the songs that came belong to (playlists, ratings, plays)
//! is done once the library has read them, at the end, or as the sync is
//! stopped.
//!
//! The link is open only while the tab shows or a sync is under way, and
//! nobody is looked for on the network for longer than [`PATIENCE`] at a
//! time.

mod choice;
pub(super) mod folder;
mod going;
mod letters;
#[cfg_attr(not(target_os = "android"), allow(dead_code, reason = "a computer shows no notification"))]
mod shade;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) use choice::{songs_of, Choice, Line, Ticked};
pub(super) use going::{Over, Progress};
use choice::{plays_of, tally_said};
use going::{Ended, Flow, Going};
#[cfg(target_os = "android")]
pub(super) use shade::bind;
use letters::{Catalogue, Failed, Paged, Plan, Reading, Refusal, Word};

use super::view::{count, file_size};
use super::{opinions, tabs, Effect, Model};
use crate::library::compare::playlists::Listed;
use crate::library::compare::plays::{Heard, Play};
use crate::library::compare::{Entry, Item, MOST_SONGS};
use crate::library::smart::Kept;
use crate::library::compare::opinions::{Change, Tally};
use crate::library::{Catalog, Folder, LibraryCommand, Listen, MetadataState, Opinion, Track};
use crate::platform::sync::{
    parts, CodeOver, Command, Device, DeviceId, Event, Failure, Link, Outgoing, Step, Way,
};
use crate::platform::{device_name, takes_songs};

/// How long another device is looked for, and one that went is waited for.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// How long the link stays once a sync is over and nobody looks: what was
/// said last is on its way.
const LINGER: Duration = Duration::from_secs(5);
/// How often the device that waits is told that its user still chooses, at
/// most, in milliseconds.
const STILL_EVERY_MS: i64 = 60_000;
/// Whether the system takes names that differ by their case for one: Android's
/// shared folders do.
const IGNORES_CASE: bool = cfg!(any(windows, target_os = "macos", target_os = "android"));
/// The songs that did not make it that are told of by name.
const MOST_FAILED: usize = 50;

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// The link told something.
    Linked(Event),
    /// Other devices are to be looked for once more.
    LookPressed,
    ShowCodePressed,
    HideCodePressed,
    /// The code the device shows was typed.
    PairPressed { device: DeviceId, code: String },
    CancelPairPressed,
    ForgetPressed(DeviceId),
    /// Songs that come are to be put in this folder of the library.
    FolderChosen(PathBuf),
    /// The device's library is to be compared with this one's.
    SyncPressed(DeviceId),
    /// This device's library is written out, or the other's plan, for the run
    /// of this number.
    Written { run: u64, pages: Vec<Vec<u8>> },
    Compared { run: u64, choice: Box<Choice> },
    /// What goes this way is to show.
    WayShown(Way),
    AlbumPressed(Way, usize),
    TickPressed(Way, Line),
    /// What is ticked is to be done.
    StartPressed,
    /// The sync is to end, whatever it is at.
    LeavePressed,
    /// What came of the last sync was read.
    OverClosed,
    /// The wait of this turn is over.
    Waited(u64),
}

/// What is asked of the world for a sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Work {
    Link(Command),
    /// Writes the library out, with the plays among `listens` and what is free
    /// in the folder, off the UI thread ([`Message::Written`]).
    Write {
        run: u64,
        ours: Box<Catalogue>,
        listens: Vec<Listen>,
        into: Option<PathBuf>,
    },
    /// Writes out what the other device is to do, as the library is.
    WritePlan { run: u64, plan: Box<Plan> },
    /// Compares the two, off the UI thread ([`Message::Compared`]).
    Compare {
        run: u64,
        ours: Box<Catalogue>,
        listens: Vec<Listen>,
        theirs: Box<Catalogue>,
        heard_ms: i64,
        /// Whether the other device takes songs, and the folder this one
        /// puts them in.
        takes: bool,
        into: Option<PathBuf>,
    },
    /// Tells the system of songs that came, where it keeps an index of them.
    Index(Vec<PathBuf>),
    /// Tells of it after a while ([`Message::Waited`]).
    Wait { turn: u64, after: Duration },
    /// Closes the link and waits until the other device was told: the app
    /// is closing. The next word to the link makes another.
    Finish,
}

/// The link, as far as it told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Linked {
    #[default]
    Closed,
    Opening,
    Open,
}

/// What there is to wait for, no longer than for a while.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Waits {
    #[default]
    Nothing,
    /// Devices are looked for, or the user left the tab as they chose.
    Look,
    /// The device of the sync went.
    Away,
    /// The last words are on their way.
    Linger,
}

/// A sync with a device, from the press that asks for it to its end.
#[derive(Debug, Clone)]
struct Run {
    /// What both know it by.
    id: u64,
    device: DeviceId,
    name: String,
    /// The user chooses here, and not on the other device.
    chooses: bool,
    stage: Stage,
    /// The tracks and the playlists of the library as it was told, in that
    /// order: what the other device means by a place.
    songs: Vec<i64>,
    lists: Vec<i64>,
    /// What is told by the page: the library, or the plan.
    pages: Vec<Vec<u8>>,
    /// The library was asked, under this ticket, to say when it is read.
    reads: Option<u64>,
}

#[derive(Debug, Clone)]
enum Stage {
    /// The other device's library is on its way here.
    Asking {
        theirs: Reading<Catalogue>,
        /// The page that is next, and of how many.
        page: u32,
        of: Option<u32>,
        /// When it told its own time.
        heard_ms: i64,
        /// The files it has yet to read before it tells.
        reading: Option<usize>,
    },
    Comparing,
    Choosing(Box<Choice>),
    /// The user of the other device chooses; what of the plan is here.
    Waiting {
        plan: Reading<Plan>,
        page: u32,
        /// This library is still to be told, once it is read.
        owes: bool,
        /// The files the other device has yet to read before its user can
        /// choose.
        reading: Option<usize>,
    },
    Going(Box<Going>),
}

/// The code that shows, for another device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Code {
    pub(super) digits: String,
    pub(super) minutes: u64,
}

/// What the tab shows, but for lists: what goes on.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Shown {
    /// No sync: the devices, and what came of the last one.
    Devices,
    /// Something is waited for that a line tells.
    Busy(String),
    Choosing,
    /// Files go: to the other device, and from it.
    Going {
        to: Option<Progress>,
        from: Option<Progress>,
        /// The device is not there now.
        is_away: bool,
    },
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    linked: Linked,
    /// Why the link does not run, and until when it is not tried again.
    broken: Option<String>,
    /// The folder songs are put in as the link was opened.
    opened_into: Option<PathBuf>,
    searching: bool,
    devices: Vec<Device>,
    code: Option<Code>,
    /// The device whose code was typed, until it is paired or not.
    pairing: Option<DeviceId>,
    /// What came of what was pressed last, and whether that is wrong.
    said: Option<(String, bool)>,
    /// The folder the user chose for the songs that come.
    into: Option<PathBuf>,
    run: Option<Run>,
    over: Option<Over>,
    /// The device and the number of the last run that was seen through, and
    /// what was said last in it: the line may have broken on that.
    last: Option<(DeviceId, u64, Word)>,
    /// A run that is through here, of which the other device has yet to say
    /// that it sent everything: the line may break as it hears that a song
    /// is here, and it offers it again.
    owed: Option<(DeviceId, u64)>,
    /// The tab was looked at too long for nothing: it looks no more.
    rests: bool,
    /// The tab showed as this was last looked at.
    shown: bool,
    /// The device that could be reached only where nothing of a sync goes, as
    /// long as it is not there.
    strayed: Option<DeviceId>,
    waits: Waits,
    turn: u64,
    lingers: bool,
    /// How many times the library was asked to say when it is read.
    tickets: u64,
    /// When the other device was last told that the user still chooses.
    told_still_ms: i64,
}

impl State {
    pub(super) fn restored() -> Self {
        Self {
            into: folder::saved(),
            ..Self::default()
        }
    }

    pub(super) fn devices(&self) -> &[Device] {
        &self.devices
    }

    pub(super) fn code(&self) -> Option<&Code> {
        self.code.as_ref()
    }

    pub(super) fn pairing(&self) -> Option<DeviceId> {
        self.pairing
    }

    pub(super) fn said(&self) -> Option<&(String, bool)> {
        self.said.as_ref()
    }

    pub(super) fn over(&self) -> Option<&Over> {
        self.over.as_ref()
    }

    /// Whether other devices are looked for now.
    pub(super) fn looks(&self) -> bool {
        self.linked != Linked::Closed
    }

    pub(super) fn broken(&self) -> Option<&str> {
        self.broken.as_deref()
    }

    /// What the device of the sync is called.
    pub(super) fn with(&self) -> &str {
        self.run.as_ref().map_or("", |run| run.name.as_str())
    }

    pub(super) fn choice(&self) -> Option<&Choice> {
        match &self.run.as_ref()?.stage {
            Stage::Choosing(choice) => Some(choice),
            _ => None,
        }
    }

    /// Whether the device of the sync is there, and what it can be sent.
    pub(super) fn is_ready(&self) -> bool {
        self.run.as_ref().is_some_and(|run| self.ready(run.device).is_some())
    }

    fn going(&self) -> Option<&Going> {
        match &self.run.as_ref()?.stage {
            Stage::Going(going) => Some(going),
            _ => None,
        }
    }

    fn ready(&self, device: DeviceId) -> Option<crate::platform::sync::Abilities> {
        self.devices.iter().find(|there| there.id == device)?.ready
    }

    /// What there is to say while the device of the sync is not there. Its
    /// app may be gone as well, which nothing tells from a network that is.
    pub(super) fn says_away(&self) -> String {
        let name = self.with();
        if self.strayed.is_some() && self.strayed == self.run.as_ref().map(|run| run.device) {
            return format!(
                "{name} can only be reached over the internet now, where no sync goes. It goes on \
                 by itself once both are on the same network."
            );
        }
        format!(
            "{name} is not there. If 618 Player is still open on it, the sync goes on by itself \
             once it is back."
        )
    }

    pub(super) fn shows(&self) -> Shown {
        let Some(run) = &self.run else {
            return Shown::Devices;
        };
        let name = &run.name;
        let is_away = !self.is_ready();
        let busy = |says: String| {
            Shown::Busy(if is_away {
                self.says_away()
            } else {
                says
            })
        };
        match &run.stage {
            Stage::Asking { reading: Some(left), .. } | Stage::Waiting { owes: false, reading: Some(left), .. } => {
                let left = match left {
                    0 => String::new(),
                    left => format!(", {} to go", files_of(*left)),
                };
                busy(format!(
                    "{name} is still reading its own library{left}. The two are compared once it is done."
                ))
            }
            Stage::Asking { of: Some(of), page, .. } if page == of => {
                busy("This library is still being read. The two are compared once it is.".to_owned())
            }
            Stage::Asking { theirs, .. } if theirs.got.count > 0 => busy(format!(
                "Reading the library of {name}: {} of {}\u{2026}",
                count(theirs.got.songs.len()),
                songs_of(theirs.got.count)
            )),
            Stage::Asking { .. } => busy(format!("Asking {name} for its library\u{2026}")),
            Stage::Comparing => Shown::Busy("Comparing the two libraries\u{2026}".to_owned()),
            Stage::Choosing(_) => Shown::Choosing,
            Stage::Waiting { owes: true, .. } => busy(
                "This library is still being read. The two are compared once it is.".to_owned(),
            ),
            Stage::Waiting { .. } => busy(format!(
                "Choose on {name} what goes to it and what comes from it. This device waits."
            )),
            Stage::Going(going) if going.settles => {
                Shown::Busy("Adding what came to the library\u{2026}".to_owned())
            }
            Stage::Going(going) => Shown::Going {
                to: going.to.has_any().then(|| going.to.progress()),
                from: going.from.has_any().then(|| going.from.progress()),
                is_away,
            },
        }
    }

    fn say(&mut self, said: impl Into<String>, is_wrong: bool) {
        self.said = Some((said.into(), is_wrong));
    }

    /// The run of this number with this device, if it is the one there is.
    fn run_of(&mut self, device: DeviceId, id: u64) -> Option<&mut Run> {
        self.run.as_mut().filter(|run| run.device == device && run.id == id)
    }

    /// The sync ends with nothing done, and has whether the other device
    /// hears of it now or once it is back.
    fn drop_run(&mut self) {
        self.last = self.run.take().map(|run| (run.device, run.id, Word::End));
        self.lingers = true;
    }

    /// Whether either library is still being read for the sync: that takes as
    /// long as it takes.
    fn reads(&self) -> bool {
        self.run.as_ref().is_some_and(|run| match run.stage {
            Stage::Asking { reading, .. } => reading.is_some() || run.reads.is_some(),
            Stage::Waiting { owes, reading, .. } => owes || reading.is_some(),
            _ => false,
        })
    }

    /// Takes no file any more for the run that is through here.
    fn shut(&mut self) -> Option<Effect> {
        self.owed.take().map(|(device, _)| take_files(device, false))
    }
}

fn link(command: Command) -> Effect {
    Effect::Sync(Work::Link(command))
}

fn take_files(from: DeviceId, takes: bool) -> Effect {
    link(Command::Take { from, takes })
}

fn tell(to: DeviceId, run: u64, word: &Word) -> Effect {
    link(Command::Tell {
        to,
        letter: letters::letter(run, word),
    })
}

impl Run {
    fn tell(&self, word: &Word) -> Effect {
        tell(self.device, self.id, word)
    }

    /// The page of this number, once there is one.
    fn page(&self, page: u32, now_ms: i64) -> Option<Effect> {
        let lines = self.pages.get(usize::try_from(page).ok()?)?.clone();
        let of = u32::try_from(self.pages.len()).ok()?;
        Some(self.tell(&Word::Page { page, of, now_ms, lines }))
    }
}

fn files_of(files: usize) -> String {
    match files {
        1 => "1 file".to_owned(),
        files => format!("{} files", count(files)),
    }
}

/// The folder of the library songs are put in: the one the user chose while
/// it is there, else the first that is ([`super::access::home`]); none where
/// the system lets no app put any.
pub(super) fn into(model: &Model) -> Option<PathBuf> {
    if !takes_songs() {
        return None;
    }
    let there = |folder: &&Folder| folder.available;
    super::access::home(model.folders.iter().filter(there), model.sync.into.as_deref()).map(Cow::into_owned)
}

/// The files the library has yet to read, as far as it told.
fn unread(tracks: &[Track]) -> usize {
    let pending = tracks.iter().filter(|track| track.present && track.metadata_state == MetadataState::Pending);
    pending.count()
}

/// Has the library say when it is read as it is ([`settled`]): every folder
/// again if it `rescans`, for songs that came; else it is to be told of, with
/// how it was listened to.
fn read(model: &mut Model, rescans: bool) -> Vec<Effect> {
    model.sync.tickets += 1;
    let ticket = model.sync.tickets;
    let Some(run) = &mut model.sync.run else {
        return Vec::new();
    };
    run.reads = Some(ticket);
    vec![Effect::Library(LibraryCommand::Settle { ticket, rescans, listens: !rescans })]
}

/// The library is read as it is: whatever of the sync waited for that goes on.
pub(super) fn settled(model: &mut Model, ticket: u64, mut listens: Vec<Listen>) -> Vec<Effect> {
    let Some(run) = model.sync.run.as_mut().filter(|run| run.reads == Some(ticket)) else {
        return Vec::new();
    };
    run.reads = None;
    // What still plays is told once it is over.
    listens.retain(|listen| !model.listens.values().any(|started| *started == listen.started));
    match &run.stage {
        Stage::Waiting { owes: true, .. } => write_out(model, listens),
        Stage::Asking { .. } => compare(model, listens),
        Stage::Going(going) if going.settles => settle(model),
        _ => Vec::new(),
    }
}

/// The plays of `songs` among `listens`.
fn played(songs: &[Entry], listens: Vec<Listen>) -> Heard {
    let places: HashMap<i64, usize> = songs.iter().map(|song| song.id).zip(0..).collect();
    let plays = listens.into_iter().filter_map(|listen| {
        let Listen { track_id, started, heard_ms, counted, end } = listen;
        Some((*places.get(&track_id)?, Play { started, heard_ms, counted, end }))
    });
    plays.take(letters::MOST_PLAYS).collect()
}

/// The listen of a track that `play` is.
fn listen(track_id: i64, play: &Play) -> Listen {
    let Play { started, heard_ms, counted, end } = *play;
    Listen { track_id, started, heard_ms, counted, end }
}

/// Has the library write these listens down too. The tracks come back from it
/// with their counts; what the stats and the mixes make of them is behind.
fn keep(model: &mut Model, listens: Vec<Listen>) -> Option<Effect> {
    if listens.is_empty() {
        return None;
    }
    model.stats.stale();
    model.mixes.stale();
    Some(Effect::Library(LibraryCommand::MergeListens(listens)))
}

/// The library as it is told to another device, all but its plays, with the
/// tracks and the playlists it means by their places; none when it is too
/// large.
fn catalogue(model: &Model) -> Option<(Catalogue, Vec<i64>, Vec<i64>)> {
    let away: Vec<i64> =
        model.folders.iter().filter(|folder| !folder.available).map(|folder| folder.id).collect();
    let is_away = |folder: Option<i64>| folder.is_some_and(|folder| away.contains(&folder));
    let catalog = Catalog::of(&model.tracks);
    let albums: HashMap<i64, (usize, &str)> = (0..)
        .zip(catalog.albums())
        .flat_map(|(at, album)| album.tracks.iter().map(move |track| (*track, (at, album.artist.as_str()))))
        .collect();
    let songs: Vec<Entry> = model
        .tracks
        .iter()
        .filter_map(|track| {
            let mut entry = Entry::of(track, !track.present && is_away(track.folder_id))?;
            // As the Albums tab has it, which only this side can tell: the
            // other knows neither the folders nor all of the tags.
            if let Some(&(at, artist)) = albums.get(&track.id) {
                (entry.album, entry.album_artist) = (u32::try_from(at).ok(), Some(artist.to_owned()));
            }
            Some(entry)
        })
        .map(letters::fit)
        .collect();
    if songs.len() > MOST_SONGS {
        return None;
    }
    let ids: Vec<i64> = songs.iter().map(|song| song.id).collect();
    let places: HashMap<i64, usize> = ids.iter().copied().zip(0..).collect();
    let lists = model.playlists.list();
    let mut told = 0;
    let listed = lists.iter().map(|list| Listed {
        name: letters::list_name(&list.name),
        songs: match list.smart {
            Some(_) => Vec::new(),
            None => list.tracks.iter().filter_map(|track| places.get(track).copied()).collect(),
        },
        rules: list.smart.as_ref().map(|smart| letters::rules(smart.text(), &mut told)),
    });
    let told = Catalogue {
        name: device_name(),
        count: songs.len(),
        now_ms: (model.clock)().utc_ms,
        free: None,
        songs,
        lists: listed.collect(),
        plays: None,
    };
    Some((told, ids, lists.iter().map(|list| list.id).collect()))
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let now_ms = (model.clock)().utc_ms;
    let mut effects = take(model, message);
    // The other device waits no longer for a user who is gone than this one.
    let state = &mut model.sync;
    if state.waits == Waits::Nothing
        && now_ms.saturating_sub(state.told_still_ms) >= STILL_EVERY_MS
        && state.is_ready()
        && let Some(run @ Run { stage: Stage::Choosing(_), .. }) = &state.run
    {
        state.told_still_ms = now_ms;
        effects.push(run.tell(&Word::Still));
    }
    effects
}

fn take(model: &mut Model, message: Message) -> Vec<Effect> {
    let now_ms = (model.clock)().utc_ms;
    // The user is there: what is waited for has all its time again.
    if !matches!(
        message,
        Message::Linked(_) | Message::Written { .. } | Message::Compared { .. } | Message::Waited(_)
    ) {
        model.sync.waits = Waits::Nothing;
        model.sync.rests = false;
    }
    let state = &mut model.sync;
    match message {
        Message::Linked(event) => return linked(model, event),
        Message::LookPressed => state.broken = None,
        Message::ShowCodePressed => {
            state.said = None;
            return vec![link(Command::ShowCode)];
        }
        Message::HideCodePressed => {
            state.code = None;
            return vec![link(Command::HideCode)];
        }
        Message::PairPressed { device, code } => {
            state.said = None;
            state.pairing = Some(device);
            return vec![link(Command::Pair { device, code })];
        }
        Message::CancelPairPressed => {
            state.pairing = None;
            return vec![link(Command::CancelPair)];
        }
        Message::ForgetPressed(device) => return vec![link(Command::Forget(device))],
        Message::FolderChosen(folder) => {
            state.into = Some(folder.clone());
            return vec![Effect::SaveSyncFolder(folder)];
        }
        Message::SyncPressed(device) => return ask(model, device),
        Message::Written { run, pages } => {
            let Some(run) = state.run.as_mut().filter(|there| there.id == run) else {
                return Vec::new();
            };
            run.pages = pages;
            return run.page(0, now_ms).into_iter().collect();
        }
        Message::Compared { run, choice } => {
            let Some(run) = state.run.as_mut().filter(|there| there.id == run) else {
                return Vec::new();
            };
            if choice.is_empty(Way::To) && choice.is_empty(Way::From) {
                let left_out = [Way::To, Way::From].map(|way| choice.left_out(way, &run.name));
                let why: Vec<String> =
                    left_out.into_iter().chain([choice.outdated(&run.name)]).flatten().collect();
                let said = if why.is_empty() {
                    format!("This device and {} have the same songs, playlists, ratings and play history.", run.name)
                } else {
                    format!("There is nothing to sync with {}. {}", run.name, why.join(" "))
                };
                let left = run.tell(&Word::End);
                state.drop_run();
                state.say(said, false);
                return vec![left];
            }
            run.stage = Stage::Choosing(choice);
            // The other device's wait for the user begins.
            state.told_still_ms = now_ms;
            return vec![run.tell(&Word::Still)];
        }
        Message::WayShown(way) => choose(state, |choice| choice.way = way),
        Message::AlbumPressed(way, album) => choose(state, |choice| choice.open(way, album)),
        Message::TickPressed(way, line) => choose(state, |choice| choice.tick(way, line)),
        Message::StartPressed => return start(model),
        Message::LeavePressed => return leave(model, Ended::Here),
        Message::OverClosed => state.over = None,
        Message::Waited(turn) if turn == state.turn => match state.waits {
            Waits::Nothing => {}
            Waits::Look if state.run.is_some() => {
                let name = state.with().to_owned();
                let effects = leave(model, Ended::Away);
                model.sync.say(format!("The sync with {name} was left open for too long and ended."), false);
                model.sync.rests = true;
                return effects;
            }
            Waits::Look => state.rests = true,
            Waits::Away => return leave(model, Ended::Away),
            Waits::Linger => state.lingers = false,
        },
        Message::Waited(_) => {}
    }
    Vec::new()
}

fn choose(state: &mut State, with: impl FnOnce(&mut Choice)) {
    if let Some(Run { stage: Stage::Choosing(choice), .. }) = &mut state.run {
        with(choice);
    }
}

/// Asks `device` for its library.
fn ask(model: &mut Model, device: DeviceId) -> Vec<Effect> {
    let now_ms = (model.clock)().utc_ms;
    let state = &mut model.sync;
    let Some(there) = state.devices.iter().find(|there| there.id == device) else {
        return Vec::new();
    };
    if state.run.is_some() || there.ready.is_none() {
        return Vec::new();
    }
    let run = Run {
        id: now_ms.unsigned_abs(),
        device,
        name: called(there),
        chooses: true,
        stage: asking(),
        songs: Vec::new(),
        lists: Vec::new(),
        pages: Vec::new(),
        reads: None,
    };
    let asked = run.tell(&Word::Ask);
    (state.run, state.over, state.said) = (Some(run), None, None);
    state.shut().into_iter().chain([asked]).collect()
}

fn asking() -> Stage {
    Stage::Asking {
        theirs: Reading::default(),
        page: 0,
        of: None,
        heard_ms: 0,
        reading: None,
    }
}

/// What a device is called where it is told of.
pub(super) fn called(device: &Device) -> String {
    match device.name.as_str() {
        "" => format!("A device without a name ({})", device.id.mark()),
        name if device.is_marked => format!("{name} ({})", device.id.mark()),
        name => name.to_owned(),
    }
}

/// Takes what the link told.
fn linked(model: &mut Model, event: Event) -> Vec<Effect> {
    let now_ms = (model.clock)().utc_ms;
    let state = &mut model.sync;
    match event {
        Event::Opened(_) => {
            // What came late of one before is not of this one.
            state.devices.clear();
            state.linked = Linked::Open;
            if let Some(Run { device, stage: Stage::Going(going), .. }) = &state.run
                && !going.settles
            {
                return vec![take_files(*device, true)];
            }
            return state.owed.iter().map(|(device, _)| take_files(*device, true)).collect();
        }
        Event::Closed(why) => {
            // One that was asked to close was opened again by now, or is no
            // more: either way that is known.
            let Some(why) = why else {
                return Vec::new();
            };
            state.linked = Linked::Closed;
            state.broken = Some(why);
            state.closed();
        }
        Event::Devices(devices) => {
            let was_ready = state.is_ready();
            state.devices = devices;
            if state.strayed.is_some_and(|device| state.ready(device).is_some()) {
                state.strayed = None;
            }
            if was_ready
                && !state.is_ready()
                && let Some(Run { stage: Stage::Going(going), .. }) = &mut state.run
            {
                going.to.halt();
                going.from.halt();
            }
            if !was_ready && state.is_ready() {
                return came_back(model);
            }
        }
        Event::Code { digits, lasts } => {
            state.code = Some(Code {
                digits,
                minutes: lasts.as_secs().div_ceil(60),
            });
        }
        Event::CodeOver(why) => {
            state.code = None;
            match why {
                CodeOver::Used | CodeOver::Hidden => {}
                CodeOver::Expired => state.say("The code ran out. Show a new one to pair.", false),
                CodeOver::Tried => state.say(
                    "Too many wrong codes were typed for this one, so it is over. If that was not \
                     you, someone else on this network tried.",
                    true,
                ),
            }
        }
        Event::Paired(device) => {
            state.pairing = None;
            state.code = None;
            // It is known for itself from now on, and needs no mark.
            let there = state.devices.iter().find(|there| there.id == device);
            let name = there.map(|there| there.name.as_str()).filter(|name| !name.is_empty());
            let name = name.unwrap_or("the other device").to_owned();
            state.say(format!("Paired with {name}. Neither needs a code from now on."), false);
        }
        Event::Unpaired { device, why } => {
            if state.pairing == Some(device) {
                state.pairing = None;
                state.say(why.to_string(), true);
            }
        }
        Event::Forgotten { device, by_it } => {
            let name = state.devices.iter().find(|there| there.id == device).map(called);
            let name = name.unwrap_or_else(|| "The other device".to_owned());
            let effects = if state.run.as_ref().is_some_and(|run| run.device == device) {
                leave(model, if by_it { Ended::There } else { Ended::Here })
            } else {
                Vec::new()
            };
            if by_it {
                let said = format!("{name} is not paired with this one any more. Pair them again to sync.");
                model.sync.say(said, true);
            }
            return effects;
        }
        Event::File { device, way, file, step } => {
            let mut effects = Vec::new();
            // It is through with the sync, and has the song or was stopped:
            // which of them only its app knows.
            if way == Way::To
                && step == Step::Failed(Failure::Stopped)
                && let Some(run) = state.run.as_mut().filter(|run| run.device == device)
                && let Stage::Going(going) = &mut run.stage
                && going.ended.is_none()
            {
                let asks = !std::mem::replace(&mut going.asks, true);
                return asks.then(|| run.tell(&Word::Still)).into_iter().collect();
            }
            if let Some(Run { stage: Stage::Going(going), .. }) =
                state.run.as_mut().filter(|run| run.device == device)
                && going.ended.is_none()
                && let Some((song, path)) = going.flow(way).step(way, file, step, now_ms)
                && let Some(path) = path
            {
                // At once: the app may not live to the end of the sync.
                effects.push(Effect::Sync(Work::Index(vec![path.clone()])));
                going.landed.insert(song, path);
            }
            effects.extend(go_on(model));
            return effects;
        }
        Event::Stopped { device, by_it } => {
            if by_it && state.run.as_ref().is_some_and(|run| run.device == device) {
                return leave(model, Ended::There);
            }
        }
        Event::Left(device) => {
            if let Some(run) = state.run.as_ref().filter(|run| run.device == device) {
                // It knows nothing of the sync once it is back.
                let id = run.id;
                return heard(model, device, id, Word::Gone);
            }
        }
        Event::Strayed(device) => state.strayed = Some(device),
        Event::Told { from, letter } => {
            // One that cannot be read is of a later version, or of nobody's.
            if let Some((run, word)) = letters::read(&letter) {
                return heard(model, from, run, word);
            }
        }
        Event::Trouble(said) => state.say(said, true),
    }
    Vec::new()
}

impl State {
    /// What went with the link.
    fn closed(&mut self) {
        self.devices.clear();
        self.code = None;
        self.pairing = None;
        self.searching = false;
    }
}

/// Takes a word of the device `from`, about the run `id`.
fn heard(model: &mut Model, from: DeviceId, id: u64, word: Word) -> Vec<Effect> {
    if word == Word::Ask {
        return asked(model, from, id);
    }
    let now_ms = (model.clock)().utc_ms;
    let state = &mut model.sync;
    let mut effects = Vec::new();
    if matches!(word, Word::Sent { .. } | Word::End) && state.owed == Some((from, id)) {
        effects.extend(state.shut());
    }
    if word == Word::Still
        && let Some(run) = state.run_of(from, id)
    {
        if let Stage::Waiting { reading, .. } = &mut run.stage {
            *reading = None;
        }
        // Its user is there: they have all their time again.
        state.waits = Waits::Nothing;
    }
    let Some(run) = state.run_of(from, id) else {
        // It waits for a run that is no more: that is through here, or this
        // app was closed since.
        let last = state.last.as_ref().filter(|(device, run, _)| (*device, *run) == (from, id));
        let said = |word: &Word| tell(from, id, word);
        return match (word, last) {
            (Word::Still, Some((_, _, last))) | (Word::Page { .. }, Some((_, _, last @ Word::End))) => {
                vec![said(last)]
            }
            // The plan was done before this one's answer to it was lost.
            (Word::Page { .. }, Some((_, _, last))) => vec![said(&Word::Begun), said(last)],
            (Word::Still | Word::Page { .. }, None) => vec![said(&Word::Gone)],
            _ => effects,
        };
    };
    let name = run.name.clone();
    match (word, &mut run.stage) {
        (Word::Reading(left), Stage::Asking { reading, .. } | Stage::Waiting { reading, .. }) => *reading = Some(left),
        (Word::Refused(why), Stage::Asking { .. }) => {
            state.drop_run();
            state.say(
                match why {
                    Refusal::Busy => format!("{name} is in another sync. Try again once that is over."),
                    Refusal::Large => too_large(&name),
                },
                true,
            );
        }
        (Word::Next(page), _) => return run.page(page, now_ms).into_iter().collect(),
        (Word::Page { page, of, now_ms: told_ms, lines }, Stage::Asking { theirs, page: next, of: all, heard_ms, reading }) => {
            if page != *next {
                return Vec::new();
            }
            if page == 0 {
                (*reading, *heard_ms, theirs.got.now_ms) = (None, now_ms, told_ms);
            }
            if theirs.take_page(&lines).is_none() || all.is_some_and(|all| all != of) {
                return misread(model);
            }
            (*all, *next) = (Some(of), page + 1);
            if page + 1 < of {
                return vec![run.tell(&Word::Next(page + 1))];
            }
            let reads = run.tell(&Word::Reading(unread(&model.tracks)));
            let mut effects = read(model, false);
            effects.push(reads);
            return effects;
        }
        (Word::Page { page, of, now_ms: told_ms, lines }, Stage::Waiting { plan, page: next, .. }) => {
            if page != *next {
                return Vec::new();
            }
            if plan.take_page(&lines).is_none() {
                return misread(model);
            }
            *next = page + 1;
            if page + 1 < of {
                return vec![run.tell(&Word::Next(page + 1))];
            }
            let mut plan = std::mem::take(plan).got;
            plan.plays.retain(|(_, play)| letters::makes_sense(play, now_ms.max(told_ms)));
            let begun = run.tell(&Word::Begun);
            let mut effects = go(model, plan);
            effects.push(begun);
            effects.extend(send(model));
            return effects;
        }
        // Told once more after a break, as its answer was lost.
        (Word::Page { .. }, Stage::Going(_)) if !run.chooses => return vec![run.tell(&Word::Begun)],
        (Word::Begun, Stage::Going(going)) if !going.is_begun => return send(model),
        (Word::Sent { failed, count }, Stage::Going(going)) => {
            going.was_told = true;
            going.from.told(failed, count);
            if going.asks {
                // Its last word, and it takes nothing more.
                return leave(model, Ended::There);
            }
            if going.settles {
                return vec![take_files(from, false)];
            }
            return go_on(model);
        }
        (Word::Gone, Stage::Going(_)) => return leave(model, Ended::Closed),
        (Word::Gone, _) => {
            state.drop_run();
            state.say(format!("618 Player was closed on {name} in between. Start the sync again."), false);
        }
        (Word::End, Stage::Going(_)) => return leave(model, Ended::There),
        (Word::End, _) => {
            let chose = run.chooses;
            state.drop_run();
            if chose {
                state.say(format!("The sync was ended on {name}."), false);
            }
        }
        _ => {}
    }
    Vec::new()
}

fn too_large(name: &str) -> String {
    format!("The library of {name} has more than {}, which is more than a sync compares.", songs_of(MOST_SONGS))
}

/// What the other device told is not to be read: no later version of the
/// app is that different, so the sync ends.
fn misread(model: &mut Model) -> Vec<Effect> {
    let name = model.sync.with().to_owned();
    let effects = leave(model, Ended::Here);
    model.sync.say(format!("What {name} told of its library could not be read. Update 618 Player on both."), true);
    effects
}

/// Another device wants this one's library, to choose there.
fn asked(model: &mut Model, from: DeviceId, id: u64) -> Vec<Effect> {
    let unread = unread(&model.tracks);
    let now_ms = (model.clock)().utc_ms;
    let state = &mut model.sync;
    if let Some(run) = &state.run {
        let is_it = run.device == from;
        match run.stage {
            // It asks once more: after a break, or as its app was closed.
            Stage::Waiting { .. } if is_it => {}
            // Two that ask each other at once: who asked first chooses.
            Stage::Asking { .. } if is_it && id < run.id => {}
            Stage::Asking { .. } if is_it => return Vec::new(),
            _ => return vec![tell(from, id, &Word::Refused(Refusal::Busy))],
        }
        if run.id == id && !run.pages.is_empty() {
            return run.page(0, now_ms).into_iter().collect();
        }
    }
    let there = state.devices.iter().find(|there| there.id == from);
    let run = Run {
        id,
        device: from,
        name: there.map_or_else(|| "the other device".to_owned(), called),
        chooses: false,
        stage: Stage::Waiting {
            plan: Reading::default(),
            page: 0,
            owes: true,
            reading: None,
        },
        songs: Vec::new(),
        lists: Vec::new(),
        pages: Vec::new(),
        reads: None,
    };
    let reads = run.tell(&Word::Reading(unread));
    (state.run, state.over, state.said) = (Some(run), None, None);
    let mut effects: Vec<Effect> = state.shut().into_iter().collect();
    effects.extend(read(model, false));
    effects.push(reads);
    effects
}

/// Has this library written out for the device that asked, now that it is
/// read.
fn write_out(model: &mut Model, listens: Vec<Listen>) -> Vec<Effect> {
    let told = catalogue(model);
    let into = into(model);
    let state = &mut model.sync;
    let Some(run) = &mut state.run else {
        return Vec::new();
    };
    let Some((ours, songs, lists)) = told else {
        let refused = run.tell(&Word::Refused(Refusal::Large));
        state.drop_run();
        state.say(too_large("this device"), true);
        return vec![refused];
    };
    if let Stage::Waiting { owes, .. } = &mut run.stage {
        *owes = false;
    }
    (run.songs, run.lists) = (songs, lists);
    vec![Effect::Sync(Work::Write {
        run: run.id,
        ours: Box::new(ours),
        listens,
        into,
    })]
}

/// Compares the two libraries once both are here and read.
fn compare(model: &mut Model, listens: Vec<Listen>) -> Vec<Effect> {
    let is_whole = matches!(
        &model.sync.run,
        Some(Run { stage: Stage::Asking { page, of: Some(of), .. }, .. }) if page == of
    );
    if !is_whole {
        return Vec::new();
    }
    let told = catalogue(model);
    let into = into(model);
    let state = &mut model.sync;
    let takes = state.run.as_ref().and_then(|run| state.ready(run.device)).is_none_or(|can| can.receives);
    let Some(run) = &mut state.run else {
        return Vec::new();
    };
    let Some((ours, songs, lists)) = told else {
        let left = run.tell(&Word::End);
        state.drop_run();
        state.say(too_large("this device"), true);
        return vec![left];
    };
    (run.songs, run.lists) = (songs, lists);
    let id = run.id;
    let Stage::Asking { theirs, heard_ms, .. } = std::mem::replace(&mut run.stage, Stage::Comparing) else {
        return Vec::new();
    };
    vec![Effect::Sync(Work::Compare {
        run: id,
        ours: Box::new(ours),
        listens,
        theirs: Box::new(theirs.got),
        heard_ms,
        takes,
        into,
    })]
}

/// Does what is ticked: this device its part, and the other is told its own.
fn start(model: &mut Model) -> Vec<Effect> {
    let state = &model.sync;
    if !state.is_ready() {
        return Vec::new();
    }
    let Some(run) = &state.run else {
        return Vec::new();
    };
    let Stage::Choosing(choice) = &run.stage else {
        return Vec::new();
    };
    if !choice.has_any() {
        return Vec::new();
    }
    let (own, other) = choice.plans();
    let names = choice.names(Way::From);
    let told = Work::WritePlan { run: run.id, plan: Box::new(other) };
    let mut effects = go(model, own);
    effects.push(Effect::Sync(told));
    if let Some(Run { stage: Stage::Going(going), .. }) = &mut model.sync.run {
        going.from.names = names;
    }
    effects
}

/// Begins `plan`, this device's part of the sync: what it says of songs that
/// are here is done at once. Files go once both know ([`send`]).
fn go(model: &mut Model, plan: Plan) -> Vec<Effect> {
    let Some(run) = &model.sync.run else {
        return Vec::new();
    };
    let track = |song: usize| run.songs.get(song).and_then(|id| model.track(*id));
    let bytes = plan.sends.iter().filter_map(|song| track(*song)).fold(0u64, |sum, track| sum.saturating_add(track.size));
    let known = plan.words.iter().filter_map(|(item, word)| match item {
        Item::There(song) => Some((*run.songs.get(*song)?, *word)),
        Item::Comes(_) => None,
    });
    let known: Vec<(i64, Opinion)> = known.collect();
    let heard = plan.plays.iter().filter_map(|(item, play)| match item {
        Item::There(song) => Some(listen(*run.songs.get(*song)?, play)),
        Item::Comes(_) => None,
    });
    let heard: Vec<Listen> = heard.collect();
    let gets_songs = plan.gets.0 > 0;
    let mut going = Going::of(plan, bytes);
    going.changed = changed(model, &known);
    going.heard = heard.len();
    let takes = take_files(run.device, true);
    if let Some(run) = &mut model.sync.run {
        run.stage = Stage::Going(Box::new(going));
    }
    // Before the other device hears that its files may come.
    let mut effects = vec![takes];
    if gets_songs && let Some(folder) = into(model) {
        effects.extend(super::access::adopt(model, &folder));
    }
    effects.extend(opinions::settle(model, known));
    effects.extend(keep(model, heard));
    effects
}

/// What is thought in another way of the tracks `said` is of by it.
fn changed(model: &Model, said: &[(i64, Opinion)]) -> Tally {
    let change = |(id, word): &(i64, Opinion)| {
        Some(Change {
            item: Item::There(0),
            was: model.track(*id)?.opinion,
            word: *word,
        })
    };
    Tally::of(&said.iter().filter_map(change).collect::<Vec<_>>())
}

/// Has the link send the songs that are to go: both devices have the plan.
fn send(model: &mut Model) -> Vec<Effect> {
    let Some(Run { device, songs, stage: Stage::Going(going), .. }) = &model.sync.run else {
        return Vec::new();
    };
    let device = *device;
    let (mut files, mut names, mut gone) = (Vec::new(), HashMap::new(), Vec::new());
    for &song in &going.sends {
        let Ok(file) = u32::try_from(song) else {
            continue;
        };
        let track = songs.get(song).and_then(|id| model.track(*id));
        match track {
            Some(track) if track.present => {
                names.insert(file, track.title.clone());
                files.push(Outgoing {
                    file,
                    path: track.path.clone(),
                    name: parts(&track.relative_path),
                });
            }
            _ => gone.push(Failed {
                song: file,
                name: track.map(|track| track.title.clone()).unwrap_or_default(),
                why: Failure::Unread,
            }),
        }
    }
    if let Some(Run { stage: Stage::Going(going), .. }) = &mut model.sync.run {
        going.is_begun = true;
        going.to.names = names;
        gone.into_iter().for_each(|failed| going.to.fail(failed));
    }
    let mut effects = Vec::new();
    if !files.is_empty() {
        effects.push(link(Command::Send { to: device, files }));
    }
    effects.extend(go_on(model));
    effects
}

/// The device of the sync is there again: what was said as it went is said
/// again.
fn came_back(model: &mut Model) -> Vec<Effect> {
    let now_ms = (model.clock)().utc_ms;
    let Some(run) = &model.sync.run else {
        return Vec::new();
    };
    let word = match &run.stage {
        Stage::Asking { .. } if run.reads.is_some() => Word::Reading(unread(&model.tracks)),
        Stage::Asking { page: 0, .. } => Word::Ask,
        Stage::Asking { page, of, .. } if Some(*page) != *of => Word::Next(*page),
        Stage::Waiting { page: page @ 1.., .. } => Word::Next(*page),
        Stage::Going(going) if !going.is_begun => return run.page(0, now_ms).into_iter().collect(),
        Stage::Going(going) if going.has_told => return vec![run.tell(&sent(going)), run.tell(&Word::Still)],
        _ => Word::Still,
    };
    vec![run.tell(&word)]
}

fn sent(going: &Going) -> Word {
    let (failed, count) = going.to.failed();
    Word::Sent {
        failed: failed.to_vec(),
        count,
    }
}

/// Goes on with a sync whose files moved or whose library changed, as far
/// as it can: says that everything was sent, has the library read what
/// came, and in the end puts it where it belongs.
fn go_on(model: &mut Model) -> Vec<Effect> {
    let is_ready = model.sync.is_ready();
    let Some(run) = &mut model.sync.run else {
        return Vec::new();
    };
    let Stage::Going(going) = &mut run.stage else {
        return Vec::new();
    };
    let mut effects = Vec::new();
    if going.is_begun && !going.has_told && going.to.is_over() && going.ended.is_none() {
        // One that is away is told as it comes back.
        going.has_told = true;
        let word = sent(going);
        if is_ready {
            effects.push(tell(run.device, run.id, &word));
        }
    }
    if !going.is_across() || going.settles {
        return effects;
    }
    going.settles = true;
    if going.was_told || going.ended.is_some() {
        effects.push(take_files(run.device, false));
    }
    if going.landed.is_empty() {
        effects.extend(settle(model));
    } else {
        // Its own watch sees them too, but not on every system.
        effects.extend(read(model, true));
    }
    effects
}

/// The tracks of the library whose files these are, by the same numbers.
fn tracks_at(model: &Model, files: &std::collections::BTreeMap<u32, PathBuf>) -> HashMap<u32, i64> {
    if files.is_empty() {
        return HashMap::new();
    }
    let mut songs: HashMap<PathBuf, Vec<u32>> = HashMap::new();
    for (song, path) in files {
        // Two that were sent may be one file here.
        songs.entry(spelled(path, IGNORES_CASE)).or_default().push(*song);
    }
    let mut tracks = HashMap::new();
    for track in model.tracks.iter().filter(|track| track.present) {
        for song in songs.get(&spelled(&track.path, IGNORES_CASE)).into_iter().flatten() {
            tracks.insert(*song, track.id);
        }
    }
    tracks
}

/// `path` as two of one file are spelled alike: where the system takes names
/// that differ by their case for one, the link knows a file by the name it was
/// sent under and the library by the one on the disk.
fn spelled(path: &Path, ignores_case: bool) -> PathBuf {
    if ignores_case {
        return path.to_string_lossy().to_lowercase().into();
    }
    path.to_owned()
}

/// Puts what came, as far as the library has it, in the playlists it is for
/// and says of it what is thought of it; then the sync is over.
fn settle(model: &mut Model) -> Vec<Effect> {
    let landed = match &model.sync.run {
        Some(Run { stage: Stage::Going(going), .. }) => &going.landed,
        _ => return Vec::new(),
    };
    let tracks = tracks_at(model, landed);
    let Some(run) = model.sync.run.take() else {
        return Vec::new();
    };
    let Stage::Going(going) = run.stage else {
        return Vec::new();
    };
    model.sync.lingers = true;
    if going.ended.is_none() && !going.was_told {
        model.sync.owed = Some((run.device, run.id));
    }
    let last = if going.ended.is_some() { Word::End } else { sent(&going) };
    model.sync.last = Some((run.device, run.id, last));
    let track = |item: &Item| match item {
        Item::There(song) => run.songs.get(*song).copied(),
        Item::Comes(song) => tracks.get(&u32::try_from(*song).ok()?).copied(),
    };
    let mut effects = Vec::new();
    let (mut grown, mut made) = (0, 0);
    for gain in &going.gains {
        if let Some(rules) = &gain.rules {
            made += 1;
            effects.push(Effect::Library(LibraryCommand::CreateSmartPlaylist {
                name: gain.name.clone(),
                smart: Kept::read(rules.clone()),
            }));
            continue;
        }
        let tracks: Vec<i64> = gain.songs.iter().filter_map(track).collect();
        if tracks.is_empty() {
            continue;
        }
        let onto = gain.onto.and_then(|onto| run.lists.get(onto).copied());
        let there = onto.and_then(|id| model.playlists.find(id)).filter(|list| list.smart.is_none());
        effects.push(Effect::Library(match there {
            Some(playlist) => {
                grown += 1;
                LibraryCommand::AddToPlaylist {
                    playlist: playlist.id,
                    tracks,
                }
            }
            None => {
                made += 1;
                LibraryCommand::CreatePlaylist {
                    name: gain.name.clone(),
                    tracks,
                }
            }
        }));
    }
    let words = going.words.iter().filter_map(|(song, word)| Some((*tracks.get(song)?, *word)));
    let words: Vec<(i64, Opinion)> = words.collect();
    let thought = going.changed.with(changed(model, &words));
    effects.extend(opinions::settle(model, words));
    let plays = going.plays.iter().filter_map(|(song, play)| Some(listen(*tracks.get(song)?, play)));
    let plays: Vec<Listen> = plays.collect();
    let heard = going.heard + plays.len();
    effects.extend(keep(model, plays));
    model.sync.over = Some(told_of(&run.name, &going, (grown, made), thought, heard));
    effects
}

/// What came of a sync with the device called `name`, in which this many
/// playlists here grew and were made, songs are `thought` of in another way,
/// and so many plays were written down.
fn told_of(name: &str, going: &Going, (grown, made): (usize, usize), thought: Tally, heard: usize) -> Over {
    let moved = |flow: &Flow, way: &str| {
        let ((songs, bytes, already), (planned, _)) = (flow.done(), flow.planned());
        let told = if songs < planned { format!("{} of {}", count(songs), songs_of(planned)) } else { songs_of(songs) };
        (planned > 0).then(|| {
            let already = match already {
                0 => String::new(),
                all if all == songs => " (there already)".to_owned(),
                some => format!(" ({} of them there already)", count(some)),
            };
            format!("{told} {way} {name} \u{b7} {}{already}", file_size(bytes))
        })
    };
    let lists = |many: usize, one: &str, more: &str| match many {
        0 => None,
        1 => Some(format!("1 playlist here {one}")),
        many => Some(format!("{} playlists here {more}", count(many))),
    };
    let lines = [
        moved(&going.from, "came from"),
        moved(&going.to, "went to"),
        lists(made, "is new", "are new"),
        lists(grown, "got songs at its end", "got songs at their ends"),
        (!thought.is_nothing()).then(|| format!("Favourites and ratings here: {}", tally_said(thought))),
        (heard > 0).then(|| format!("Play history here: {} from {name}", plays_of(heard))),
    ];
    let mut lines: Vec<String> = lines.into_iter().flatten().collect();
    if lines.is_empty() {
        lines.push(match going.ended {
            None => "Playlists, favourites, ratings and play history are the same on both as far as you chose.".to_owned(),
            Some(_) => "No song had gone either way by then.".to_owned(),
        });
    }
    let ended = going.ended.map(|ended| {
        let why = match ended {
            Ended::Here => "The sync was stopped.".to_owned(),
            Ended::There => format!("The sync was stopped on {name}."),
            Ended::Away => format!("{name} did not come back, so the sync ended."),
            Ended::Closed => format!("618 Player was closed on {name} in between, so the sync ended."),
        };
        format!("{why} Songs that already arrived stay, and the next sync continues with the rest.")
    });
    let ((to, to_count), (from, from_count)) = (going.to.failed(), going.from.failed());
    let named = |failed: &Failed| {
        let name = if failed.name.is_empty() { "A song that is gone".to_owned() } else { failed.name.clone() };
        (name, failed.why)
    };
    let failed: Vec<(String, Failure)> = from.iter().chain(to).take(MOST_FAILED).map(named).collect();
    Over {
        device: name.to_owned(),
        ended,
        lines,
        // One that ended early did not come to the rest, and says so.
        more: (to_count + from_count + going.ended.map_or(going.from.planned().1, |_| 0))
            .saturating_sub(failed.len()),
        failed,
    }
}

/// Ends the sync, as was said on this device or for another reason: before
/// anything was begun nothing is left of it, and what had come by then is
/// put where it belongs.
fn leave(model: &mut Model, ended: Ended) -> Vec<Effect> {
    let state = &mut model.sync;
    let Some(run) = &mut state.run else {
        return Vec::new();
    };
    let mut effects = Vec::new();
    if !matches!(ended, Ended::There | Ended::Closed) && !matches!(&run.stage, Stage::Going(going) if going.settles) {
        effects.push(run.tell(&Word::End));
    }
    let Stage::Going(going) = &mut run.stage else {
        state.drop_run();
        return effects;
    };
    if going.settles {
        // Nothing is left but the library, which only this device's own user
        // stops waiting for.
        return if ended == Ended::Here { settle(model) } else { Vec::new() };
    }
    effects.push(link(Command::Stop(run.device)));
    going.ended = Some(ended);
    effects.extend(go_on(model));
    effects
}

/// Opens the link while there is anything for it and closes it once there is
/// not, and looks again at what waits for the library. After every update.
pub(super) fn sync(model: &mut Model) -> Vec<Effect> {
    if model.leaving.is_closed() {
        return close(model).into_iter().collect();
    }
    let mut effects = Vec::new();
    let shown = model.tabs.shows(tabs::Kind::Sync);
    let folder = into(model);
    let state = &mut model.sync;
    if shown && !state.shown {
        (state.rests, state.broken) = (false, None);
    }
    state.shown = shown;
    let looks = shown && !state.rests;
    let wanted = (looks || state.run.is_some() || state.lingers) && state.broken.is_none();
    // Another folder is one the link is opened with.
    let is_other = state.run.is_none() && !state.lingers && state.opened_into != folder;
    if state.linked != Linked::Closed && (!wanted || is_other) {
        state.linked = Linked::Closed;
        state.closed();
        effects.push(link(Command::Close));
    }
    if state.linked == Linked::Closed && wanted && !(state.lingers && !looks && state.run.is_none()) {
        state.linked = Linked::Opening;
        state.opened_into.clone_from(&folder);
        effects.push(link(Command::Open {
            name: device_name(),
            into: folder,
        }));
    }
    if state.linked == Linked::Open && state.searching != looks {
        state.searching = looks;
        effects.push(link(Command::Search(looks)));
    }

    let is_going = matches!(&state.run, Some(Run { stage: Stage::Going(_), .. }));
    let settles = matches!(&state.run, Some(Run { stage: Stage::Going(going), .. }) if going.settles);
    let waits = if settles {
        Waits::Nothing
    } else if let Some(run) = &state.run {
        // Who chooses takes the time it takes, but not with the tab left; and
        // the device that waits hears of them while they do.
        match state.is_ready() {
            false => Waits::Away,
            true if !is_going && !state.reads() && !(run.chooses && shown) => Waits::Look,
            true => Waits::Nothing,
        }
    } else if state.lingers {
        Waits::Linger
    } else if looks {
        Waits::Look
    } else {
        Waits::Nothing
    };
    if waits != state.waits {
        state.waits = waits;
        state.turn += 1;
        if waits != Waits::Nothing {
            effects.push(Effect::Sync(Work::Wait {
                turn: state.turn,
                after: if waits == Waits::Linger { LINGER } else { PATIENCE },
            }));
        }
    }
    effects
}

/// The app is closing: the other device is told, if there is one, and what is
/// left of a sync is for the next. Should the app come back after all, the
/// link is opened again as the tab shows.
fn close(model: &mut Model) -> Option<Effect> {
    let state = &mut model.sync;
    if state.linked == Linked::Closed {
        return None;
    }
    (state.linked, state.run, state.shown) = (Linked::Closed, None, false);
    state.closed();
    Some(Effect::Sync(Work::Finish))
}

/// Carries out what is not the link's: writes the library out or compares
/// two, on whatever thread this is.
pub(super) fn work(work: Work) -> Option<Message> {
    let free = |into: Option<PathBuf>| into.and_then(|into| crate::platform::sync::free(&into).ok());
    match work {
        Work::Write { run, mut ours, listens, into } => {
            ours.free = free(into);
            ours.plays = Some(played(&ours.songs, listens));
            Some(Message::Written {
                run,
                pages: ours.pages(),
            })
        }
        Work::WritePlan { run, plan } => Some(Message::Written { run, pages: plan.pages() }),
        Work::Compare { run, mut ours, listens, theirs, heard_ms, takes, into } => {
            let receives = into.is_some();
            ours.free = free(into);
            ours.plays = Some(played(&ours.songs, listens));
            Some(Message::Compared {
                run,
                choice: Box::new(Choice::of(*ours, *theirs, heard_ms, (takes, receives))),
            })
        }
        Work::Index(files) => {
            crate::platform::index(&files);
            None
        }
        Work::Link(_) | Work::Wait { .. } | Work::Finish => None,
    }
}

/// The link, which reports through `emit`.
pub(super) fn spawn_link(emit: impl FnMut(Event) -> bool + Send + 'static) -> Link {
    Link::spawn(emit)
}

#[cfg(test)]
mod tests;
