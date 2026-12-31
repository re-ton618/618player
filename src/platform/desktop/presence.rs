//! Discord's Rich Presence: what plays, on the user's Discord profile as
//! "Listening to", by the user's [`Preferences`]: which lines, the album's
//! cover, the progress, and how long a pause shows (as "Paused", with how
//! long for) before the activity comes down until something plays again.
//! Discord is spoken to over its local IPC (a named pipe on Windows, a Unix
//! socket elsewhere) on a thread of its own, so the app neither waits on
//! Discord nor needs it running. The thread starts as something first plays
//! and ends as the user turns this off; Discord takes the activity down as
//! the IPC closes, then or as the app exits.
//!
//! Discord shows only artwork it can fetch, not a file's embedded one: the
//! cover is looked up once an album on Apple's iTunes Search (`curl`, which
//! Windows 10, macOS and Linux all have), and the app's icon shows without.
//! With the cover turned off nothing is looked up.

use std::collections::hash_map::{Entry, HashMap};
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use super::media::NowPlaying;
use crate::library::values;
use crate::status::discord::{self, Line, Member, Preferences};

/// The Discord application the activity is of: its name heads it
/// ("Listening to <name>") and its icon stands in for a missing cover. From
/// discord.com/developers/applications; empty, nothing is shown.
const CLIENT_ID: &str = "1575985731795427539";

/// Discord takes five activity updates in twenty seconds; a test's Discord
/// takes more.
const MIN_GAP: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 4_000 });
/// How long to wait before looking for Discord again.
const RECONNECT: Duration = Duration::from_secs(15);
/// How long to wait after Discord turned the app away (a wrong client id).
const REFUSED: Duration = Duration::from_secs(600);
/// How long Discord may take to answer: a stuck one must not keep the
/// thread from ending.
const PATIENCE: Duration = Duration::from_secs(5);
/// Two starts (or pauses) this close are the same: what playing on drifts by.
const SAME_START_MS: u64 = 2_000;
/// A text field's length in Discord, in UTF-16 units.
const MIN_FIELD: usize = 2;
const MAX_FIELD: usize = 128;
/// The biggest reply read from Discord.
const MAX_FRAME: usize = 64 * 1024;
/// The activity's kind ("Listening to") and what the member list names.
const LISTENING: u8 = 2;
const SHOWS_NAME: u8 = 0;
const SHOWS_STATE: u8 = 1;
const SHOWS_DETAILS: u8 = 2;

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

/// What Discord can be told of a song: a change of anything else about it
/// is none to Discord.
#[derive(Debug, PartialEq, Eq)]
struct Song {
    title: String,
    artist: Option<String>,
    album: Option<String>,
    duration_ms: Option<u64>,
}

impl Song {
    fn of(now: &NowPlaying) -> Self {
        Self {
            title: now.title.clone(),
            artist: now.artist.clone(),
            album: now.album.clone(),
            duration_ms: now.duration_ms,
        }
    }

    fn is(&self, now: &NowPlaying) -> bool {
        self.title == now.title
            && self.artist == now.artist
            && self.album == now.album
            && self.duration_ms == now.duration_ms
    }

    fn says(&self, line: Line) -> Option<&str> {
        match line {
            Line::Title => Some(&self.title),
            Line::Artist => self.artist.as_deref(),
            Line::Album => self.album.as_deref(),
        }
    }

    /// Discord's three lines by `lines`. One the song has nothing for stays
    /// empty, but never the first, which Discord needs: the next that says
    /// something moves up, and failing all, the title is said.
    fn lines(&self, lines: &[Line]) -> [Option<&str>; 3] {
        let mut said = [None; 3];
        for (said, line) in said.iter_mut().zip(lines) {
            *said = self.says(*line);
        }
        if said[0].is_none() {
            said[0] = said.iter_mut().find_map(Option::take).or(Some(&self.title));
        }
        said
    }

    /// What its cover is looked up by: the artist, iTunes' kind of thing and
    /// the field that names it, and the name.
    fn cover_of(&self) -> (Option<&str>, &'static str, &'static str, &str) {
        let (entity, name, wanted) = match &self.album {
            Some(album) => ("album", "collectionName", album),
            None => ("song", "trackName", &self.title),
        };
        // A shop has an album under one name, not under everyone's on it.
        let artist = self.artist.as_deref().and_then(|artist| values::split(artist).next());
        (artist, entity, name, wanted)
    }

