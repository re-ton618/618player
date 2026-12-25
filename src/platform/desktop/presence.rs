//! Discord's Rich Presence: what plays, on the user's Discord profile as
//! "Listening to" with its title, artist, progress and album cover; a pause
//! shows as "Paused" with how long for, and after [`PAUSE_SHOWN`] the
//! activity comes down until something plays again. Discord
//! is spoken to over its local IPC (a named pipe on Windows, a Unix socket
//! elsewhere) on a thread of its own, so the app neither waits on Discord nor
//! needs it running; Discord takes the activity down as the app exits.
//!
//! Discord shows only artwork it can fetch, not a file's embedded one: the
//! cover is looked up once an album on Apple's iTunes Search (`curl`, which
//! Windows 10, macOS and Linux all have), and the app's icon shows without.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use super::media::NowPlaying;
use crate::library::values;
use crate::settings::YesOrNo;

/// The Discord application the activity is of: its name heads it
/// ("Listening to <name>") and its icon stands in for a missing cover. From
/// discord.com/developers/applications; empty, nothing is shown.
const CLIENT_ID: &str = "1575985731795427539";

/// Discord takes five activity updates in twenty seconds.
const MIN_GAP: Duration = Duration::from_secs(4);
/// How long to wait before looking for Discord again.
const RECONNECT: Duration = Duration::from_secs(15);
/// How long to wait after Discord turned the app away (a wrong client id).
const REFUSED: Duration = Duration::from_secs(600);
/// How long a pause shows before the activity comes down.
const PAUSE_SHOWN: Duration = Duration::from_secs(30);
/// Two starts (or pauses) this close are the same: what playing on drifts by.
const SAME_START_MS: u64 = 2_000;
/// A text field's length in Discord, in UTF-16 units.
const MIN_FIELD: usize = 2;
const MAX_FIELD: usize = 128;
/// The biggest reply read from Discord.
const MAX_FRAME: usize = 64 * 1024;
/// The activity's kind ("Listening to") and what the member list names
/// (its `details`, the title).
const LISTENING: u8 = 2;
const SHOWS_DETAILS: u8 = 2;

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

const HEADER: &str = "618player-discord-v1";
/// The choice's file: whether what plays is shown on Discord.
const CHOICE: YesOrNo = YesOrNo {
    header: HEADER,
    key: "shown",
    yes: "true",
    no: "false",
    called: "Discord presence choice",
};

/// What Discord is to show: the track (its position left at zero), and
/// where it is in time.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Wanted {
    now: NowPlaying,
    clock: Clock,
}

/// In Unix milliseconds: Discord counts on from them by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Clock {
    /// Playing: when it would have started had it played straight through
    /// (Discord shows progress).
    Started(u64),
    /// Paused since (Discord shows how long for).
    Paused(u64),
}

impl Wanted {
    /// `now` at `at_ms`; a track still paused keeps the pause `last` shows,
    /// whatever else (a seek) changed while paused.
    fn new(now: &NowPlaying, last: Option<&Self>, at_ms: u64) -> Self {
        let now_shown = NowPlaying {
            position_ms: 0,
            ..now.clone()
        };
        let clock = if now.playing {
            Clock::Started(at_ms.saturating_sub(now.position_ms))
        } else {
            match last {
                Some(Self {
                    now: last,
                    clock: Clock::Paused(since),
                }) if *last == now_shown => Clock::Paused(*since),
                _ => Clock::Paused(at_ms),
            }
        };
        Self {
            now: now_shown,
            clock,
        }
    }

    /// How long a pause has left to show at `at_ms`; none while playing.
    fn left(&self, at_ms: u64) -> Option<Duration> {
        match self.clock {
            Clock::Started(_) => None,
            Clock::Paused(since) => {
                Some(PAUSE_SHOWN.saturating_sub(Duration::from_millis(at_ms.saturating_sub(since))))
            }
        }
    }
}

struct Presence {
    /// The user's choice (Settings).
    shown: bool,
    /// What plays, to show once it is chosen again.
    last: Option<Wanted>,
    /// The thread that speaks to Discord, started as something first plays.
    worker: Option<Sender<Option<Wanted>>>,
}

