//! The seek bar drawn as the shape of the track's sound, for the user who
//! asks for it (Settings > Appearance; a line otherwise): whether it is
//! asked for, kept beside the other settings, and the shapes themselves,
//! which are the views' and not the model's, as the lists' covers are
//! ([`Waveforms`]).
//!
//! A shape is read of a whole file by one thread, one file at a time
//! ([`Reader`]), and kept as a file once it is ([`cache`]). Only the track
//! the bar shows is read: a track that follows it ends the read of the
//! one before, and what comes of a read is shown for the file it was
//! read of and no other.
//!
//! The bar of a guest that shows its room's track stays a line
//! ([`source`]): that file is still arriving, and half of one is not
//! drawn as a whole.

mod cache;

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use nsh_core::prelude::*;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use super::Model;
use crate::audio::waveform::{self, Shape};
use crate::library::Track;

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-waveform-v1";
/// How long the reader decodes before it rests, and it rests as long: at
/// most half of one core is its, whatever else wants one.
const WORK_SLICE: Duration = Duration::from_millis(8);

/// Whether the user had the seek bar drawn as a waveform last: not,
/// unless they chose so.
pub(super) fn saved() -> bool {
    match load_from(&choice_path()) {
        Ok(shown) => shown.unwrap_or(false),
        Err(error) => {
            eprintln!("Waveform setting restore failed: {error}");
            false
        }
    }
}

/// Keeps `shown` for the next launch.
pub(super) fn save(shown: bool) {
    if let Err(error) = save_to(&choice_path(), shown) {
        eprintln!("Waveform setting save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/waveform-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<bool>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<bool> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown waveform setting header".into());
    }
    let mut shown = false;
    for line in lines {
        if let Some(("shown", value)) = line.split_once('=') {
            shown = match value {
                "0" => false,
                "1" => true,
                _ => return Err("unknown waveform setting".into()),
            };
        }
    }
    Ok(shown)
}

fn text(shown: bool) -> String {
    format!("{HEADER}\nshown={}\n", u8::from(shown))
}

fn save_to(path: &Path, shown: bool) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text(shown))?;
    Ok(())
}

/// The file a shape is of: where it is, and what tells it has not been
/// written again since (as the library knows it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Source {
    path: PathBuf,
    size: u64,
    modified_ns: i64,
}

impl Source {
    fn of(track: &Track) -> Self {
        Self {
            path: track.path.clone(),
            size: track.size,
            modified_ns: track.modified_ns,
        }
    }
}

/// The file whose shape the seek bar draws: the current track's, when the
/// user asked for waveforms and the bar shows a track of their own. None
/// while it shows what plays in a room this player is a guest of.
pub(super) fn source(model: &Model) -> Option<Source> {
    if !model.waveform || super::room::showing(model).is_some() {
        return None;
    }
    model.current_track().map(Source::of)
}

/// What came of reading a file's shape.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Ready(Rc<Shape>),
    /// It has none that can be drawn: its bar stays a line.
    Missing,
}

/// What a change of the file the bar shows asks of the reader.
#[derive(Debug, PartialEq, Eq)]
enum Ask {
    /// Nothing: its shape is here, or is being read.
    Nothing,
    Read(Source),
    /// No shape is wanted: what is being read is not, any more.
    Stop,
}

/// The one shape that is here or awaited: the bar shows one track.
#[derive(Default)]
struct Shown {
    /// The file the bar shows.
    wanted: Option<Source>,
    /// What came of reading it, once something has.
    outcome: Option<Outcome>,
}

impl Shown {
    /// Takes note that the bar shows `source` now. The shape of the file
    /// it showed before is let go at once.
    fn want(&mut self, source: Option<&Source>) -> Ask {
        if self.wanted.as_ref() == source {
            return Ask::Nothing;
        }
        self.wanted = source.cloned();
        self.outcome = None;
        source.map_or(Ask::Stop, |source| Ask::Read(source.clone()))
    }

    /// A read of `source` ended with `shape` (none: it has none). True
    /// when that is the file the bar still shows; of any other it is
    /// forgotten.
    fn finish(&mut self, source: &Source, shape: Option<Shape>) -> bool {
        if self.wanted.as_ref() != Some(source) {
            return false;
        }
        self.outcome = Some(shape.map_or(Outcome::Missing, |shape| Outcome::Ready(Rc::new(shape))));
        true
    }