    /// The album (or lone track) its cover is kept under.
    fn cover_key(&self) -> String {
        let (artist, entity, _, wanted) = self.cover_of();
        format!("{}\0{entity}\0{wanted}", artist.unwrap_or_default()).to_lowercase()
    }
}

/// What Discord is to show: the song, and where it is in time.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Wanted {
    song: Arc<Song>,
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
        let last = last.filter(|last| last.song.is(now));
        let clock = if now.playing {
            Clock::Started(at_ms.saturating_sub(now.position_ms))
        } else {
            match last {
                Some(Self {
                    clock: Clock::Paused(since),
                    ..
                }) => Clock::Paused(*since),
                _ => Clock::Paused(at_ms),
            }
        };
        Self {
            song: last.map_or_else(|| Arc::new(Song::of(now)), |last| Arc::clone(&last.song)),
            clock,
        }
    }
}

/// What the thread is to show, and by which preferences.
#[derive(Debug, Clone)]
struct Order {
    wanted: Wanted,
    by: Arc<Preferences>,
}

impl Order {
    /// How long a pause has left to show at `at_ms`; none while playing, or
    /// for as long as it lasts.
    fn left(&self, at_ms: u64) -> Option<Duration> {
        let Clock::Paused(since) = self.wanted.clock else {
            return None;
        };
        let paused = Duration::from_millis(at_ms.saturating_sub(since));
        Some(self.by.paused.shows_for()?.saturating_sub(paused))
    }
}

/// How Discord is reached.
type Connect = fn() -> io::Result<Box<dyn Ipc>>;

struct Presence {
    /// The user's choices (Settings).
    preferences: Arc<Preferences>,
    /// What plays, to show once that is turned on again.
    last: Option<Wanted>,
    connect: Connect,
    /// The thread that speaks to Discord, started as something first plays.
    worker: Option<Running>,
    /// The thread before it, told to end: the next speaks only once it has.
    leaving: Option<JoinHandle<Option<Instant>>>,
}

struct Running {
    /// Dropped, the thread ends.
    orders: Sender<Option<Order>>,
    /// Gives when Discord was last told something.
    thread: JoinHandle<Option<Instant>>,
}

static PRESENCE: Mutex<Option<Presence>> = Mutex::new(None);

/// Shows `now` as playing (or paused) on Discord, or nothing.
pub(crate) fn show(now: Option<&NowPlaying>) {
    let at_ms = unix_ms();
    with(|presence| presence.show(now, at_ms));
}

/// Shows what plays by `preferences` from now on, or takes it down, and
/// keeps them.
pub(crate) fn choose(preferences: Preferences) {
    discord::save(&preferences);
    with(|presence| presence.choose(preferences));
}

fn with(f: impl FnOnce(&mut Presence)) {
    let mut presence = PRESENCE.lock().unwrap_or_else(PoisonError::into_inner);
    f(presence.get_or_insert_with(|| Presence::new(discord::saved(), connect)));
}

impl Presence {
    fn new(preferences: Preferences, connect: Connect) -> Self {
        Self {
            preferences: Arc::new(preferences),
            last: None,
            connect,
            worker: None,
            leaving: None,
        }
    }

    fn show(&mut self, now: Option<&NowPlaying>, at_ms: u64) {
        self.last = now.map(|now| Wanted::new(now, self.last.as_ref(), at_ms));
        if self.preferences.shown {
            self.send();
        }
    }

    fn choose(&mut self, preferences: Preferences) {
        if *self.preferences == preferences {
            return;
        }
        self.preferences = Arc::new(preferences);
        if self.preferences.shown {
            self.send();
        } else {
            self.stop();
        }
    }