static PRESENCE: Mutex<Option<Presence>> = Mutex::new(None);

/// Shows `now` as playing (or paused) on Discord, or nothing.
pub(crate) fn show(now: Option<&NowPlaying>) {
    let at_ms = unix_ms();
    with(|presence| {
        let wanted = now.map(|now| Wanted::new(now, presence.last.as_ref(), at_ms));
        presence.last.clone_from(&wanted);
        if presence.shown {
            presence.send(wanted);
        }
    });
}

/// Whether the user chose to show what plays on Discord (shown unless
/// they chose not to).
pub(crate) fn saved() -> bool {
    CHOICE
        .load_from(&choice_path())
        .ok()
        .flatten()
        .unwrap_or(true)
}

/// Shows what plays on Discord or takes it down, and keeps the choice.
pub(crate) fn choose(shown: bool) {
    if let Err(error) = CHOICE.save_to(&choice_path(), shown) {
        eprintln!("Discord presence choice save failed: {error}");
    }
    with(|presence| {
        if presence.shown != shown {
            presence.shown = shown;
            let wanted = if shown { presence.last.clone() } else { None };
            presence.send(wanted);
        }
    });
}

fn with<T>(f: impl FnOnce(&mut Presence) -> T) -> T {
    let mut presence = PRESENCE.lock().unwrap_or_else(PoisonError::into_inner);
    f(presence.get_or_insert_with(|| Presence {
        shown: saved(),
        last: None,
        worker: None,
    }))
}

impl Presence {
    fn send(&mut self, wanted: Option<Wanted>) {
        if CLIENT_ID.is_empty() {
            return;
        }
        if self.worker.is_none() {
            if wanted.is_none() {
                return;
            }
            let (orders, heard) = mpsc::channel();
            let spawned = thread::Builder::new()
                .name("discord-presence".into())
                .spawn(move || Worker::new().run(&heard));
            match spawned {
                Ok(_) => self.worker = Some(orders),
                Err(error) => {
                    eprintln!("Discord presence unavailable: {error}");
                    return;
                }
            }
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.send(wanted).is_err())
        {
            self.worker = None;
        }
    }
}

