//! The library's thread: reconciles the database with the folders at
//! launch, then follows them: a change on disk is scanned once it has
//! gone quiet, and only where it happened.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::NaiveDate;

use super::analyser::{Analyser, Told};
use super::cache::{Cache, CacheResult};
use super::duplicates::{self, Merge, Merged, Removal};
use super::identity::{IdentityIndex, TrackIdentity};
use super::features;
use super::listens::{self, Listen, Moment};
use super::loudness;
use super::lrclib::{self, Found, Lookup};
use super::lyrics;
use super::metadata::{self, MetadataJob};
use super::mixes::{self, Mixes};
use super::scanner::{self, DiscoveredTrack, Walks, is_within};
use super::stats::{self, Period, Report};
use super::watcher::{Change, Dirty, Pending, Watcher};
use super::tag_writer::{Outcome, Undo, WriteError};
use super::{
    AlbumTags, Folder, LibraryCommand, LibraryEvent, ReplayGain, TagEdit, TagsWritten, Track, TrackUpdate,
};
use crate::audio::analysis;

const METADATA_BATCH_SIZE: usize = 64;
const MAX_METADATA_WORKERS: usize = 4;
/// How often an idle library looks whether its folders are still there:
/// a drive that is unplugged or back tells nobody.
const FOLDER_CHECK_INTERVAL: Duration = Duration::from_secs(10);

enum Input {
    Command(LibraryCommand),
    Disk(Change),
    /// The analysis' thread says how far it is, or what it measured.
    Analysis(Told),
    /// Answered once whatever sent before it only writes to the database
    /// is written ([`only_writes`]).
    Sync(Sender<()>),
    /// The app ends once the tags it asked for are written: nothing else is
    /// begun before they are, and a walk of the folders ends where it is.
    /// Whoever waits for them is answered once none is left to write.
    TagsAlone(Option<Sender<()>>),
    /// It goes on after all, and so does what was left for that.
    AllAgain,
    Stop,
}

/// The handle of the library's thread, which ends when this is dropped.
pub(crate) struct Library {
    inputs: Sender<Input>,
    #[cfg(test)]
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Library {
    /// Starts the user's library, which reports through `emit` until it
    /// returns false (nobody listens any more). With `scans` it scans its
    /// songs for their loudness ([`LibraryCommand::ScanLoudness`]).
    pub(crate) fn spawn(
        scans: bool,
        emit: impl FnMut(LibraryEvent) -> bool + Send + 'static,
    ) -> Self {
        Self::spawn_with(Cache::open, scans, emit)
    }

    fn spawn_with(
        open: impl FnOnce() -> CacheResult<Cache> + Send + 'static,
        scans: bool,
        emit: impl FnMut(LibraryEvent) -> bool + Send + 'static,
    ) -> Self {
        let (inputs, receiver) = mpsc::channel();
        let disk = inputs.clone();
        let thread = std::thread::Builder::new()
            .name("library".to_owned())
            .spawn(move || run(open, scans, &receiver, disk, emit))
            .inspect_err(|error| eprintln!("Library thread failed to start: {error}"))
            .ok();
        #[cfg(not(test))]
        let _ = thread;
        Self {
            inputs,
            #[cfg(test)]
            thread,
        }
    }

    pub(crate) fn send(&self, command: LibraryCommand) {
        // The library only goes away with the app.
        let _ = self.inputs.send(Input::Command(command));
    }

    /// Waits, at most `patience`, until what the user did before, and what
    /// was listened to, is written: the app closing waits for it.
    pub(crate) fn sync(&self, patience: Duration) {
        self.wait(Input::Sync, patience);
    }

    /// The app ends once the tags it asked for are written: nothing goes
    /// before them from here on.
    pub(crate) fn leave(&self) {
        let _ = self.inputs.send(Input::TagsAlone(None));
    }

    /// The app goes on after [`Self::leave`].
    pub(crate) fn stay(&self) {
        let _ = self.inputs.send(Input::AllAgain);
    }

    /// As [`Self::leave`], and waits for it, at most `patience`.
    pub(crate) fn finish_tags(&self, patience: Duration) {
        self.wait(|done| Input::TagsAlone(Some(done)), patience);
    }

    fn wait(&self, what: fn(Sender<()>) -> Input, patience: Duration) {
        let (done, answer) = mpsc::channel();
        if self.inputs.send(what(done)).is_ok() {
            let _ = answer.recv_timeout(patience);
        }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // The watcher holds a sender too: the channel alone never closes.
        let _ = self.inputs.send(Input::Stop);
    }
}

fn run(
    open: impl FnOnce() -> CacheResult<Cache>,
    scans: bool,
    inputs: &Receiver<Input>,
    disk: Sender<Input>,
    mut emit: impl FnMut(LibraryEvent) -> bool,
) {
    let cache = match open() {
        Ok(cache) => cache,
        Err(error) => {
            emit(LibraryEvent::Failed(error.to_string()));
            return;
        }
    };
    let analysis = disk.clone();
    let watcher = Watcher::new(move |change| {
        let _ = disk.send(Input::Disk(change));
    });
    let mut service = Service {
        cache,
        inputs,
        waiting: VecDeque::new(),
        folders: Vec::new(),
        watcher,
        pending: Pending::default(),
        jobs: VecDeque::new(),
        writes: VecDeque::new(),
        finishing: Vec::new(),
        settling: Vec::new(),
        tags_alone: false,
        walk_ended: false,
        tag_undo: None,
        identity: None,
        unsettled: true,
        emit,
        listening: true,
        analysis,
        analyser: None,
        scans,
        first: Vec::new(),
        loudness_behind: false,
        heard: None,
    };

    service.emit(LibraryEvent::Loaded(service.cache.tracks()));
    service.refresh_playlists();
    service.refresh_folders();
    service.tell_loudness();
    service.scan_everything();
    service.settle();

    while service.listening {
        // With tags left to read or to write nothing is waited for.
        let wait = if service.busy() || !service.waiting.is_empty() {
            Duration::ZERO
        } else if let Some(due) = service.pending.due().filter(|_| !service.tags_alone) {
            due.saturating_duration_since(Instant::now())
        } else {
            FOLDER_CHECK_INTERVAL
        };
        let first = match service.waiting.pop_front() {
            Some(input) => Ok(input),
            None => inputs.recv_timeout(wait),
        };
        let mut input = match first {
            Ok(input) => Some(input),
            Err(RecvTimeoutError::Timeout) => {
                if !service.busy() && !service.tags_alone && service.pending.due().is_none() {
                    service.check_folders();
                }
                None
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Everything asked and told so far, before any work.
        while let Some(taken) = input {
            match taken {
                Input::Command(command) => service.handle(command),
                Input::Disk(change) => service.pending.note(change, Instant::now()),
                Input::Analysis(told) => match told {
                    Told::Analysis(progress) => service.emit(LibraryEvent::Analysis(progress)),
                    Told::Scan(scan) => service.emit(LibraryEvent::Scan(scan)),
                    Told::Measured(track) => service.measured(track),
                },
                Input::Sync(done) => {
                    let _ = done.send(());
                }
                Input::TagsAlone(done) => {
                    service.tags_alone = true;
                    service.finishing.extend(done);
                }
                Input::AllAgain => {
                    service.tags_alone = false;
                    if std::mem::take(&mut service.walk_ended) {
                        service.rescan(Dirty::Everything);
                    }
                }
                Input::Stop => return,
            }
            input = service
                .waiting
                .pop_front()
                .or_else(|| inputs.try_recv().ok());
        }

        // While tags are written the watcher's changes wait: every file
        // written marks its folder, which would be walked between the
        // files again and again.
        if service.writes.is_empty()
            && !service.tags_alone
            && service
                .pending
                .due()
                .is_some_and(|due| due <= Instant::now())
            && let Some(dirty) = service.pending.take()
        {
            service.rescan(dirty);
        }
        service.write_next();
        if service.writes.is_empty() {
            for done in service.finishing.drain(..) {
                let _ = done.send(());
            }
        }
        if !service.tags_alone {
            service.read_batch();
            service.settle();
        }
    }
}

struct Service<'a, E> {
    cache: Cache,
    /// Where whatever is asked and told comes from.
    inputs: &'a Receiver<Input>,
    /// What came while a folder was walked and could not be done there: it
    /// is before what is still in `inputs`.
    waiting: VecDeque<Input>,
    folders: Vec<Folder>,
    watcher: Watcher,
    /// Changes on disk that wait to be scanned.
    pending: Pending,
    /// Tracks whose tags are to be read, a batch at a time between
    /// whatever else is asked.
    jobs: VecDeque<i64>,
    /// Tags that are to be written, a file at a time between whatever
    /// else is asked: what each [`LibraryCommand::WriteTags`] asked, in
    /// the order they came.
    writes: VecDeque<Writing>,
    /// Who waits until none of them is left.
    finishing: Vec<Sender<()>>,
    /// The tickets of who waits until nothing is left to read, and whether
    /// they want the listens.
    settling: Vec<(u64, bool)>,
    /// Nothing but tags is worked on, as the app ends after them.
    tags_alone: bool,
    /// A walk was ended for that: the folders are not as the disk is.
    walk_ended: bool,
    /// What takes back the last write of tags, while it may be asked for,
    /// and that write's ticket.
    tag_undo: Option<(u64, Undo)>,
    /// What tells the songs of the library apart, from when it is first
    /// asked by them (for its duplicates, or for what it holds of the
    /// songs a room's guest names), and kept true from then on: made
    /// once, here, off the UI thread.
    identity: Option<IdentityIndex>,
    /// Something changed since the library was last said to be complete.
    unsettled: bool,
    emit: E,
    /// Somebody still takes the events.
    listening: bool,
    /// Where the analysis' thread says how far it is.
    analysis: Sender<Input>,
    /// The analysis of the tracks, from the first time the library is
    /// complete: it starts behind the scan, not beside it.
    analyser: Option<Analyser>,
    /// The user has songs evened out: those without loudness tags are
    /// scanned for it.
    scans: bool,
    /// The tracks that are to be measured before all else, for the analysis
    /// once it starts.
    first: Vec<i64>,
    /// Tracks changed since the app was told what is known of the loudness
    /// of them all: their files, or what albums they are of.
    loudness_behind: bool,
    /// What the listens before a day tell of each track, from when that
    /// day's mixes were last made.
    heard: Option<mixes::HeardBefore>,
}

/// One [`LibraryCommand::WriteTags`] or [`LibraryCommand::UndoTags`], while
/// its files are written.
struct Writing {
    ticket: u64,
    work: Work,
    /// How many files it is of, and how many of them are done.
    total: usize,
    done: usize,
    /// What became of those that are done, in the order they were written.
    written: Vec<TagsWritten>,
    /// The edits, where they are all of one album that is to stay one: what
    /// is written once more when a file fails.
    whole: Vec<TagEdit>,
    album: AlbumTags,
    /// The tracks whose files were written, to take up as they are now.
    taken_up: Vec<i64>,
}

/// What is left to write.
enum Work {
    /// These edits; and what takes back those that are written.
    Edits(std::vec::IntoIter<TagEdit>, Undo),
    /// The tags the files of an earlier write had.
    Undo(Undo),
    /// Those that this one's own files had: one of them failed, and the
    /// others are to be written once more without it.
    Back(Undo),
}

impl Writing {
    fn new(ticket: u64, work: Work, total: usize) -> Self {
        Self {
            ticket,
            work,
            total,
            done: 0,
            written: Vec::with_capacity(total),
            whole: Vec::new(),
            album: AlbumTags::AsAsked,
            taken_up: Vec::new(),
        }
    }

    /// Says what became of a file, in place of what was said of it before
    /// when this is the second time.
    fn tell(&mut self, file: TagsWritten) {
        let again = self.album == AlbumTags::Withheld;
        let known = self.written.iter_mut().find(|known| again && known.track == file.track);
        match known {
            Some(known) => *known = file,
            None => self.written.push(file),
        }
    }

    /// All of `work` is done: what is left to do, once a file of an album
    /// failed that is to stay one. `hindered` tells whether what was written
    /// cannot be taken back, `folder` is where the pictures of the next
    /// write are kept. False when it is over.
    fn go_on(&mut self, hindered: impl Fn(&Undo) -> bool, folder: PathBuf) -> bool {
        let failed = |file: &TagsWritten| {
            file.result.as_ref().is_err_and(|error| *error != WriteError::TakenBack)
        };
        match &mut self.work {
            Work::Edits(_, undo) => {
                let wrote = !self.taken_up.is_empty();
                // One that is gone is of no album any more.
                let apart = |file: &TagsWritten| failed(file) && file.result != Err(WriteError::Gone);
                if self.whole.is_empty() || !wrote || !self.written.iter().any(apart) {
                    return false;
                }
                if !undo.is_offered() || hindered(undo) {
                    self.album = AlbumTags::Apart;
                    return false;
                }
                let undo = std::mem::replace(undo, Undo::new(folder));
                self.album = AlbumTags::Withheld;
                self.work = Work::Back(undo);
                true
            }
            // One could not be, whatever was in the way; one that is gone is
            // of no album any more.
            Work::Back(_) if self.written.iter().any(|file| file.result == Ok(Outcome::Written)) => {
                self.album = AlbumTags::Apart;
                false
            }
            Work::Back(_) => {
                let failed: Vec<i64> =
                    self.written.iter().filter(|file| failed(file)).map(|file| file.track).collect();
                let edits = std::mem::take(&mut self.whole).into_iter();
                let edits = edits.filter(|edit| !failed.contains(&edit.track)).map(|edit| TagEdit {
                    edit: edit.edit.without_album(),
                    ..edit
                });
                let edits: Vec<TagEdit> = edits.filter(|edit| !edit.edit.is_empty()).collect();
                (self.done, self.total) = (0, edits.len());
                self.work = Work::Edits(edits.into_iter(), Undo::new(folder));
                self.total > 0
            }
            Work::Undo(undo) => {
                let mut albums: HashMap<&str, [bool; 2]> = HashMap::new();
                for file in &self.written {
                    let back = match &file.result {
                        Ok(_) => 0,
                        Err(WriteError::Gone | WriteError::Together) => continue,
                        Err(_) => 1,
                    };
                    if let Some(album) = undo.album(file.track) {
                        albums.entry(album).or_default()[back] = true;
                    }
                }
                if albums.values().any(|some| *some == [true, true]) {
                    self.album = AlbumTags::Apart;
                }
                false
            }
        }
    }
}

/// Where the file of `track` is, or why it is nowhere.
fn file_of(cache: &Cache, folders: &[Folder], track: i64) -> Result<PathBuf, WriteError> {
    let known = cache.track(track).filter(|track| track.present);
    known.map(|track| track.path.clone()).ok_or_else(|| not_there(cache, folders, track))
}

/// What a file is that is not there: deleted, unless the library's folder it
/// was in is not there either, or holds nothing, as where a drive was that
/// was taken away. That one comes back as it is.
fn not_there(cache: &Cache, folders: &[Folder], track: i64) -> WriteError {
    let folder = cache.track(track).and_then(|track| track.folder_id);
    let folder = folder.and_then(|id| folders.iter().find(|folder| folder.id == id));
    let is_there = |folder: &Folder| {
        std::fs::read_dir(&folder.path).is_ok_and(|mut inside| inside.next().is_some())
    };
    if folder.is_none_or(is_there) {
        WriteError::Gone
    } else {
        WriteError::Failed("The folder or the drive it is on is not there.".to_owned())
    }
}

/// Whether `command` does no more than write what the user did, or
/// listened to, to the database, or words that were looked up to an `.lrc`,
/// which no walk looks at. Such a one never waits for the end of a
/// walk of the folders ([`Walks::between_files`]): it is done between two
/// files, also ahead of a command that waits, which finds it done then as
/// it would have found it later. What changes folders or files, looks at
/// them, or only works something out waits its turn.
fn only_writes(command: &LibraryCommand) -> bool {
    match command {
        LibraryCommand::CreatePlaylist { .. }
        | LibraryCommand::ImportPlaylist { .. }
        | LibraryCommand::CreateSmartPlaylist { .. }
        | LibraryCommand::SetSmartPlaylist { .. }
        | LibraryCommand::RenamePlaylist { .. }
        | LibraryCommand::DeletePlaylist(_)
        | LibraryCommand::AddToPlaylist { .. }
        | LibraryCommand::RemoveFromPlaylist { .. }
        | LibraryCommand::RecordListen(_)
        | LibraryCommand::MergeListens(_)
        | LibraryCommand::KeepLyricsLookup { .. }
        | LibraryCommand::KeepOpinions(_)
        | LibraryCommand::SettleOpinions { .. }
        | LibraryCommand::DismissDuplicates(_)
        | LibraryCommand::RestoreDismissedDuplicates
        | LibraryCommand::PauseAnalysis(_) => true,
        LibraryCommand::AddFolder(_)
        | LibraryCommand::RemoveFolder(_)
        | LibraryCommand::Rescan
        | LibraryCommand::Settle { .. }
        | LibraryCommand::Stats(_)
        | LibraryCommand::ExportListens(_)
        | LibraryCommand::FindDuplicates
        | LibraryCommand::MergeDuplicates(_)
        | LibraryCommand::DuplicatesLeft(_)
        | LibraryCommand::FindHeld { .. }
        | LibraryCommand::Mixes(_)
        | LibraryCommand::AnalyseNow
        | LibraryCommand::ScanLoudness(_)
        | LibraryCommand::MeasureFirst(_)
        | LibraryCommand::WriteTags { .. }
        | LibraryCommand::UndoTags { .. }
        | LibraryCommand::ForgetTagUndo(_)
        | LibraryCommand::FindLyricsLookup(_) => false,
    }
}

impl<E: FnMut(LibraryEvent) -> bool> Walks for Service<'_, E> {
    fn knows(&self, path: &Path, size: u64, modified_ns: i64) -> bool {
        self.cache.knows(path, size, modified_ns)
    }

    fn between_files(&mut self) -> bool {
        while let Ok(input) = self.inputs.try_recv() {
            match input {
                Input::Command(command) if only_writes(&command) => self.handle(command),
                Input::Sync(done) => {
                    let _ = done.send(());
                }
                input => {
                    // It is answered in its turn, behind the tags that are
                    // asked for already.
                    self.tags_alone |= matches!(input, Input::TagsAlone(_));
                    self.waiting.push_back(input);
                }
            }
        }
        self.walk_ended |= self.tags_alone;
        !self.tags_alone
    }
}

impl<E: FnMut(LibraryEvent) -> bool> Service<'_, E> {
    /// Whether tags are left to read or to write: work that goes on
    /// between whatever else is asked.
    fn busy(&self) -> bool {
        (!self.jobs.is_empty() && !self.tags_alone) || !self.writes.is_empty()
    }

