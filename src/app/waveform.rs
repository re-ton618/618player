//! The seek bar drawn as the shape of the track's sound, for the user who
//! asks for it (Settings > Appearance; a line otherwise): whether it is
//! asked for, kept beside the other settings, and the shapes themselves,
//! which are the views' and not the model's, as the lists' covers are
//! ([`Waveforms`]).
//!
//! A shape is read of a whole file off the engine's thread, one file at
//! a time ([`load`]), and kept as a file once it is ([`cache`]). Only the
//! track the bar shows is read: a track that follows it ends the read of
//! the one before, and what comes of a read is shown for the file it was
//! read of and no other.
//!
//! The bar of a guest that shows its room's track stays a line
//! ([`source`]): that file is still arriving, and half of one is not
//! drawn as a whole.

mod cache;

use std::convert::Infallible;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use nsh_core::prelude::*;

use super::Model;
use crate::audio::waveform::{self, Shape};
use crate::library::Track;

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-waveform-v1";
/// How long a read decodes before it rests, and it rests as long: at
/// most half of one core is its, whatever else wants one.
const WORK_SLICE: Duration = Duration::from_millis(8);

/// Whether the user had the seek bar drawn as a waveform last: not,
/// unless they chose so.
pub(super) fn saved() -> bool {
    match load_from(&choice_path()) {
        Ok(shown) => shown.unwrap_or(false),
        Err(error) => {
            crate::platform::report_error(&format!("Waveform setting restore failed: {error}"));
            false
        }
    }
}