    /// The shape of `source`, when it is the one here.
    fn shape(&self, source: &Source) -> Option<Rc<Shape>> {
        match (&self.wanted, &self.outcome) {
            (Some(wanted), Some(Outcome::Ready(shape))) if wanted == source => Some(shape.clone()),
            _ => None,
        }
    }
}

/// The shape the seek bar draws, and the reads that bring it.
#[derive(Clone, Copy)]
pub(super) struct Waveforms {
    shown: Stored<Shown>,
    /// Counts the reads that ended: what draws a shape reads it again.
    read: Signal<u64>,
    /// Started with the first shape asked for: none for a user who never
    /// asks for waveforms.
    reader: Stored<Option<Reader>>,
    /// Where the reader tells what it read.
    told: Stored<UnboundedSender<(Source, Option<Shape>)>>,
}

impl Waveforms {
    /// Made once, by the store: what it hears of the reader ends with the
    /// owner that makes it.
    pub(super) fn new() -> Self {
        let (told, mut reports) = unbounded_channel::<(Source, Option<Shape>)>();
        let waveforms = Self {
            shown: stored(Shown::default()),
            read: signal(0),
            reader: stored(None),
            told: stored(told),
        };
        spawn(async move {
            while let Some((source, shape)) = reports.recv().await {
                if waveforms.shown.with(|shown| shown.finish(&source, shape)) {
                    waveforms.read.update(|count| *count += 1);
                }
            }
        });
        waveforms
    }

    /// The shape of `source` as it comes: none until it is read, none for
    /// a file that has none, and never that of a file `source` named
    /// before. Asks for it whenever `source` changes.
    pub(super) fn shape(self, source: Memo<Option<Source>>) -> Memo<Option<Rc<Shape>>> {
        effect(move || {
            let ask = source.with(|source| self.shown.with(|shown| shown.want(source.as_ref())));
            match ask {
                Ask::Nothing => {}
                Ask::Read(source) => self.ask(Some(source)),
                Ask::Stop => self.ask(None),
            }
        });
        computed(move || {
            self.read.get();
            source.with(|source| {
                let source = source.as_ref()?;
                self.shown.with(|shown| shown.shape(source))
            })
        })
    }

    /// Has the reader read `source` in place of what it reads (none:
    /// nothing).
    fn ask(self, source: Option<Source>) {
        self.reader.with(|reader| {
            if reader.is_none() && source.is_none() {
                return;
            }
            let told = self.told.with(|told| told.clone());
            reader
                .get_or_insert_with(|| {
                    Reader::spawn(cache::folder(), move |source, shape| {
                        told.send((source, shape)).is_ok()
                    })
                })
                .ask(source);
        });
    }
}

/// What the reader's thread is told: the file to read next, which takes
/// the place of one that waits, and the ticket of the last file asked
/// for, by which a read knows it is no longer wanted.
struct Desk {
    next: Mutex<Option<(u64, Source)>>,
    asked: Condvar,
    latest: AtomicU64,
}

/// The thread that reads shapes, one file at a time: from the cache when
/// it was read before, else by decoding all of it, slowly
/// ([`WORK_SLICE`]). It decodes with a decoder of its own and shares
/// nothing with the engine's thread, which plays on while it reads.
struct Reader {
    desk: Arc<Desk>,
}

impl Reader {
    /// Shapes are kept in `folder`. `emit` is called with each file read
    /// that is still the one wanted, and with what it has for a shape,
    /// until it tells there is nobody left to hear of one.
    fn spawn(
        folder: PathBuf,
        emit: impl Fn(Source, Option<Shape>) -> bool + Send + 'static,
    ) -> Self {
        let desk = Arc::new(Desk {
            next: Mutex::new(None),
            asked: Condvar::new(),
            latest: AtomicU64::new(0),
        });
        let shared = desk.clone();
        let run = move || {
            let mut kept = cache::count(&folder);
            loop {
                let (ticket, source) = {
                    let mut next = shared.next.lock().unwrap_or_else(PoisonError::into_inner);
                    loop {
                        if let Some(job) = next.take() {
                            break job;
                        }
                        next = shared
                            .asked
                            .wait(next)
                            .unwrap_or_else(PoisonError::into_inner);
                    }
                };
                let wanted = || shared.latest.load(Ordering::Acquire) == ticket;
                let Some(shape) = shape_of(&folder, &mut kept, &source, wanted) else {
                    continue;
                };
                if wanted() && !emit(source, shape) {
                    return;
                }
            }
        };
        if let Err(error) = std::thread::Builder::new()
            .name("waveform".to_owned())
            .spawn(run)
        {
            eprintln!("Waveform thread failed to start: {error}");
        }
        Self { desk }
    }