    fn emit(&mut self, event: LibraryEvent) {
        if !(self.emit)(event) {
            self.listening = false;
        }
    }

    fn fail(&mut self, error: impl ToString) {
        self.emit(LibraryEvent::Failed(error.to_string()));
    }

    fn handle(&mut self, command: LibraryCommand) {
        match command {
            LibraryCommand::AddFolder(path) => match self.cache.add_folder_telling(&path) {
                Ok(Some((id, absent))) => {
                    self.refresh_folders();
                    self.changed(absent);
                    self.scan(id, &path, std::slice::from_ref(&path));
                }
                // A folder of the library holds it already.
                Ok(None) => {}
                Err(error) => self.fail(error),
            },
            LibraryCommand::RemoveFolder(id) => match self.cache.remove_folder(id) {
                Ok(removed) => {
                    self.refresh_folders();
                    self.changed(removed);
                }
                Err(error) => self.fail(error),
            },
            LibraryCommand::CreatePlaylist { name, tracks } => {
                let done = self.cache.create_playlist(&name, &tracks).map(drop);
                self.playlists_changed(done);
            }
            LibraryCommand::ImportPlaylist { ticket, name, tracks } => {
                let made = self.cache.create_playlist(&name, &tracks).map(drop);
                let made = made.map_err(|error| error.to_string());
                self.emit(LibraryEvent::PlaylistImported { ticket, made });
                self.refresh_playlists();
            }
            LibraryCommand::CreateSmartPlaylist { name, smart } => {
                let done = self.cache.create_smart_playlist(&name, &smart);
                self.playlists_changed(done);
            }
            LibraryCommand::SetSmartPlaylist { playlist, smart } => {
                let done = self.cache.set_smart_playlist(playlist, &smart);
                self.playlists_changed(done);
            }
            LibraryCommand::RenamePlaylist { playlist, name } => {
                let done = self.cache.rename_playlist(playlist, &name);
                self.playlists_changed(done);
            }
            LibraryCommand::DeletePlaylist(playlist) => {
                let done = self.cache.delete_playlist(playlist);
                self.playlists_changed(done);
            }
            LibraryCommand::AddToPlaylist { playlist, tracks } => {
                let done = self.cache.add_to_playlist(playlist, &tracks);
                self.playlists_changed(done);
            }
            LibraryCommand::RemoveFromPlaylist { playlist, tracks } => {
                let done = self.cache.remove_from_playlist(playlist, &tracks);
                self.playlists_changed(done);
            }
            LibraryCommand::RecordListen(listen) => {
                self.keep_listens(&[listen]);
            }
            LibraryCommand::KeepOpinions(said) => match self.cache.keep_opinions(&said) {
                Ok(others) => self.tell_opinions(others),
                Err(error) => self.fail(error),
            },
            LibraryCommand::SettleOpinions { said, now_ms } => {
                match self.cache.settle_opinions(&said, now_ms) {
                    Ok(others) => self.tell_opinions(others),
                    Err(error) => self.fail(error),
                }
            }
            LibraryCommand::Stats(period) => match self.stats(period) {
                Ok(report) => self.emit(LibraryEvent::Stats(Box::new(report))),
                Err(error) => self.fail(error),
            },
            LibraryCommand::ExportListens(path) => {
                let done = self.export_listens(&path).map(|()| path);
                self.emit(LibraryEvent::Exported(
                    done.map_err(|error| error.to_string()),
                ));
            }
            LibraryCommand::Rescan => self.rescan(Dirty::Everything),
            LibraryCommand::Settle { ticket, rescans } => {
                if rescans {
                    self.rescan(Dirty::Everything);
                }
                self.settling.push((ticket, !rescans));
            }
            LibraryCommand::MergeListens(listens) => {
                let played = self.keep_listens(&listens).into_iter();
                let tracks: Vec<_> = played.filter_map(|id| self.cache.track(id).cloned()).collect();
                // Nothing of their files is another: the library is as
                // complete as it was.
                if !tracks.is_empty() {
                    self.emit(LibraryEvent::Changed(tracks));
                }
            }
            LibraryCommand::FindDuplicates => self.find_duplicates(),
            LibraryCommand::DismissDuplicates(tracks) => {
                if let Err(error) = self.cache.dismiss_duplicates(&tracks) {
                    self.fail(error);
                }
                self.find_duplicates();
            }
            LibraryCommand::RestoreDismissedDuplicates => {
                if let Err(error) = self.cache.restore_dismissed_duplicates() {
                    self.fail(error);
                }
                self.find_duplicates();
            }
            LibraryCommand::MergeDuplicates(merges) => {
                let merged = self.merge_duplicates(&merges);
                if !merged.removals.is_empty() {
                    self.refresh_playlists();
                    let kept = merged.removals.iter().map(|removal| removal.into);
                    self.tell_opinions(kept.collect());
                }
                self.emit(LibraryEvent::DuplicatesMerged(Box::new(merged)));
            }
            LibraryCommand::DuplicatesLeft(tracks) => self.cache.duplicates_left(&tracks),
            LibraryCommand::FindHeld { ticket, songs } => self.find_held(ticket, &songs),
            LibraryCommand::Mixes(day) => match self.mixes(day) {
                Ok(mixes) => self.emit(LibraryEvent::Mixes(Box::new(mixes))),
                Err(error) => self.fail(error),
            },
            LibraryCommand::PauseAnalysis(paused) => {
                if let Err(error) = features::set_paused(self.cache.connection(), paused) {
                    self.fail(error);
                }
                if let Some(analyser) = &self.analyser {
                    analyser.pause(paused);
                }
            }
            LibraryCommand::AnalyseNow => {
                if let Some(analyser) = &self.analyser {
                    analyser.force();
                }
            }
            LibraryCommand::WriteTags {
                ticket,
                edits,
                whole,
            } => {
                self.tag_undo = None;
                let total = edits.len();
                let again = if whole { edits.clone() } else { Vec::new() };
                let work = Work::Edits(edits.into_iter(), Undo::new(self.undo_folder()));
                self.writes.push_back(Writing {
                    whole: again,
                    ..Writing::new(ticket, work, total)
                });
            }
            LibraryCommand::UndoTags { ticket, of, leave } => {
                let undo = self.tag_undo.take_if(|(write, _)| *write == of);
                let Some((_, mut undo)) = undo else {
                    return self.emit(LibraryEvent::TagsWritten {
                        ticket,
                        written: Vec::new(),
                        undoable: false,
                        album: AlbumTags::AsAsked,
                    });
                };
                let stays = undo.leave(&leave, |track| file_of(&self.cache, &self.folders, track));
                let total = undo.len();
                let stays = stays.into_iter().map(|(track, why)| TagsWritten {
                    track,
                    album: String::new(),
                    result: Err(why),
                    cover_changed: false,
                });
                self.writes.push_back(Writing {
                    written: stays.collect(),
                    ..Writing::new(ticket, Work::Undo(undo), total)
                });
            }
            LibraryCommand::ForgetTagUndo(of) => {
                self.tag_undo.take_if(|(write, _)| *write == of);
            }
            LibraryCommand::ScanLoudness(scans) => {
                self.scans = scans;
                if let Some(analyser) = &self.analyser {
                    analyser.scan(scans);
                }
                self.tell_loudness();
            }
            LibraryCommand::MeasureFirst(tracks) => self.measure_first(tracks),
            LibraryCommand::FindLyricsLookup(track) => match self.lyrics_lookup(track) {
                Ok(lookup) => self.emit(LibraryEvent::LyricsLookup { track, lookup }),
                Err(error) => self.fail(error),
            },
            LibraryCommand::KeepLyricsLookup { track, lookup } => {
                if let Err(error) = self.keep_lyrics_lookup(track, &lookup) {
                    self.fail(error);
                }
            }
        }
    }

    /// Where what takes tags back keeps its pictures: beside the database,
    /// as they may be more than a temporary folder in memory has room for.
    fn undo_folder(&self) -> PathBuf {
        self.cache
            .connection()
            .path()
            .and_then(|database| Path::new(database).parent())
            .filter(|folder| folder.is_dir())
            .map_or_else(std::env::temp_dir, Path::to_path_buf)
    }

    /// Keeps `listens`, and gives the tracks that have more plays now.
    fn keep_listens(&mut self, listens: &[Listen]) -> Vec<i64> {
        // A listen from before the day is the day's mixes' to count.
        self.heard.take_if(|kept| listens.iter().any(|listen| kept.counts(listen)));
        self.cache.merge_listens(listens).unwrap_or_else(|error| {
            self.fail(error);
            Vec::new()
        })
    }

    /// Tells the app what is thought of `tracks` now.
    fn tell_opinions(&mut self, tracks: Vec<i64>) {
        let told: Vec<_> = tracks
            .into_iter()
            .filter_map(|id| Some((id, self.cache.track(id)?.opinion)))
            .collect();
        if !told.is_empty() {
            self.emit(LibraryEvent::Opinions(told));
        }
    }

    /// What was kept of looking up the lyrics of `track`: the words in the
    /// `.lrc` beside it, which may have been put there after the app looked
    /// for one, else what the database has.
    fn lyrics_lookup(&self, track: i64) -> CacheResult<Option<Lookup>> {
        let beside = || {
            let (written, _) = lyrics::beside(&self.cache.track(track)?.path).ok()??;
            Some(Lookup::beside(written))
        };
        Ok(beside().or(lrclib::kept(self.cache.connection(), track)?))
    }

    /// Keeps what came of looking up the lyrics of `track`, as
    /// [`LibraryCommand::KeepLyricsLookup`] says.
    fn keep_lyrics_lookup(&self, id: i64, lookup: &Lookup) -> CacheResult<()> {
        let Some(track) = self.cache.track(id) else {
            return Ok(());
        };
        if let Found::Words(words) = &lookup.found
            && lyrics::put_beside(&track.path, words)
        {
            return Ok(());
        }
        lrclib::keep(self.cache.connection(), id, lookup)?;
        Ok(())
    }

    /// Tells the app the library's duplicates as they are now.
    fn find_duplicates(&mut self) {
        let dismissed = match self.cache.dismissed_duplicates() {
            Ok(dismissed) => dismissed,
            Err(error) => return self.fail(error),
        };
        let tracks = self.cache.by_id();
        let index = self
            .identity
            .get_or_insert_with(|| IdentityIndex::of(tracks.values()));
        let found = duplicates::find(index, tracks, &dismissed);
        self.emit(LibraryEvent::Duplicates(Box::new(found)));
    }

    /// Tells the app which of its tracks the library holds of `songs`,
    /// each with its file there as it was scanned, read from the disk
    /// now.
    fn find_held(&mut self, ticket: u64, songs: &[TrackIdentity]) {
        let tracks = self.cache.by_id();
        let index = self
            .identity
            .get_or_insert_with(|| IdentityIndex::of(tracks.values()));
        let there = |track: &super::Track| {
            scanner::fingerprint(&track.path) == Some((track.size, track.modified_ns))
        };
        let held = songs
            .iter()
            .map(|song| index.held(song, tracks, there))
            .collect();
        self.emit(LibraryEvent::Held {
            ticket,
            tracks: held,
        });
    }

    /// Checks `merges` against the database and the disk, and gives what
    /// belongs to the copies that may go to the copies that stay.
    fn merge_duplicates(&mut self, merges: &[Merge]) -> Merged {
        let tracks = self.cache.by_id();
        let (allowed, refused) = duplicates::checked(merges, tracks, scanner::fingerprint);
        let file = |id: &i64| {
            let track = &tracks[id];
            (track.path.clone(), track.size, track.modified_ns)
        };
        let removals: Vec<Removal> = allowed
            .iter()
            .map(|(track, into)| Removal {
                track: *track,
                into: *into,
                file: file(track),
                kept_file: file(into),
            })
            .collect();
        match self.cache.merge_duplicates(&allowed) {
            Ok(plays) => {
                // The stats are of other tracks from here on, and so is
                // what the day's mixes count.
                self.unsettled |= !removals.is_empty();
                self.heard = None;
                Merged {
                    removals,
                    refused,
                    plays,
                    failed: None,
                }
            }
            Err(error) => Merged {
                removals: Vec::new(),
                refused,
                plays: Vec::new(),
                failed: Some(error.to_string()),
            },
        }
    }

    /// The mixes of `day`: the ones made for it before as they were, and
    /// what the tracks analysed since add to them.
    fn mixes(&mut self, day: NaiveDate) -> CacheResult<Mixes> {
        // Every listen is read once for a day: what is listened to on the
        // day itself is not the day's mixes' to count.
        let heard = match &mut self.heard {
            Some(heard) if heard.day == day => heard,
            other => {
                let listens = self.cache.listens_since(i64::MIN)?;
                let tracks = mixes::heard(&listens, day);
                other.insert(mixes::HeardBefore { day, tracks })
            }
        };
        let connection = self.cache.connection();
        let told = features::all(connection, analysis::VERSION)?;
        let kept = features::kept_mixes(connection, day)?;
        let made = mixes::build(self.cache.every_track(), &heard.tracks, &told, day, &kept);
        if !kept_as_made(&kept, &made.mixes) {
            features::keep_mixes(self.cache.connection(), day, &made.mixes)?;
        }
        Ok(made)
    }

    /// Starts the analysis of the tracks, or tells it that they changed.
    fn analyse(&mut self) {
        if let Some(analyser) = &self.analyser {
            return analyser.wake();
        }
        let connection = self.cache.connection();
        let Some(database) = connection.path().map(PathBuf::from) else {
            return;
        };
        let paused = features::paused(connection).unwrap_or(false);
        let told = self.analysis.clone();
        let analyser = Analyser::spawn(&database, paused, self.scans, move |what| {
            let _ = told.send(Input::Analysis(what));
        });
        if !self.first.is_empty() {
            analyser.measure_first(std::mem::take(&mut self.first), true);
        }
        self.analyser = Some(analyser);
    }

    /// Tells the app all that is known of how loud the tracks are, while
    /// the user has songs evened out.
    fn tell_loudness(&mut self) {
        self.loudness_behind = false;
        if self.scans {
            let told = loudness::all_gains(self.cache.connection(), self.cache.by_id());
            self.loudness(true, told);
        }
    }

    /// The analysis measured the track `id`: what is known now of it, and
    /// of the album it may have been the last song of.
    fn measured(&mut self, id: i64) {
        let told = loudness::gains(self.cache.connection(), self.cache.by_id(), id);
        self.loudness(false, told);
    }

    /// Has `tracks` measured before all else, those that are to be, and
    /// tells what is known of them already.
    fn measure_first(&mut self, tracks: Vec<i64>) {
        for &track in &tracks {
            self.measured(track);
        }
        let connection = self.cache.connection();
        match loudness::named(connection, features::now(), &tracks) {
            Ok(due) => match &self.analyser {
                Some(analyser) => analyser.measure_first(tracks, !due.is_empty()),
                None => self.first = tracks,
            },
            Err(error) => self.fail(error),
        }
    }

    fn loudness(&mut self, whole: bool, told: CacheResult<Vec<(i64, ReplayGain)>>) {
        match told {
            Ok(gains) => self.emit(LibraryEvent::Loudness { whole, gains }),
            Err(error) => self.fail(error),
        }
    }