    /// Has the thread show what plays, starting it if there is something to
    /// show.
    fn send(&mut self) {
        if CLIENT_ID.is_empty() {
            return;
        }
        let order = self.last.clone().map(|wanted| Order {
            wanted,
            by: Arc::clone(&self.preferences),
        });
        if self.worker.is_none() {
            if order.is_none() {
                return;
            }
            let (orders, heard) = mpsc::channel();
            let connect = self.connect;
            let leaving = self.leaving.take();
            let spawned = thread::Builder::new()
                .name("discord-presence".into())
                .spawn(move || {
                    // Closing after this one spoke, the one before would take
                    // down what this one shows.
                    let sent_at = leaving.and_then(|thread| thread.join().ok()).flatten();
                    Worker::new(connect, sent_at).run(&heard)
                });
            match spawned {
                Ok(thread) => self.worker = Some(Running { orders, thread }),
                Err(error) => {
                    eprintln!("Discord presence unavailable: {error}");
                    return;
                }
            }
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.orders.send(order).is_err())
        {
            self.stop();
        }
    }

    /// Has the thread end, and Discord take down what it showed.
    fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.leaving = Some(worker.thread);
        }
    }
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
    connect: Connect,
    ipc: Option<Box<dyn Ipc>>,
    /// When Discord may be looked for again.
    retry_at: Instant,
    /// When Discord was last told something.
    sent_at: Option<Instant>,
    /// What Discord shows.
    shown: Option<Order>,
    /// An album's (or a lone track's) cover, or none found.
    covers: HashMap<String, Option<String>>,
    nonce: u64,
}

impl Worker {
    fn new(connect: Connect, sent_at: Option<Instant>) -> Self {
        Self {
            connect,
            ipc: None,
            retry_at: Instant::now(),
            sent_at,
            shown: None,
            covers: HashMap::new(),
            nonce: 0,
        }
    }