fn choice_path() -> PathBuf {
    super::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/discord-v1.txt")
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Discord's end of the IPC.
trait Ipc: Read + Write + Send {}
impl<T: Read + Write + Send> Ipc for T {}

struct Worker {
    ipc: Option<Box<dyn Ipc>>,
    /// When Discord may be looked for again.
    retry_at: Instant,
    /// When Discord was last told something.
    sent_at: Option<Instant>,
    /// What Discord shows.
    shown: Option<Wanted>,
    /// An album's (or a lone track's) cover, or none found.
    covers: HashMap<String, Option<String>>,
    nonce: u64,
}

impl Worker {
    fn new() -> Self {
        Self {
            ipc: None,
            retry_at: Instant::now(),
            sent_at: None,
            shown: None,
            covers: HashMap::new(),
            nonce: 0,
        }
    }

    /// Tells Discord the latest it was asked, no faster than it takes it,
    /// and takes a pause down once it has shown long enough.
    fn run(mut self, orders: &Receiver<Option<Wanted>>) {
        // The latest order, until Discord shows it.
        let mut pending: Option<Option<Wanted>> = None;
        // When the pause last ordered comes down.
        let mut lapse: Option<Instant> = None;
        loop {
            let now = Instant::now();
            let timeout = pending
                .as_ref()
                .map(|_| self.wait())
                .into_iter()
                .chain(lapse.map(|at| at.saturating_duration_since(now)))
                .min();
            let received = match timeout {
                None => orders.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(timeout) => orders.recv_timeout(timeout),
            };
            match received {
                Ok(order) => {
                    let left = order.as_ref().and_then(|wanted| wanted.left(unix_ms()));
                    lapse = left.map(|left| Instant::now() + left);
                    pending = Some(order);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if lapse.is_some_and(|at| at <= Instant::now()) {
                lapse = None;
                pending = Some(None);
            }
            if self.wait().is_zero()
                && let Some(order) = &pending
                && self.apply(order)
            {
                pending = None;
            }
        }
    }

    fn wait(&self) -> Duration {
        let now = Instant::now();
        let mut ready = self.sent_at.map_or(now, |at| at + MIN_GAP);
        if self.ipc.is_none() {
            ready = ready.max(self.retry_at);
        }
        ready.saturating_duration_since(now)
    }

    /// Shows `order`; false when Discord could not be told.
    fn apply(&mut self, order: &Option<Wanted>) -> bool {
        if same(order, &self.shown) {
            return true;
        }
        if self.ipc.is_none() {
            if order.is_none() {
                self.shown = None;
                return true;
            }
            match connect() {
                Ok(ipc) => self.ipc = Some(ipc),
                Err(error) => {
                    let refused = error.kind() == io::ErrorKind::InvalidData;
                    if error.kind() != io::ErrorKind::NotFound {
                        eprintln!("Discord presence: {error}");
                    }
                    self.retry_at = Instant::now() + if refused { REFUSED } else { RECONNECT };
                    return false;
                }
            }
        }
        let activity = order.as_ref().map(|wanted| self.activity(wanted));
        if let Err(error) = self.set_activity(activity) {
            eprintln!("Discord presence: {error}");
            self.ipc = None;
            self.shown = None;
            self.retry_at = Instant::now() + RECONNECT;
            return false;
        }
        self.sent_at = Some(Instant::now());
        self.shown.clone_from(order);
        true
    }

    fn activity(&mut self, wanted: &Wanted) -> Value {
        let now = &wanted.now;
        let mut activity = json!({
            "type": LISTENING,
            "status_display_type": SHOWS_DETAILS,
            "details": field(&now.title),
        });
        match (wanted.clock, &now.artist) {
            (Clock::Started(_), Some(artist)) => activity["state"] = field(artist).into(),
            (Clock::Started(_), None) => {}
            (Clock::Paused(_), Some(artist)) => {
                activity["state"] = field(&format!("Paused \u{b7} {artist}")).into();
            }
            (Clock::Paused(_), None) => activity["state"] = "Paused".into(),
        }
        match wanted.clock {
            Clock::Started(start) => {
                if let Some(duration) = now.duration_ms.filter(|&duration| duration > 0) {
                    activity["timestamps"] = json!({ "start": start, "end": start + duration });
                }
            }
            // No end: Discord counts how long it has been paused.
            Clock::Paused(since) => activity["timestamps"] = json!({ "start": since }),
        }
        let mut assets = Map::new();
        if let Some(cover) = self.cover(now) {
            assets.insert("large_image".into(), cover.into());
        }
        if let Some(album) = &now.album {
            assets.insert("large_text".into(), field(album).into());
        }
        if !assets.is_empty() {
            activity["assets"] = Value::Object(assets);
        }
        activity
    }

    fn cover(&mut self, now: &NowPlaying) -> Option<String> {
        let (entity, name, wanted) = match &now.album {
            Some(album) => ("album", "collectionName", album),
            None => ("song", "trackName", &now.title),
        };
        // A shop has an album under one name, not under everyone's on it.
        let artist = now.artist.as_deref().and_then(|artist| values::split(artist).next());
        let key = format!("{}\0{entity}\0{wanted}", artist.unwrap_or_default()).to_lowercase();
        self.covers
            .entry(key)
            .or_insert_with(|| look_up(artist, entity, name, wanted))
            .clone()
    }

    fn set_activity(&mut self, activity: Option<Value>) -> io::Result<()> {
        let ipc = self.ipc.as_deref_mut().ok_or(io::ErrorKind::NotConnected)?;
        self.nonce += 1;
        let nonce = self.nonce.to_string();
        let command = json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": activity },
            "nonce": nonce,
        });
        write_frame(ipc, FRAME, &command)?;
        loop {
            match read_frame(ipc)? {
                (PING, body) => write_frame(ipc, PONG, &body)?,
                (CLOSE, body) => return Err(io::Error::other(format!("Discord closed: {body}"))),
                (FRAME, reply) if reply["nonce"] == nonce => {
                    if reply["evt"] == "ERROR" {
                        eprintln!("Discord presence refused: {}", reply["data"]["message"]);
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
    }
}

/// Whether Discord, showing `a`, shows `b` too.
fn same(a: &Option<Wanted>, b: &Option<Wanted>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.now == b.now
                && match (a.clock, b.clock) {
                    (Clock::Started(a), Clock::Started(b))
                    | (Clock::Paused(a), Clock::Paused(b)) => a.abs_diff(b) <= SAME_START_MS,
                    _ => false,
                }
        }
        _ => false,
    }
}

/// A text as Discord takes it: 2 to 128 UTF-16 units.
fn field(value: &str) -> String {
    let value = value.trim();
    let mut field = String::new();
    if value.encode_utf16().count() <= MAX_FIELD {
        field.push_str(value);
    } else {
        let mut units = 0;
        for c in value.chars() {
            units += c.len_utf16();
            if units > MAX_FIELD - 1 {
                break;
            }
            field.push(c);
        }
        field.push('\u{2026}');
    }
    while field.encode_utf16().count() < MIN_FIELD {
        field.push('\u{200B}');
    }
    field
}

fn connect() -> io::Result<Box<dyn Ipc>> {
    let mut ipc = open()?;
    write_frame(
        ipc.as_mut(),
        HANDSHAKE,
        &json!({ "v": 1, "client_id": CLIENT_ID }),
    )?;
    match read_frame(ipc.as_mut())? {
        (FRAME, reply) if reply["evt"] == "READY" => Ok(ipc),
        (_, reply) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Discord refused the app: {reply}"),
        )),
    }
}

#[cfg(windows)]
fn open() -> io::Result<Box<dyn Ipc>> {
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for n in 0..10 {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!(r"\\.\pipe\discord-ipc-{n}"))
        {
            Ok(pipe) => return Ok(Box::new(pipe)),
            Err(error) => last = error,
        }
    }
    Err(last)
}