    /// Writes the next edit that waits into its track's file, or takes the
    /// next one back, and tells how far its command is. With the last of a
    /// command, takes the files that were written as they are now (the
    /// tracks they were, their tags due to be read) and tells what became
    /// of every one.
    /// One file a pass, so that whatever else is asked is not kept
    /// waiting; on this thread, so that no scan sees a file half done.
    /// No folder is walked for it: what the watcher saw meanwhile waits
    /// until nothing is left to write, and is scanned once then. That
    /// scan finds nothing new of the written files, and whatever else
    /// changed beside them.
    fn write_next(&mut self) {
        if self.writes.is_empty() {
            return;
        }
        let folder = self.undo_folder();
        let Some(writing) = self.writes.front_mut() else {
            return;
        };
        let known = |track| self.cache.track(track).filter(|track| track.present);
        let not_there = |track, error| match error {
            WriteError::Gone => not_there(&self.cache, &self.folders, track),
            error => error,
        };
        let done = match &mut writing.work {
            Work::Edits(left, undo) => left.next().map(|edit| {
                let TagEdit { track, edit, expected } = edit;
                let known = known(track);
                let result = known
                    .ok_or(WriteError::Gone)
                    .and_then(|known| undo.write(track, &known.path, &edit, expected.as_deref()))
                    .map_err(|error| not_there(track, error));
                if let Some(known) = known.filter(|_| edit.refiles()) {
                    undo.note_album(track, known.album_identity());
                }
                (track, known, result, edit.changes_cover())
            }),
            Work::Undo(undo) | Work::Back(undo) => undo.next().map(|(track, kept)| {
                let known = known(track);
                let result = known
                    .ok_or(WriteError::Gone)
                    .and_then(|known| undo.take_back(track, &known.path, &kept))
                    .map(|()| Outcome::Written)
                    .map_err(|error| not_there(track, error));
                let cover_changed = kept.changes_cover();
                // Whatever kept it from being written may pass: a disk that
                // is full, a folder that is read-only, a drive not there.
                if result.as_ref().is_err_and(|error| *error != WriteError::Changed) {
                    undo.put_off(track, kept);
                }
                (track, known, result, cover_changed)
            }),
        };
        if let Some((track, known, result, cover_changed)) = done {
            if result == Ok(Outcome::Written) {
                writing.taken_up.push(track);
            }
            let back = matches!(writing.work, Work::Back(_));
            // One that is not taken back stays written, unless it is gone.
            if !back || result.is_ok() || result == Err(WriteError::Gone) {
                writing.tell(TagsWritten {
                    track,
                    album: known.map_or_else(String::new, |track| track.album_identity().to_owned()),
                    result: match result {
                        Ok(_) if back => Err(WriteError::TakenBack),
                        result => result,
                    },
                    cover_changed,
                });
            }
            writing.done += usize::from(!back);
            let event = LibraryEvent::TagsWriting {
                ticket: writing.ticket,
                done: if back { 0 } else { writing.done },
                total: writing.total,
                again: writing.album == AlbumTags::Withheld,
            };
            self.emit(event);
        }
        let over = self.writes.pop_front_if(|writing| {
            let done = match &writing.work {
                Work::Edits(left, _) => left.len() == 0,
                Work::Undo(undo) | Work::Back(undo) => undo.len() == 0,
            };
            let (cache, folders) = (&self.cache, &self.folders);
            let hindered = |undo: &Undo| undo.is_hindered(|track| file_of(cache, folders, track));
            done && !writing.go_on(hindered, folder)
        });
        if let Some(writing) = over {
            self.take_up(writing.taken_up);
            let undo = match writing.work {
                // One write is taken back at a time, the last.
                _ if !self.writes.is_empty() => None,
                Work::Edits(_, undo) => Some(undo),
                Work::Undo(undo) | Work::Back(undo) => Some(undo.again()),
            };
            self.tag_undo = undo
                .filter(Undo::is_offered)
                .map(|undo| (writing.ticket, undo));
            self.emit(LibraryEvent::TagsWritten {
                ticket: writing.ticket,
                written: writing.written,
                undoable: self.tag_undo.is_some(),
                album: writing.album,
            });
        }
    }

    /// Takes the files of `tracks`, which were written, as they are now:
    /// each stays the track it was, with its new size and time, and its
    /// tags due to be read. A write puts another file in the old one's
    /// place, so what names the file itself is asked again too. Only
    /// these files are looked at, each in the folder the library has it
    /// in.
    fn take_up(&mut self, mut tracks: Vec<i64>) {
        // A track that was written twice is taken up once.
        tracks.sort_unstable();
        tracks.dedup();
        let folders: Vec<i64> = self.folders.iter().map(|folder| folder.id).collect();
        for folder in folders {
            let mut paths = Vec::new();
            let mut found = Vec::new();
            let written = tracks
                .iter()
                .filter_map(|&id| self.cache.track(id))
                .filter(|track| track.present && track.folder_id == Some(folder));
            for track in written {
                paths.push(track.path.clone());
                // One that is gone since goes absent, as a scan has it.
                let Some(metadata) = std::fs::symlink_metadata(&track.path)
                    .ok()
                    .filter(std::fs::Metadata::is_file)
                else {
                    continue;
                };
                found.push(DiscoveredTrack {
                    path: track.path.clone(),
                    relative_path: track.relative_path.clone(),
                    size: metadata.len(),
                    modified_ns: scanner::modified_ns(&metadata),
                    file_identity: scanner::file_identity(&track.path, &metadata),
                });
            }
            if paths.is_empty() {
                continue;
            }
            match self.cache.reconcile(folder, &paths, found) {
                Ok(reconciled) => {
                    self.jobs.extend(reconciled.jobs);
                    self.changed(reconciled.changed);
                }
                Err(error) => self.fail(error),
            }
        }
    }

    /// The listening stats of `period`, up to now.
    fn stats(&mut self, period: Period) -> CacheResult<Report> {
        let now = Moment::now();
        let listens = self.cache.listens_since(stats::since(period, now))?;
        let (tracks, history) = self.cache.tracks_and_listened()?;
        Ok(stats::report(period, now, &listens, tracks, history))
    }

    /// Writes every listen, oldest first, as CSV to `path`.
    fn export_listens(&self, path: &Path) -> CacheResult<()> {
        let listens = self.cache.listens_since(i64::MIN)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
        listens::csv(&mut file, &listens, |id| self.cache.track(id))?;
        std::io::Write::flush(&mut file)?;
        Ok(())
    }

    /// Tells the app the playlists as they are after a change to them,
    /// and what went wrong with it.
    fn playlists_changed(&mut self, done: CacheResult<()>) {
        if let Err(error) = done {
            self.fail(error);
        }
        self.refresh_playlists();
    }

    fn refresh_playlists(&mut self) {
        match self.cache.playlists() {
            Ok(playlists) => self.emit(LibraryEvent::Playlists(playlists)),
            Err(error) => self.fail(error),
        }
    }

    /// Reads the folders from the database, watches those that are there
    /// and tells the app when anything about them differs.
    fn refresh_folders(&mut self) {
        let folders: Vec<Folder> = match self.cache.folders() {
            Ok(folders) => folders
                .into_iter()
                .map(|(id, path)| Folder {
                    id,
                    available: path.is_dir(),
                    path,
                })
                .collect(),
            Err(error) => return self.fail(error),
        };
        for old in &self.folders {
            if !folders
                .iter()
                .any(|folder| folder.available && folder.path == old.path)
            {
                self.watcher.unwatch(&old.path);
            }
        }
        for folder in folders.iter().filter(|folder| folder.available) {
            self.watcher.watch(&folder.path);
        }
        if folders != self.folders {
            self.folders = folders.clone();
            self.unsettled = true;
            self.emit(LibraryEvent::Folders(folders));
        }
    }

    /// Scans the folders that came or went since they were last looked at.
    fn check_folders(&mut self) {
        let flipped: Vec<Folder> = self
            .folders
            .iter()
            .filter(|folder| folder.path.is_dir() != folder.available)
            .cloned()
            .collect();
        if flipped.is_empty() {
            return;
        }
        for folder in flipped {
            self.scan(folder.id, &folder.path, std::slice::from_ref(&folder.path));
        }
    }

    /// Reconciles every folder with the disk, and what is under none of
    /// them any more with that.
    fn scan_everything(&mut self) {
        for folder in self.folders.clone() {
            self.scan(folder.id, &folder.path, std::slice::from_ref(&folder.path));
        }
        if self.walk_ended {
            return;
        }
        let roots: Vec<PathBuf> = self
            .folders
            .iter()
            .map(|folder| folder.path.clone())
            .collect();
        match self.cache.mark_absent_outside(&roots) {
            Ok(gone) => self.changed(gone),
            Err(error) => self.fail(error),
        }
    }

    /// Scans what changed, each folder in the library folder it is in.
    fn rescan(&mut self, dirty: Dirty) {
        let directories = match dirty {
            Dirty::Everything => {
                self.refresh_folders();
                return self.scan_everything();
            }
            Dirty::Directories(directories) => directories,
        };
        for folder in self.folders.clone() {
            // A change above the folder may have been to the folder.
            if directories
                .iter()
                .any(|directory| is_within(&folder.path, directory))
            {
                self.scan(folder.id, &folder.path, std::slice::from_ref(&folder.path));
                continue;
            }
            let inside: Vec<PathBuf> = directories
                .iter()
                .filter(|directory| is_within(directory, &folder.path))
                .cloned()
                .collect();
            if !inside.is_empty() {
                self.scan(folder.id, &folder.path, &inside);
            }
        }
    }

    /// Reconciles `directories` of the folder at `root` with the disk. A
    /// folder that is not there holds nothing: its tracks go absent, and
    /// are the tracks they were once it is back.
    fn scan(&mut self, folder_id: i64, root: &std::path::Path, directories: &[PathBuf]) {
        let available = root.is_dir();
        if self
            .folders
            .iter()
            .any(|folder| folder.id == folder_id && folder.available != available)
        {
            // Lost or back since it was last looked at.
            self.refresh_folders();
        }
        let whole = [root.to_path_buf()];
        let (directories, discovered) = if available {
            let mut discovered = Vec::new();
            for directory in directories {
                // What was not come to is not gone for that.
                let Some(found) = scanner::scan(root, directory, self) else {
                    return;
                };
                discovered.extend(found);
            }
            (directories, discovered)
        } else {
            (&whole[..], Vec::new())
        };
        match self.cache.reconcile(folder_id, directories, discovered) {
            Ok(reconciled) => {
                self.jobs.extend(reconciled.jobs);
                self.changed(reconciled.changed);
            }
            Err(error) => self.fail(error),
        }
    }

    fn changed(&mut self, tracks: Vec<super::Track>) {
        if !tracks.is_empty() {
            if let Some(index) = &mut self.identity {
                for track in &tracks {
                    index.update(track);
                }
            }
            self.unsettled = true;
            self.loudness_behind = true;
            self.emit(LibraryEvent::Changed(tracks));
        }
    }