    /// Tells Discord the latest it was asked, no faster than it takes it,
    /// and takes a pause down once it has shown long enough. Ends, whatever
    /// was still to be told, as the orders do; gives when Discord was last
    /// told something.
    fn run(mut self, orders: &Receiver<Option<Order>>) -> Option<Instant> {
        // The latest order, until Discord shows it.
        let mut pending: Option<Option<Order>> = None;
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
                Ok(mut order) => {
                    loop {
                        match orders.try_recv() {
                            Ok(newer) => order = newer,
                            Err(TryRecvError::Empty) => break,
                            Err(TryRecvError::Disconnected) => return self.sent_at,
                        }
                    }
                    let left = order.as_ref().and_then(|order| order.left(unix_ms()));
                    lapse = left.map(|left| Instant::now() + left);
                    pending = Some(order);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return self.sent_at,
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

    /// Shows `order`; false when Discord is yet to be told: it could not be,
    /// or a cover was looked up, which takes long enough for another order
    /// (or the end of them) to have come first.
    fn apply(&mut self, order: &Option<Order>) -> bool {
        if same(order, &self.shown) {
            return true;
        }
        if self.ipc.is_none() {
            if order.is_none() {
                self.shown = None;
                return true;
            }
            match (self.connect)() {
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
        if let Some(order) = order
            && order.by.cover
            && self.finds_cover(&order.wanted.song)
        {
            return false;
        }
        let activity = order.as_ref().map(|order| self.activity(order));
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

    fn activity(&self, order: &Order) -> Value {
        let Order { wanted, by } = order;
        let song = &wanted.song;
        let [details, state, beside] = song.lines(&by.lines);
        let state = match (wanted.clock, state) {
            (Clock::Started(_), state) => state.map(field),
            (Clock::Paused(_), Some(state)) => Some(field(&format!("Paused \u{b7} {state}"))),
            (Clock::Paused(_), None) => Some("Paused".into()),
        };
        let mut activity = json!({
            "type": LISTENING,
            "status_display_type": match by.member {
                Member::Second if state.is_some() => SHOWS_STATE,
                Member::First | Member::Second => SHOWS_DETAILS,
                Member::App => SHOWS_NAME,
            },
            "details": details.map(field),
        });
        if let Some(state) = state {
            activity["state"] = state.into();
        }
        if by.progress {
            match wanted.clock {
                Clock::Started(start) => {
                    if let Some(duration) = song.duration_ms.filter(|&duration| duration > 0) {
                        activity["timestamps"] = json!({ "start": start, "end": start + duration });
                    }
                }
                // No end: Discord counts how long it has been paused.
                Clock::Paused(since) => activity["timestamps"] = json!({ "start": since }),
            }
        }
        let mut assets = Map::new();
        if by.cover
            && let Some(Some(cover)) = self.covers.get(&song.cover_key())
        {
            assets.insert("large_image".into(), cover.as_str().into());
        }
        if let Some(beside) = beside {
            assets.insert("large_text".into(), field(beside).into());
        }
        if !assets.is_empty() {
            activity["assets"] = Value::Object(assets);
        }
        activity
    }

    /// Looks the song's cover up; false when that was done before.
    fn finds_cover(&mut self, song: &Song) -> bool {
        let Entry::Vacant(cover) = self.covers.entry(song.cover_key()) else {
            return false;
        };
        let (artist, entity, name, wanted) = song.cover_of();
        cover.insert(look_up(artist, entity, name, wanted));
        true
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
fn same(a: &Option<Order>, b: &Option<Order>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.wanted.song == b.wanted.song
                && a.by == b.by
                && match (a.wanted.clock, b.wanted.clock) {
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
            Ok(pipe) => return Ok(Box::new(Pipe(pipe))),
            Err(error) => last = error,
        }
    }
    Err(last)
}

/// Discord's pipe, read no longer than [`PATIENCE`]: a file has no time limit
/// of its own, as a socket has.
#[cfg(windows)]
struct Pipe(std::fs::File);

#[cfg(windows)]
impl Pipe {
    /// Whether there is something to read, so that reading does not wait.
    fn has_answer(&self) -> io::Result<bool> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Pipes::PeekNamedPipe;

        let mut waiting = 0;
        // SAFETY: the handle is the open pipe's, and `waiting` outlives the
        // call; nothing else is written.
        unsafe {
            PeekNamedPipe(
                HANDLE(self.0.as_raw_handle()),
                None,
                0,
                None,
                Some(&raw mut waiting),
                None,
            )
        }?;
        Ok(waiting > 0)
    }
}

#[cfg(windows)]
impl Read for Pipe {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        /// How often an answer is looked for.
        const LOOK: Duration = Duration::from_millis(10);

        // An empty read (a frame without a body) has nothing to wait for.
        if into.is_empty() {
            return Ok(0);
        }
        let deadline = Instant::now() + PATIENCE;
        while !self.has_answer()? {
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(LOOK);
        }
        self.0.read(into)
    }
}

#[cfg(windows)]
impl Write for Pipe {
    fn write(&mut self, frame: &[u8]) -> io::Result<usize> {
        self.0.write(frame)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(unix)]
fn open() -> io::Result<Box<dyn Ipc>> {
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;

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
                    socket.set_read_timeout(Some(PATIENCE))?;
                    socket.set_write_timeout(Some(PATIENCE))?;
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
    let output = super::curl(5)
        .args(["--get", "https://itunes.apple.com/search", "--data-urlencode"])
        .arg(format!("term={term}"))
        .args(["--data", "media=music", "--data", "limit=10", "--data"])
        .arg(format!("entity={entity}"))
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
    use std::path::PathBuf;

    use super::*;
    use crate::status::{Credits, Paused};

    fn playing() -> NowPlaying {
        NowPlaying {
            title: "Song".into(),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            path: PathBuf::from("song.flac"),
            modified_ns: 0,
            duration_ms: Some(200_000),
            position_ms: 0,
            playing: true,
            waiting: false,
            credits: None,
        }
    }

    fn order_of(now: &NowPlaying, clock: Clock, by: Preferences) -> Order {
        Order {
            wanted: Wanted {
                song: Arc::new(Song::of(now)),
                clock,
            },
            by: Arc::new(by),
        }
    }

    fn order(clock: Clock) -> Order {
        order_of(&playing(), clock, Preferences::default())
    }

    fn no_discord() -> io::Result<Box<dyn Ipc>> {
        Err(io::ErrorKind::NotFound.into())
    }

    /// A thread that knows the album's cover.
    fn worker() -> Worker {
        let mut worker = Worker::new(no_discord, None);
        worker
            .covers
            .insert("artist\0album\0album".into(), Some("https://cover".into()));
        worker
    }

    /// The activity of `now` a second into 1970, `by` these preferences.
    fn activity(now: &NowPlaying, by: Preferences) -> Value {
        worker().activity(&order_of(now, Clock::Started(1_000), by))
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
        let started = |ms| Some(order(Clock::Started(ms)));
        let paused = Some(order(Clock::Paused(10_000)));
        assert!(same(&started(10_000), &started(11_500)));
        assert!(!same(&started(10_000), &started(40_000)));
        assert!(!same(&started(10_000), &paused));
        assert!(!same(&paused, &None));
        assert!(same(&None, &None));
    }

    #[test]
    fn a_changed_setting_is_told_of_the_same_song() {
        let changed = Preferences {
            progress: false,
            ..Preferences::default()
        };
        assert!(!same(
            &Some(order(Clock::Started(10_000))),
            &Some(order_of(&playing(), Clock::Started(10_000), changed)),
        ));
    }

    #[test]
    fn what_only_vrchat_is_told_neither_resends_nor_restarts_a_pause() {
        let mut now = playing();
        now.playing = false;
        let paused = Wanted::new(&now, None, 50_000);
        now.credits = Some(Box::new(Credits {
            genre: Some("Genre".into()),
            ..Credits::default()
        }));
        assert_eq!(Wanted::new(&now, Some(&paused), 60_000), paused);
    }

    #[test]
    fn a_pause_keeps_its_start_until_it_plays_again() {
        let mut now = playing();
        now.playing = false;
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
        let paused = order(Clock::Paused(100_000));
        assert_eq!(paused.left(100_000), Some(Duration::from_secs(30)));
        assert_eq!(paused.left(120_000), Some(Duration::from_secs(10)));
        assert_eq!(paused.left(130_000), Some(Duration::ZERO));
        assert_eq!(paused.left(500_000), Some(Duration::ZERO));
        assert_eq!(order(Clock::Started(100_000)).left(500_000), None);
    }

    #[test]
    fn a_pause_comes_down_at_once_or_never_as_chosen() {
        let left = |paused, clock| {
            let by = Preferences {
                paused,
                ..Preferences::default()
            };
            order_of(&playing(), clock, by).left(100_000)
        };
        assert_eq!(
            left(Paused::Hidden, Clock::Paused(100_000)),
            Some(Duration::ZERO)
        );
        assert_eq!(left(Paused::Hidden, Clock::Started(0)), None);
        assert_eq!(left(Paused::Kept, Clock::Paused(0)), None);
    }

    #[test]
    fn a_cover_is_looked_up_by_the_first_of_several_artists_and_all_are_shown() {
        let mut now = playing();
        now.artist = Some("Artist; Guest".into());
        let activity = activity(&now, Preferences::default());
        assert_eq!(activity["assets"]["large_image"], "https://cover");
        assert_eq!(activity["state"], "Artist; Guest");
    }

    #[test]
    fn the_activity_shows_the_track_its_progress_and_its_album() {
        let shown = |clock| worker().activity(&order(clock));
        assert_eq!(
            shown(Clock::Started(1_000)),
            json!({
                "type": 2,
                "status_display_type": 2,
                "details": "Song",
                "state": "Artist",
                "timestamps": { "start": 1_000, "end": 201_000 },
                "assets": { "large_image": "https://cover", "large_text": "Album" },
            })
        );
        assert_eq!(
            shown(Clock::Paused(5_000)),
            json!({
                "type": 2,
                "status_display_type": 2,
                "details": "Song",
                "state": "Paused \u{b7} Artist",
                "timestamps": { "start": 5_000 },
                "assets": { "large_image": "https://cover", "large_text": "Album" },
            })
        );
    }

    #[test]
    fn the_lines_show_in_the_order_chosen_and_the_first_is_never_missing() {
        let shown = |now: &NowPlaying, lines: &[Line]| {
            let activity = activity(
                now,
                Preferences {
                    lines: lines.to_vec(),
                    ..Preferences::default()
                },
            );
            [
                activity["details"].clone(),
                activity["state"].clone(),
                activity["assets"]["large_text"].clone(),
            ]
        };
        let mut now = playing();
        assert_eq!(
            shown(&now, &[Line::Album, Line::Title, Line::Artist]),
            [json!("Album"), json!("Song"), json!("Artist")]
        );
        assert_eq!(
            shown(&now, &[Line::Artist]),
            [json!("Artist"), Value::Null, Value::Null]
        );
        now.artist = None;
        assert_eq!(
            shown(&now, &[Line::Title, Line::Artist, Line::Album]),
            [json!("Song"), Value::Null, json!("Album")]
        );
        assert_eq!(
            shown(&now, &[Line::Artist, Line::Title, Line::Album]),
            [json!("Song"), Value::Null, json!("Album")]
        );
        assert_eq!(
            shown(&now, &[Line::Artist]),
            [json!("Song"), Value::Null, Value::Null]
        );
    }

    #[test]
    fn a_pause_without_a_second_line_says_only_that() {
        let mut now = playing();
        now.artist = None;
        let paused = order_of(&now, Clock::Paused(5_000), Preferences::default());
        assert_eq!(worker().activity(&paused)["state"], "Paused");
    }

    #[test]
    fn without_the_cover_none_is_shown_but_the_album_still_is() {
        let by = Preferences {
            cover: false,
            ..Preferences::default()
        };
        assert_eq!(
            activity(&playing(), by)["assets"],
            json!({ "large_text": "Album" })
        );
    }

    #[test]
    fn without_the_progress_there_is_no_time_playing_or_paused() {
        let by = Preferences {
            progress: false,
            ..Preferences::default()
        };
        for clock in [Clock::Started(1_000), Clock::Paused(1_000)] {
            let activity = worker().activity(&order_of(&playing(), clock, by.clone()));
            assert!(activity.get("timestamps").is_none());
        }
    }

    #[test]
    fn the_member_list_says_the_line_chosen_or_the_first_without_a_second() {
        let shown = |now: &NowPlaying, member| {
            let by = Preferences {
                member,
                ..Preferences::default()
            };
            activity(now, by)["status_display_type"].clone()
        };
        let mut now = playing();
        assert_eq!(shown(&now, Member::First), 2);
        assert_eq!(shown(&now, Member::Second), 1);
        assert_eq!(shown(&now, Member::App), 0);
        now.artist = None;
        assert_eq!(shown(&now, Member::Second), 2);
    }

    /// What happened to the Discord of
    /// `turned_off_it_closes_and_on_again_shows_only_what_plays_no_sooner_than_discord_takes_it`.
    static HEARD: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

    fn hear(what: String) {
        HEARD.lock().unwrap().push((what, Instant::now()));
    }

    /// A Discord that takes every activity.
    struct Discord {
        replies: Cursor<Vec<u8>>,
    }

    impl Discord {
        fn open() -> io::Result<Box<dyn Ipc>> {
            hear("opened".into());
            Ok(Box::new(Self {
                replies: Cursor::default(),
            }))
        }
    }

    impl Read for Discord {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            self.replies.read(into)
        }
    }

    impl Write for Discord {
        /// Takes a whole frame, as `write_frame` writes it.
        fn write(&mut self, frame: &[u8]) -> io::Result<usize> {
            let (_, asked) = read_frame(&mut Cursor::new(frame.to_vec()))?;
            hear(asked["args"]["activity"]["details"].to_string());
            self.replies = Cursor::default();
            write_frame(&mut self.replies, FRAME, &json!({ "nonce": asked["nonce"] }))?;
            self.replies.set_position(0);
            Ok(frame.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Drop for Discord {
        fn drop(&mut self) {
            hear("closed".into());
        }
    }

    #[test]
    fn turned_off_it_closes_and_on_again_shows_only_what_plays_no_sooner_than_discord_takes_it() {
        let chosen = |shown| Preferences {
            shown,
            cover: false,
            ..Preferences::default()
        };
        let until_heard = |count| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while HEARD.lock().unwrap().len() < count {
                assert!(Instant::now() < deadline, "heard fewer than {count}");
                thread::sleep(Duration::from_millis(5));
            }
        };
        let mut now = playing();
        let mut presence = Presence::new(chosen(false), Discord::open);
        presence.show(Some(&now), unix_ms());
        assert!(presence.worker.is_none());

        presence.choose(chosen(true));
        until_heard(2);
        presence.choose(chosen(false));
        assert!(presence.worker.is_none());
        now.title = "Other".into();
        presence.show(Some(&now), unix_ms());
        presence.choose(chosen(true));
        until_heard(5);
        presence.choose(chosen(false));
        presence.leaving.take().unwrap().join().unwrap();
        let (heard, at): (Vec<_>, Vec<_>) = HEARD.lock().unwrap().iter().cloned().unzip();
        assert_eq!(
            heard,
            ["opened", "\"Song\"", "closed", "opened", "\"Other\"", "closed"]
        );
        assert!(at[4] - at[1] >= MIN_GAP);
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
}
