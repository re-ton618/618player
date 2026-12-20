//! What the app noted of itself since it started, for the user to copy
//! into a bug report (Settings, Debug): which build runs on what, how the
//! audio output kept its time, and the last things that went wrong.
//!
//! Nothing is noted until the user turns collecting on (Settings, Debug),
//! and what was noted goes when they turn it off; the choice is kept for
//! the next launch.
//!
//! Nothing is noted until the user turns collecting on (Settings, Debug),
//! and what was noted goes when they turn it off; the choice is kept for
//! the next launch.
//!
//! It is kept in memory, bounded, and gone with the app: nothing is written
//! or sent. It names no track, file, folder or person: what is noted is
//! what the app's own code says (counts, timings, the numbers a room gives
//! its tracks and guests), and what a system's error brings along is
//! scrubbed of paths, addresses and keys ([`scrub`]). The report is short
//! enough for one chat message ([`MOST_REPORT_CHARS`]).

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// How many events are kept: the oldest goes first.
const MOST_EVENTS: usize = 200;
/// How long an event may be.
const MOST_EVENT_CHARS: usize = 160;
/// How long the report may be: a message of Discord's holds 2,000.
const MOST_REPORT_CHARS: usize = 1_900;
/// What frames the report: the fences that have a chat show it as it is
/// written, and the line over the events.
const FRAME_CHARS: usize = 80;
/// How often the log is told of the callbacks that came late since.
const AUDIO_INTERVAL: Duration = Duration::from_secs(60);
/// How much later than it was due a callback of the output is counted.
const LATE: Duration = Duration::from_millis(10);

const HEADER: &str = "618player-debug-v1";

/// Whether the user chose to collect: until they do, nothing is noted.
static COLLECTING: AtomicBool = AtomicBool::new(false);
static STARTED: OnceLock<Instant> = OnceLock::new();
static LOG: Mutex<Log> = Mutex::new(Log::new());
/// The format of the output last opened.
static OUTPUT: Mutex<String> = Mutex::new(String::new());

// The output's callback counts here: it neither waits nor allocates.
static LATE_CALLBACKS: AtomicU64 = AtomicU64::new(0);
static LATE_IN_BACKGROUND: AtomicU64 = AtomicU64::new(0);
static WORST_LATE_MICROS: AtomicU64 = AtomicU64::new(0);
static WORST_LATE_SINCE_MICROS: AtomicU64 = AtomicU64::new(0);
static XRUNS: AtomicU64 = AtomicU64::new(0);
/// What was counted when the log was last told.
static TOLD: Mutex<Told> = Mutex::new(Told {
    at: None,
    late: 0,
    background: 0,
    xruns: 0,
});

// The window: in the background while it is not focused or is minimized.
static UNFOCUSED: AtomicBool = AtomicBool::new(false);
static MINIMIZED: AtomicBool = AtomicBool::new(false);
static BACKGROUND: AtomicBool = AtomicBool::new(false);
static BACKGROUND_SINCE_MICROS: AtomicU64 = AtomicU64::new(0);
static BACKGROUND_MICROS: AtomicU64 = AtomicU64::new(0);

struct Told {
    at: Option<Instant>,
    late: u64,
    background: u64,
    xruns: u64,
}

/// Something that happened, and how often in a row.
struct Event {
    first: Duration,
    last: Duration,
    times: u32,
    said: String,
}

impl Event {
    fn line(&self) -> String {
        if self.times > 1 {
            format!(
                "{} x{} until {} {}",
                clock(self.first),
                self.times,
                clock(self.last),
                self.said
            )
        } else {
            format!("{} {}", clock(self.first), self.said)
        }
    }
}

struct Log {
    events: VecDeque<Event>,
    /// How many events went to make room.
    dropped: u64,
}

impl Log {
    const fn new() -> Self {
        Self {
            events: VecDeque::new(),
            dropped: 0,
        }
    }

