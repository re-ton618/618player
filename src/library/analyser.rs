//! The thread that analyses the library's tracks ([`crate::audio::analysis`])
//! and, while the user has songs evened out, measures how loud they are
//! ([`crate::audio::loudness`]), one at a time, behind everything else the
//! app does. With both to do it does them in turn, so that neither waits
//! for the whole library to be done with the other.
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
//!
//! The few songs that play now or next ([`Analyser::measure_first`]) are
//! measured before all that: whatever the user chose, paused or not, and
//! the file it is in is left for them.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::Connection;

use super::cache::CacheResult;
use super::features::{self, Counts, Job};
use super::loudness;
use crate::audio::analysis::{self, Failure, Features};
use crate::audio::loudness::{Measured, Unmeasured, measure_file};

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

/// How far the scan for the loudness of the songs without loudness tags
/// is, which is made while the user has songs evened out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Scan {
    /// The songs that have no loudness tags, those of them that were
    /// scanned, and those among these that could not be read.
    pub(crate) total: usize,
    pub(crate) scanned: usize,
    pub(crate) failed: usize,
    pub(crate) activity: Activity,
}

/// What the thread does to a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    /// Hears what it sounds like, for the mixes.
    Analyse,
    /// Measures how loud it is.
    Measure,
}

/// What the thread tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Told {
    /// How far the analysis is.
    Analysis(Progress),
    /// How far the scan is.
    Scan(Scan),
    /// It is done with measuring the track of this id, whatever came of
    /// it.
    Measured(i64),
}

/// What reads a file: the analysis, or a test's stand-in for it.
type Analyse = fn(&Path, &dyn Fn() -> bool) -> Result<Features, Failure>;
type Measure = fn(&Path, &dyn Fn() -> bool) -> Result<Measured, Unmeasured>;

/// What the thread works with, or a test's stand-ins for it.
#[derive(Clone, Copy)]
struct Means {
    analyse: Analyse,
    measure: Measure,
    /// Whether the device may be worked on now.
    allowed: fn() -> bool,
    /// How long it waits with nothing due before it looks again.
    look_again: Duration,
}

/// What the thread is told from outside.
struct Control {
    paused: AtomicBool,
    /// Analyse though the device is not to be worked on: the user asked.
    forced: AtomicBool,
    stopped: AtomicBool,
    /// The user has songs evened out: those without loudness tags are
    /// measured.
    measures: AtomicBool,
    /// The songs to measure before all else, and that one of them may be
    /// due since the thread last looked.
    first: Mutex<Vec<i64>>,
    first_due: AtomicBool,
}

impl Control {
    /// Whether to leave what is in hand at once: it is to stop, the user
    /// paused it, or a song is to be measured first.
    fn leave(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
            || self.paused.load(Ordering::Relaxed)
            || self.first_due.load(Ordering::Relaxed)
    }

    fn measures(&self) -> bool {
        self.measures.load(Ordering::Relaxed)
    }

    fn first(&self) -> MutexGuard<'_, Vec<i64>> {
        self.first.lock().unwrap_or_else(PoisonError::into_inner)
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
    /// `database`, on a connection of its own, and with `measures` the
    /// scan for the loudness of its songs. `tell` is given how far they
    /// are, now and then.
    pub(super) fn spawn(
        database: &Path,
        paused: bool,
        measures: bool,
        tell: impl FnMut(Told) + Send + 'static,
    ) -> Self {
        let means = Means {
            analyse: analysis::analyse_file,
            measure: measure_file,
            allowed: crate::platform::may_analyse,
            look_again: LOOK_AGAIN,
        };
        Self::spawn_with(database, paused, measures, means, tell)
    }