#[cfg(unix)]
fn open() -> io::Result<Box<dyn Ipc>> {
    use std::os::unix::net::UnixStream;

    let roots = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .chain([PathBuf::from("/tmp")]);
    // Discord itself, then as Flatpak and Snap keep it, then Vesktop's.
    let homes = [
        "",
        "app/com.discordapp.Discord",
        "snap.discord",
        ".flatpak/dev.vencord.Vesktop/xdg-run",
    ];
    for root in roots {
        for home in homes {
            for n in 0..10 {
                if let Ok(socket) =
                    UnixStream::connect(root.join(home).join(format!("discord-ipc-{n}")))
                {
                    return Ok(Box::new(socket));
                }
            }
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

fn write_frame(ipc: &mut dyn Ipc, op: u32, body: &Value) -> io::Result<()> {
    let body = body.to_string();
    let length = u32::try_from(body.len()).map_err(io::Error::other)?;
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend(op.to_le_bytes());
    frame.extend(length.to_le_bytes());
    frame.extend(body.as_bytes());
    ipc.write_all(&frame)?;
    ipc.flush()
}

fn read_frame(ipc: &mut dyn Ipc) -> io::Result<(u32, Value)> {
    let mut header = [0; 8];
    ipc.read_exact(&mut header)?;
    let [a, b, c, d, e, f, g, h] = header;
    let op = u32::from_le_bytes([a, b, c, d]);
    let length = usize::try_from(u32::from_le_bytes([e, f, g, h])).map_err(io::Error::other)?;
    if length > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Discord's reply is too long",
        ));
    }
    let mut body = vec![0; length];
    ipc.read_exact(&mut body)?;
    Ok((op, serde_json::from_slice(&body).map_err(io::Error::other)?))
}

/// The cover of `wanted` (an album, or a song) by `artist` on iTunes.
fn look_up(artist: Option<&str>, entity: &str, name: &str, wanted: &str) -> Option<String> {
    let term = artist.map_or_else(|| wanted.to_owned(), |artist| format!("{artist} {wanted}"));
    let mut curl = Command::new("curl");
    curl.args([
        "--silent",
        "--fail",
        "--location",
        "--max-time",
        "5",
        "--get",
    ])
    .arg("https://itunes.apple.com/search")
    .arg("--data-urlencode")
    .arg(format!("term={term}"))
    .args(["--data", "media=music", "--data", "limit=10", "--data"])
    .arg(format!("entity={entity}"))
    .stdin(Stdio::null())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// No console flashes up for it.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        curl.creation_flags(CREATE_NO_WINDOW);
    }
    let output = curl
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let found: Value = serde_json::from_slice(&output.stdout).ok()?;
    cover_in(&found, name, wanted, artist)
}

