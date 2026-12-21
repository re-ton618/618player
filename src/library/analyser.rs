//! The thread that analyses the library's tracks ([`crate::audio::analysis`]),
//! one at a time, behind everything else the app does.
//!
//! It is one thread that rests after each track for as long as the track
//! took ([`REST`]), so that it never has more than half of one core, and
//! reads a file's two excerpts only: the player and the UI have threads
//! of their own and are never waited on. What it has done is in the
//! database, a row a track ([`super::features`]): it picks up where it
//! was when the app starts again, and a track is analysed once, until
//! its file changes or the analysis does; one it failed on is tried
//! again a day later ([`features::FAILED_FOR`]), not before: with
//! nothing due it looks again now and then ([`LOOK_AGAIN`]), since no
//! waking comes when a failure is old enough.
//!
//! It leaves the file it is in between two packets when it is paused or
//! when the library goes. That the device may no longer be worked on
//! ([`crate::platform::may_analyse`]) is seen between two tracks: the
//! file it is in is finished first.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::Connection;

use super::cache::CacheResult;
use super::features::{self, Counts, Job};
use crate::audio::analysis::{self, Failure, Features};

/// How many tracks are taken from the database at a time: many, so that
/// the query for them, over every track that is due, is seldom asked.
const BATCH: usize = 1024;
/// How long it rests after a track, as a share of what the track took,
/// and at least.
const REST: f64 = 1.0;
const LEAST_REST: Duration = Duration::from_millis(20);
/// How often it says how far it is while it works.
const TOLD_EVERY: Duration = Duration::from_secs(1);
/// How often it looks whether the device may be worked on by now.
const ALLOWED_CHECK: Duration = Duration::from_secs(30);
/// How long it waits before it tries a database that failed again.
const RETRY: Duration = Duration::from_secs(30);
/// How often it looks whether something is due when nothing was: a
/// track it failed on becomes due by time alone, and nothing wakes it
/// then.
const LOOK_AGAIN: Duration = Duration::from_secs(60 * 60);

/// What the analysis is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Activity {
    /// Tracks are being analysed.
    #[default]
    Working,
    /// The user paused it.
    Paused,
    /// The device is not to be worked on now: a phone that is not
    /// charging.
    Waiting,
    /// Every track is analysed.
    Done,
}

/// How far the analysis is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Progress {
    /// The tracks that are there, and those of them that are analysed
    /// (the ones that could not be among them).
    pub(crate) total: usize,
    pub(crate) analysed: usize,
    pub(crate) activity: Activity,
}

/// What reads a file: the analysis, or a test's stand-in for it.
type Analyse = fn(&Path, &dyn Fn() -> bool) -> Result<Features, Failure>;

/// What the thread is told from outside.
struct Control {
    paused: AtomicBool,
    /// Analyse though the device is not to be worked on: the user asked.
    forced: AtomicBool,
    stopped: AtomicBool,
}

impl Control {
    /// Whether to leave what is in hand at once: it is to stop, or the
    /// user paused it.
    fn leave(&self) -> bool {
        self.stopped.load(Ordering::Relaxed) || self.paused.load(Ordering::Relaxed)
    }
}