/// Keeps `shown` for the next launch.
pub(super) fn save(shown: bool) {
    if let Err(error) = save_to(&choice_path(), shown) {
        crate::platform::report_error(&format!("Waveform setting save failed: {error}"));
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

/// A file whose shape was read, and the shape (none: it has none that
/// can be drawn, and its bar stays a line).
type Read = (Source, Option<Rc<Shape>>);

/// The shape the seek bar draws, and what the reads that bring it share.
#[derive(Clone, Copy)]
pub(super) struct Waveforms {
    kept: Stored<Kept>,
}

/// How many shapes the cache keeps ([`cache::count`]), counted by the
/// first read: none is for a user who never asks for waveforms. Held by
/// the read that runs, so one file is read at a time.
type Kept = Arc<Mutex<Option<usize>>>;

impl Waveforms {
    /// Made once, by the store: the count outlives the views that read.
    pub(super) fn new() -> Self {
        Self {
            kept: stored(Kept::default()),
        }
    }

    /// The shape of `source` as it comes: none until it is read, none for
    /// a file that has none, and never that of another file `source`
    /// named before. Read whenever `source` changes, in place of what was
    /// being read, and by nothing once the current owner is gone.
    pub(super) fn shape(self, source: Memo<Option<Source>>) -> Memo<Option<Rc<Shape>>> {
        let folder = cache::folder();
        let read = resource(
            move || source.get(),
            move |source: Source, _| {
                let read = self
                    .kept
                    .with(|kept| load(folder.clone(), kept.clone(), source.clone()));
                async move { Ok::<Read, Infallible>((source, read.await.map(Rc::new))) }
            },
        );
        computed(move || {
            source.with(|source| read.with(|read| shown(read, source.as_ref()?)))
        })
    }
}

/// The shape of `source`, when `read` is of it: a resource keeps what it
/// read last while it reads the next, and that is of another file.
fn shown(read: Option<&Read>, source: &Source) -> Option<Rc<Shape>> {
    match read {
        Some((of, shape)) if of == source => shape.clone(),
        _ => None,
    }
}

/// Tells a read that it is no longer wanted, when what awaited it goes.
struct Awaited(Arc<AtomicBool>);

impl Drop for Awaited {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Reads the shape of `source` on a thread that may block, at once: from
/// the cache in `folder` when it was read before, else by decoding all of
/// it, slowly ([`WORK_SLICE`]), with a decoder of its own that shares
/// nothing with the engine's thread, which plays on meanwhile. None for a
/// file that has none.
///
/// The thread is not stopped by dropping what this returns, so it is
/// told: the read ends at its next packet, and one that had not begun
/// reads nothing. The one after it waits for that, with `kept`.
fn load(folder: PathBuf, kept: Kept, source: Source) -> impl Future<Output = Option<Shape>> {
    let wanted = Arc::new(AtomicBool::new(true));
    let awaited = Awaited(wanted.clone());
    let read = blocking(move || {
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        let wanted = || wanted.load(Ordering::Acquire);
        if !wanted() {
            return None;
        }
        let kept = kept.get_or_insert_with(|| cache::count(&folder));
        shape_of(&folder, kept, &source, wanted).flatten()
    });
    async move {
        let _awaited = awaited;
        read.await.unwrap_or_else(|error| {
            crate::platform::report_error(&format!("Waveform read failed: {error}"));
            None
        })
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
                crate::platform::report_error(&format!("Waveform cache write failed: {error}"));
            }
            Some(Some(shape))
        }
        Ok(None) => None,
        Err(error) => {
            crate::platform::report_error(&format!(
                "Waveform of {} failed: {error}",
                source.path.display()
            ));
            Some(None)
        }
    }
}

#[cfg(test)]
mod tests {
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

    /// A mono 16-bit WAV at 8 kHz of `frames` frames at `level` in
    /// `folder`, as the library would know it.
    fn sound(folder: &Path, name: &str, frames: u32, level: i16) -> Source {
        let path = folder.join(name);
        let bytes = crate::audio::test_wav(8_000, &vec![level; frames as usize]);
        fs::write(&path, bytes).unwrap();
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
            ..Programme::default()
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
        assert_eq!(shown(None, &first), None);
        let read = (first.clone(), Some(Rc::new(flat(7))));
        assert_eq!(shown(Some(&read), &first).as_deref(), Some(&flat(7)));
        // The next track, while its own is read: the first one's is gone.
        assert_eq!(shown(Some(&read), &second), None);
        // A file written again is another file.
        let again = Source {
            modified_ns: 2,
            ..first.clone()
        };
        assert_eq!(shown(Some(&read), &again), None);
        // A file without a shape stays a line.
        assert_eq!(shown(Some(&(first.clone(), None)), &first), None);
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
        // Ten seconds: many packets, of which a few are read.
        let song = sound(directory.path(), "song.wav", 80_000, 1_000);
        let asked = std::cell::Cell::new(0);
        let wanted = || {
            asked.set(asked.get() + 1);
            asked.get() <= 3
        };
        assert_eq!(shape_of(&folder, &mut 0, &song, wanted), None);
        assert_eq!(asked.get(), 4);
        assert!(!folder.exists());
    }

    #[test]
    fn a_read_that_is_awaited_no_longer_ends_and_the_next_is_read() {
        let directory = tempdir().unwrap();
        let folder = directory.path().join("waveforms");
        // Ten minutes, which takes a while to read, and a second.
        let long = sound(directory.path(), "long.wav", 4_800_000, 1_000);
        let short = sound(directory.path(), "short.wav", 8_000, 2_000);
        let missing = file("/nowhere/missing.flac");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _context = runtime.enter();
        let kept = Kept::default();
        let read = |source: &Source| load(folder.clone(), kept.clone(), source.clone());
        // The long one is let go once its read has begun, which holds
        // the count from then on; the next one before its turn came.
        let begun = read(&long);
        while kept.try_lock().is_ok() {
            std::thread::yield_now();
        }
        drop(begun);
        drop(read(&missing));
        // The short one waits for what was read of the long one by then
        // to end: nothing is kept of that.
        assert!(runtime.block_on(read(&short)).is_some());
        assert_eq!(cache::load(&folder, &long), None);
        assert!(cache::load(&folder, &short).is_some());
        assert_eq!(*kept.lock().unwrap(), Some(1));

        assert_eq!(runtime.block_on(read(&missing)), None);
    }
}