    /// Reads `source` next, in place of what is read or waits (none:
    /// reads nothing).
    fn ask(&self, source: Option<Source>) {
        let mut next = self
            .desk
            .next
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let ticket = self.desk.latest.fetch_add(1, Ordering::AcqRel) + 1;
        *next = source.map(|source| (ticket, source));
        self.desk.asked.notify_one();
    }
}

/// The shape of `source`: the one kept in `folder`, which `kept` shapes
/// were counted in, else read of its file and then kept. `Some(None)` for
/// a file that has none; `None` when `wanted` said, while it was read,
/// that it no longer is.
fn shape_of(
    folder: &Path,
    kept: &mut usize,
    source: &Source,
    wanted: impl Fn() -> bool,
) -> Option<Option<Shape>> {
    if let Some(shape) = cache::load(folder, source) {
        return Some(Some(shape));
    }
    let mut since = Instant::now();
    let read = waveform::read(&source.path, || {
        let worked = since.elapsed();
        if worked >= WORK_SLICE {
            std::thread::sleep(worked);
            since = Instant::now();
        }
        wanted()
    });
    match read {
        Ok(Some(shape)) => {
            if let Err(error) = cache::save(folder, source, &shape, kept) {
                eprintln!("Waveform cache write failed: {error}");
            }
            Some(Some(shape))
        }
        Ok(None) => None,
        Err(error) => {
            eprintln!("Waveform of {} failed: {error}", source.path.display());
            Some(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use tempfile::tempdir;

    use super::*;
    use crate::audio::waveform::BUCKETS;

    fn file(path: &str) -> Source {
        Source {
            path: PathBuf::from(path),
            size: 1,
            modified_ns: 1,
        }
    }

    fn flat(level: u16) -> Shape {
        Shape::of(vec![level; BUCKETS]).unwrap()
    }

    /// A mono 16-bit WAV at 8 kHz of `frames` frames at `level`.
    fn wav(frames: u32, level: i16) -> Vec<u8> {
        let (rate, size) = (8_000_u32, frames * 2);
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + size).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16_u32.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(rate.to_le_bytes());
        bytes.extend((rate * 2).to_le_bytes());
        bytes.extend(2_u16.to_le_bytes());
        bytes.extend(16_u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(size.to_le_bytes());
        for _ in 0..frames {
            bytes.extend(level.to_le_bytes());
        }
        bytes
    }

    /// A WAV of `frames` frames at `level` in `folder`, as the library
    /// would know it.
    fn sound(folder: &Path, name: &str, frames: u32, level: i16) -> Source {
        let path = folder.join(name);
        fs::write(&path, wav(frames, level)).unwrap();
        Source {
            size: fs::metadata(&path).unwrap().len(),
            path,
            modified_ns: 1,
        }
    }

    #[test]
    fn the_setting_round_trips_and_a_new_file_is_off() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/waveform.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        for shown in [true, false] {
            save_to(&path, shown).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(shown));
        }
    }

    #[test]
    fn unknown_lines_are_passed_over_and_unknown_values_are_not() {
        assert!(!parse(&format!("{HEADER}\n")).unwrap());
        assert!(parse(&format!("{HEADER}\nlater=thing\nshown=1\n")).unwrap());
        assert!(parse(&format!("{HEADER}\nshown=maybe\n")).is_err());
        assert!(parse("618player-waveform-v9\nshown=1\n").is_err());
    }

    /// A model of three tracks of the user's own.
    fn app() -> Model {
        let track = |id: i64| {
            let path = PathBuf::from(format!("/music/album/{id}.flac"));
            crate::library::test_track(id, path, Some("album"))
        };
        let mut app = Model::default();
        let _ = app.set_tracks((1..=3).map(track).collect());
        app
    }

    #[test]
    fn choosing_a_waveform_keeps_it_once_and_it_is_off_until_then() {
        use crate::app::{Effect, Message, update};

        let mut app = Model::default();
        assert!(!app.waveform);
        let effects = update(&mut app, Message::WaveformChosen(true));
        assert!(effects.contains(&Effect::SaveWaveform(true)));
        assert!(app.waveform);
        assert!(update(&mut app, Message::WaveformChosen(true)).is_empty());
        let effects = update(&mut app, Message::WaveformChosen(false));
        assert!(effects.contains(&Effect::SaveWaveform(false)));
    }

    #[test]
    fn the_bar_draws_the_current_tracks_shape_only_when_asked_to() {
        use crate::app::{Message, update};

        let mut app = app();
        let _ = update(&mut app, Message::PlayPausePressed);
        let first = app.current_track().map(Source::of);
        assert!(first.is_some());
        // Not asked for: nothing is read.
        assert_eq!(source(&app), None);

        let _ = update(&mut app, Message::WaveformChosen(true));
        assert_eq!(source(&app), first);
        // The next track's is another file's.
        let _ = update(&mut app, Message::NextPressed);
        let second = source(&app);
        assert!(second.is_some());
        assert_ne!(second, first);

        let _ = update(&mut app, Message::WaveformChosen(false));
        assert_eq!(source(&app), None);
        // With nothing in the queue there is nothing to draw.
        let mut empty = Model::default();
        let _ = update(&mut empty, Message::WaveformChosen(true));
        assert_eq!(source(&empty), None);
    }

    #[test]
    fn a_guests_bar_that_shows_its_rooms_track_stays_a_line() {
        use crate::app::room::Message as Room;
        use crate::app::{Message, update};
        use crate::audio::{Arriving, Timeline};
        use crate::platform::room::{Entered, Event, Heard, Programme, Song, Timing, test_invite};

        let linked = |heard| Message::Room(Room::Linked(Event { session: 1, heard }));
        let mut app = app();
        let _ = update(&mut app, Message::WaveformChosen(true));
        let _ = update(&mut app, Message::PlayPausePressed);
        assert!(source(&app).is_some());

        let folder = tempdir().unwrap();
        let arriving = Arriving::create(folder.path().join("1"), 1_000).unwrap();
        let told = Heard::Told(Programme {
            playing: Some(Song {
                title: "One".to_owned(),
                artist: "Someone".to_owned(),
                album: String::new(),
                year: None,
            }),
            people: Vec::new(),
        });
        let timed = Heard::Timed(Some(Timing {
            track: 1,
            timeline: Timeline {
                position: Duration::from_secs(30),
                at: Instant::now(),
                playing: true,
            },
        }));
        let _ = update(
            &mut app,
            Message::Room(Room::JoinPressed(test_invite().to_string())),
        );
        let _ = update(&mut app, linked(Heard::Joined(Ok(Entered::test("Studio")))));
        let _ = update(&mut app, linked(told));
        let _ = update(
            &mut app,
            linked(Heard::Offered {
                track: 1,
                source: arriving,
                next: false,
            }),
        );
        let _ = update(&mut app, linked(timed));
        // It hears the room: the file that plays is still arriving, and
        // the track of its own that the queue is at is not what shows.
        assert!(app.room.listening());
        assert!(crate::app::room::showing(&app).is_some());
        assert_eq!(source(&app), None);
    }

    #[test]
    fn a_shape_shows_for_the_file_it_was_read_of_and_no_other() {
        let (first, second) = (file("/music/first.flac"), file("/music/second.flac"));
        let mut shown = Shown::default();
        assert_eq!(shown.want(Some(&first)), Ask::Read(first.clone()));
        // Asked for again while it is read: once is enough.
        assert_eq!(shown.want(Some(&first)), Ask::Nothing);
        assert_eq!(shown.shape(&first), None);
        assert!(shown.finish(&first, Some(flat(7))));
        assert_eq!(shown.shape(&first).as_deref(), Some(&flat(7)));
        assert_eq!(shown.shape(&second), None);

        // The next track: the first one's shape is gone before the
        // second's is read, and a late word of the first changes nothing.
        assert_eq!(shown.want(Some(&second)), Ask::Read(second.clone()));
        assert_eq!(shown.shape(&first), None);
        assert_eq!(shown.shape(&second), None);
        assert!(!shown.finish(&first, Some(flat(7))));
        assert_eq!(shown.shape(&second), None);
        assert!(shown.finish(&second, Some(flat(9))));
        assert_eq!(shown.shape(&second).as_deref(), Some(&flat(9)));

        // Back to the first: read again (from the cache, by the reader).
        assert_eq!(shown.want(Some(&first)), Ask::Read(first.clone()));
        assert_eq!(shown.shape(&first), None);
    }

    #[test]
    fn a_file_written_again_is_another_file() {
        let old = file("/music/song.flac");
        let new = Source {
            modified_ns: 2,
            ..old.clone()
        };
        let mut shown = Shown::default();
        shown.want(Some(&old));
        shown.finish(&old, Some(flat(7)));
        assert_eq!(shown.want(Some(&new)), Ask::Read(new.clone()));
        assert_eq!(shown.shape(&new), None);
        assert_eq!(shown.shape(&old), None);
    }

    #[test]
    fn no_file_stops_the_read_and_a_file_without_a_shape_stays_a_line() {
        let first = file("/music/first.flac");
        let mut shown = Shown::default();
        assert_eq!(shown.want(None), Ask::Nothing);
        shown.want(Some(&first));
        assert_eq!(shown.want(None), Ask::Stop);
        assert!(!shown.finish(&first, Some(flat(7))));
        assert_eq!(shown.shape(&first), None);

        shown.want(Some(&first));
        assert!(shown.finish(&first, None));
        assert_eq!(shown.shape(&first), None);
        // Not read over and over: it is known to have none.
        assert_eq!(shown.want(Some(&first)), Ask::Nothing);
    }

    #[test]
    fn a_file_is_decoded_once_and_read_from_the_cache_after() {
        let directory = tempdir().unwrap();
        let folder = directory.path().join("waveforms");
        let song = sound(directory.path(), "song.wav", 8_000, i16::MAX / 2);

        let mut kept = 0;
        let read = shape_of(&folder, &mut kept, &song, || true)
            .unwrap()
            .unwrap();
        let half = i32::from(u16::MAX) / 2;
        assert!(
            read.levels()
                .iter()
                .all(|&level| (i32::from(level) - half).abs() < 8)
        );

        // The file is gone: what is read now is what was kept.
        fs::remove_file(&song.path).unwrap();
        assert_eq!(
            shape_of(&folder, &mut kept, &song, || true),
            Some(Some(read))
        );
        // Of the file as it was before it was written again, nothing is.
        let again = Source {
            modified_ns: 2,
            ..song
        };
        assert_eq!(shape_of(&folder, &mut kept, &again, || true), Some(None));
    }

    #[test]
    fn a_read_that_is_no_longer_wanted_keeps_nothing() {
        let directory = tempdir().unwrap();
        let folder = directory.path().join("waveforms");
        let song = sound(directory.path(), "song.wav", 8_000, 1_000);
        assert_eq!(shape_of(&folder, &mut 0, &song, || false), None);
        assert!(!folder.exists());
    }

    #[test]
    fn the_reader_reads_the_last_file_asked_for() {
        let directory = tempdir().unwrap();
        let folder = directory.path().join("waveforms");
        // Ten minutes, which takes a while to read, and a second.
        let long = sound(directory.path(), "long.wav", 4_800_000, 1_000);
        let short = sound(directory.path(), "short.wav", 8_000, 2_000);
        let missing = file("/nowhere/missing.flac");

        let (told, reports) = mpsc::channel();
        let reader = Reader::spawn(folder.clone(), move |source, shape| {
            told.send((source, shape)).is_ok()
        });
        reader.ask(Some(long.clone()));
        reader.ask(Some(missing.clone()));
        reader.ask(Some(short.clone()));
        let wait = Duration::from_secs(30);
        let (source, shape) = reports.recv_timeout(wait).unwrap();
        // Whatever of the long one was read by then, nothing is told of
        // it, nor of the one that never got its turn.
        assert_eq!(source, short);
        assert!(shape.is_some());

        reader.ask(Some(missing.clone()));
        assert_eq!(reports.recv_timeout(wait).unwrap(), (missing, None));

        // Asked for nothing: the long one is given up, and nothing comes.
        reader.ask(Some(long.clone()));
        reader.ask(None);
        assert!(reports.recv_timeout(Duration::from_millis(300)).is_err());
        assert!(cache::load(&folder, &long).is_none());
    }
}