/// The handle of the analysis' thread, which ends when this is dropped.
pub(super) struct Analyser {
    control: Arc<Control>,
    wake: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Analyser {
    /// Starts the analysis of the library whose database is at
    /// `database`, on a connection of its own. `tell` is given how far
    /// it is, now and then.
    pub(super) fn spawn(
        database: &Path,
        paused: bool,
        tell: impl FnMut(Progress) + Send + 'static,
    ) -> Self {
        Self::spawn_with(
            database,
            paused,
            analysis::analyse_file,
            crate::platform::may_analyse,
            LOOK_AGAIN,
            tell,
        )
    }

    fn spawn_with(
        database: &Path,
        paused: bool,
        analyse: Analyse,
        allowed: fn() -> bool,
        look_again: Duration,
        tell: impl FnMut(Progress) + Send + 'static,
    ) -> Self {
        let control = Arc::new(Control {
            paused: AtomicBool::new(paused),
            forced: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
        });
        let (wake, woken) = mpsc::channel();
        let database = database.to_path_buf();
        let thread = std::thread::Builder::new()
            .name("analysis".to_owned())
            .spawn({
                let control = Arc::clone(&control);
                move || {
                    let worker = Worker {
                        control,
                        woken,
                        analyse,
                        allowed,
                        look_again,
                        tell,
                        told: None,
                    };
                    worker.run(&database);
                }
            })
            .inspect_err(|error| {
                crate::platform::report_error(&format!("Analysis thread failed to start: {error}"));
            })
            .ok();
        Self {
            control,
            wake,
            thread,
        }
    }

    /// Pauses the analysis, or lets it go on.
    pub(super) fn pause(&self, paused: bool) {
        self.control.paused.store(paused, Ordering::Relaxed);
        self.wake();
    }

    /// Analyses now, whatever the device says, until the app closes.
    pub(super) fn force(&self) {
        self.control.forced.store(true, Ordering::Relaxed);
        self.wake();
    }

    /// The tracks may have changed: there may be more to analyse.
    pub(super) fn wake(&self) {
        let _ = self.wake.send(());
    }
}

impl Drop for Analyser {
    fn drop(&mut self) {
        self.control.stopped.store(true, Ordering::Relaxed);
        self.wake();
        // It leaves the file it is in at the next packet; its hold on
        // the database goes with it.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Worker<T> {
    control: Arc<Control>,
    woken: Receiver<()>,
    analyse: Analyse,
    allowed: fn() -> bool,
    /// How long it waits with nothing due before it looks again.
    look_again: Duration,
    tell: T,
    /// What was told last, and when.
    told: Option<(Progress, Instant)>,
}

impl<T: FnMut(Progress)> Worker<T> {
    fn run(mut self, database: &Path) {
        while !self.stopped() {
            if let Err(error) = self.work(database) {
                crate::platform::report_error(&format!("Analysis failed: {error}"));
                self.wait(Some(RETRY));
            }
        }
    }

    fn stopped(&self) -> bool {
        self.control.stopped.load(Ordering::Relaxed)
    }

    /// What keeps it from working now, if anything does.
    fn held(&self) -> Option<Activity> {
        if self.control.paused.load(Ordering::Relaxed) {
            Some(Activity::Paused)
        } else if !self.control.forced.load(Ordering::Relaxed) && !(self.allowed)() {
            Some(Activity::Waiting)
        } else {
            None
        }
    }

    /// Waits until it is woken, at most `patience`; takes every waking
    /// there is, so that many of them are one.
    fn wait(&self, patience: Option<Duration>) {
        match patience {
            Some(patience) => match self.woken.recv_timeout(patience) {
                Ok(()) | Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {}
            },
            None => {
                let _ = self.woken.recv();
            }
        }
        while self.woken.try_recv().is_ok() {}
    }

    /// Rests for `rest`, and says whether it was woken meanwhile: the
    /// tracks may have changed. A waking does not cut the rest short,
    /// unless it is to stop or to pause.
    fn rested(&self, rest: Duration) -> bool {
        let until = Instant::now() + rest;
        let mut woken = false;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.woken.recv_timeout(left) {
                Ok(()) if self.control.leave() => return true,
                Ok(()) => woken = true,
                Err(RecvTimeoutError::Timeout) => return woken,
                Err(RecvTimeoutError::Disconnected) => return true,
            }
        }
    }