/// The first result named `wanted` by `artist`, its cover at 512 pixels.
fn cover_in(found: &Value, name: &str, wanted: &str, artist: Option<&str>) -> Option<String> {
    let wanted = folded(wanted);
    if wanted.is_empty() {
        return None;
    }
    let artist = artist.map(folded);
    let alike =
        |a: &str, b: &str| !a.is_empty() && !b.is_empty() && (a.contains(b) || b.contains(a));
    found["results"].as_array()?.iter().find(|result| {
        alike(&folded(result[name].as_str().unwrap_or_default()), &wanted)
            && artist.as_deref().is_none_or(|artist| {
                artist.is_empty()
                    || alike(
                        &folded(result["artistName"].as_str().unwrap_or_default()),
                        artist,
                    )
            })
    })?["artworkUrl100"]
        .as_str()
        .map(|url| url.replace("100x100bb", "512x512bb"))
}

/// Letters and digits alone, lowercase: names as both sides spell them.
fn folded(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn wanted(clock: Clock) -> Option<Wanted> {
        Some(Wanted {
            now: NowPlaying {
                title: "Song".into(),
                artist: Some("Artist".into()),
                album: Some("Album".into()),
                path: PathBuf::from("song.flac"),
                modified_ns: 0,
                duration_ms: Some(200_000),
                position_ms: 0,
                playing: matches!(clock, Clock::Started(_)),
                waiting: false,
            },
            clock,
        })
    }

    #[test]
    fn fields_are_kept_to_discords_lengths() {
        assert_eq!(field("  Song "), "Song");
        assert_eq!(field("A").encode_utf16().count(), MIN_FIELD);
        let long = field(&"x".repeat(300));
        assert_eq!(long.encode_utf16().count(), MAX_FIELD);
        assert!(long.ends_with('\u{2026}'));
        let emoji = field(&"\u{1F3B5}".repeat(100));
        assert!(emoji.encode_utf16().count() <= MAX_FIELD);
    }

    #[test]
    fn playing_on_is_not_told_again_but_a_seek_or_a_pause_is() {
        let started = |ms| wanted(Clock::Started(ms));
        assert!(same(&started(10_000), &started(11_500)));
        assert!(!same(&started(10_000), &started(40_000)));
        assert!(!same(&started(10_000), &wanted(Clock::Paused(10_000))));
        assert!(!same(&wanted(Clock::Paused(10_000)), &None));
        assert!(same(&None, &None));
    }

    #[test]
    fn a_pause_keeps_its_start_until_it_plays_again() {
        let mut now = wanted(Clock::Paused(0)).unwrap().now;
        let paused = Wanted::new(&now, None, 50_000);
        assert_eq!(paused.clock, Clock::Paused(50_000));
        now.position_ms = 90_000;
        let seeked = Wanted::new(&now, Some(&paused), 60_000);
        assert_eq!(seeked.clock, Clock::Paused(50_000));
        now.playing = true;
        let resumed = Wanted::new(&now, Some(&seeked), 200_000);
        assert_eq!(resumed.clock, Clock::Started(110_000));
        now.playing = false;
        let repaused = Wanted::new(&now, Some(&resumed), 210_000);
        assert_eq!(repaused.clock, Clock::Paused(210_000));
        now.title = "Other".into();
        let other = Wanted::new(&now, Some(&repaused), 215_000);
        assert_eq!(other.clock, Clock::Paused(215_000));
    }

    #[test]
    fn a_pause_shows_for_thirty_seconds_and_playing_for_good() {
        let paused = wanted(Clock::Paused(100_000)).unwrap();
        assert_eq!(paused.left(100_000), Some(PAUSE_SHOWN));
        assert_eq!(paused.left(120_000), Some(Duration::from_secs(10)));
        assert_eq!(paused.left(130_000), Some(Duration::ZERO));
        assert_eq!(paused.left(500_000), Some(Duration::ZERO));
        assert_eq!(wanted(Clock::Started(100_000)).unwrap().left(500_000), None);
    }

    #[test]
    fn a_cover_is_looked_up_by_the_first_of_several_artists_and_all_are_shown() {
        let mut worker = Worker::new();
        worker
            .covers
            .insert("artist\0album\0album".into(), Some("https://cover".into()));
        let mut wanted = wanted(Clock::Started(1_000)).unwrap();
        wanted.now.artist = Some("Artist; Guest".into());
        let activity = worker.activity(&wanted);
        assert_eq!(activity["assets"]["large_image"], "https://cover");
        assert_eq!(activity["state"], "Artist; Guest");
        assert_eq!(worker.covers.len(), 1);
    }

    #[test]
    fn the_activity_shows_the_track_its_progress_and_its_album() {
        let mut worker = Worker::new();
        worker
            .covers
            .insert("artist\0album\0album".into(), Some("https://cover".into()));
        let activity = worker.activity(&wanted(Clock::Started(1_000)).unwrap());
        assert_eq!(activity["type"], 2);
        assert_eq!(activity["details"], "Song");
        assert_eq!(activity["state"], "Artist");
        assert_eq!(activity["timestamps"]["start"], 1_000);
        assert_eq!(activity["timestamps"]["end"], 201_000);
        assert_eq!(activity["assets"]["large_image"], "https://cover");
        assert_eq!(activity["assets"]["large_text"], "Album");
        let paused = worker.activity(&wanted(Clock::Paused(5_000)).unwrap());
        assert_eq!(paused["state"], "Paused \u{b7} Artist");
        assert_eq!(paused["timestamps"]["start"], 5_000);
        assert!(paused["timestamps"].get("end").is_none());
    }

    #[test]
    fn frames_are_an_op_a_length_and_json() {
        let mut ipc = Cursor::new(Vec::new());
        write_frame(&mut ipc, FRAME, &json!({ "evt": "READY" })).unwrap();
        assert_eq!(&ipc.get_ref()[..8], &[1, 0, 0, 0, 15, 0, 0, 0]);
        ipc.set_position(0);
        assert_eq!(
            read_frame(&mut ipc).unwrap(),
            (FRAME, json!({ "evt": "READY" }))
        );
    }

    #[test]
    fn the_cover_is_the_matching_albums_at_512_pixels() {
        let found = json!({ "results": [
            { "collectionName": "Other", "artistName": "Artist", "artworkUrl100": "https://a/100x100bb.jpg" },
            { "collectionName": "Album (Deluxe Edition)", "artistName": "Artist", "artworkUrl100": "https://b/100x100bb.jpg" },
        ]});
        assert_eq!(
            cover_in(
                &found,
                "collectionName",
                "Album",
                Some("Artist feat. Someone")
            )
            .as_deref(),
            Some("https://b/512x512bb.jpg")
        );
        assert_eq!(
            cover_in(&found, "collectionName", "Album", Some("Nobody")),
            None
        );
        assert_eq!(cover_in(&found, "collectionName", "!!", None), None);
    }

    #[test]
    fn the_choice_round_trips() {
        assert_eq!(CHOICE.parse(&format!("{HEADER}\nshown=false\n")).ok(), Some(false));
        assert_eq!(CHOICE.parse(&format!("{HEADER}\nshown=true\n")).ok(), Some(true));
        assert_eq!(CHOICE.parse("618player-discord-v9\nshown=false\n").ok(), None);
    }

    #[test]
    fn the_choice_is_written_and_read_as_the_file_has_always_been() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("discord.txt");
        for (shown, written) in [
            (true, "618player-discord-v1\nshown=true\n"),
            (false, "618player-discord-v1\nshown=false\n"),
        ] {
            CHOICE.save_to(&path, shown).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), written.as_bytes());
            assert_eq!(CHOICE.parse(written).unwrap(), shown);
        }
    }
}