    fn spawn_with(
        database: &Path,
        paused: bool,
        measures: bool,
        means: Means,
        tell: impl FnMut(Told) + Send + 'static,
    ) -> Self {
        let control = Arc::new(Control {
            paused: AtomicBool::new(paused),
            forced: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            measures: AtomicBool::new(measures),
            first: Mutex::default(),
            first_due: AtomicBool::new(false),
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
                        means,
                        tell,
                        aside: Vec::new(),
                        analysis: None,
                        scan: None,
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

    /// Starts the scan for the loudness of the songs, where it was, or
    /// stops it.
    pub(super) fn scan(&self, measures: bool) {
        self.control.measures.store(measures, Ordering::Relaxed);
        self.wake();
    }

    /// The songs `first` are to be measured before all else, in place of
    /// those named before. With `due`, one of them is not measured yet:
    /// what is in hand is left for it.
    pub(super) fn measure_first(&self, first: Vec<i64>, due: bool) {
        *self.control.first() = first;
        if due {
            self.control.first_due.store(true, Ordering::Relaxed);
            self.wake();
        }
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
    means: Means,
    tell: T,
    /// The songs whose files were left half-way for one to be measured
    /// first, the last one last: the scan comes back to them when all else
    /// is done. One that takes longer than the songs that play would hold
    /// everything up otherwise, given up and begun again with each.
    aside: Vec<i64>,
    /// How far it said last that the analysis is and that the scan is, and
    /// when.
    analysis: Option<(Progress, Instant)>,
    scan: Option<(Scan, Instant)>,
}

impl<T: FnMut(Told)> Worker<T> {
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
        } else if !self.control.forced.load(Ordering::Relaxed) && !(self.means.allowed)() {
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
    /// unless it is to stop, to pause or to measure a song first.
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
            self.measure_first(&connection)?;
            // Counted here, where what it does changes or a waking came;
            // while it works, one less is due after each track kept.
            let now = features::now();
            let mut analysed = features::counts(&connection, analysis::VERSION, now)?;
            // None while the user wants no scan, and nothing is said of it.
            let mut measured = match self.control.measures() {
                true => Some(loudness::counts(&connection, now)?),
                false => None,
            };
            if let Some(held) = self.held() {
                self.tell(analysed, held, true);
                self.tell_scan(measured, held, true);
                // The device is asked again now and then; a pause ends
                // with a waking.
                self.wait((held == Activity::Waiting).then_some(ALLOWED_CHECK));
                continue;
            }
            let analyse = features::due(&connection, analysis::VERSION, now, BATCH)?;
            let measure = match measured {
                Some(_) => loudness::due(&connection, now, BATCH)?,
                None => Vec::new(),
            };
            if analyse.is_empty() {
                self.tell(analysed, Activity::Done, true);
            }
            if measure.is_empty() {
                self.tell_scan(measured, Activity::Done, true);
            }
            if analyse.is_empty() && measure.is_empty() {
                self.wait(Some(self.means.look_again));
                continue;
            }
            let place = |job: &Job| self.aside.iter().position(|song| *song == job.track_id);
            let (mut last, measure): (Vec<Job>, Vec<Job>) =
                measure.into_iter().partition(|job| place(job).is_some());
            last.sort_by_key(place);
            let last = last.into_iter().map(|job| (Work::Measure, job));
            for (work, job) in in_turn(analyse, measure).chain(last) {
                if self.control.leave() || self.held().is_some() {
                    break;
                }
                let started = Instant::now();
                // Left half-way, a track is due as before. The last of the
                // one is told as it is done: the other may take hours more.
                match work {
                    Work::Analyse => {
                        self.tell(analysed, Activity::Working, false);
                        if !self.analyse(&connection, &job)? {
                            break;
                        }
                        analysed.due = analysed.due.saturating_sub(1);
                        if analysed.due == 0 {
                            self.tell(analysed, Activity::Done, true);
                        }
                    }
                    Work::Measure => {
                        self.tell_scan(measured, Activity::Working, false);
                        let leave = || self.control.leave() || !self.control.measures();
                        let told = self.measure(&connection, &job, leave)?;
                        self.aside.retain(|song| *song != job.track_id);
                        let Some(told) = told else {
                            if self.control.first_due.load(Ordering::Relaxed) {
                                self.aside.push(job.track_id);
                            }
                            break;
                        };
                        (self.tell)(Told::Measured(job.track_id));
                        if let Some(counts) = &mut measured {
                            counts.due = counts.due.saturating_sub(1);
                            counts.failed += usize::from(!told);
                            if counts.due == 0 {
                                self.tell_scan(measured, Activity::Done, true);
                            }
                        }
                    }
                }
                let rest = started.elapsed().mul_f64(REST).max(LEAST_REST);
                if self.rested(rest) {
                    // What is due is asked again, and counted.
                    break;
                }
            }
        }
        Ok(())
    }

    /// Measures the songs that are to be before all else, as long as each
    /// is one of them; it does not rest between them.
    fn measure_first(&mut self, connection: &Connection) -> CacheResult<()> {
        // Named again meanwhile, they are looked at again.
        while self.control.first_due.swap(false, Ordering::Relaxed) {
            let first = self.control.first().clone();
            for job in loudness::named(connection, features::now(), &first)? {
                let gone = || self.stopped() || !self.control.first().contains(&job.track_id);
                if self.measure(connection, &job, gone)?.is_some() {
                    (self.tell)(Told::Measured(job.track_id));
                }
            }
        }
        Ok(())
    }

    /// Keeps what the analysis tells of `job`'s file, or why nothing;
    /// whether it did, and was not told to leave it.
    fn analyse(&self, connection: &Connection, job: &Job) -> CacheResult<bool> {
        let told = match (self.means.analyse)(&job.path, &|| self.control.leave()) {
            Err(Failure::Left) => return Ok(false),
            Ok(features) => Ok(features),
            Err(Failure::Failed(why)) => Err(why),
        };
        features::store(connection, job, analysis::VERSION, &told)?;
        Ok(true)
    }

    /// Keeps how loud `job`'s file is, or why that is not known: whether it
    /// is, and nothing when `leave` had it leave the file.
    fn measure(
        &self,
        connection: &Connection,
        job: &Job,
        leave: impl Fn() -> bool,
    ) -> CacheResult<Option<bool>> {
        let told = (self.means.measure)(&job.path, &leave);
        loudness::store(connection, job, &told)?;
        Ok((told != Err(Unmeasured::Left)).then_some(told.is_ok()))
    }

    /// Says how far the analysis is, `counts` being what is there and
    /// due: at once when `now`, or when what it does changed; else no
    /// more often than [`TOLD_EVERY`].
    fn tell(&mut self, counts: Counts, activity: Activity, now: bool) {
        let due = self.analysis.is_none_or(|(told, at)| {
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
        if self.analysis.is_none_or(|(told, _)| told != progress) {
            (self.tell)(Told::Analysis(progress));
        }
        self.analysis = Some((progress, Instant::now()));
    }

    /// As [`Self::tell`], how far the scan is. With no counts there is
    /// none: what was said of the last is forgotten, for the next to be
    /// told anew.
    fn tell_scan(&mut self, counts: Option<loudness::Counts>, activity: Activity, now: bool) {
        let Some(counts) = counts else {
            self.scan = None;
            return;
        };
        let due = self.scan.is_none_or(|(told, at)| {
            now || told.activity != activity || at.elapsed() >= TOLD_EVERY
        });
        if !due {
            return;
        }
        let scan = Scan {
            total: counts.wanted,
            scanned: counts.wanted.saturating_sub(counts.due),
            failed: counts.failed,
            activity,
        };
        if self.scan.is_none_or(|(told, _)| told != scan) {
            (self.tell)(Told::Scan(scan));
        }
        self.scan = Some((scan, Instant::now()));
    }
}

/// The tracks to analyse and those to measure, one of each in turn and
/// then the rest of the longer list.
fn in_turn(analyse: Vec<Job>, measure: Vec<Job>) -> impl Iterator<Item = (Work, Job)> {
    let mut analyse = analyse.into_iter().map(|job| (Work::Analyse, job));
    let mut measure = measure.into_iter().map(|job| (Work::Measure, job));
    let mut measures = false;
    std::iter::from_fn(move || {
        measures = !measures;
        if measures {
            measure.next().or_else(|| analyse.next())
        } else {
            analyse.next().or_else(|| measure.next())
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;

    use super::super::features::tests::{file, library, told};
    use super::super::loudness::tests::{tagged, tone};
    use super::super::track::ReplayGain;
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

    /// An analysis of the library at `database` that sends how far it
    /// tells it is, and measures nothing.
    fn started(
        database: &Path,
        paused: bool,
        analyse: Analyse,
        allowed: fn() -> bool,
    ) -> (Analyser, Receiver<Progress>) {
        let (tell, told) = mpsc::channel();
        let means = Means {
            analyse,
            measure: |_, _| panic!("nothing is to be measured"),
            allowed,
            look_again: LOOKS_AGAIN,
        };
        let analyser =
            Analyser::spawn_with(database, paused, false, means, move |told| match told {
                Told::Analysis(progress) => {
                    let _ = tell.send(progress);
                }
                told => panic!("{told:?} is told of measuring"),
            });
        (analyser, told)
    }

    /// As [`started`], and with `measures` a scan: sends all it tells.
    fn measuring(
        database: &Path,
        paused: bool,
        measures: bool,
        measure: Measure,
    ) -> (Analyser, Receiver<Told>) {
        let (tell, told) = mpsc::channel();
        let means = Means {
            analyse: ready,
            measure,
            allowed: always,
            look_again: LOOKS_AGAIN,
        };
        let analyser = Analyser::spawn_with(database, paused, measures, means, move |told| {
            let _ = tell.send(told);
        });
        (analyser, told)
    }

    /// The songs told as measured until `last` is told, that one excepted.
    fn measured_until(told: &Receiver<Told>, last: impl Fn(Told) -> bool) -> Vec<i64> {
        let mut songs = Vec::new();
        loop {
            let told = told.recv_timeout(PATIENCE).expect("it says how far it is");
            if last(told) {
                return songs;
            }
            if let Told::Measured(song) = told {
                songs.push(song);
            }
        }
    }

    fn scanned(told: Told) -> bool {
        matches!(told, Told::Scan(scan) if scan.activity == Activity::Done)
    }

    fn scanning(told: Told) -> bool {
        matches!(told, Told::Scan(scan) if scan.activity == Activity::Working)
    }

    fn quick(_: &Path, _: &dyn Fn() -> bool) -> Result<Measured, Unmeasured> {
        Ok(tone(-20.0, 1.0))
    }

    /// Stays in a file until it is told to leave it.
    fn endless(_: &Path, leave: &dyn Fn() -> bool) -> Result<Measured, Unmeasured> {
        let until = Instant::now() + PATIENCE;
        while Instant::now() < until {
            if leave() {
                return Err(Unmeasured::Left);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(tone(-20.0, 1.0))
    }

    const NO_GAIN: ReplayGain = ReplayGain {
        track_gain_db: None,
        track_peak: None,
        album_gain_db: None,
        album_peak: None,
    };
    const SONGS: [(&str, Option<&str>, ReplayGain); 3] = [
        ("a.flac", None, NO_GAIN),
        ("b.flac", None, NO_GAIN),
        ("c.flac", None, NO_GAIN),
    ];

    #[test]
    fn songs_are_measured_beside_the_analysis_only_while_they_are_evened_out() -> CacheResult<()> {
        let (directory, cache, _) = tagged(&SONGS)?;
        let database = directory.path().join("library.sqlite3");
        let (analyser, told) = measuring(&database, false, false, quick);
        let ended = |told: Told| matches!(told, Told::Analysis(progress) if done(progress));
        assert_eq!(measured_until(&told, ended), Vec::<i64>::new());

        analyser.scan(true);
        let mut songs = measured_until(&told, scanned);
        songs.sort_unstable();
        let ids: Vec<i64> = cache.tracks().iter().map(|track| track.id).collect();
        assert_eq!(songs, ids);
        // Measured once: started again, it finds nothing to do.
        drop(analyser);
        let (_analyser, told) = measuring(&database, false, true, |_, _| {
            panic!("everything is measured")
        });
        assert_eq!(measured_until(&told, scanned), Vec::<i64>::new());
        Ok(())
    }

    #[test]
    fn a_scan_counts_as_it_goes_stops_when_told_and_goes_on_with_what_is_missing()
    -> CacheResult<()> {
        /// The files it was asked to measure, in their order.
        static READ: Mutex<Vec<String>> = Mutex::new(Vec::new());
        fn noted(path: &Path) -> String {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            READ.lock().unwrap().push(name.clone());
            name
        }
        /// The first cannot be read, and it would stay in the second.
        fn halting(path: &Path, leave: &dyn Fn() -> bool) -> Result<Measured, Unmeasured> {
            match noted(path).as_str() {
                "a.flac" => Err(Unmeasured::Failed("no sound".to_owned())),
                _ => endless(path, leave),
            }
        }
        fn whole(path: &Path, leave: &dyn Fn() -> bool) -> Result<Measured, Unmeasured> {
            noted(path);
            quick(path, leave)
        }
        let (directory, mut cache, folder) = tagged(&SONGS)?;
        let database = directory.path().join("library.sqlite3");
        let scan = |scanned, failed, activity| {
            Told::Scan(Scan { total: 3, scanned, failed, activity })
        };

        let (analyser, told) = measuring(&database, false, true, halting);
        measured_until(&told, |told| told == scan(0, 0, Activity::Working));
        analyser.pause(true);
        measured_until(&told, |told| {
            matches!(told, Told::Scan(scan) if scan.activity == Activity::Paused)
        });
        analyser.pause(false);
        while READ.lock().unwrap().len() < 2 {
            std::thread::sleep(Duration::from_millis(2));
        }
        // Turned off, it leaves the file, and does what else there is.
        analyser.scan(false);
        measured_until(&told, |told| matches!(told, Told::Analysis(progress) if done(progress)));
        drop(analyser);
        let left = loudness::counts(cache.connection(), features::now())?;
        assert_eq!((left.wanted, left.due, left.failed), (3, 2, 1));

        // Turned on again, it goes on with the ones that are missing.
        READ.lock().unwrap().clear();
        let (analyser, told) = measuring(&database, false, false, whole);
        analyser.scan(true);
        let end = scan(3, 1, Activity::Done);
        assert_eq!(measured_until(&told, |told| told == end).len(), 2);
        assert_eq!(*READ.lock().unwrap(), ["b.flac", "c.flac"]);
        // Off and on again there is nothing to do, which it says.
        analyser.scan(false);
        analyser.scan(true);
        // A song that is added while it is on is scanned.
        let root = directory.path();
        let files = ["a.flac", "b.flac", "c.flac", "d.flac"];
        let files = files.iter().zip(1..).map(|(name, place)| file(root, name, place * 10));
        cache.reconcile(folder, &[root.to_path_buf()], files.collect())?;
        cache.connection().execute("UPDATE tracks SET metadata_state = 1", [])?;
        analyser.wake();
        measured_until(&told, |told| {
            told == Told::Scan(Scan { total: 4, scanned: 4, failed: 1, activity: Activity::Done })
        });
        assert_eq!(*READ.lock().unwrap(), ["b.flac", "c.flac", "d.flac"]);
        Ok(())
    }

    #[test]
    fn neither_the_analysis_nor_the_measuring_waits_for_all_of_the_other() {
        let jobs = |ids: std::ops::Range<i64>| {
            ids.map(|track_id| Job {
                track_id,
                path: Default::default(),
                size: 1,
                modified_ns: 1,
            })
            .collect::<Vec<_>>()
        };
        let turns: Vec<_> =
            in_turn(jobs(0..2), jobs(10..14)).map(|(work, job)| (work, job.track_id)).collect();
        let (analyse, measure) = (Work::Analyse, Work::Measure);
        assert_eq!(
            turns,
            [(measure, 10), (analyse, 0), (measure, 11), (analyse, 1), (measure, 12), (measure, 13)]
        );
    }

    #[test]
    fn a_file_that_is_measured_is_left_when_songs_are_evened_out_no_more() -> CacheResult<()> {
        let (directory, cache, _) = tagged(&SONGS[..1])?;
        let database = directory.path().join("library.sqlite3");
        let (analyser, told) = measuring(&database, false, true, endless);
        measured_until(&told, scanning);
        let began = Instant::now();
        analyser.scan(false);
        drop(analyser);
        assert!(began.elapsed() < PATIENCE / 2, "it did not wait the file out");
        assert_eq!(loudness::due(cache.connection(), features::now(), 9)?.len(), 1);
        Ok(())
    }

    #[test]
    fn a_song_that_plays_is_measured_whatever_was_chosen_and_though_it_is_paused() -> CacheResult<()>
    {
        let (directory, cache, _) = tagged(&SONGS)?;
        let database = directory.path().join("library.sqlite3");
        let ids: Vec<i64> = cache.tracks().iter().map(|track| track.id).collect();
        for (measures, song) in [(false, ids[1]), (true, ids[2])] {
            let (analyser, told) = measuring(&database, true, measures, quick);
            analyser.measure_first(vec![song], true);
            let measured = |told: Told| told == Told::Measured(song);
            assert_eq!(measured_until(&told, measured), Vec::<i64>::new());
            // The rest stays paused.
            drop(analyser);
            assert_eq!(measured_until_gone(&told), Vec::<i64>::new());
        }
        assert_eq!(rows(&database), 0);
        assert_eq!(loudness::due(cache.connection(), features::now(), 9)?.len(), 1);
        Ok(())
    }

    /// The songs told as measured before the analysis went.
    fn measured_until_gone(told: &Receiver<Told>) -> Vec<i64> {
        told.iter()
            .filter_map(|told| match told {
                Told::Measured(song) => Some(song),
                Told::Analysis(_) | Told::Scan(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_song_that_plays_goes_before_the_file_that_is_measured_and_leaves_with_its_turn(
    ) -> CacheResult<()> {
        /// Stays in every file but the song that plays.
        fn stuck(path: &Path, leave: &dyn Fn() -> bool) -> Result<Measured, Unmeasured> {
            if path.ends_with("c.flac") { quick(path, leave) } else { endless(path, leave) }
        }
        let (directory, cache, _) = tagged(&SONGS)?;
        let database = directory.path().join("library.sqlite3");
        let ids: Vec<i64> = cache.tracks().iter().map(|track| track.id).collect();
        let (analyser, told) = measuring(&database, false, true, stuck);
        measured_until(&told, scanning);

        // It is in a file it would stay in; a song that is named is
        // stayed in just so, until another is named in its place.
        let began = Instant::now();
        analyser.measure_first(vec![ids[1]], true);
        std::thread::sleep(Duration::from_millis(50));
        analyser.measure_first(vec![ids[2]], true);
        assert_eq!(
            measured_until(&told, |told| told == Told::Measured(ids[2])),
            Vec::<i64>::new()
        );
        assert!(began.elapsed() < PATIENCE / 2, "nothing was waited out");
        Ok(())
    }

    #[test]
    fn a_file_that_was_left_for_a_song_that_plays_waits_until_all_else_is_done() -> CacheResult<()> {
        /// The files it was asked to measure, in their order.
        static READ: Mutex<Vec<String>> = Mutex::new(Vec::new());
        /// The first takes longer than any song plays.
        fn long(path: &Path, leave: &dyn Fn() -> bool) -> Result<Measured, Unmeasured> {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            READ.lock().unwrap().push(name.clone());
            if name == "a.flac" { endless(path, leave) } else { quick(path, leave) }
        }
        let read = |files: usize| {
            let until = Instant::now() + PATIENCE / 2;
            loop {
                let read = READ.lock().unwrap().clone();
                if read.len() >= files {
                    return read;
                }
                assert!(Instant::now() < until, "only {read:?} are read");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let songs = ["a.flac", "b.flac", "c.flac", "d.flac", "e.flac"].map(|name| (name, None, NO_GAIN));
        let (directory, cache, _) = tagged(&songs)?;
        let database = directory.path().join("library.sqlite3");
        let ids: Vec<i64> = cache.tracks().iter().map(|track| track.id).collect();
        let (analyser, told) = measuring(&database, false, true, long);
        assert_eq!(read(1), ["a.flac"]);

        // The next song leaves it, and the queue moves on past it: the
        // others are measured and all are analysed before it is begun again.
        analyser.measure_first(vec![ids[4]], true);
        assert_eq!(read(5), ["a.flac", "e.flac", "b.flac", "c.flac", "d.flac"]);
        measured_until(&told, |told| matches!(told, Told::Analysis(progress) if done(progress)));
        assert_eq!(read(6)[5], "a.flac");
        assert_eq!(features::due(cache.connection(), analysis::VERSION, features::now(), 9)?, []);
        Ok(())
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