    /// Analyses what is due until it is stopped, from a connection of
    /// its own: the library's thread keeps its own for itself.
    fn work(&mut self, database: &Path) -> CacheResult<()> {
        let connection = Connection::open(database)?;
        connection.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")?;
        while !self.stopped() {
            // Counted here, where what it does changes or a waking came;
            // while it works, one less is due after each track kept.
            let now = features::now();
            let mut counts = features::counts(&connection, analysis::VERSION, now)?;
            if let Some(held) = self.held() {
                self.tell(counts, held, true);
                // The device is asked again now and then; a pause ends
                // with a waking.
                self.wait((held == Activity::Waiting).then_some(ALLOWED_CHECK));
                continue;
            }
            let jobs = features::due(&connection, analysis::VERSION, now, BATCH)?;
            if jobs.is_empty() {
                self.tell(counts, Activity::Done, true);
                self.wait(Some(self.look_again));
                continue;
            }
            for job in jobs {
                if self.stopped() || self.held().is_some() {
                    break;
                }
                self.tell(counts, Activity::Working, false);
                let started = Instant::now();
                let Some(told) = self.analysed(&job) else {
                    // Left half-way: it is due as before.
                    break;
                };
                features::store(&connection, &job, analysis::VERSION, &told)?;
                counts.due = counts.due.saturating_sub(1);
                let rest = started.elapsed().mul_f64(REST).max(LEAST_REST);
                if self.rested(rest) {
                    // What is due is asked again, and counted.
                    break;
                }
            }
        }
        Ok(())
    }

    /// What the analysis tells of `job`'s file, or why nothing; none
    /// when it was told to leave it.
    fn analysed(&self, job: &Job) -> Option<Result<Features, String>> {
        match (self.analyse)(&job.path, &|| self.control.leave()) {
            Ok(features) => Some(Ok(features)),
            Err(Failure::Left) => None,
            Err(Failure::Failed(why)) => Some(Err(why)),
        }
    }