    /// Notes `said` at `at` since the start. What is said again right away
    /// is one event, counted.
    fn note(&mut self, at: Duration, said: &str) {
        let said = scrub(said);
        if let Some(event) = self.events.back_mut()
            && event.said == said
        {
            event.times = event.times.saturating_add(1);
            event.last = at;
            return;
        }
        if self.events.len() == MOST_EVENTS {
            self.events.pop_front();
            self.dropped += 1;
        }
        self.events.push_back(Event {
            first: at,
            last: at,
            times: 1,
            said,
        });
    }

    /// The report: `header`, then the newest events that fit in `most`
    /// characters, the oldest of them first.
    fn write(&self, header: &str, most: usize) -> String {
        let mut left = most.saturating_sub(header.chars().count() + FRAME_CHARS);
        let mut lines = Vec::new();
        for event in self.events.iter().rev() {
            let line = event.line();
            let cost = line.chars().count() + 1;
            if cost > left {
                break;
            }
            left -= cost;
            lines.push(line);
        }
        let earlier = self.dropped + (self.events.len() - lines.len()) as u64;

        let mut report = format!("```\n{header}\n");
        if lines.is_empty() && earlier == 0 {
            report.push_str("events: none\n");
        } else if earlier == 0 {
            report.push_str("events, by time since start:\n");
        } else {
            let _ = writeln!(
                report,
                "events, by time since start ({earlier} earlier not shown):"
            );
        }
        for line in lines.iter().rev() {
            report.push_str(line);
            report.push('\n');
        }
        report.push_str("```");
        report
    }
}

/// `said` without what could tell where or who: from the first path or
/// link on, nothing; no network address; no key. Cut to
/// [`MOST_EVENT_CHARS`], on one line.
fn scrub(said: &str) -> String {
    let mut scrubbed = String::new();
    for word in said.split_whitespace() {
        if !scrubbed.is_empty() {
            scrubbed.push(' ');
        }
        if is_place(word) {
            // A path may have spaces in it: what follows may be its rest.
            scrubbed.push_str("<path>");
            break;
        }
        if is_address(word) {
            scrubbed.push_str("<address>");
        } else if is_key(word) {
            scrubbed.push_str("<id>");
        } else {
            scrubbed.push_str(word);
        }
    }
    match scrubbed.char_indices().nth(MOST_EVENT_CHARS) {
        Some((end, _)) => {
            scrubbed.truncate(end);
            scrubbed.push('\u{2026}');
            scrubbed
        }
        None => scrubbed,
    }
}

fn bare(word: &str) -> &str {
    word.trim_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '/' | '\\' | '~'))
}

/// A path or a link.
fn is_place(word: &str) -> bool {
    let word = bare(word);
    let mut chars = word.chars();
    let drive = matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(letter), Some(':'), Some('\\' | '/')) if letter.is_ascii_alphabetic()
    );
    drive
        || (word.len() > 1 && word.starts_with('/'))
        || word.starts_with("~/")
        || word.contains('\\')
        || word.contains("://")
        || word.matches('/').count() >= 2
}

/// An IPv4 or IPv6 address, with or without its port.
fn is_address(word: &str) -> bool {
    let word = word.replace(['[', ']'], "");
    let word = word.trim_matches(|c: char| !c.is_ascii_hexdigit());
    let host = word.split(':').next().unwrap_or(word);
    let parts: Vec<&str> = host.split('.').collect();
    let v4 = parts.len() == 4
        && parts.iter().all(|part| {
            !part.is_empty() && part.len() <= 3 && part.bytes().all(|b| b.is_ascii_digit())
        });
    let v6 = word.matches(':').count() >= 2
        && word.chars().all(|c| c.is_ascii_hexdigit() || c == ':')
        && word.chars().any(|c| c.is_ascii_alphabetic());
    v4 || v6
}

/// A key or a hash: long, and letters and digits only.
fn is_key(word: &str) -> bool {
    let word = bare(word);
    word.len() >= 24
        && word.chars().all(|c| c.is_ascii_alphanumeric())
        && word.chars().any(|c| c.is_ascii_digit())
}