    /// Reads the tags of the next tracks that are due.
    fn read_batch(&mut self) {
        let mut ids: Vec<i64> = Vec::with_capacity(METADATA_BATCH_SIZE);
        while ids.len() < METADATA_BATCH_SIZE
            && let Some(id) = self.jobs.pop_front()
        {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        // A track that went absent or was read meanwhile is no longer due.
        let jobs: Vec<MetadataJob> = ids
            .into_iter()
            .filter_map(|id| self.cache.pending_job(id))
            .collect();
        if jobs.is_empty() {
            return;
        }
        let updates = extract_batch(&jobs);
        match self.cache.store_updates(&updates) {
            Ok(()) => {
                let read: Vec<Track> = updates
                    .iter()
                    .filter_map(|update| self.cache.track(update.id).cloned())
                    .collect();
                if let Some(index) = &mut self.identity {
                    for track in &read {
                        index.update(track);
                    }
                }
                self.unsettled = true;
                self.loudness_behind = true;
                self.emit(LibraryEvent::MetadataBatch(read));
            }
            Err(error) => self.fail(error),
        }
    }

    /// Tells the app once nothing is left to do.
    fn settle(&mut self) {
        if self.unsettled && self.jobs.is_empty() {
            self.unsettled = false;
            self.emit(LibraryEvent::Complete);
            if self.loudness_behind {
                self.tell_loudness();
            }
            self.analyse();
        }
        if self.jobs.is_empty() {
            for (ticket, listens) in std::mem::take(&mut self.settling) {
                let listens = match listens {
                    true => self.cache.listens_since(i64::MIN),
                    false => Ok(Vec::new()),
                };
                // Whoever waits is answered all the same.
                let listens = listens.unwrap_or_else(|error| {
                    self.fail(error);
                    Vec::new()
                });
                self.emit(LibraryEvent::Settled { ticket, listens });
            }
        }
    }
}

/// Whether the mixes that were kept are the ones made, and nothing is to
/// be written: the same rules with the same tracks, in the same order. A
/// mix's cover is not kept.
fn kept_as_made(kept: &[mixes::Mix], made: &[mixes::Mix]) -> bool {
    let kept = kept.iter().map(|mix| (&mix.rule, &mix.tracks));
    kept.eq(made.iter().map(|mix| (&mix.rule, &mix.tracks)))
}

fn extract_batch(jobs: &[MetadataJob]) -> Vec<TrackUpdate> {
    if jobs.len() <= 1 {
        return jobs.iter().map(metadata::extract).collect();
    }

    let worker_count = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_METADATA_WORKERS)
        .min(jobs.len());
    let next_job = AtomicUsize::new(0);
    let updates = Mutex::new(Vec::with_capacity(jobs.len()));

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            scope.spawn(|| loop {
                let index = next_job.fetch_add(1, Ordering::Relaxed);
                let Some(job) = jobs.get(index) else {
                    break;
                };
                let update = metadata::extract(job);
                updates
                    .lock()
                    .expect("metadata update lock poisoned")
                    .push(update);
            });
        }
    });

    let mut updates = updates.into_inner().expect("metadata update lock poisoned");
    updates.sort_unstable_by_key(|update| update.id);
    updates
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;

    use tempfile::{tempdir, TempDir};

    use super::*;
    use crate::library::metadata::tests::write_wav;
    use crate::library::track::MetadataState;
    use crate::library::Track;

    const PATIENCE: Duration = Duration::from_secs(20);

    /// A library on a thread, and what it has told so far.
    struct Following {
        library: Option<Library>,
        events: Receiver<LibraryEvent>,
        tracks: HashMap<i64, Track>,
        folders: Vec<Folder>,
        playlists: Vec<super::super::Playlist>,
        /// How many times it told of changed tracks.
        changes: usize,
        /// How many tracks' tags it told it read.
        read: usize,
        /// The duplicates it told last, and what came of the last merge.
        duplicates: Option<crate::library::Duplicates>,
        merged: Option<Merged>,
        /// What it last told it holds of the songs it was asked for.
        held: Option<(u64, Vec<Option<i64>>)>,
        settled: Option<u64>,
        /// What it told of the tags it was asked to write.
        written: Vec<TagsWritten>,
        /// Whether it can take back what it wrote last.
        undoable: bool,
        album: Option<AlbumTags>,
        /// How far it told the writing was: how many done, of how many.
        writing: Vec<(usize, usize)>,
        /// What it told of how loud the tracks are.
        gains: HashMap<i64, ReplayGain>,
        /// What it last told it kept of looking up a track's lyrics.
        lookup: Option<Option<Lookup>>,
        /// Which playlist files it told it made playlists of, or not.
        imported: Vec<(u64, bool)>,
    }

    impl Following {
        /// Starts a library whose database is in `home`, with `music` as
        /// its first folder on its first run.
        fn start(home: &Path, music: &Path) -> Self {
            Self::start_with(home, music, |_| {})
        }

        /// As [`Self::start`]; `seen` is given each event on the
        /// library's thread before it is told, so that a test can hold
        /// the library where it is.
        fn start_with(
            home: &Path,
            music: &Path,
            mut seen: impl FnMut(&LibraryEvent) + Send + 'static,
        ) -> Self {
            let (database, music) = (home.join("library.sqlite3"), music.to_path_buf());
            let (sender, events) = mpsc::channel();
            let library = Library::spawn_with(
                move || {
                    let mut cache = Cache::open_at(&database)?;
                    cache.seed(Some(music))?;
                    Ok(cache)
                },
                false,
                move |event| {
                    seen(&event);
                    sender.send(event).is_ok()
                },
            );
            Self {
                library: Some(library),
                events,
                tracks: HashMap::new(),
                folders: Vec::new(),
                playlists: Vec::new(),
                changes: 0,
                read: 0,
                duplicates: None,
                merged: None,
                held: None,
                settled: None,
                written: Vec::new(),
                undoable: false,
                album: None,
                writing: Vec::new(),
                gains: HashMap::new(),
                lookup: None,
                imported: Vec::new(),
            }
        }

        fn send(&self, command: LibraryCommand) {
            self.library.as_ref().unwrap().send(command);
        }

        /// Takes events until the library is complete and `done` holds.
        fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
            let deadline = Instant::now() + PATIENCE;
            let mut complete = false;
            while !(complete && done(self)) {
                let left = deadline.saturating_duration_since(Instant::now());
                let event = self
                    .events
                    .recv_timeout(left)
                    .unwrap_or_else(|_| panic!("{what}: not in time"));
                complete = matches!(event, LibraryEvent::Complete);
                self.take(what, event);
            }
        }

        /// Takes events until `done` holds, whether the library is
        /// complete or not: what it answers is told at once.
        fn until_told(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
            let deadline = Instant::now() + PATIENCE;
            while !done(self) {
                let left = deadline.saturating_duration_since(Instant::now());
                let event = self
                    .events
                    .recv_timeout(left)
                    .unwrap_or_else(|_| panic!("{what}: not in time"));
                self.take(what, event);
            }
        }

        fn take(&mut self, what: &str, event: LibraryEvent) {
            match event {
                LibraryEvent::Loaded(tracks) => {
                    self.tracks = tracks.into_iter().map(|track| (track.id, track)).collect();
                }
                LibraryEvent::Changed(tracks) => {
                    self.changes += 1;
                    for track in tracks {
                        self.tracks.insert(track.id, track);
                    }
                }
                LibraryEvent::MetadataBatch(tracks) => {
                    self.read += tracks.len();
                    for track in tracks {
                        self.tracks.insert(track.id, track);
                    }
                }
                LibraryEvent::Opinions(told) => {
                    for (id, opinion) in told {
                        self.tracks.get_mut(&id).expect("a known track").opinion = opinion;
                    }
                }
                LibraryEvent::Folders(folders) => self.folders = folders,
                LibraryEvent::Playlists(playlists) => self.playlists = playlists,
                LibraryEvent::Duplicates(found) => self.duplicates = Some(*found),
                LibraryEvent::DuplicatesMerged(merged) => self.merged = Some(*merged),
                LibraryEvent::Held { ticket, tracks } => self.held = Some((ticket, tracks)),
                LibraryEvent::Settled { ticket, .. } => self.settled = Some(ticket),
                LibraryEvent::TagsWritten { written, undoable, album, .. } => {
                    self.written.extend(written);
                    self.album = Some(album);
                    self.undoable = undoable;
                }
                LibraryEvent::TagsWriting { done, total, .. } => {
                    self.writing.push((done, total));
                }
                LibraryEvent::Loudness { whole, gains } => {
                    if whole {
                        self.gains.clear();
                    }
                    self.gains.extend(gains);
                }
                LibraryEvent::LyricsLookup { lookup, .. } => self.lookup = Some(lookup),
                LibraryEvent::PlaylistImported { ticket, made } => {
                    self.imported.push((ticket, made.is_ok()));
                }
                LibraryEvent::Complete
                | LibraryEvent::Stats(_)
                | LibraryEvent::Exported(_)
                | LibraryEvent::Analysis(_)
                | LibraryEvent::Scan(_)
                | LibraryEvent::Mixes(_) => {}
                LibraryEvent::Failed(error) => panic!("{what}: {error}"),
            }
        }

        /// Takes events until the playlists it told last are `expected`:
        /// a change to them is told without the library going unsettled.
        fn until_playlists(&mut self, what: &str, expected: &[(&str, Vec<i64>)]) {
            let deadline = Instant::now() + PATIENCE;
            let told = |library: &Self| {
                library
                    .playlists
                    .iter()
                    .map(|playlist| (playlist.name.as_str(), playlist.tracks.clone()))
                    .eq(expected.iter().cloned())
            };
            while !told(self) {
                let left = deadline.saturating_duration_since(Instant::now());
                match self.events.recv_timeout(left) {
                    Ok(LibraryEvent::Playlists(playlists)) => self.playlists = playlists,
                    Ok(LibraryEvent::Failed(error)) => panic!("{what}: {error}"),
                    Ok(_) => {}
                    Err(_) => panic!("{what}: not in time"),
                }
            }
        }

        fn present(&self) -> Vec<&Track> {
            let mut tracks: Vec<&Track> =
                self.tracks.values().filter(|track| track.present).collect();
            tracks.sort_unstable_by_key(|track| track.id);
            tracks
        }

        fn named(&self, name: &str) -> Option<&Track> {
            self.tracks
                .values()
                .find(|track| track.path.file_name().is_some_and(|file| file == name))
        }

        /// Ends the library's thread, and with it its hold on the database.
        fn stop(&mut self) {
            if let Some(mut library) = self.library.take() {
                let thread = library.thread.take();
                drop(library);
                if let Some(thread) = thread {
                    thread.join().unwrap();
                }
            }
        }
    }

    /// A home for the database and, beside it, a music folder of two
    /// albums of two tracks.
    fn music() -> (TempDir, PathBuf) {
        let home = tempdir().unwrap();
        let music = home.path().join("music");
        for album in ["first", "second"] {
            fs::create_dir_all(music.join(album)).unwrap();
            for track in ["1.wav", "2.wav"] {
                write_wav(&music.join(album).join(track), 44_100, 4_410);
            }
        }
        (home, music)
    }

    #[test]
    fn the_tracks_are_analysed_behind_the_scan_and_the_days_mixes_are_made_and_kept() {
        use crate::library::{Activity, Rule};

        let (home, music) = music();
        for track in 3..=14 {
            write_wav(&music.join("first").join(format!("{track}.wav")), 44_100, 4_410);
        }
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 16);
        let next = |library: &Following, what: &str| {
            library
                .events
                .recv_timeout(PATIENCE)
                .unwrap_or_else(|_| panic!("{what}: not in time"))
        };

        // Every track is looked at once the scan is over, the ones that
        // tell nothing (these are silent) too.
        loop {
            if let LibraryEvent::Analysis(progress) = next(&library, "the analysis") {
                assert_eq!(progress.total, 16);
                if progress.activity == Activity::Done {
                    assert_eq!(progress.analysed, 16);
                    break;
                }
            }
        }

        let day = NaiveDate::from_ymd_opt(2024, 6, 15).unwrap();
        let made = |library: &Following| {
            library.send(LibraryCommand::Mixes(day));
            loop {
                if let LibraryEvent::Mixes(mixes) = next(library, "the mixes") {
                    return *mixes;
                }
            }
        };
        let first = made(&library);
        assert_eq!(first.day, day);
        // Nothing was played and nothing tells how it sounds. The files
        // are new, and that is a mix; the songs never played would be the
        // same one again and are not made. The rest say what they wait for.
        let [fresh] = &first.mixes[..] else {
            panic!("one mix: {:?}", first.mixes);
        };
        assert_eq!(fresh.rule, Rule::RecentlyAdded);
        assert_eq!(fresh.tracks.len(), 16);
        assert!(first.awaited.iter().any(|awaited| awaited.title == "Calm"));

        // Paused, and the library started again: the pause and the day's
        // mixes are as they were.
        library.send(LibraryCommand::PauseAnalysis(true));
        library.library.as_ref().unwrap().sync(PATIENCE);
        library.stop();
        let mut library = Following::start(home.path(), &music);
        library.until("the second run", |library| library.present().len() == 16);
        loop {
            if let LibraryEvent::Analysis(progress) = next(&library, "the paused analysis") {
                assert_eq!(progress.activity, Activity::Paused);
                break;
            }
        }
        assert_eq!(made(&library), first);
        library.stop();
    }

    #[test]
    fn songs_are_measured_when_they_are_evened_out_and_one_that_plays_whatever_was_chosen() {
        /// Two seconds of a tone as loud as `level`, 1 being full scale.
        fn tone(path: &Path, level: f64) {
            let samples = crate::audio::loudness::tests::sine(8_000, 1, 1_000.0, level, 2.0);
            fs::write(path, crate::audio::test_wav(8_000, &samples)).unwrap();
        }
        let home = tempdir().unwrap();
        let music = home.path().join("music");
        fs::create_dir_all(&music).unwrap();
        for (name, level) in [("a.wav", 0.1), ("b.wav", 0.5), ("c.wav", 0.01)] {
            tone(&music.join(name), level);
        }
        let before: Vec<Vec<u8>> =
            ["a.wav", "b.wav", "c.wav"].map(|name| fs::read(music.join(name)).unwrap()).into();

        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| all_read(library, 3));
        let id = |library: &Following, name: &str| library.named(name).unwrap().id;
        let (a, b) = (id(&library, "a.wav"), id(&library, "b.wav"));

        // Off, and the analysis paused: the song that is asked for is
        // measured, and no other.
        library.send(LibraryCommand::PauseAnalysis(true));
        library.send(LibraryCommand::MeasureFirst(vec![b, 999]));
        library.until_told("the song that plays", |library| library.gains.contains_key(&b));
        assert_eq!(library.gains.len(), 1);
        assert!((library.gains[&b].track_peak.unwrap() - 0.5).abs() < 0.03);
        // Asked again, it is told at once, from what was kept.
        library.gains.clear();
        library.send(LibraryCommand::MeasureFirst(vec![b]));
        library.until_told("the song that played", |library| library.gains.contains_key(&b));

        // On, they all are, and each is as much louder as it is quieter.
        library.send(LibraryCommand::PauseAnalysis(false));
        library.send(LibraryCommand::ScanLoudness(true));
        library.until_told("every song", |library| library.gains.len() == 3);
        let gain = |library: &Following, id: i64| library.gains[&id].track_gain_db.unwrap();
        let apart = gain(&library, a) - gain(&library, b);
        assert!((apart - 20.0 * 5.0_f64.log10()).abs() < 0.11, "{apart}");

        // Written again, a song is what it is now; no other is touched.
        let was = gain(&library, a);
        tone(&music.join("a.wav"), 0.2);
        library.send(LibraryCommand::Rescan);
        library.until_told("the song that changed", |library| {
            library.gains.get(&a).is_some_and(|gain| {
                (gain.track_gain_db.unwrap() - (was - 20.0 * 2.0_f64.log10())).abs() < 0.11
            })
        });
        library.stop();

        // Started again, the playlists and the folders do not wait for it.
        let database = home.path().join("library.sqlite3");
        let (sender, events) = mpsc::channel();
        let again = Library::spawn_with(
            move || Cache::open_at(&database),
            true,
            move |event| sender.send(event).is_ok(),
        );
        let first: Vec<LibraryEvent> =
            (0..4).map(|_| events.recv_timeout(PATIENCE).unwrap()).collect();
        assert!(
            matches!(
                &first[..],
                [
                    LibraryEvent::Loaded(_),
                    LibraryEvent::Playlists(_),
                    LibraryEvent::Folders(_),
                    LibraryEvent::Loudness { whole: true, gains },
                ] if gains.len() == 3
            ),
            "{first:?}"
        );
        drop(again);
        for (name, bytes) in [("b.wav", &before[1]), ("c.wav", &before[2])] {
            assert_eq!(&fs::read(music.join(name)).unwrap(), bytes);
        }
    }

    #[test]
    fn the_days_mixes_count_a_listen_of_an_earlier_day_told_or_merged_after_they_were_made() {
        use crate::library::listens::{Listen, ListenEnd};
        use crate::library::Seen;

        let (home, music) = music();
        let [best, second, _] = copies(&music);
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| all_read(library, 7));
        let track = |library: &Following, path: &Path| {
            library.tracks.values().find(|track| track.path == path).unwrap().clone()
        };
        let (keep, lesser) = (track(&library, &best), track(&library, &second));
        let other = library.named("1.wav").unwrap().id;

        let day = NaiveDate::from_ymd_opt(2024, 6, 15).unwrap();
        // How many songs On Repeat has: those played twice in the month
        // before the day.
        let repeated = |library: &Following| {
            library.send(LibraryCommand::Mixes(day));
            let deadline = Instant::now() + PATIENCE;
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                match library.events.recv_timeout(left).expect("the mixes") {
                    LibraryEvent::Mixes(made) => {
                        let on_repeat = |awaited: &&mixes::Awaited| awaited.title == "On Repeat";
                        break made.awaited.iter().find(on_repeat).map(|awaited| awaited.has);
                    }
                    LibraryEvent::Failed(error) => panic!("{error}"),
                    _ => {}
                }
            }
        };
        assert_eq!(repeated(&library), Some(0));

        // Plays of the day before, told only now: two of one track, and
        // one of each of two copies of a song.
        let noon_before = 1_718_366_400_000;
        let heard = |track_id: i64, minutes: i64| {
            LibraryCommand::RecordListen(Listen {
                track_id,
                started: Moment {
                    utc_ms: noon_before + minutes * 60_000,
                    offset_min: 0,
                },
                heard_ms: 60_000,
                counted: true,
                end: Some(ListenEnd::Finished),
            })
        };
        for (track, minutes) in [(other, 0), (other, 5), (keep.id, 10), (lesser.id, 15)] {
            library.send(heard(track, minutes));
        }
        assert_eq!(repeated(&library), Some(1));

        // The copies merged, both plays are the kept copy's.
        let merged = merge(
            &mut library,
            vec![Merge {
                keep: Seen::of(&keep),
                remove: vec![Seen::of(&lesser)],
            }],
        );
        assert_eq!(merged.plays, [(keep.id, 2), (lesser.id, 0)]);
        assert_eq!(repeated(&library), Some(2));

        // Two more that another device had, of a third song: the app is told
        // of the track, and the mixes count them as well.
        let third = library.named("2.wav").unwrap().id;
        let had = [20, 25].map(|minutes| match heard(third, minutes) {
            LibraryCommand::RecordListen(listen) => listen,
            _ => unreachable!(),
        });
        library.send(LibraryCommand::MergeListens(had.to_vec()));
        library.until_told("the listens", |library| library.tracks[&third].play_count == 2);
        assert_eq!(repeated(&library), Some(3));
        library.stop();
    }

    #[test]
    fn listens_are_kept_worked_into_stats_and_exported() {
        use crate::library::{Listen, ListenEnd, Moment, Period};

        let (home, music) = music();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 4);
        let id = library.present()[0].id;
        let started = Moment::now().earlier(60_000);
        for (heard_ms, counted, end) in [
            (15_000, false, None),
            (40_000, true, None),
            (60_000, true, Some(ListenEnd::Finished)),
        ] {
            library.send(LibraryCommand::RecordListen(Listen {
                track_id: id,
                started,
                heard_ms,
                counted,
                end,
            }));
        }
        library.send(LibraryCommand::Stats(Period::Week));
        let exported = home.path().join("out/history.csv");
        library.send(LibraryCommand::ExportListens(exported.clone()));

        let deadline = Instant::now() + PATIENCE;
        let (mut report, mut done) = (None, None);
        while report.is_none() || done.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            match library.events.recv_timeout(left) {
                Ok(LibraryEvent::Stats(told)) => report = Some(told),
                Ok(LibraryEvent::Exported(told)) => done = Some(told),
                Ok(LibraryEvent::Failed(error)) => panic!("stats: {error}"),
                Ok(_) => {}
                Err(_) => panic!("stats: not in time"),
            }
        }
        let report = report.unwrap();
        assert_eq!(
            (report.listened_ms, report.plays, report.listens),
            (60_000, 1, 1)
        );
        assert_eq!(report.top_tracks[0].track_id, Some(id));
        assert_eq!(done.unwrap(), Ok(exported.clone()));
        let csv = fs::read_to_string(&exported).unwrap();
        assert_eq!(csv.lines().count(), 2);
        assert!(csv.lines().nth(1).unwrap().contains(",60000,1,finished,"));
        library.stop();
    }

    /// The tagged file of the tag writer's tests, as `name` in `folder`.
    fn tagged(folder: &Path, name: &str) -> PathBuf {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/library/tag_writer/fixtures/tagged.flac");
        let path = folder.join(name);
        fs::copy(fixture, &path).unwrap();
        path
    }

    #[test]
    fn a_track_whose_tags_are_written_is_the_track_it_was() {
        use crate::library::tag_writer::{Change, Edit};
        use crate::library::{Listen, ListenEnd, Moment, Period};

        let (home, music) = music();
        let path = tagged(&music.join("first"), "song.flac");
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 5);
        let track = library.named("song.flac").unwrap().clone();
        assert_eq!(
            (track.title.as_str(), track.album.as_deref(), track.artist.as_deref()),
            ("Old Title", Some("Old Album"), Some("Old Artist"))
        );
        let id = track.id;
        // It was heard, and is in a playlist.
        library.send(LibraryCommand::RecordListen(Listen {
            track_id: id,
            started: Moment::now().earlier(60_000),
            heard_ms: 60_000,
            counted: true,
            end: Some(ListenEnd::Finished),
        }));
        library.send(LibraryCommand::CreatePlaylist {
            name: "Mix".into(),
            tracks: vec![id],
        });
        library.until_playlists("made", &[("Mix", vec![id])]);

        // Another album of another artist: the track moves to it.
        let edit = Edit {
            title: Change::Set("New Title".into()),
            artist: Change::Set("New Artist".into()),
            album: Change::Set("New Album".into()),
            album_artist: Change::Clear,
            ..Edit::default()
        };
        library.send(write_tags(vec![TagEdit { track: id, edit, expected: None }]));
        // No rescan is asked for, and none is waited for: the library
        // tells the new tags with its answer.
        library.until("the tags written", |library| {
            !library.written.is_empty()
                && library.tracks[&id].metadata_state == MetadataState::Ready
                && library.tracks[&id].title == "New Title"
        });

        assert_eq!(
            library.written,
            [TagsWritten {
                track: id,
                album: track.album_identity().to_owned(),
                result: Ok(Outcome::Written),
                cover_changed: false,
            }]
        );
        let now = library.tracks[&id].clone();
        assert_eq!(
            (now.album.as_deref(), now.artist.as_deref(), now.album_artist.as_deref()),
            (Some("New Album"), Some("New Artist"), None)
        );
        assert_ne!(now.album_identity(), track.album_identity());
        assert_eq!(now.path, path);
        assert_eq!(now.play_count, 1);
        assert!(!now.matches_fingerprint(track.size, track.modified_ns));
        assert_eq!(library.present().len(), 5);
        // What a later look at the folder finds is nothing new.
        library.send(LibraryCommand::Rescan);
        library.send(LibraryCommand::Stats(Period::Week));
        let deadline = Instant::now() + PATIENCE;
        let report = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match library.events.recv_timeout(left) {
                Ok(LibraryEvent::Stats(report)) => break report,
                Ok(LibraryEvent::Changed(tracks)) => panic!("changed again: {tracks:?}"),
                Ok(LibraryEvent::Failed(error)) => panic!("stats: {error}"),
                Ok(_) => {}
                Err(_) => panic!("stats: not in time"),
            }
        };
        assert_eq!((report.plays, report.listens), (1, 1));
        assert_eq!(report.top_tracks[0].track_id, Some(id));
        assert_eq!(report.top_tracks[0].name, "New Title");
        assert_eq!(library.playlists[0].tracks, [id]);

        // And on the next run.
        library.stop();
        let mut library = Following::start(home.path(), &music);
        library.until("the next run", |library| library.present().len() == 5);
        let kept = library.named("song.flac").unwrap();
        assert_eq!((kept.id, kept.title.as_str(), kept.play_count), (id, "New Title", 1));
        assert_eq!(kept.album.as_deref(), Some("New Album"));
        library.until_playlists("the next run", &[("Mix", vec![id])]);
        library.stop();
    }

    #[test]
    fn what_is_thought_of_a_track_survives_a_restart_a_rescan_a_move_and_an_edit_of_its_tags() {
        use crate::library::tag_writer::{Change, Edit};
        use crate::library::{Opinion, Rating};

        let (home, music) = music();
        let path = tagged(&music.join("first"), "song.flac");
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 5);
        let track = library.named("song.flac").unwrap().clone();
        let id = track.id;
        assert_eq!(track.opinion, Opinion::default());

        // Said apart, as the app says them.
        let favourite = Opinion {
            favourite: track.opinion.favourite.changed(true, 1_000).unwrap(),
            ..Opinion::default()
        };
        let rated = Opinion {
            rating: track.opinion.rating.changed(Rating::of(4), 2_000).unwrap(),
            ..Opinion::default()
        };
        let both = favourite.latest(rated);
        library.send(LibraryCommand::KeepOpinions(vec![(id, favourite), (999, favourite)]));
        library.send(LibraryCommand::KeepOpinions(vec![(id, rated)]));

        // Its tags are edited: another file is in its place.
        let edit = Edit {
            title: Change::Set("New Title".into()),
            ..Edit::default()
        };
        library.send(LibraryCommand::WriteTags {
            ticket: 1,
            edits: vec![TagEdit { track: id, edit, expected: None }],
            whole: false,
        });
        library.until("the tags written", |library| {
            library.tracks[&id].title == "New Title"
        });
        assert_eq!(library.tracks[&id].opinion, both);

        // It moves to another folder, under another name.
        let moved = music.join("second/moved.flac");
        fs::rename(&path, &moved).unwrap();
        library.send(LibraryCommand::Rescan);
        library.until("the file moved", |library| library.tracks[&id].path == moved);
        assert_eq!(library.tracks[&id].opinion, both);

        // Another run finds it so, and so does a file that changed under it.
        library.stop();
        written_later(&moved);
        let mut library = Following::start(home.path(), &music);
        library.until("the second run", |library| all_read(library, 5));
        assert_eq!(library.tracks[&id].opinion, both);
        assert_eq!(library.present().len(), 5);

        // Taken back, it stays so, with when it was.
        let taken_back = Opinion {
            favourite: both.favourite.changed(false, 3_000).unwrap(),
            rating: both.rating.changed(None, 3_000).unwrap(),
        };
        library.send(LibraryCommand::KeepOpinions(vec![(id, taken_back)]));
        // An older word that comes late does not undo that.
        library.send(LibraryCommand::KeepOpinions(vec![(id, both)]));
        library.stop();
        let mut library = Following::start(home.path(), &music);
        library.until("the third run", |library| all_read(library, 5));
        assert_eq!(library.tracks[&id].opinion, taken_back);
        library.stop();
    }

    /// Has the file at `path` have been written to later than it was.
    fn written_later(path: &Path) {
        let file = fs::File::options().write(true).open(path).unwrap();
        let later = file.metadata().unwrap().modified().unwrap() + Duration::from_secs(60);
        file.set_modified(later).unwrap();
    }

    #[test]
    fn a_written_file_is_taken_up_alone_and_what_is_new_beside_it_is_left_to_the_watcher() {
        use crate::library::tag_writer::{Change, Edit};

        let (home, music) = music();
        // At the library's root: its folder is the whole library.
        let path = tagged(&music, "song.flac");
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 5);
        let track = library.named("song.flac").unwrap().clone();

        write_wav(&music.join("new.wav"), 44_100, 4_410);
        let edit = Edit {
            title: Change::Set("New Title".into()),
            ..Edit::default()
        };
        library.send(write_tags(vec![TagEdit {
            track: track.id,
            edit,
            expected: None,
        }]));
        library.until_told("the tags written", |library| !library.written.is_empty());

        assert_eq!(library.written[0].result, Ok(Outcome::Written));
        // The written file is told as it is now, and nothing else is.
        let now = &library.tracks[&track.id];
        assert_eq!(now.path, path);
        assert!(!now.matches_fingerprint(track.size, track.modified_ns));
        assert!(library.named("new.wav").is_none());

        library.until("the watcher's look", |library| {
            library.named("new.wav").is_some() && library.tracks[&track.id].title == "New Title"
        });
        assert_eq!(library.present().len(), 6);
        library.stop();
    }

    #[test]
    fn a_file_that_cannot_be_written_stops_none_of_the_others() {
        use crate::library::tag_writer::{Change, Edit};

        let (home, music) = music();
        let folder = music.join("first");
        let paths = ["a.flac", "b.flac", "c.flac"].map(|name| tagged(&folder, name));
        let mut permissions = fs::metadata(&paths[1]).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&paths[1], permissions).unwrap();
        let untouched = fs::read(&paths[1]).unwrap();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 7);
        let ids = ["a.flac", "b.flac", "c.flac"].map(|name| library.named(name).unwrap().id);

        let edit = Edit {
            album: Change::Set("New Album".into()),
            ..Edit::default()
        };
        let edits = ids
            .iter()
            .chain(&[i64::MAX])
            .map(|&track| TagEdit {
                track,
                edit: edit.clone(),
                expected: None,
            })
            .collect();
        library.send(write_tags(edits));
        library.until("the tags written", |library| {
            !library.written.is_empty()
                && library
                    .tracks
                    .values()
                    .all(|track| track.metadata_state == MetadataState::Ready)
        });

        let results: Vec<_> = library
            .written
            .iter()
            .map(|written| (written.track, written.result.clone()))
            .collect();
        assert_eq!(
            results,
            [
                (ids[0], Ok(Outcome::Written)),
                (
                    ids[1],
                    Err(WriteError::Unwritable("The file is read-only.".to_owned()))
                ),
                (ids[2], Ok(Outcome::Written)),
                (
                    i64::MAX,
                    Err(WriteError::Gone)
                ),
            ]
        );
        let album = |id: i64| library.tracks[&id].album.clone().unwrap();
        assert_eq!(
            ids.map(album),
            ["New Album", "Old Album", "New Album"].map(str::to_owned)
        );
        assert_eq!(fs::read(&paths[1]).unwrap(), untouched);
        library.stop();
    }

    /// A folder of `count` tagged files in `music`, in the order of their
    /// names.
    fn batch(music: &Path, count: usize) -> Vec<PathBuf> {
        let folder = music.join("first");
        (0..count)
            .map(|index| tagged(&folder, &format!("batch{index:02}.flac")))
            .collect()
    }

    /// An edit of each of `paths`' tracks that gives it another album.
    fn another_album(library: &Following, paths: &[PathBuf]) -> Vec<TagEdit> {
        use crate::library::tag_writer::{Change, Edit};

        let edit = Edit {
            album: Change::Set("New Album".into()),
            ..Edit::default()
        };
        paths
            .iter()
            .map(|path| TagEdit {
                track: library.tracks.values().find(|track| track.path == *path).unwrap().id,
                edit: edit.clone(),
                expected: None,
            })
            .collect()
    }

    #[test]
    fn the_writing_of_a_batch_is_told_file_by_file_up_to_its_size() {
        let (home, music) = music();
        let paths = batch(&music, 3);
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 7);

        // The last of them is a file the library has not.
        let mut edits = another_album(&library, &paths);
        let mut missing = edits[0].clone();
        missing.track = i64::MAX;
        edits.push(missing);
        library.send(write_tags(edits));
        library.until_told("the tags written", |library| !library.written.is_empty());

        assert_eq!(library.writing, [(1, 4), (2, 4), (3, 4), (4, 4)]);
        assert_eq!(library.written.len(), 4);
        library.stop();
    }

    fn write_tags(edits: Vec<TagEdit>) -> LibraryCommand {
        LibraryCommand::WriteTags {
            ticket: 1,
            edits,
            whole: false,
        }
    }

    /// As [`another_album`], another title.
    fn another_title(library: &Following, paths: &[PathBuf]) -> Vec<TagEdit> {
        use crate::library::tag_writer::{Change, Edit};

        let edits = another_album(library, paths).into_iter().map(|edit| TagEdit {
            edit: Edit {
                title: Change::Set("New Title".into()),
                ..Edit::default()
            },
            ..edit
        });
        edits.collect()
    }

    const RELEASE: &str = "5f1d3b7c-1111-4222-8333-444455556666";

    /// An album of `count` files and an edit of each: a title, and the id of
    /// the release.
    fn album(library: &Following, paths: &[PathBuf]) -> Vec<TagEdit> {
        use crate::library::tag_writer::Change;

        let mut edits = another_title(library, paths);
        for edit in &mut edits {
            edit.edit.release_id = Change::Set(RELEASE.into());
        }
        edits
    }

    fn whole(edits: Vec<TagEdit>) -> LibraryCommand {
        LibraryCommand::WriteTags {
            ticket: 1,
            edits,
            whole: true,
        }
    }

    /// The title of each file, and whether it says it is of [`RELEASE`].
    fn said(paths: &[PathBuf]) -> Vec<(String, bool)> {
        let read = super::super::tag_writer::inspect_all(paths).into_iter();
        let read = read.map(|file| file.unwrap().tags);
        read.map(|tags| (tags.title.unwrap(), tags.release_id.as_deref() == Some(RELEASE)))
            .collect()
    }

    fn set_read_only(path: &Path, read_only: bool) {
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_readonly(read_only);
        fs::set_permissions(path, permissions).unwrap();
    }

    fn says(title: &str, of_release: bool) -> (String, bool) {
        (title.to_owned(), of_release)
    }

    #[test]
    fn what_an_album_is_told_by_goes_into_all_its_files_or_none_when_one_fails() {
        let (home, music) = music();
        let paths = batch(&music, 4);
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 8);
        // All that is told of them but what room their tags take.
        let as_they_are = || {
            let times: Vec<_> =
                paths.iter().map(|path| fs::metadata(path).unwrap().modified().unwrap()).collect();
            (super::super::tag_writer::inspect_all(&paths), times)
        };
        set_read_only(&paths[2], true);
        let before = as_they_are();
        let edits = album(&library, &paths);
        let ids: Vec<i64> = edits.iter().map(|edit| edit.track).collect();
        library.send(whole(edits.clone()));
        library.until_told("the tags written", |library| !library.written.is_empty());

        assert_eq!(library.album, Some(AlbumTags::Withheld));
        let new = says("New Title", false);
        assert_eq!(said(&paths), [new.clone(), new.clone(), says("Old Title", false), new]);
        // Each file is told once, as it is in the end.
        let told: Vec<_> =
            library.written.iter().map(|file| (file.track, file.result.is_ok())).collect();
        assert_eq!(told, [(ids[0], true), (ids[1], true), (ids[2], false), (ids[3], true)]);
        assert_eq!(library.writing.last(), Some(&(3, 3)));

        // Taken back, all of it is as it was before the first time.
        assert!(library.undoable);
        library.written.clear();
        library.send(LibraryCommand::UndoTags {
            ticket: 2,
            of: 1,
            leave: Vec::new(),
        });
        library.until_told("the tags taken back", |library| !library.written.is_empty());
        assert!(as_they_are() == before);

        // With no file in the way all of them have it.
        set_read_only(&paths[2], false);
        library.written.clear();
        library.send(whole(edits));
        library.until_told("the tags written", |library| !library.written.is_empty());
        assert_eq!(library.album, Some(AlbumTags::AsAsked));
        assert_eq!(said(&paths), vec![says("New Title", true); 4]);
        library.stop();
    }

    #[test]
    fn an_album_that_cannot_be_taken_back_is_said_to_be_apart_and_nothing_more_is_written() {
        let (home, music) = music();
        let paths = batch(&music, 4);
        // The first is read-only by the time the third fails: it could not
        // be taken back, so none is.
        let first = paths[0].clone();
        let mut library = Following::start_with(home.path(), &music, move |event| {
            if matches!(event, LibraryEvent::TagsWriting { ticket: 1, done: 2, .. }) {
                set_read_only(&first, true);
            }
        });
        library.until("the first scan", |library| library.present().len() == 8);
        set_read_only(&paths[2], true);
        library.send(whole(album(&library, &paths)));
        library.until_told("the tags written", |library| !library.written.is_empty());

        assert_eq!(library.album, Some(AlbumTags::Apart));
        let new = says("New Title", true);
        assert_eq!(said(&paths), [new.clone(), new.clone(), says("Old Title", false), new]);
        let told: Vec<_> = library.written.iter().map(|file| file.result.is_ok()).collect();
        assert_eq!(told, [true, true, false, true]);

        // It can be undone once nothing is in the way, and not before.
        assert!(library.undoable);
        let undo = |ticket, of| LibraryCommand::UndoTags {
            ticket,
            of,
            leave: Vec::new(),
        };
        library.written.clear();
        library.send(undo(2, 1));
        library.until_told("the tags left", |library| !library.written.is_empty());
        let first = album(&library, &paths[..1])[0].track;
        let in_the_way: Vec<_> =
            library.written.iter().filter(|file| file.result != Err(WriteError::Together)).collect();
        assert_eq!(in_the_way.iter().map(|file| file.track).collect::<Vec<_>>(), [first]);
        assert_eq!(library.written.len(), 3);
        assert!(library.undoable);
        assert_eq!(said(&paths).iter().filter(|(_, of)| *of).count(), 3);
        set_read_only(&paths[0], false);
        library.written.clear();
        library.send(undo(3, 2));
        library.until_told("the tags taken back", |library| !library.written.is_empty());
        let results: Vec<_> = library.written.iter().map(|file| file.result.clone()).collect();
        assert_eq!(results, vec![Ok(Outcome::Written); 3]);
        assert_eq!(said(&paths), vec![says("Old Title", false); 4]);
        library.stop();
    }

    /// Has write 1 taken back as write `ticket`, or what `of` left of it, but
    /// for `leave`; what became of each file.
    fn undone(
        library: &mut Following,
        ticket: u64,
        of: u64,
        leave: Vec<i64>,
    ) -> HashMap<i64, Result<Outcome, WriteError>> {
        library.written.clear();
        library.send(LibraryCommand::UndoTags { ticket, of, leave });
        library.until_told("the tags taken back", |library| !library.written.is_empty());
        library.written.iter().map(|file| (file.track, file.result.clone())).collect()
    }

    #[test]
    fn a_file_that_changed_since_holds_its_album_back_once_and_one_that_is_gone_never() {
        let (home, music) = music();
        let paths = batch(&music, 4);
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 8);
        let edits = album(&library, &paths);
        let ids: Vec<i64> = edits.iter().map(|edit| edit.track).collect();
        library.send(whole(edits.clone()));
        library.until_told("the tags written", |library| !library.written.is_empty());
        written_later(&paths[1]);
        fs::remove_file(&paths[3]).unwrap();
        let results = undone(&mut library, 2, 1, Vec::new());
        assert_eq!(results[&ids[1]], Err(WriteError::Changed));
        assert_eq!(results[&ids[0]], Err(WriteError::Together));
        assert_eq!(said(&paths[..3]), vec![says("New Title", true); 3]);
        // Asked once more, the others are: it never is as it was left again.
        assert!(library.undoable);
        let results = undone(&mut library, 3, 2, Vec::new());
        assert_eq!(results[&ids[0]], Ok(Outcome::Written));
        assert!(results[&ids[3]].is_err());
        let old = says("Old Title", false);
        assert_eq!(said(&paths[..3]), [old.clone(), says("New Title", true), old.clone()]);

        // One that is gone alone holds nothing back.
        fs::write(&paths[3], fs::read(&paths[0]).unwrap()).unwrap();
        library.send(LibraryCommand::Rescan);
        library.until("all of them", |library| {
            paths.iter().all(|path| library.tracks.values().any(|track| track.path == *path && track.present))
        });
        library.written.clear();
        library.send(whole(album(&library, &paths)));
        library.until_told("the tags written", |library| !library.written.is_empty());
        fs::remove_file(&paths[2]).unwrap();
        let results = undone(&mut library, 4, 1, Vec::new());
        assert!(results.values().all(|result| *result != Err(WriteError::Together)));
        assert_eq!(said(&paths[..1]), [old]);
        assert_eq!(library.album, Some(AlbumTags::AsAsked));
        library.stop();
    }

    #[test]
    fn a_drive_that_goes_away_is_no_deleting_and_what_is_left_of_an_album_is_said() {
        let (home, music) = music();
        let paths = batch(&music, 4);
        // It goes after two of the four, and again after two of an undo.
        let away = home.path().join("away");
        let (from, to) = (music.clone(), away.clone());
        let mut library = Following::start_with(home.path(), &music, move |event| {
            if matches!(event, LibraryEvent::TagsWriting { ticket: 1 | 3, done: 2, .. }) {
                fs::rename(&from, &to).unwrap();
                // Where it is mounted may stay, with nothing in it.
                if matches!(event, LibraryEvent::TagsWriting { ticket: 3, .. }) {
                    fs::create_dir(&from).unwrap();
                }
            }
        });
        library.until("the first scan", |library| library.present().len() == 8);
        library.send(whole(album(&library, &paths)));
        library.until_told("the tags written", |library| !library.written.is_empty());
        assert_eq!(library.album, Some(AlbumTags::Apart));
        let failed: Vec<_> =
            library.written.iter().filter_map(|file| file.result.as_ref().err()).collect();
        assert_eq!(failed.len(), 2);
        assert!(failed.iter().all(|why| **why != WriteError::Gone), "{failed:?}");

        // While it is away nothing of the album is undone; nor is it taken
        // for deleted.
        let results = undone(&mut library, 2, 1, Vec::new());
        assert!(results.values().all(|result| matches!(result, Err(WriteError::Failed(_)))));
        assert!(library.undoable);
        fs::rename(&away, &music).unwrap();
        let (new, old) = (says("New Title", true), says("Old Title", false));
        assert_eq!(said(&paths), [new.clone(), new, old.clone(), old.clone()]);
        library.send(LibraryCommand::Rescan);
        library.until("it is back", |library| library.present().len() == 8);

        // All four again; and it goes in the middle of taking them back.
        assert_eq!(undone(&mut library, 4, 2, Vec::new()).len(), 2);
        assert_eq!(said(&paths), vec![old; 4]);
        library.written.clear();
        library.send(LibraryCommand::WriteTags {
            ticket: 9,
            edits: album(&library, &paths),
            whole: true,
        });
        library.until_told("the tags written", |library| !library.written.is_empty());
        let results = undone(&mut library, 3, 9, Vec::new());
        assert_eq!(results.values().filter(|result| result.is_ok()).count(), 2);
        assert_eq!(library.album, Some(AlbumTags::Apart));
        library.stop();
    }

    #[test]
    fn a_file_that_is_left_holds_back_its_own_album_only_and_only_what_albums_are_told_by() {
        let (home, music) = music();
        let paths = batch(&music, 4);
        // Two albums of two.
        for (at, path) in paths.iter().enumerate() {
            let mut undo = Undo::new(home.path().to_owned());
            let edit = crate::library::tag_writer::Edit {
                album: crate::library::tag_writer::Change::Set(format!("Album {}", at / 2)),
                ..Default::default()
            };
            undo.write(0, path, &edit, None).unwrap();
        }
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 8);
        let edits = album(&library, &paths);
        let ids: Vec<i64> = edits.iter().map(|edit| edit.track).collect();
        library.send(write_tags(edits));
        library.until_told("the tags written", |library| !library.written.is_empty());
        let results = undone(&mut library, 2, 1, vec![ids[0]]);
        assert_eq!(results[&ids[1]], Err(WriteError::Together));
        assert_eq!((&results[&ids[2]], &results[&ids[3]]), (&Ok(Outcome::Written), &Ok(Outcome::Written)));
        let (new, old) = (says("New Title", true), says("Old Title", false));
        assert_eq!(said(&paths), [new.clone(), new, old.clone(), old.clone()]);
        assert_eq!(library.album, Some(AlbumTags::AsAsked));
        assert_eq!(undone(&mut library, 3, 2, Vec::new()).len(), 2);
        assert_eq!(said(&paths), vec![old.clone(); 4]);

        // Of titles alone, each goes back by itself.
        library.written.clear();
        library.send(write_tags(another_title(&library, &paths)));
        library.until_told("the titles written", |library| !library.written.is_empty());
        assert_eq!(undone(&mut library, 4, 1, vec![ids[0]]).len(), 3);
        assert_eq!(said(&paths[1..]), vec![old; 3]);
        library.stop();
    }

    #[test]
    fn a_walk_of_the_folders_ends_for_tags_that_wait_behind_it_and_is_made_again() {
        let (home, music) = music();
        let paths = batch(&music, 3);
        // The library is held before the walk that is asked for until the
        // tags are too; what that walk would find is new.
        let new = music.join("first/new.wav");
        let (go_on, resumed) = mpsc::channel::<()>();
        let mut library = Following::start_with(home.path(), &music, {
            let new = new.clone();
            move |event| {
                if matches!(event, LibraryEvent::Stats(_)) {
                    write_wav(&new, 44_100, 4_410);
                    let _ = resumed.recv_timeout(PATIENCE);
                }
            }
        });
        library.until("the first scan", |library| library.present().len() == 7);
        let edits = album(&library, &paths);
        library.send(LibraryCommand::Stats(crate::library::Period::Week));
        library.send(LibraryCommand::Rescan);
        library.send(whole(edits));
        let handle = library.library.as_ref().unwrap();
        handle.leave();
        go_on.send(()).unwrap();
        handle.finish_tags(PATIENCE);
        assert_eq!(said(&paths), vec![says("New Title", true); 3]);
        library.until_told("the tags written", |library| !library.written.is_empty());
        // Nothing is taken for gone that was not come to.
        assert_eq!(library.present().iter().filter(|track| track.path == new).count(), 0);
        assert_eq!(library.present().len(), 7);

        // The app stays after all, and all is as the disk is.
        library.library.as_ref().unwrap().stay();
        library.until("the walk made again", |library| library.named("new.wav").is_some());
        assert_eq!(library.present().len(), 8);
        library.stop();
    }

    #[test]
    fn an_app_that_ends_waits_for_the_whole_of_a_write_and_no_longer_than_it_may() {
        let (home, music) = music();
        let paths = batch(&music, 4);
        let (reached, at_first) = mpsc::channel();
        let mut library = Following::start_with(home.path(), &music, move |event| {
            if matches!(event, LibraryEvent::TagsWriting { .. }) {
                let _ = reached.send(());
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        library.until("the first scan", |library| library.present().len() == 8);
        // One fails: the others are taken back and written once more, which
        // is waited for too.
        set_read_only(&paths[3], true);
        library.send(whole(album(&library, &paths)));
        at_first.recv_timeout(PATIENCE).expect("the first file is written");
        let handle = library.library.as_ref().unwrap();
        let asked = Instant::now();
        handle.finish_tags(Duration::from_millis(1));
        assert!(asked.elapsed() < Duration::from_millis(100));
        handle.finish_tags(PATIENCE);
        let new = says("New Title", false);
        assert_eq!(said(&paths), [new.clone(), new.clone(), new, says("Old Title", false)]);
        // With nothing to write it is answered at once.
        library.until_told("the tags written", |library| !library.written.is_empty());
        library.library.as_ref().unwrap().finish_tags(PATIENCE);
        library.stop();
    }

    #[test]
    fn a_file_that_says_something_else_than_when_its_edit_was_made_is_not_written() {
        use crate::library::tag_writer::{self, Change};

        let (home, music) = music();
        let paths = batch(&music, 2);
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 6);
        let mut edits = another_title(&library, &paths);
        for (edit, file) in edits.iter_mut().zip(tag_writer::inspect_all(&paths)) {
            edit.expected = Some(Box::new(file.unwrap().tags));
        }
        // Another program writes an id into the second.
        let mut undo = Undo::new(home.path().to_owned());
        let id = tag_writer::Edit {
            recording_id: Change::Set(RELEASE.into()),
            ..Default::default()
        };
        undo.write(0, &paths[1], &id, None).unwrap();
        let others = fs::read(&paths[1]).unwrap();
        // The first is asked twice, and is as this write left it then.
        let mut again = edits[0].clone();
        again.edit.composer = Change::Set("Someone".into());
        edits.push(again);
        library.send(write_tags(edits));
        library.until_told("the tags written", |library| !library.written.is_empty());
        let results: Vec<_> = library.written.iter().map(|file| file.result.clone()).collect();
        assert_eq!(
            results,
            [Ok(Outcome::Written), Err(WriteError::Outdated), Ok(Outcome::Written)]
        );
        assert_eq!(fs::read(&paths[1]).unwrap(), others);
        library.stop();
    }

    #[test]
    fn a_write_is_taken_back_once_until_the_next_and_names_what_it_leaves() {
        let (home, music) = music();
        let paths = batch(&music, 4);
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 8);
        let mut edits = another_title(&library, &paths);
        // The library has no such file: the others are taken back.
        edits.push(TagEdit {
            track: i64::MAX,
            edit: edits[0].edit.clone(),
            expected: None,
        });
        let ids: Vec<i64> = edits.iter().map(|edit| edit.track).collect();
        let titles = |library: &Following| -> Vec<String> {
            ids[..4].iter().map(|id| library.tracks[id].title.clone()).collect()
        };
        library.send(write_tags(edits));
        library.until("the tags written", |library| {
            !library.written.is_empty() && titles(library) == ["New Title"; 4]
        });
        assert!(library.undoable);
        library.written.clear();
        library.writing.clear();

        // One is to be left, and one changed since. One cannot be written
        // now.
        let read_only = |path: &Path, read_only: bool| {
            let mut permissions = fs::metadata(path).unwrap().permissions();
            permissions.set_readonly(read_only);
            fs::set_permissions(path, permissions).unwrap();
        };
        read_only(&paths[3], true);
        let mut other = fs::read(&paths[1]).unwrap();
        other.extend(b"more");
        fs::write(&paths[1], other).unwrap();
        let undo = |ticket| LibraryCommand::UndoTags {
            ticket,
            of: 1,
            leave: vec![ids[2]],
        };
        library.send(undo(2));
        library.until("the tags taken back", |library| {
            !library.written.is_empty() && titles(library).contains(&"Old Title".to_owned())
        });
        assert_eq!(titles(&library), ["Old Title", "New Title", "New Title", "New Title"]);
        assert_eq!(library.writing, [(1, 3), (2, 3), (3, 3)]);
        // The last that was written first.
        let results: Vec<_> =
            library.written.iter().map(|file| (file.track, file.result.is_ok())).collect();
        assert_eq!(results, [(ids[3], false), (ids[1], false), (ids[0], true)]);
        assert_eq!(library.written[1].result, Err(WriteError::Changed));

        // The two that may be taken back yet are, once they can be.
        assert!(library.undoable);
        read_only(&paths[3], false);
        library.written.clear();
        library.writing.clear();
        library.send(LibraryCommand::UndoTags {
            ticket: 9,
            of: 2,
            leave: Vec::new(),
        });
        library.until("the rest taken back", |library| {
            !library.written.is_empty()
                && titles(library) == ["Old Title", "New Title", "Old Title", "Old Title"]
        });
        assert_eq!(library.writing, [(1, 2), (2, 2)]);
        assert!(!library.undoable);

        // Only once.
        library.written.clear();
        library.writing.clear();
        library.send(undo(3));
        library.send(write_tags(another_title(&library, &paths[..1])));
        library.until_told("another write", |library| !library.written.is_empty());
        assert_eq!(library.writing, [(1, 1)]);
        assert!(library.undoable);

        // Nor once it is forgotten.
        library.written.clear();
        library.writing.clear();
        library.send(LibraryCommand::ForgetTagUndo(1));
        library.send(undo(4));
        library.send(write_tags(another_title(&library, &paths[3..])));
        library.until_told("a third write", |library| !library.written.is_empty());
        assert_eq!(library.writing, [(1, 1)]);
        library.stop();
    }

    #[test]
    fn a_folder_that_changes_while_tags_are_written_is_scanned_once_after_them() {
        use super::super::watcher::QUIET;

        let (home, music) = music();
        let paths = batch(&music, 2);
        // Between the two files, two edits that write nothing; after
        // each the library is held for longer than the watcher waits for
        // quiet. A new file is made at the first, so at the second the
        // folder is due to be scanned with a file still to write.
        let new = music.join("first").join("new.wav");
        let held = QUIET + Duration::from_millis(100);
        let mut library = Following::start_with(home.path(), &music, move |event| match event {
            LibraryEvent::TagsWriting { done: 2, .. } => {
                write_wav(&new, 44_100, 4_410);
                std::thread::sleep(held);
            }
            LibraryEvent::TagsWriting { done: 3, .. } => std::thread::sleep(held),
            _ => {}
        });
        library.until("the first scan", |library| library.present().len() == 6);
        let changes_before = library.changes;

        let mut edits = another_album(&library, &paths);
        let mut missing = edits[0].clone();
        missing.track = i64::MAX;
        edits.splice(1..1, [missing.clone(), missing]);
        library.send(write_tags(edits));
        library.until_told("the tags written", |library| !library.written.is_empty());

        // Nothing was scanned between the files: only the written ones
        // were told, once.
        assert_eq!(library.changes - changes_before, 1);
        assert!(library.named("new.wav").is_none());

        library.until("the watcher's look", |library| library.named("new.wav").is_some());
        assert_eq!(library.changes - changes_before, 2);
        assert_eq!(library.present().len(), 7);
        library.stop();
    }

    #[test]
    fn what_is_asked_while_tags_are_written_is_answered_before_they_all_are() {
        use crate::library::Period;

        let (home, music) = music();
        let paths = batch(&music, 3);
        // The library is held at the first file until the stats are
        // asked: they are asked with two files left to write.
        let (reached, at_first) = mpsc::channel();
        let (go_on, resumed) = mpsc::channel::<()>();
        let mut library = Following::start_with(home.path(), &music, move |event| {
            if matches!(event, LibraryEvent::TagsWriting { done: 1, .. }) {
                let _ = reached.send(());
                let _ = resumed.recv_timeout(PATIENCE);
            }
        });
        library.until("the first scan", |library| library.present().len() == 7);

        library.send(write_tags(another_album(&library, &paths)));
        at_first.recv_timeout(PATIENCE).expect("the first file is written");
        library.send(LibraryCommand::Stats(Period::Week));
        go_on.send(()).unwrap();
        let deadline = Instant::now() + PATIENCE;
        let mut answered_after = None;
        while library.written.is_empty() {
            let left = deadline.saturating_duration_since(Instant::now());
            match library.events.recv_timeout(left) {
                Ok(LibraryEvent::Stats(_)) => {
                    answered_after = Some(library.writing.last().map_or(0, |&(done, _)| done));
                }
                Ok(event) => library.take("the tags written", event),
                Err(_) => panic!("the tags written: not in time"),
            }
        }

        // Before the next file, not after the last.
        assert_eq!(answered_after, Some(1));
        assert_eq!(library.written.len(), paths.len());
        library.stop();
    }

    #[test]
    fn what_the_user_does_while_a_folder_is_walked_is_written_before_the_walk_ends() {
        use crate::library::{Listen, Opinion, Rating};

        let (home, music) = music();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| all_read(library, 4));
        let song = library.named("1.wav").unwrap();
        let (id, lrc) = (song.id, song.path.with_extension("lrc"));
        library.stop();

        // The next run has a new file to find. It is held before its first
        // walk, and everything below is asked by the time that begins: all
        // that is told before the walk's own find was done during it.
        write_wav(&music.join("first/new.wav"), 44_100, 4_410);
        let elsewhere = home.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        let (go_on, resumed) = mpsc::channel::<()>();
        let mut library = Following::start_with(home.path(), &music, move |event| {
            if matches!(event, LibraryEvent::Folders(_)) {
                let _ = resumed.recv_timeout(PATIENCE);
            }
        });
        let rated = Opinion {
            rating: Opinion::default().rating.changed(Rating::of(4), 1_000).unwrap(),
            ..Opinion::default()
        };
        library.send(LibraryCommand::AddFolder(elsewhere));
        library.send(LibraryCommand::KeepOpinions(vec![(id, rated)]));
        library.send(LibraryCommand::RecordListen(Listen {
            track_id: id,
            started: Moment::now().earlier(60_000),
            heard_ms: 60_000,
            counted: true,
            end: None,
        }));
        library.send(LibraryCommand::KeepLyricsLookup {
            track: id,
            lookup: Lookup::beside("The kettle hums".to_owned()),
        });
        library.send(LibraryCommand::CreatePlaylist {
            name: "Mix".into(),
            tracks: vec![id],
        });
        // As the app closing does.
        let (written, answer) = mpsc::channel();
        let asked = Input::Sync(written);
        library.library.as_ref().unwrap().inputs.send(asked).unwrap();
        // Let go for good: nothing holds it again.
        drop(go_on);

        let deadline = Instant::now() + PATIENCE;
        let mut told = Vec::new();
        while told.last() != Some(&"the folder added") {
            let left = deadline.saturating_duration_since(Instant::now());
            match library.events.recv_timeout(left).expect("told in time") {
                LibraryEvent::Playlists(playlists) if !playlists.is_empty() => {
                    told.push("the playlist made");
                }
                LibraryEvent::Changed(_) => {
                    // Found as the walk ended: by then the app that waited
                    // to close was let go, with everything written.
                    assert!(answer.try_recv().is_ok());
                    let database = rusqlite::Connection::open(home.path().join("library.sqlite3"));
                    let kept: (u8, u32) = database
                        .unwrap()
                        .query_row(
                            "SELECT rating, play_count FROM tracks WHERE id = ?1",
                            [id],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .unwrap();
                    assert_eq!(kept, (4, 1));
                    assert_eq!(fs::read_to_string(&lrc).unwrap(), "The kettle hums");
                    told.push("the new file");
                }
                LibraryEvent::Folders(folders) if folders.len() == 2 => {
                    told.push("the folder added");
                }
                LibraryEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
        // The folder waited for the walk, though it was asked first.
        assert_eq!(told, ["the playlist made", "the new file", "the folder added"]);
        library.stop();
    }

    #[test]
    fn a_stop_while_tags_are_written_leaves_the_files_not_yet_written_as_they_were() {
        let (home, music) = music();
        let paths = batch(&music, 48);
        let untouched = fs::read(&paths[0]).unwrap();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 52);

        library.send(write_tags(another_album(&library, &paths)));
        library.stop();
        while let Ok(event) = library.events.try_recv() {
            library.take("the stop", event);
        }

        // However far it came before the stop: the file in hand was
        // finished and none after it begun, and nothing is told as
        // written unless all of it was.
        let done = library.writing.last().map_or(0, |&(done, _)| done);
        let told = if done == paths.len() { done } else { 0 };
        assert_eq!(library.written.len(), told);
        for path in &paths[done..] {
            assert_eq!(fs::read(path).unwrap(), untouched, "{}", path.display());
        }
        for path in &paths[..done] {
            assert_ne!(fs::read(path).unwrap(), untouched, "{}", path.display());
        }
    }

    #[test]
    fn a_library_scanned_before_identifiers_gets_them_on_its_next_run_alone() {
        use lofty::config::WriteOptions;
        use lofty::tag::{ItemKey, Tag, TagExt, TagType};

        use crate::library::MatchLevel;

        let (home, music) = music();
        // One recording in two folders, told by its ISRC alone.
        let isrc = |album: &str, written: &str, title: &str| {
            let mut tag = Tag::new(TagType::Id3v2);
            tag.insert_text(ItemKey::TrackTitle, title.to_owned());
            tag.insert_text(ItemKey::Isrc, written.to_owned());
            tag.save_to_path(music.join(album).join("1.wav"), WriteOptions::default())
                .unwrap();
        };
        isrc("first", "USRC17607839", "Song");
        isrc("second", "US-RC1-76-07839", "The Song, Misnamed");
        // What a scan tells of the files, taken from a library elsewhere.
        let elsewhere = tempdir().unwrap();
        let mut library = Following::start(elsewhere.path(), &music);
        library.until("the first scan", |library| library.present().len() == 4);
        let scanned: Vec<Track> = library.present().into_iter().cloned().collect();
        let ids: Vec<i64> = scanned.iter().map(|track| track.id + 100).collect();
        library.stop();

        // The database as the build before the identifiers left it, every
        // file read: nothing but the step says to read one again.
        {
            let mut connection =
                rusqlite::Connection::open(home.path().join("library.sqlite3")).unwrap();
            crate::library::migrations::tests::before_identifiers(&mut connection);
            for track in &scanned {
                connection
                    .execute(
                        "INSERT INTO tracks (id, path, relative_path, size, modified_ns,
                                             file_identity, present, title, duration_ms,
                                             metadata_state)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 'As it was read', ?7, 1)",
                        rusqlite::params![
                            track.id + 100,
                            track.path.to_str().unwrap(),
                            track.relative_path.to_str().unwrap(),
                            track.size as i64,
                            track.modified_ns,
                            track.file_identity,
                            track.duration_ms.map(|duration| duration as i64),
                        ],
                    )
                    .unwrap();
            }
        }

        // The next run reads every file once more, unasked, and has them.
        let mut library = Following::start(home.path(), &music);
        library.until("the upgrade", |library| library.read == 4);
        let present = library.present();
        assert_eq!(
            present.iter().map(|track| track.id).collect::<Vec<_>>(),
            ids
        );
        let tagged: Vec<&&Track> = present.iter().filter(|track| track.isrc.is_some()).collect();
        assert_eq!(tagged.len(), 2);
        assert!(tagged
            .iter()
            .all(|track| track.isrc.as_deref() == Some("USRC17607839")));
        // And with them the two copies are known as one song.
        let index = IdentityIndex::of(present.iter().copied());
        let found = index.matches(&TrackIdentity::of(tagged[0]));
        assert_eq!(
            found
                .iter()
                .map(|found| (found.track_id, found.level))
                .collect::<Vec<_>>(),
            [
                (tagged[0].id, MatchLevel::Exact),
                (tagged[1].id, MatchLevel::Exact)
            ]
        );
        library.stop();

        // The run after that reads nothing.
        let mut library = Following::start(home.path(), &music);
        library.until("the run after", |library| library.present().len() == 4);
        assert_eq!(library.read, 0);
        assert_eq!(
            library
                .present()
                .iter()
                .filter(|track| track.isrc.is_some())
                .count(),
            2
        );
        library.stop();
    }

    #[test]
    fn playlists_are_told_at_once_and_after_every_change_to_them() {
        let (home, music) = music();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 4);
        let ids: Vec<i64> = library.present().iter().map(|track| track.id).collect();

        library.send(LibraryCommand::CreatePlaylist {
            name: "Mix".into(),
            tracks: vec![ids[2]],
        });
        library.until_playlists("made", &[("Mix", vec![ids[2]])]);
        let id = library.playlists[0].id;
        library.send(LibraryCommand::AddToPlaylist {
            playlist: id,
            tracks: vec![ids[0], ids[2]],
        });
        library.until_playlists("added to", &[("Mix", vec![ids[2], ids[0]])]);
        library.send(LibraryCommand::RemoveFromPlaylist {
            playlist: id,
            tracks: vec![ids[2]],
        });
        library.send(LibraryCommand::RenamePlaylist {
            playlist: id,
            name: "Kept".into(),
        });
        library.until_playlists("renamed", &[("Kept", vec![ids[0]])]);

        // Told at once on the next run.
        library.stop();
        let mut library = Following::start(home.path(), &music);
        library.until_playlists("the next run", &[("Kept", vec![ids[0]])]);
        library.send(LibraryCommand::DeletePlaylist(id));
        library.until_playlists("deleted", &[]);
    }

    #[test]
    fn an_imported_playlist_is_told_made_only_when_it_was() {
        let (home, music) = music();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 4);
        let id = library.present()[0].id;
        let import = |ticket| LibraryCommand::ImportPlaylist {
            ticket,
            name: "Mix".into(),
            tracks: vec![id],
        };
        library.send(import(1));
        library.until_told("made", |library| library.imported == [(1, true)]);
        library.until_playlists("told", &[("Mix", vec![id])]);

        // The database takes no more playlists.
        rusqlite::Connection::open(home.path().join("library.sqlite3"))
            .and_then(|other| {
                other.execute_batch(
                    "CREATE TRIGGER full BEFORE INSERT ON playlists
                     BEGIN SELECT RAISE(ABORT, 'full'); END;",
                )
            })
            .unwrap();
        library.send(import(2));
        library.until_told("not made", |library| library.imported.contains(&(2, false)));
        assert_eq!(library.playlists.len(), 1);
    }

    #[test]
    fn the_library_follows_files_added_renamed_changed_and_deleted_while_it_runs() {
        let (home, music) = music();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 4);
        assert!(library
            .present()
            .iter()
            .all(|track| track.metadata_state == MetadataState::Ready
                && track.sample_rate == Some(44_100)
                && track.duration_ms == Some(100)));
        assert_eq!(
            library.folders,
            [Folder {
                id: library.folders[0].id,
                path: music.clone(),
                available: true
            }]
        );

        // Added.
        write_wav(&music.join("first").join("3.wav"), 48_000, 4_800);
        library.until("the added file", |library| {
            library
                .named("3.wav")
                .is_some_and(|track| track.sample_rate == Some(48_000))
        });
        assert_eq!(library.present().len(), 5);

        // Renamed, and moved to another folder: the same track.
        let id = library.named("3.wav").unwrap().id;
        fs::rename(
            music.join("first").join("3.wav"),
            music.join("second").join("three.wav"),
        )
        .unwrap();
        library.until("the renamed file", |library| {
            library.named("three.wav").is_some()
        });
        let renamed = library.named("three.wav").unwrap();
        assert_eq!(renamed.id, id);
        assert!(renamed.present);
        assert_eq!(renamed.path, music.join("second").join("three.wav"));
        assert_eq!(library.present().len(), 5);

        // Changed: read again.
        write_wav(&music.join("second").join("three.wav"), 96_000, 19_200);
        library.until("the changed file", |library| {
            library.tracks[&id].sample_rate == Some(96_000)
        });
        assert_eq!(library.tracks[&id].duration_ms, Some(200));

        // Deleted: absent, and kept.
        fs::remove_file(music.join("second").join("three.wav")).unwrap();
        library.until("the deleted file", |library| !library.tracks[&id].present);
        assert_eq!(library.present().len(), 4);

        // A whole folder renamed: its tracks keep their ids.
        let before: Vec<i64> = library
            .present()
            .iter()
            .filter(|track| track.path.starts_with(music.join("first")))
            .map(|track| track.id)
            .collect();
        fs::rename(music.join("first"), music.join("renamed")).unwrap();
        library.until("the renamed folder", |library| {
            library
                .present()
                .iter()
                .filter(|track| track.path.starts_with(music.join("renamed")))
                .count()
                == 2
        });
        let after: Vec<i64> = library
            .present()
            .iter()
            .filter(|track| track.path.starts_with(music.join("renamed")))
            .map(|track| track.id)
            .collect();
        assert_eq!(after, before);
        assert_eq!(library.present().len(), 4);
        library.stop();
    }

    #[test]
    fn what_changed_while_the_app_was_closed_is_reconciled_at_launch() {
        let (home, music) = music();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 4);
        let moved = library
            .present()
            .iter()
            .find(|track| track.path == music.join("first").join("1.wav"))
            .map(|track| track.id)
            .unwrap();
        let deleted = library
            .present()
            .iter()
            .find(|track| track.path == music.join("first").join("2.wav"))
            .map(|track| track.id)
            .unwrap();
        library.stop();

        fs::rename(
            music.join("first").join("1.wav"),
            music.join("second").join("moved.wav"),
        )
        .unwrap();
        fs::remove_file(music.join("first").join("2.wav")).unwrap();
        write_wav(&music.join("new.wav"), 44_100, 441);

        let mut library = Following::start(home.path(), &music);
        // What the last run knew is there at once...
        let first = library.events.recv_timeout(PATIENCE).unwrap();
        let LibraryEvent::Loaded(cached) = first else {
            panic!("the cached library comes first: {first:?}");
        };
        assert_eq!(cached.iter().filter(|track| track.present).count(), 4);
        library.tracks = cached.into_iter().map(|track| (track.id, track)).collect();
        // ...and then what happened since.
        library.until("the launch scan", |library| {
            library
                .named("new.wav")
                .is_some_and(|track| track.metadata_state == MetadataState::Ready)
        });

        assert_eq!(
            library.tracks[&moved].path,
            music.join("second").join("moved.wav")
        );
        assert!(library.tracks[&moved].present);
        assert!(!library.tracks[&deleted].present);
        assert_eq!(library.present().len(), 4);
        assert_eq!(library.tracks.len(), 5);
        library.stop();
    }

    #[test]
    fn folders_are_added_and_removed_while_it_runs() {
        let (home, music) = music();
        let other = home.path().join("other");
        fs::create_dir(&other).unwrap();
        write_wav(&other.join("elsewhere.wav"), 44_100, 441);
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 4);

        library.send(LibraryCommand::AddFolder(other.clone()));
        library.until("the added folder", |library| {
            library
                .named("elsewhere.wav")
                .is_some_and(|track| track.metadata_state == MetadataState::Ready)
        });
        assert_eq!(library.folders.len(), 2);
        let id = library.named("elsewhere.wav").unwrap().id;

        // The new folder is followed as the first is.
        write_wav(&other.join("later.wav"), 44_100, 441);
        library.until("a file in the added folder", |library| {
            library.named("later.wav").is_some()
        });

        let folder = library
            .folders
            .iter()
            .find(|folder| folder.path == other)
            .map(|folder| folder.id)
            .unwrap();
        library.send(LibraryCommand::RemoveFolder(folder));
        library.until("the removed folder", |library| library.present().len() == 4);
        assert_eq!(library.folders.len(), 1);
        assert!(!library.tracks[&id].present);

        // Added again, its tracks are the tracks they were.
        library.send(LibraryCommand::AddFolder(other.clone()));
        library.until("the folder added again", |library| {
            library.present().len() == 6
        });
        assert_eq!(library.named("elsewhere.wav").unwrap().id, id);
        library.stop();

        // Both folders are the library's at the next launch.
        let mut library = Following::start(home.path(), &music);
        library.until("the next launch", |library| library.folders.len() == 2);
        assert_eq!(library.present().len(), 6);
        library.stop();
    }

    #[test]
    fn a_folder_that_goes_away_takes_its_tracks_absent_until_it_is_back() {
        let (home, music) = music();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 4);
        let ids: Vec<i64> = library.present().iter().map(|track| track.id).collect();

        // As an unplugged drive: the whole folder is not there.
        let parked = home.path().join("unplugged");
        fs::rename(&music, &parked).unwrap();
        library.until("the lost folder", |library| {
            library.present().is_empty() && !library.folders[0].available
        });
        assert_eq!(library.tracks.len(), 4);

        fs::rename(&parked, &music).unwrap();
        library.until("the folder back", |library| {
            library.present().len() == 4 && library.folders[0].available
        });
        let back: Vec<i64> = library.present().iter().map(|track| track.id).collect();
        assert_eq!(back, ids);
        library.stop();
    }

    #[test]
    fn a_burst_of_new_files_is_taken_in_a_few_scans_not_one_each() {
        let (home, music) = music();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| library.present().len() == 4);
        let changes_before = library.changes;

        for album in 0..20 {
            let folder = music.join(format!("burst {album}"));
            fs::create_dir(&folder).unwrap();
            for track in 0..25 {
                write_wav(&folder.join(format!("{track}.wav")), 44_100, 44);
            }
        }
        library.until("the burst", |library| {
            library.present().len() == 504
                && library
                    .present()
                    .iter()
                    .all(|track| track.metadata_state == MetadataState::Ready)
        });

        let scans = library.changes - changes_before;
        assert!(scans <= 10, "500 files took {scans} scans");
        library.stop();
    }

    /// One song as three files of `music`: tagged alike, of other lengths
    /// of file, with an ISRC that tells them one recording.
    fn copies(music: &Path) -> [PathBuf; 3] {
        use lofty::config::WriteOptions;
        use lofty::tag::{ItemKey, Tag, TagExt, TagType};

        let paths = ["first/song.wav", "second/song.wav", "second/again.wav"].map(|at| music.join(at));
        for (path, rate) in paths.iter().zip([96_000, 48_000, 44_100]) {
            write_wav(path, rate, rate);
            let mut tag = Tag::new(TagType::Id3v2);
            tag.insert_text(ItemKey::TrackTitle, "Song".to_owned());
            tag.insert_text(ItemKey::TrackArtist, "Artist".to_owned());
            tag.insert_text(ItemKey::Isrc, "USRC17607839".to_owned());
            tag.save_to_path(path, WriteOptions::default()).unwrap();
        }
        paths
    }

    #[test]
    fn lyrics_that_are_looked_up_go_beside_the_song_or_else_in_the_database() {
        let (home, music) = music();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| all_read(library, 4));
        let (song, blank) = (music.join("first/1.wav"), music.join("first/2.wav"));
        let id = |library: &Following, path: &Path| {
            library.tracks.values().find(|track| track.path == path).unwrap().id
        };
        let (song_id, blank_id) = (id(&library, &song), id(&library, &blank));
        let mut track = library.tracks[&song_id].clone();
        track.artist = Some("Someone".to_owned());
        track.duration_ms = Some(180_000);
        let question = lrclib::Question::of(&track).unwrap();
        let lookup = |found| Lookup::new(question.clone(), found, 5_000);
        let words = || Found::Words("[00:01.00]Hello\n".to_owned());
        let kept = |library: &mut Following, track: i64| {
            library.lookup = None;
            library.send(LibraryCommand::FindLyricsLookup(track));
            library.until_told("the lookup", |library| library.lookup.is_some());
            library.lookup.take().unwrap()
        };
        let keep = |library: &Following, track: i64, found| {
            library.send(LibraryCommand::KeepLyricsLookup {
                track,
                lookup: lookup(found),
            });
        };

        // Nothing is known, then that there is nothing.
        assert_eq!(kept(&mut library, song_id), None);
        for found in [Found::Nothing, Found::Instrumental] {
            keep(&library, song_id, found.clone());
            assert_eq!(kept(&mut library, song_id), Some(lookup(found)));
        }

        // Words go beside the song, and are found there from then on.
        keep(&library, song_id, words());
        assert_eq!(kept(&mut library, song_id).unwrap().found, words());
        let beside = song.with_extension("lrc");
        assert_eq!(fs::read_to_string(&beside).unwrap(), "[00:01.00]Hello\n");
        assert_eq!(lrclib_rows_with_words(home.path()), 0);

        // Where a file is in the way it stays, and the words are kept.
        let in_the_way = blank.with_extension("lrc");
        fs::write(&in_the_way, "").unwrap();
        keep(&library, blank_id, words());
        assert_eq!(kept(&mut library, blank_id), Some(lookup(words())));
        assert_eq!(fs::read_to_string(&in_the_way).unwrap(), "");
        // A track the library does not know keeps nothing, and fails
        // nothing.
        keep(&library, 999, words());
        assert_eq!(kept(&mut library, 999), None);

        // Still so at the next launch.
        library.stop();
        let mut library = Following::start(home.path(), &music);
        assert_eq!(kept(&mut library, blank_id), Some(lookup(words())));
        library.stop();
    }

    fn lrclib_rows_with_words(home: &Path) -> i64 {
        rusqlite::Connection::open(home.join("library.sqlite3"))
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM lyrics_lookups WHERE words IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn lyrics_for_a_song_in_a_read_only_folder_are_kept_in_the_database() {
        use std::os::unix::fs::PermissionsExt;

        let (home, music) = music();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| all_read(library, 4));
        let folder = music.join("first");
        let of_it = library.tracks.values().find(|track| track.path.starts_with(&folder));
        let mut track = of_it.unwrap().clone();
        track.artist = Some("Someone".to_owned());
        track.duration_ms = Some(180_000);
        let words = Found::Words("Hello\n".to_owned());
        let lookup = Lookup::new(lrclib::Question::of(&track).unwrap(), words, 5_000);

        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
        library.send(LibraryCommand::KeepLyricsLookup {
            track: track.id,
            lookup: lookup.clone(),
        });
        library.send(LibraryCommand::FindLyricsLookup(track.id));
        library.until_told("the lookup", |library| library.lookup.is_some());
        let beside = track.path.with_extension("lrc").exists();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!beside);
        assert_eq!(library.lookup.take().unwrap(), Some(lookup));
        library.stop();
    }

    fn all_read(library: &Following, files: usize) -> bool {
        let present = library.present();
        present.len() == files
            && present
                .iter()
                .all(|track| track.metadata_state == MetadataState::Ready)
    }

    fn found(library: &mut Following) -> crate::library::Duplicates {
        library.duplicates = None;
        library.send(LibraryCommand::FindDuplicates);
        library.until_told("the duplicates", |library| library.duplicates.is_some());
        library.duplicates.take().unwrap()
    }

    fn merge(library: &mut Following, merges: Vec<Merge>) -> Merged {
        library.merged = None;
        library.send(LibraryCommand::MergeDuplicates(merges));
        library.until_told("the merge", |library| library.merged.is_some());
        library.merged.take().unwrap()
    }

    #[test]
    fn who_waits_for_the_library_is_told_whether_anything_was_new_or_not() {
        let (home, music) = music();
        let mut library = Following::start(home.path(), &music);
        // Asked as it is being read, it is told once all of it is.
        library.send(LibraryCommand::Settle { ticket: 1, rescans: false });
        library.until_told("the first answer", |library| library.settled == Some(1));
        assert!(all_read(&library, 4));
        // Nothing is new, and yet it is told; and what is new is told first.
        library.send(LibraryCommand::Settle { ticket: 2, rescans: true });
        library.until_told("the second answer", |library| library.settled == Some(2));
        copies(&music);
        library.send(LibraryCommand::Settle { ticket: 3, rescans: true });
        library.until_told("the third answer", |library| library.settled == Some(3));
        assert!(all_read(&library, 7));

        // It is answered though the listens cannot be read.
        let database = rusqlite::Connection::open(home.path().join("library.sqlite3")).unwrap();
        database.execute_batch("DROP TABLE listens").unwrap();
        library.send(LibraryCommand::Settle { ticket: 4, rescans: false });
        let deadline = Instant::now() + PATIENCE;
        let mut failed = false;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match library.events.recv_timeout(left).expect("the fourth answer") {
                LibraryEvent::Failed(_) => failed = true,
                LibraryEvent::Settled { ticket: 4, listens } => break assert!(failed && listens.is_empty()),
                _ => {}
            }
        }
    }

    #[test]
    fn duplicates_follow_the_disk_and_a_dismissed_group_survives_rescans_and_a_restart() {
        use crate::library::MatchLevel;

        let (home, music) = music();
        let [best, second, third] = copies(&music);
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| all_read(library, 7));
        let id = |library: &Following, path: &Path| {
            library.tracks.values().find(|track| track.path == path).unwrap().id
        };
        let ids = [&best, &second, &third].map(|path| id(&library, path));

        // One group, the file of the highest rate first; the four files
        // that came with the folder are one song each.
        let told = found(&mut library);
        assert_eq!(told.sure.len(), 1);
        assert_eq!(told.sure[0].level, MatchLevel::Exact);
        assert_eq!(told.sure[0].tracks, ids);
        assert_eq!((told.files, told.unread, told.dismissed), (7, 0, 0));

        // A copy that goes from the disk goes from the group, and comes
        // back to it with its file.
        let aside = home.path().join("aside.wav");
        fs::rename(&third, &aside).unwrap();
        library.until("a copy gone", |library| all_read(library, 6));
        assert_eq!(found(&mut library).sure[0].tracks, ids[..2]);

        // The two that are left are said not to be duplicates.
        library.send(LibraryCommand::DismissDuplicates(ids[..2].to_vec()));
        library.duplicates = None;
        library.until_told("the dismissal", |library| library.duplicates.is_some());
        let told = library.duplicates.take().unwrap();
        assert!(told.sure.is_empty() && told.possible.is_empty());
        assert_eq!(told.dismissed, 1);

        // Still so after everything is scanned again, and after a restart.
        library.send(LibraryCommand::Rescan);
        assert_eq!(found(&mut library).dismissed, 1);
        library.stop();
        let mut library = Following::start(home.path(), &music);
        library.until("the second run", |library| all_read(library, 6));
        let told = found(&mut library);
        assert!(told.sure.is_empty());
        assert_eq!(told.dismissed, 1);

        // A copy that was not there to be judged brings the group back.
        fs::rename(&aside, &third).unwrap();
        library.until("the copy back", |library| all_read(library, 7));
        let told = found(&mut library);
        assert_eq!(told.sure.len(), 1);
        assert_eq!(told.sure[0].tracks.len(), 3);
        assert_eq!(told.dismissed, 0);

        // And all of it comes back when the dismissals are forgotten.
        library.send(LibraryCommand::DismissDuplicates(told.sure[0].tracks.clone()));
        library.duplicates = None;
        library.until_told("the dismissal", |library| library.duplicates.is_some());
        assert_eq!(library.duplicates.take().unwrap().dismissed, 1);
        library.send(LibraryCommand::RestoreDismissedDuplicates);
        library.until_told("the restoring", |library| library.duplicates.is_some());
        assert_eq!(library.duplicates.take().unwrap().sure.len(), 1);
        library.stop();
    }

    #[test]
    fn what_another_player_asks_for_is_held_when_a_sure_copy_of_it_is_on_the_disk() {
        use lofty::config::WriteOptions;
        use lofty::tag::{ItemKey, Tag, TagExt, TagType};

        use crate::library::TrackIdentity;

        // Two files of "Song" from "Album", a second long and told one
        // recording by their ISRC, and one of it from a compilation.
        let (home, music) = music();
        let paths = ["first/song.wav", "second/song.wav", "second/hit.wav"].map(|at| music.join(at));
        for (path, album) in paths.iter().zip(["Album", "Album", "Greatest Hits"]) {
            write_wav(path, 44_100, 44_100);
            let mut tag = Tag::new(TagType::Id3v2);
            tag.insert_text(ItemKey::TrackTitle, "Song".to_owned());
            tag.insert_text(ItemKey::TrackArtist, "Artist".to_owned());
            tag.insert_text(ItemKey::AlbumTitle, album.to_owned());
            if album == "Album" {
                tag.insert_text(ItemKey::Isrc, "USRC17607839".to_owned());
            }
            tag.save_to_path(path, WriteOptions::default()).unwrap();
        }
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| all_read(library, 7));
        let id = |library: &Following, path: &Path| {
            library.tracks.values().find(|track| track.path == path).unwrap().id
        };
        let [first, second, compiled] = [&paths[0], &paths[1], &paths[2]].map(|path| id(&library, path));
        assert_eq!(library.tracks[&first].duration_ms, Some(1_000));
        let mut ticket = 0;
        let mut held = |library: &mut Following, songs: Vec<TrackIdentity>| {
            ticket += 1;
            library.held = None;
            library.send(LibraryCommand::FindHeld { ticket, songs });
            library.until_told("what it holds", |library| library.held.is_some());
            let (told, tracks) = library.held.take().unwrap();
            assert_eq!(told, ticket);
            tracks
        };
        let song = |album: &str, duration_ms, isrc: Option<&str>| TrackIdentity {
            isrc: isrc.map(str::to_owned),
            recording_id: None,
            title: "song".to_owned(),
            artist: Some("ARTIST".to_owned()),
            album: Some(album.to_owned()),
            duration_ms,
        };

        // One answer for each song, in their order: of two sure copies
        // the one known longest, the compilation's only for itself, and
        // nothing that is not surely the song or far from as long.
        let lower = first.min(second);
        let asked = vec![
            song("Album", Some(3_500), None),
            song("Greatest Hits", Some(1_000), None),
            song("Album", Some(4_500), None),
            song("Album", Some(4_500), Some("USRC17607839")),
            song("Album", None, None),
            song("Album", None, Some("US-RC1-76-07839")),
            song("Another Album", Some(1_000), None),
            song("Another Album", Some(1_000), Some("USRC17607839")),
            TrackIdentity {
                title: "Unheard".to_owned(),
                ..song("Album", Some(1_000), None)
            },
        ];
        assert_eq!(
            held(&mut library, asked),
            [
                Some(lower),
                Some(compiled),
                None,
                None,
                None,
                Some(lower),
                None,
                Some(lower),
                None
            ]
        );
        assert_eq!(held(&mut library, Vec::new()), []);

        // A file that went since it was scanned is not held, whether
        // the library has seen it go or not: the next surest is.
        let gone = if lower == first { &paths[0] } else { &paths[1] };
        fs::remove_file(gone).unwrap();
        let asked = vec![song("Album", Some(1_000), None)];
        assert_eq!(held(&mut library, asked.clone()), [Some(first.max(second))]);
        // And the index follows the library: gone absent, it is not
        // looked at; none of the two left, there is none.
        library.until("the copy gone", |library| all_read(library, 6));
        assert_eq!(held(&mut library, asked.clone()), [Some(first.max(second))]);
        fs::remove_file(if lower == first { &paths[1] } else { &paths[0] }).unwrap();
        assert_eq!(held(&mut library, asked), [None]);
        library.stop();
    }

    #[cfg(unix)]
    #[test]
    fn a_file_under_two_folders_is_no_duplicate_of_itself_and_is_never_removed_for_one() {
        use crate::library::{Refusal, Seen};

        let (home, music) = music();
        let [best, second, third] = copies(&music);
        // A second folder, which becomes a link to the first once the
        // library has it: every file is there under two paths.
        let linked = home.path().join("linked");
        fs::create_dir(&linked).unwrap();
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| all_read(library, 7));
        library.send(LibraryCommand::AddFolder(linked.clone()));
        library.until_told("the second folder", |library| library.folders.len() == 2);
        fs::remove_dir(&linked).unwrap();
        std::os::unix::fs::symlink(&music, &linked).unwrap();
        library.send(LibraryCommand::Rescan);
        library.until("the files under both", |library| all_read(library, 14));
        let track = |library: &Following, path: &Path| {
            library.tracks.values().find(|track| track.path == path).unwrap().clone()
        };
        let (real, twin) = (
            track(&library, &best),
            track(&library, &linked.join("first/song.wav")),
        );
        assert_eq!(real.file_identity, twin.file_identity);
        assert!(real.file_identity.is_some());

        // The song has three files, not six, and no file is a copy of
        // itself: not the tagged ones, nor the four that match nothing.
        let told = found(&mut library);
        assert_eq!(told.sure.len(), 1);
        assert_eq!(told.sure[0].tracks.len(), 3);
        let files: std::collections::HashSet<Option<String>> = told.sure[0]
            .tracks
            .iter()
            .map(|id| library.tracks[id].file_identity.clone())
            .collect();
        assert_eq!(files.len(), 3);
        assert!(told.possible.is_empty());

        // Asked all the same to keep one path and remove the other,
        // either way round: refused, and the file reads under both.
        for (keep, remove) in [(&real, &twin), (&twin, &real)] {
            let asked = vec![Merge {
                keep: Seen::of(keep),
                remove: vec![Seen::of(remove)],
            }];
            let merged = merge(&mut library, asked);
            assert_eq!(merged.removals, []);
            assert_eq!(merged.refused, [(remove.id, Refusal::SameFile)]);
            // Nor would its file go, had the library let it through.
            let file = |track: &Track| (track.path.clone(), track.size, track.modified_ns);
            let removal = Removal {
                track: remove.id,
                into: keep.id,
                file: file(remove),
                kept_file: file(keep),
            };
            assert_eq!(removal.stale(), Some(Refusal::SameFile));
        }
        assert_eq!(fs::read(&real.path).unwrap(), fs::read(&twin.path).unwrap());
        // A true copy of it still goes.
        let lesser = track(&library, &second);
        let asked = vec![Merge {
            keep: Seen::of(&real),
            remove: vec![Seen::of(&lesser)],
        }];
        let merged = merge(&mut library, asked);
        assert_eq!(merged.refused, []);
        assert_eq!(merged.removals.len(), 1);
        assert_eq!(merged.removals[0].stale(), None);
        assert!(third.is_file());
        library.stop();
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_folder_taken_up_by_the_folder_it_leads_into_keeps_its_tracks() {
        use crate::library::listens::{Listen, ListenEnd, Moment};

        // A library of one folder, which is a link to an album of the
        // music: its tracks are known under the link's path.
        let (home, music) = music();
        let linked = home.path().join("linked");
        std::os::unix::fs::symlink(music.join("first"), &linked).unwrap();
        let mut library = Following::start(home.path(), &linked);
        library.until("the first scan", |library| all_read(library, 2));
        let before = library
            .tracks
            .values()
            .find(|track| track.path == linked.join("1.wav"))
            .unwrap()
            .clone();
        // One of them was played, and is in a playlist.
        library.send(LibraryCommand::RecordListen(Listen {
            track_id: before.id,
            started: Moment {
                utc_ms: 1_000,
                offset_min: 0,
            },
            heard_ms: 1_000,
            counted: true,
            end: Some(ListenEnd::Finished),
        }));
        library.send(LibraryCommand::CreatePlaylist {
            name: "Kept".to_owned(),
            tracks: vec![before.id],
        });
        library.until_playlists("the playlist", &[("Kept", vec![before.id])]);

        // The music itself is added: it holds where the link leads, and
        // takes the linked folder up.
        library.send(LibraryCommand::AddFolder(music.clone()));
        library.until("the music added", |library| {
            library.folders.len() == 1 && library.folders[0].path == music && all_read(library, 4)
        });

        // Each file is the track it was, where it really is: once, with
        // what was its.
        let after = &library.tracks[&before.id];
        assert!(after.present);
        assert_eq!(after.path, music.join("first/1.wav"));
        assert_eq!(after.play_count, 1);
        assert_eq!(after.file_identity, before.file_identity);
        let of_the_file = |track: &&Track| track.file_identity == before.file_identity;
        assert_eq!(library.present().into_iter().filter(of_the_file).count(), 1);
        assert!(library.present().iter().all(|track| track.path.starts_with(&music)));
        assert_eq!(library.tracks.len(), 4);
        assert_eq!(library.playlists[0].tracks, [before.id]);

        // And so it is found by the next run.
        library.stop();
        let mut library = Following::start(home.path(), &music);
        library.until("the second run", |library| all_read(library, 4));
        let kept = &library.tracks[&before.id];
        assert_eq!((kept.present, kept.play_count), (true, 1));
        assert_eq!(kept.path, music.join("first/1.wav"));
        assert_eq!(library.tracks.len(), 4);
        library.stop();
    }

    #[test]
    fn a_merge_carries_playlists_and_listens_over_and_spares_files_that_changed() {
        use crate::library::listens::{Listen, ListenEnd, Moment};
        use crate::library::{Opinion, Rating, Refusal, Seen};

        let (home, music) = music();
        let [best, second, third] = copies(&music);
        let mut library = Following::start(home.path(), &music);
        library.until("the first scan", |library| all_read(library, 7));
        let track = |library: &Following, path: &Path| {
            library.tracks.values().find(|track| track.path == path).unwrap().clone()
        };
        let (keep, lesser, least) = (
            track(&library, &best),
            track(&library, &second),
            track(&library, &third),
        );
        let other = library.named("1.wav").unwrap().id;

        library.send(LibraryCommand::CreatePlaylist {
            name: "Both".to_owned(),
            tracks: vec![lesser.id, other, keep.id],
        });
        library.send(LibraryCommand::CreatePlaylist {
            name: "Lesser".to_owned(),
            tracks: vec![other, least.id, lesser.id],
        });
        let heard = |track_id: i64, at: i64| {
            LibraryCommand::RecordListen(Listen {
                track_id,
                started: Moment {
                    utc_ms: at,
                    offset_min: 0,
                },
                heard_ms: 1_000,
                counted: true,
                end: Some(ListenEnd::Finished),
            })
        };
        library.send(heard(keep.id, 1_000));
        library.send(heard(lesser.id, 2_000));
        library.send(heard(lesser.id, 3_000));
        library.send(heard(least.id, 4_000));

        let liked = Opinion {
            favourite: lesser.opinion.favourite.changed(true, 1_000).unwrap(),
            ..Opinion::default()
        };
        let starred = Opinion {
            rating: least.opinion.rating.changed(Rating::of(5), 1_000).unwrap(),
            ..Opinion::default()
        };
        library.send(LibraryCommand::KeepOpinions(vec![(lesser.id, liked), (least.id, starred)]));

        // The least copy is written to after it was scanned and chosen:
        // it is not what the user saw, and stays. So would the others if
        // the copy to keep had changed.
        let asked = vec![Merge {
            keep: Seen::of(&keep),
            remove: vec![Seen::of(&lesser), Seen::of(&least), Seen::of(&keep)],
        }];
        write_wav(&third, 44_100, 22_050);
        let merged = merge(&mut library, asked);
        let removed: Vec<i64> = merged.removals.iter().map(|removal| removal.track).collect();
        assert_eq!(removed, [lesser.id]);
        assert_eq!(merged.removals[0].into, keep.id);
        assert_eq!(merged.removals[0].file.0, second);
        assert_eq!(merged.removals[0].stale(), None);
        assert!(merged.refused.contains(&(keep.id, Refusal::Kept)));
        let least_refused = merged.refused.iter().find(|(id, _)| *id == least.id).unwrap().1;
        assert_eq!(least_refused, Refusal::Changed);
        assert_eq!(merged.failed, None);
        // The copy that stays is what the other was, and the app was told;
        // one that was refused gives nothing.
        let opinion = library.tracks[&keep.id].opinion;
        assert_eq!(opinion.favourite, liked.favourite);
        assert_eq!(opinion.rating.value, None);
        // Its plays are the kept copy's.
        assert_eq!(merged.plays, [(keep.id, 3), (lesser.id, 0)]);

        // The playlists have the copy that stays where the other was,
        // once; nothing of the file is touched by the library.
        library.until_playlists(
            "the playlists merged",
            &[
                ("Both", vec![other, keep.id]),
                ("Lesser", vec![other, least.id, keep.id]),
            ],
        );
        assert!(second.is_file() && best.is_file());

        // A listen of the removed copy that was under way is the kept
        // copy's too, and the stats count them all as its.
        library.send(heard(lesser.id, 5_000));
        library.send(LibraryCommand::Stats(Period::AllTime));
        let deadline = Instant::now() + PATIENCE;
        let report = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match library.events.recv_timeout(left).expect("the stats") {
                LibraryEvent::Stats(report) => break report,
                LibraryEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        };
        let plays = |id: i64| {
            report
                .top_tracks
                .iter()
                .find(|entry| entry.track_id == Some(id))
                .map(|entry| entry.plays)
        };
        assert_eq!(plays(keep.id), Some(4));
        assert_eq!(plays(lesser.id), None);

        // The file removed, as the app does once the merge is told: the
        // track goes absent and what is left is no group of three.
        fs::remove_file(&second).unwrap();
        library.until("the copy gone", |library| library.present().len() == 6);

        // After a restart the plays and the history are as they were.
        library.stop();
        let mut library = Following::start(home.path(), &music);
        library.until("the second run", |library| library.present().len() == 6);
        assert_eq!(library.tracks[&keep.id].play_count, 4);
        assert_eq!(library.tracks[&lesser.id].play_count, 0);
        library.stop();
    }
}