    /// Says how far the analysis is, `counts` being what is there and
    /// due: at once when `now`, or when what it does changed; else no
    /// more often than [`TOLD_EVERY`].
    fn tell(&mut self, counts: Counts, activity: Activity, now: bool) {
        let due = self.told.is_none_or(|(told, at)| {
            now || told.activity != activity || at.elapsed() >= TOLD_EVERY
        });
        if !due {
            return;
        }
        let progress = Progress {
            total: counts.present,
            analysed: counts.present - counts.due.min(counts.present),
            activity,
        };
        if self.told.is_none_or(|(told, _)| told != progress) {
            (self.tell)(progress);
        }
        self.told = Some((progress, Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;

    use super::super::features::tests::{file, library, told};
    use super::*;

    /// How long a test waits for the thread before it fails.
    const PATIENCE: Duration = Duration::from_secs(20);
    /// How often the analysis of a test looks again with nothing due.
    const LOOKS_AGAIN: Duration = Duration::from_millis(20);

    fn ready(_: &Path, _: &dyn Fn() -> bool) -> Result<Features, Failure> {
        Ok(told(120.0))
    }

    fn never() -> bool {
        false
    }

    fn always() -> bool {
        true
    }

    /// An analysis of the library at `database` that sends what it tells.
    fn started(
        database: &Path,
        paused: bool,
        analyse: Analyse,
        allowed: fn() -> bool,
    ) -> (Analyser, Receiver<Progress>) {
        let (tell, told) = mpsc::channel();
        let analyser = Analyser::spawn_with(
            database,
            paused,
            analyse,
            allowed,
            LOOKS_AGAIN,
            move |progress| {
                let _ = tell.send(progress);
            },
        );
        (analyser, told)
    }

    /// What the analysis tells next that `wanted` holds of.
    fn awaited(told: &Receiver<Progress>, wanted: impl Fn(Progress) -> bool) -> Progress {
        let until = Instant::now() + PATIENCE;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let progress = told.recv_timeout(left).expect("the analysis says how far it is");
            if wanted(progress) {
                return progress;
            }
        }
    }

    fn done(progress: Progress) -> bool {
        progress.activity == Activity::Done
    }

    fn rows(database: &Path) -> i64 {
        Connection::open(database)
            .and_then(|connection| {
                connection.query_row("SELECT COUNT(*) FROM track_features", [], |row| row.get(0))
            })
            .expect("the rows are counted")
    }

    #[test]
    fn every_track_is_analysed_once_and_a_second_run_finds_nothing_to_do() -> CacheResult<()> {
        static ANALYSED: AtomicUsize = AtomicUsize::new(0);
        fn counted(path: &Path, leave: &dyn Fn() -> bool) -> Result<Features, Failure> {
            ANALYSED.fetch_add(1, Ordering::Relaxed);
            ready(path, leave)
        }
        let (directory, cache, _) = library(&["a.flac", "b.flac", "c.flac"])?;
        let database = directory.path().join("library.sqlite3");

        let (analyser, told) = started(&database, false, counted, always);
        let end = awaited(&told, done);
        assert_eq!((end.total, end.analysed), (3, 3));
        drop(analyser);
        assert_eq!(ANALYSED.load(Ordering::Relaxed), 3);
        assert_eq!(features::all(cache.connection(), analysis::VERSION)?.len(), 3);

        // The app starts again: what was done is not done again.
        let (analyser, told) = started(&database, false, counted, always);
        assert_eq!(awaited(&told, done).analysed, 3);
        drop(analyser);
        assert_eq!(ANALYSED.load(Ordering::Relaxed), 3);
        Ok(())
    }

    #[test]
    fn a_file_that_changes_is_analysed_again_once_the_analysis_is_woken() -> CacheResult<()> {
        let (directory, mut cache, folder) = library(&["a.flac", "b.flac"])?;
        let root = directory.path();
        let (analyser, told) = started(&root.join("library.sqlite3"), false, ready, always);
        awaited(&told, done);

        let files = vec![file(root, "a.flac", 11), file(root, "b.flac", 20), file(root, "c.flac", 30)];
        cache.reconcile(folder, &[root.to_path_buf()], files)?;
        analyser.wake();

        let end = awaited(&told, |progress| done(progress) && progress.total == 3);
        assert_eq!(end.analysed, 3);
        drop(analyser);
        let due = features::due(cache.connection(), analysis::VERSION, features::now(), 10)?;
        assert!(due.is_empty());
        Ok(())
    }

    #[test]
    fn a_file_that_fails_is_tried_once_and_counted_as_analysed() -> CacheResult<()> {
        static ANALYSED: AtomicUsize = AtomicUsize::new(0);
        fn failing(_: &Path, _: &dyn Fn() -> bool) -> Result<Features, Failure> {
            ANALYSED.fetch_add(1, Ordering::Relaxed);
            Err(Failure::Failed("drive away".to_owned()))
        }
        let (directory, _cache, _) = library(&["a.flac", "b.flac"])?;
        let database = directory.path().join("library.sqlite3");
        let (analyser, told) = started(&database, false, failing, always);

        let end = awaited(&told, done);
        assert_eq!((end.total, end.analysed), (2, 2));
        drop(analyser);
        assert_eq!(ANALYSED.load(Ordering::Relaxed), 2);
        assert_eq!(rows(&database), 2);
        Ok(())
    }

    #[test]
    fn a_failure_that_is_old_enough_is_tried_again_though_nothing_wakes_the_analysis(
    ) -> CacheResult<()> {
        static ANALYSED: AtomicUsize = AtomicUsize::new(0);
        fn failing(_: &Path, _: &dyn Fn() -> bool) -> Result<Features, Failure> {
            ANALYSED.fetch_add(1, Ordering::Relaxed);
            Err(Failure::Failed("drive away".to_owned()))
        }
        let (directory, cache, _) = library(&["a.flac"])?;
        let database = directory.path().join("library.sqlite3");
        let (_analyser, told) = started(&database, false, failing, always);
        awaited(&told, done);
        assert_eq!(ANALYSED.load(Ordering::Relaxed), 1);

        // More than a day passes, as the row tells it; the analysis is
        // told nothing.
        cache.connection().execute(
            "UPDATE track_features SET analysed_at = analysed_at - ?1",
            [features::FAILED_FOR + 60],
        )?;
        awaited(&told, |progress| progress.activity == Activity::Working);
        awaited(&told, done);
        assert_eq!(ANALYSED.load(Ordering::Relaxed), 2);
        Ok(())
    }

    #[test]
    fn a_paused_analysis_does_nothing_until_it_is_let_go_on() -> CacheResult<()> {
        let (directory, _cache, _) = library(&["a.flac", "b.flac"])?;
        let database = directory.path().join("library.sqlite3");
        let (analyser, told) = started(&database, true, ready, always);

        let held = awaited(&told, |_| true);
        assert_eq!(held, Progress { total: 2, analysed: 0, activity: Activity::Paused });
        assert_eq!(rows(&database), 0);

        analyser.pause(false);
        assert_eq!(awaited(&told, done).analysed, 2);

        // And paused again, it says so though nothing is left to do.
        analyser.pause(true);
        assert_eq!(awaited(&told, |_| true).activity, Activity::Paused);
        Ok(())
    }

    #[test]
    fn a_device_that_is_not_to_be_worked_on_waits_until_the_user_says_otherwise() -> CacheResult<()>
    {
        let (directory, _cache, _) = library(&["a.flac"])?;
        let database = directory.path().join("library.sqlite3");
        let (analyser, told) = started(&database, false, ready, never);

        assert_eq!(awaited(&told, |_| true).activity, Activity::Waiting);
        assert_eq!(rows(&database), 0);

        analyser.force();
        assert_eq!(awaited(&told, done).analysed, 1);
        Ok(())
    }

    #[test]
    fn the_rest_after_a_track_is_not_waited_out_when_the_analysis_is_dropped() -> CacheResult<()> {
        /// As long as the stand-in takes, so as long as the rest after it.
        const TAKES: Duration = Duration::from_millis(500);
        fn slow(path: &Path, leave: &dyn Fn() -> bool) -> Result<Features, Failure> {
            std::thread::sleep(TAKES);
            ready(path, leave)
        }
        let (directory, _cache, _) = library(&["a.flac", "b.flac"])?;
        let database = directory.path().join("library.sqlite3");
        let (analyser, _told) = started(&database, false, slow, always);

        // The first track is kept: the analysis rests.
        let until = Instant::now() + PATIENCE;
        while rows(&database) == 0 {
            assert!(Instant::now() < until, "a track is analysed");
            std::thread::sleep(Duration::from_millis(5));
        }
        let began = Instant::now();
        drop(analyser);
        assert!(began.elapsed() < TAKES / 5, "it did not wait the rest out");
        assert_eq!(rows(&database), 1);
        Ok(())
    }

    #[test]
    fn a_file_it_is_in_is_left_when_the_analysis_is_paused_or_dropped() -> CacheResult<()> {
        /// The file the stand-in is in, once it is.
        static INSIDE: Mutex<Option<Sender<()>>> = Mutex::new(None);
        fn long(_: &Path, leave: &dyn Fn() -> bool) -> Result<Features, Failure> {
            if let Some(inside) = INSIDE.lock().unwrap().as_ref() {
                let _ = inside.send(());
            }
            let until = Instant::now() + PATIENCE;
            while Instant::now() < until {
                if leave() {
                    return Err(Failure::Left);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(told(120.0))
        }
        let (directory, _cache, _) = library(&["a.flac", "b.flac"])?;
        let database = directory.path().join("library.sqlite3");
        let (inside, entered) = mpsc::channel();
        *INSIDE.lock().unwrap() = Some(inside);
        let (analyser, told) = started(&database, false, long, always);

        entered.recv_timeout(PATIENCE).expect("a file is being analysed");
        let began = Instant::now();
        analyser.pause(true);
        assert_eq!(
            awaited(&told, |progress| progress.activity == Activity::Paused).analysed,
            0
        );
        // What was left half-way has no row: it is due as before.
        assert_eq!(rows(&database), 0);

        analyser.pause(false);
        entered.recv_timeout(PATIENCE).expect("a file is being analysed again");
        drop(analyser);
        assert!(began.elapsed() < PATIENCE / 2, "it did not wait the file out");
        assert_eq!(rows(&database), 0);
        Ok(())
    }
}