/// "1:02:03".
fn clock(since: Duration) -> String {
    let seconds = since.as_secs();
    format!(
        "{}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn since_start() -> Duration {
    STARTED.get_or_init(Instant::now).elapsed()
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn collecting_now() -> bool {
    COLLECTING.load(Ordering::Relaxed)
}

/// The app starts: events are timed from now, and collected if the user
/// chose so before.
pub(crate) fn start() {
    let _ = since_start();
    COLLECTING.store(saved(), Ordering::Relaxed);
}

/// Whether the user chose to collect.
pub(crate) fn collecting() -> bool {
    collecting_now()
}

/// The user turns collecting on or off, and it stays so across launches.
/// Turned off, what was noted goes.
pub(crate) fn collect(on: bool) {
    if COLLECTING.swap(on, Ordering::Relaxed) != on && !on {
        forget();
    }
    if let Err(error) = save_to(&choice_path(), on) {
        eprintln!("Debug choice save failed: {error}");
    }
}

/// Everything noted so far goes.
fn forget() {
    *lock(&LOG) = Log::new();
    for count in [
        &LATE_CALLBACKS,
        &LATE_IN_BACKGROUND,
        &WORST_LATE_MICROS,
        &WORST_LATE_SINCE_MICROS,
        &XRUNS,
    ] {
        count.store(0, Ordering::Relaxed);
    }
    *lock(&TOLD) = Told {
        at: None,
        late: 0,
        background: 0,
        xruns: 0,
    };
}

/// Notes what happened, if collecting. Never from the output's callback:
/// it waits.
pub(crate) fn note(said: &str) {
    if collecting_now() {
        lock(&LOG).note(since_start(), said);
    }
}

/// An output was opened with this format. Its device is not named: a
/// device's name is often its owner's.
pub(crate) fn output_opened(rate: u32, channels: usize, sample: &str) {
    let format = format!("{rate} Hz, {channels} ch, {sample}");
    note(&format!("Audio: output opened, {format}"));
    *lock(&OUTPUT) = format;
}

/// A callback of the output came `by` later than it was due, while the
/// output played. From the callback: counted, nothing else.
pub(crate) fn callback_late(by: Duration) {
    if by < LATE || !collecting_now() {
        return;
    }
    LATE_CALLBACKS.fetch_add(1, Ordering::Relaxed);
    if BACKGROUND.load(Ordering::Relaxed) {
        LATE_IN_BACKGROUND.fetch_add(1, Ordering::Relaxed);
    }
    let by = micros(by);
    WORST_LATE_MICROS.fetch_max(by, Ordering::Relaxed);
    WORST_LATE_SINCE_MICROS.fetch_max(by, Ordering::Relaxed);
}

/// The output said it ran dry. From its error callback: counted.
pub(crate) fn xrun() {
    if collecting_now() {
        XRUNS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Notes the callbacks that came late and the times the output ran dry
/// since the last note, at most every [`AUDIO_INTERVAL`]: called by the
/// engine as it plays.
pub(crate) fn audio_tick() {
    if !collecting_now() {
        return;
    }
    let now = Instant::now();
    let mut told = lock(&TOLD);
    if told
        .at
        .is_some_and(|at| now.duration_since(at) < AUDIO_INTERVAL)
    {
        return;
    }
    let late = LATE_CALLBACKS.load(Ordering::Relaxed);
    let background = LATE_IN_BACKGROUND.load(Ordering::Relaxed);
    let xruns = XRUNS.load(Ordering::Relaxed);
    let (new_late, new_background, new_xruns) = (
        late - told.late,
        background - told.background,
        xruns - told.xruns,
    );
    *told = Told {
        at: Some(now),
        late,
        background,
        xruns,
    };
    drop(told);
    if new_late == 0 && new_xruns == 0 {
        return;
    }
    let worst = WORST_LATE_SINCE_MICROS.swap(0, Ordering::Relaxed) / 1000;
    note(&format!(
        "Audio: {new_late} late callbacks ({new_background} in background, worst +{worst} ms), {new_xruns} xruns"
    ));
}

/// Has the window that renders this tell when it leaves the front and
/// comes back: how late the output is in the background is counted apart.
pub(crate) fn watch_window() {
    let window = nsh_core::element::desktop::current_window();
    window.on_focus_change(|focused| {
        UNFOCUSED.store(!focused, Ordering::Relaxed);
        window_changed();
    });
    window.on_mode_change(|_, minimized| {
        MINIMIZED.store(minimized, Ordering::Relaxed);
        window_changed();
    });
}

fn window_changed() {
    let background = UNFOCUSED.load(Ordering::Relaxed) || MINIMIZED.load(Ordering::Relaxed);
    let now = micros(since_start());
    if BACKGROUND.swap(background, Ordering::Relaxed) == background {
        return;
    }
    if background {
        BACKGROUND_SINCE_MICROS.store(now, Ordering::Relaxed);
    } else {
        let since = BACKGROUND_SINCE_MICROS.load(Ordering::Relaxed);
        BACKGROUND_MICROS.fetch_add(now.saturating_sub(since), Ordering::Relaxed);
    }
}

/// "618 Player 0.2.0 (build 3)": as `nsh package` built it, else this
/// crate's version (a development run).
fn version() -> String {
    let info = nsh_core::element::app_info();
    let version = info
        .as_ref()
        .and_then(|info| info.version.clone())
        .unwrap_or_else(|| format!("{} (development)", env!("CARGO_PKG_VERSION")));
    let build = info
        .and_then(|info| info.build)
        .map(|build| format!(" (build {build})"))
        .unwrap_or_default();
    format!("{} {version}{build}", crate::TITLE)
}

/// The report of this run, to be copied: at most [`MOST_REPORT_CHARS`]
/// characters, fenced so that a chat shows it as it is written.
pub(crate) fn report() -> String {
    let version = version();
    let up = since_start();
    let threads = std::thread::available_parallelism().map_or(0, usize::from);
    let mut header = format!(
        "{version} | {} {} | {threads} threads | up {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        clock(up)
    );

    let output = lock(&OUTPUT).clone();
    let _ = writeln!(
        header,
        "audio: {} | late callbacks {} ({} in background, worst +{} ms) | xruns {}",
        if output.is_empty() {
            "no output opened"
        } else {
            &output
        },
        LATE_CALLBACKS.load(Ordering::Relaxed),
        LATE_IN_BACKGROUND.load(Ordering::Relaxed),
        WORST_LATE_MICROS.load(Ordering::Relaxed) / 1000,
        XRUNS.load(Ordering::Relaxed),
    );

    let mut background = BACKGROUND_MICROS.load(Ordering::Relaxed);
    if BACKGROUND.load(Ordering::Relaxed) {
        background += micros(up).saturating_sub(BACKGROUND_SINCE_MICROS.load(Ordering::Relaxed));
    }
    let share = background * 100 / micros(up).max(1);
    let _ = write!(header, "window: in background {share}% of the time");

    lock(&LOG).write(&header, MOST_REPORT_CHARS)
}

/// What the user chose last; at first, not to collect.
fn saved() -> bool {
    match load_from(&choice_path()) {
        Ok(on) => on.unwrap_or(false),
        Err(error) => {
            eprintln!("Debug choice restore failed: {error}");
            false
        }
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/debug-v1.txt")
}

fn load_from(path: &Path) -> Result<Option<bool>, Box<dyn std::error::Error + Send + Sync>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown debug header".into());
    }
    match lines.next().and_then(|line| line.strip_prefix("collect=")) {
        Some("on") => Ok(Some(true)),
        Some("off") => Ok(Some(false)),
        _ => Err("missing collect line".into()),
    }
}

fn save_to(path: &Path, on: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let collect = if on { "on" } else { "off" };
    fs::write(path, format!("{HEADER}\ncollect={collect}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_that_tells_where_or_who_is_kept() {
        assert_eq!(
            scrub("Library failed: unable to open /home/ada/My Music/Artist - Song.flac"),
            "Library failed: unable to open <path>"
        );
        assert_eq!(
            scrub(r"not read: C:\Users\Ada Lovelace\Music\a.mp3 (os error 2)"),
            "not read: <path>"
        );
        assert_eq!(
            scrub("asked https://mornye.example/search?q=song twice"),
            "asked <path>"
        );
        assert_eq!(
            scrub("guest 3 is gone: timed out at 192.168.1.20:4433, then [fe80::1c2a:3bff]:80"),
            "guest 3 is gone: timed out at <address> then <address>"
        );
        assert_eq!(
            scrub("no route to 6f02e8d0327b42d3e2e4ab2119af397344eb9fc5"),
            "no route to <id>"
        );
    }

    #[test]
    fn what_the_app_says_of_itself_is_kept_as_it_is() {
        for said in [
            "Playback: a room's track is heard +92 ms from the room: opened again",
            "Room: track 4 is not taken: 1048576 bytes",
            "Audio: 3 late callbacks (2 in background, worst +41 ms), 1 xruns",
            "Audio: output opened, 48000 Hz, 2 ch, f32",
            "Room: connection 2 came to nothing: it showed no invite within 10s",
        ] {
            assert_eq!(scrub(said), said);
        }
    }

    #[test]
    fn an_event_is_one_line_and_no_longer_than_it_may_be() {
        let scrubbed = scrub(&format!("first\nsecond {}", "word ".repeat(100)));
        assert!(scrubbed.starts_with("first second word"));
        assert_eq!(scrubbed.chars().count(), MOST_EVENT_CHARS + 1);
    }

    #[test]
    fn what_is_said_again_right_away_is_counted_not_repeated() {
        let mut log = Log::new();
        for second in 0..5 {
            log.note(Duration::from_secs(second), "Playback: waits");
        }
        log.note(Duration::from_secs(3_725), "Room: the room is closed");
        assert_eq!(log.events.len(), 2);
        let report = log.write("header", MOST_REPORT_CHARS);
        assert_eq!(
            report,
            "```\nheader\nevents, by time since start:\n\
             0:00:00 x5 until 0:00:04 Playback: waits\n\
             1:02:05 Room: the room is closed\n```"
        );
    }

    #[test]
    fn a_long_session_keeps_the_newest_and_fits_one_message() {
        let mut log = Log::new();
        for event in 0..1_000_u64 {
            log.note(
                Duration::from_secs(event * 10),
                &format!("Audio: {event} late callbacks (0 in background, worst +12 ms), 0 xruns"),
            );
        }
        assert_eq!(log.events.len(), MOST_EVENTS);
        let header = "618 Player 0.1.14 | windows x86_64 | 16 threads | up 2:46:40";
        let report = log.write(header, MOST_REPORT_CHARS);
        assert!(
            report.chars().count() <= MOST_REPORT_CHARS,
            "{}",
            report.len()
        );
        assert!(report.contains("Audio: 999 late callbacks"));
        assert!(!report.contains("Audio: 0 late callbacks"));
        assert!(report.contains("earlier not shown"));
        assert!(report.ends_with("```"));
    }

    #[test]
    fn the_choice_to_collect_round_trips_and_is_off_at_first() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nested/debug.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        for on in [true, false] {
            save_to(&path, on).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(on));
        }
        fs::write(&path, "618player-debug-v9\ncollect=on\n").unwrap();
        assert!(load_from(&path).is_err());
    }

    #[test]
    fn a_report_of_nothing_says_so() {
        assert_eq!(
            Log::new().write("header", MOST_REPORT_CHARS),
            "```\nheader\nevents: none\n```"
        );
    }
}
