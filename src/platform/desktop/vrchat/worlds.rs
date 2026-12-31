//! Which world VRChat is in, by the log it writes: a file for each time it
//! runs, in its own folder (under Proton, in the one Steam keeps for it). The
//! log is read through once, then only what is added to it, on a thread of
//! its own.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::platform::desktop::curl;

/// How often the log is looked at for more.
const LOOK: Duration = Duration::from_secs(1);
/// How often a newer log is looked for: VRChat starts one as it starts.
const SEARCH: Duration = Duration::from_secs(10);
/// The longest line read; those told apart here are far shorter.
const MAX_LINE: usize = 8 * 1024;
const CHUNK: usize = 16 * 1024;

/// The clubs that ask for no chatbox, kept by their visitors.
const CLUBS: &str =
    "https://github.com/cyberkitsune/chatbox-club-blacklist/raw/master/npblacklist.json";
/// The biggest club list read (it is 15 KB).
const MAX_CLUBS: u64 = 1024 * 1024;

/// What the log told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum World {
    Left,
    /// In a world: one of the chatbox club list, or not.
    Joined {
        club: bool,
    },
}

/// Reads the log until it is dropped.
pub(super) struct Worlds {
    /// Nothing is sent: the thread ends as this goes.
    _alive: Option<Sender<()>>,
}

impl Worlds {
    /// Tells `seen` the world VRChat is in, then of each it leaves and
    /// joins. The club list is fetched only with `clubs`: without, no world
    /// is one.
    ///
    /// A log just taken up tells only of the world it ends in: one left
    /// before is old news, maybe of a VRChat long closed.
    pub(super) fn watch(clubs: bool, seen: impl Fn(World) + Send + 'static) -> Self {
        Self::watch_in(folders(), clubs.then_some(fetch_clubs), seen)
    }

    fn watch_in(
        folders: Vec<PathBuf>,
        fetch: Option<impl Fn() -> Option<Vec<u8>> + Send + 'static>,
        seen: impl Fn(World) + Send + 'static,
    ) -> Self {
        if folders.is_empty() {
            return Self { _alive: None };
        }
        let (alive, gone) = mpsc::channel();
        let watcher = Watcher::new(folders, fetch, gone);
        let spawned = thread::Builder::new()
            .name("vrchat-worlds".into())
            .spawn(move || watcher.run(&seen));
        if let Err(error) = spawned {
            eprintln!("VRChat's worlds unavailable: {error}");
        }
        Self {
            _alive: Some(alive),
        }
    }
}

struct Watcher<F> {
    folders: Vec<PathBuf>,
    /// Gets the club list; none when no world is to be told as a club.
    fetch: Option<F>,
    /// The ids of the clubs, once fetched.
    clubs: Option<HashSet<String>>,
    log: Option<Log>,
    /// Disconnected once nobody wants to know any more.
    gone: Receiver<()>,
}

impl<F: Fn() -> Option<Vec<u8>>> Watcher<F> {
    fn new(folders: Vec<PathBuf>, fetch: Option<F>, gone: Receiver<()>) -> Self {
        Self {
            folders,
            fetch,
            clubs: None,
            log: None,
            gone,
        }
    }

    fn run(mut self, seen: &impl Fn(World)) {
        let mut search_at = Instant::now();
        loop {
            if search_at <= Instant::now() {
                self.search();
                search_at = Instant::now() + SEARCH;
            }
            self.look(seen);
            let wait = if self.log.is_some() { LOOK } else { SEARCH };
            if self.gone.recv_timeout(wait) != Err(RecvTimeoutError::Timeout) {
                return;
            }
        }
    }

    /// Takes up the newest log, if it is newer than the one being read.
    fn search(&mut self) {
        if let Some((name, path)) = newest(&self.folders)
            && self.log.as_ref().is_none_or(|log| log.name < name)
        {
            self.log = Some(Log::new(name, path));
        }
    }

    /// Tells `seen` what the log says since the last look.
    fn look(&mut self, seen: &impl Fn(World)) {
        let Some(log) = &mut self.log else {
            return;
        };
        for step in log.read_on(&self.gone) {
            let world = match step {
                Step::Left => World::Left,
                Step::Joined(id) => World::Joined {
                    club: id.is_some_and(|id| self.is_club(&id)),
                },
            };
            // The club list may have taken its time.
            if is_gone(&self.gone) {
                return;
            }
            seen(world);
        }
    }

    /// Whether the world is on the club list, which is fetched for the first
    /// world asked about, and again for the next if that failed.
    fn is_club(&mut self, id: &str) -> bool {
        let Some(fetch) = &self.fetch else {
            return false;
        };
        if self.clubs.is_none() {
            self.clubs = fetch().and_then(|list| clubs_in(&list));
        }
        self.clubs.as_ref().is_some_and(|clubs| clubs.contains(id))
    }
}

fn is_gone(gone: &Receiver<()>) -> bool {
    gone.try_recv() == Err(TryRecvError::Disconnected)
}

/// A move from one world to another.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Left,
    /// The world's id, if the log named it.
    Joined(Option<String>),
}

/// A log as far as it is read. The file is opened anew for each look, so
/// VRChat never finds it held.
struct Log {
    name: OsString,
    path: PathBuf,
    /// How many bytes are read.
    at: u64,
    /// Whether its end was reached once: what comes then is news.
    caught_up: bool,
    /// The start of a line whose end is not written yet.
    rest: Vec<u8>,
    /// The line being read is longer than [`MAX_LINE`], and passed over.
    too_long: bool,
    /// The id of the world being joined.
    joining: Option<String>,
}

impl Log {
    const fn new(name: OsString, path: PathBuf) -> Self {
        Self {
            name,
            path,
            at: 0,
            caught_up: false,
            rest: Vec::new(),
            too_long: false,
            joining: None,
        }
    }

    /// What was added since the last look; the first time, only the world the
    /// log ends in. A log that cannot be read just now has nothing new.
    fn read_on(&mut self, gone: &Receiver<()>) -> Vec<Step> {
        let mut steps = Vec::new();
        let Ok(mut file) = File::open(&self.path) else {
            return steps;
        };
        let Ok(length) = file.metadata().map(|metadata| metadata.len()) else {
            return steps;
        };
        if length < self.at {
            let (name, path) = (
                std::mem::take(&mut self.name),
                std::mem::take(&mut self.path),
            );
            *self = Self::new(name, path);
        }
        if length == self.at || file.seek(SeekFrom::Start(self.at)).is_err() {
            return steps;
        }
        let mut chunk = [0; CHUNK];
        while !is_gone(gone)
            && let Ok(read @ 1..) = file.read(&mut chunk)
        {
            self.at += read as u64;
            self.take_in(&chunk[..read], &mut steps);
            if !self.caught_up {
                steps.drain(..steps.len().saturating_sub(1));
            }
        }
        if !self.caught_up {
            self.caught_up = true;
            steps.retain(|step| *step != Step::Left);
        }
        steps
    }

    /// Adds to `steps` those of the lines that end in `bytes`, and keeps
    /// what is left of them.
    fn take_in(&mut self, bytes: &[u8], steps: &mut Vec<Step>) {
        for piece in bytes.split_inclusive(|byte| *byte == b'\n') {
            self.too_long |= self.rest.len() + piece.len() > MAX_LINE;
            let ends = piece.ends_with(b"\n");
            if !self.too_long {
                let line = if ends && self.rest.is_empty() {
                    piece
                } else {
                    self.rest.extend_from_slice(piece);
                    &self.rest
                };
                if ends {
                    match Line::read(line) {
                        Some(Line::Joining(id)) => self.joining = Some(id),
                        Some(Line::Joined) => steps.push(Step::Joined(self.joining.take())),
                        Some(Line::Left) => steps.push(Step::Left),
                        None => {}
                    }
                }
            }
            if ends {
                self.rest.clear();
                self.too_long = false;
            }
        }
    }
}

/// A line that tells of worlds.
enum Line {
    /// On the way to the world of this id.
    Joining(String),
    Joined,
    Left,
}

impl Line {
    fn read(line: &[u8]) -> Option<Self> {
        let line = String::from_utf8_lossy(line);
        let line = line.trim_end();
        if line.ends_with("OnLeftRoom") {
            Some(Self::Left)
        } else if line.ends_with("Successfully joined room") {
            Some(Self::Joined)
        } else {
            let (_, instance) = line.split_once("Joining wrld_")?;
            let (id, _) = instance.split_once(':')?;
            Some(Self::Joining(format!("wrld_{id}")))
        }
    }
}

/// The log VRChat started last, whose name says when: a log's times on the
/// disk lag behind on Windows while it is written.
fn newest(folders: &[PathBuf]) -> Option<(OsString, PathBuf)> {
    folders
        .iter()
        .filter_map(|folder| fs::read_dir(folder).ok())
        .flatten()
        .flatten()
        .map(|entry| (entry.file_name(), entry.path()))
        .filter(|(name, _)| {
            name.to_str()
                .is_some_and(|name| name.starts_with("output_log_") && name.ends_with(".txt"))
        })
        .max()
}

/// Where VRChat may write its logs.
#[cfg(windows)]
fn folders() -> Vec<PathBuf> {
    dirs::home_dir()
        .map(|home| home.join(r"AppData\LocalLow\VRChat\VRChat"))
        .into_iter()
        .collect()
}

/// Where VRChat may write its logs: under Proton, in any Steam library.
#[cfg(target_os = "linux")]
fn folders() -> Vec<PathBuf> {
    dirs::home_dir().map_or_else(Vec::new, |home| folders_of(&home))
}

/// Where VRChat may write its logs: it does not run here.
#[cfg(not(any(windows, target_os = "linux")))]
const fn folders() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(target_os = "linux")]
fn folders_of(home: &std::path::Path) -> Vec<PathBuf> {
    const STEAMS: [&str; 3] = [
        ".local/share/Steam",
        ".steam/steam",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
    ];
    const LOGS: &str =
        "steamapps/compatdata/438100/pfx/drive_c/users/steamuser/AppData/LocalLow/VRChat/VRChat";
    let mut folders = Vec::new();
    for steam in STEAMS.map(|steam| home.join(steam)) {
        let listed =
            fs::read_to_string(steam.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
        for library in std::iter::once(steam).chain(libraries_in(&listed)) {
            let folder = library.join(LOGS);
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        }
    }
    folders
}

/// The Steam libraries a `libraryfolders.vdf` lists, each with a line
/// `"path" "/where/it/is"`.
#[cfg(target_os = "linux")]
fn libraries_in(listed: &str) -> impl Iterator<Item = PathBuf> {
    listed.lines().filter_map(|line| {
        let path = line
            .trim()
            .strip_prefix("\"path\"")?
            .trim_start()
            .strip_prefix('"')?
            .strip_suffix('"')?;
        Some(path.replace(r"\\", r"\").into())
    })
}

/// The club list as it is kept online. More than [`MAX_CLUBS`] of it is cut
/// off, and then no list.
fn fetch_clubs() -> Option<Vec<u8>> {
    let mut curl = curl(5).arg(CLUBS).stdout(Stdio::piped()).spawn().ok()?;
    let mut list = Vec::new();
    // The pipe closes behind it, which ends a curl with more to write.
    let read = curl
        .stdout
        .take()
        .map(|pipe| pipe.take(MAX_CLUBS).read_to_end(&mut list));
    let ended = curl.wait().ok()?;
    (ended.success() && matches!(read, Some(Ok(_)))).then_some(list)
}

/// The ids of the worlds in a club list.
fn clubs_in(list: &[u8]) -> Option<HashSet<String>> {
    let list: Value = serde_json::from_slice(list).ok()?;
    let worlds = list["worlds"].as_array()?;
    Some(
        worlds
            .iter()
            .filter_map(|world| world["id"].as_str())
            .map(str::to_owned)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::io::Write;
    use std::path::Path;

    use tempfile::tempdir;

    use super::*;

    const FIRST: &str = "output_log_2026-01-02_10-00-00.txt";
    const SECOND: &str = "output_log_2026-01-02_11-00-00.txt";
    const LEFT: &str = "2026.01.02 10:00:09 Debug      -  [Behaviour] OnLeftRoom\r\n\r\n";
    const IN_CLUB: World = World::Joined { club: true };
    const IN_WORLD: World = World::Joined { club: false };

    fn join(id: &str) -> String {
        format!(
            "2026.01.02 10:00:01 Debug      -  [Behaviour] Joining {id}:123~region(eu)\n\
             2026.01.02 10:00:01 Debug      -  [Behaviour] Joining or Creating Room: Some Place\n\
             2026.01.02 10:00:02 Debug      -  [Behaviour] Successfully joined room\n"
        )
    }

    fn append(folder: &Path, name: &str, text: impl AsRef<[u8]>) {
        File::options()
            .create(true)
            .append(true)
            .open(folder.join(name))
            .unwrap()
            .write_all(text.as_ref())
            .unwrap();
    }

    fn list() -> Option<Vec<u8>> {
        Some(br#"{"updated":0,"worlds":[{"id":"wrld_club","name":"A Club"}]}"#.to_vec())
    }

    /// A watcher of `folder`, and what keeps it going.
    fn watcher<F: Fn() -> Option<Vec<u8>>>(folder: &Path, fetch: F) -> (Watcher<F>, Sender<()>) {
        let (alive, gone) = mpsc::channel();
        (
            Watcher::new(vec![folder.to_owned()], Some(fetch), gone),
            alive,
        )
    }

    /// What a look tells, a newer log looked for first.
    fn told<F: Fn() -> Option<Vec<u8>>>(watcher: &mut Watcher<F>) -> Vec<World> {
        let told = RefCell::new(Vec::new());
        watcher.search();
        watcher.look(&|world| told.borrow_mut().push(world));
        told.into_inner()
    }

    #[test]
    fn a_log_tells_the_world_it_ends_in_and_then_each_step() {
        let folder = tempdir().unwrap();
        append(
            folder.path(),
            FIRST,
            join("wrld_a") + LEFT + &join("wrld_club"),
        );
        let (mut watcher, _alive) = watcher(folder.path(), list);
        assert_eq!(told(&mut watcher), [IN_CLUB]);
        assert_eq!(told(&mut watcher), []);
        append(folder.path(), FIRST, LEFT);
        assert_eq!(told(&mut watcher), [World::Left]);
        append(
            folder.path(),
            FIRST,
            join("wrld_a") + LEFT + &join("wrld_club"),
        );
        assert_eq!(told(&mut watcher), [IN_WORLD, World::Left, IN_CLUB]);
    }

    #[test]
    fn a_world_left_before_the_log_was_taken_up_is_not_told() {
        let folder = tempdir().unwrap();
        append(folder.path(), FIRST, join("wrld_a") + LEFT);
        let (mut watcher, _alive) = watcher(folder.path(), list);
        assert_eq!(told(&mut watcher), []);
        append(folder.path(), FIRST, join("wrld_a"));
        assert_eq!(told(&mut watcher), [IN_WORLD]);
    }

    #[test]
    fn a_half_written_line_is_read_once_it_is_whole() {
        let folder = tempdir().unwrap();
        let text = join("wrld_club");
        let (start, end) = text.split_at(text.find("_club").unwrap() + 2);
        append(folder.path(), FIRST, start);
        let (mut watcher, _alive) = watcher(folder.path(), list);
        assert_eq!(told(&mut watcher), []);
        append(folder.path(), FIRST, end.trim_end());
        assert_eq!(told(&mut watcher), []);
        append(folder.path(), FIRST, "\n");
        assert_eq!(told(&mut watcher), [IN_CLUB]);
    }

    #[test]
    fn endless_lines_and_broken_text_are_passed_over() {
        let folder = tempdir().unwrap();
        append(folder.path(), FIRST, join("wrld_a"));
        let (mut watcher, _alive) = watcher(folder.path(), list);
        assert_eq!(told(&mut watcher), [IN_WORLD]);
        append(folder.path(), FIRST, vec![b'x'; 3 * CHUNK]);
        assert_eq!(told(&mut watcher), []);
        assert!(watcher.log.as_ref().unwrap().rest.len() <= MAX_LINE);
        append(folder.path(), FIRST, "OnLeftRoom\n");
        append(folder.path(), FIRST, b"\xff\xfe\n");
        append(folder.path(), FIRST, join("wrld_club"));
        assert_eq!(told(&mut watcher), [IN_CLUB]);
    }

    #[test]
    fn a_newer_log_is_taken_up_and_an_older_one_is_not() {
        let folder = tempdir().unwrap();
        append(folder.path(), FIRST, join("wrld_club"));
        let (mut watcher, _alive) = watcher(folder.path(), list);
        assert_eq!(told(&mut watcher), [IN_CLUB]);
        append(
            folder.path(),
            SECOND,
            "2026.01.02 11:00:00 Debug      -  Hello\n",
        );
        assert_eq!(told(&mut watcher), []);
        append(folder.path(), SECOND, join("wrld_a"));
        assert_eq!(told(&mut watcher), [IN_WORLD]);
        fs::remove_file(folder.path().join(SECOND)).unwrap();
        assert_eq!(told(&mut watcher), []);
    }

    #[test]
    fn a_log_that_shrank_starts_over() {
        let folder = tempdir().unwrap();
        append(
            folder.path(),
            FIRST,
            join("wrld_a") + LEFT + &join("wrld_a"),
        );
        let (mut watcher, _alive) = watcher(folder.path(), list);
        assert_eq!(told(&mut watcher), [IN_WORLD]);
        fs::write(folder.path().join(FIRST), join("wrld_club")).unwrap();
        assert_eq!(told(&mut watcher), [IN_CLUB]);
    }

    #[test]
    fn a_club_list_that_failed_is_asked_for_at_the_next_world_and_then_kept() {
        let folder = tempdir().unwrap();
        let asked = Cell::new(0);
        append(folder.path(), FIRST, join("wrld_club"));
        let (mut watcher, _alive) = watcher(folder.path(), || {
            asked.set(asked.get() + 1);
            (asked.get() > 1).then(list).flatten()
        });
        assert_eq!(told(&mut watcher), [IN_WORLD]);
        append(folder.path(), FIRST, join("wrld_club"));
        assert_eq!(told(&mut watcher), [IN_CLUB]);
        append(folder.path(), FIRST, join("wrld_club"));
        assert_eq!(told(&mut watcher), [IN_CLUB]);
        assert_eq!(asked.get(), 2);
    }

    #[test]
    fn the_thread_tells_the_world_and_ends_as_it_is_dropped() {
        let folder = tempdir().unwrap();
        append(folder.path(), FIRST, join("wrld_club"));
        let (tell, heard) = mpsc::channel();
        let worlds = Worlds::watch_in(vec![folder.path().to_owned()], Some(list), move |world| {
            let _ = tell.send(world);
        });
        let patience = Duration::from_secs(20);
        assert_eq!(heard.recv_timeout(patience), Ok(IN_CLUB));
        drop(worlds);
        assert_eq!(
            heard.recv_timeout(patience),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn logs_are_looked_for_in_every_steam_library() {
        let home = tempdir().unwrap();
        let steam = home.path().join(".local/share/Steam");
        fs::create_dir_all(steam.join("steamapps")).unwrap();
        fs::write(
            steam.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\
                 \t\t\"label\"\t\t\"\"\n\t}}\n\t\"1\"\n\t{{\n\
                 \t\t\"path\"\t\t\"/mnt/My Games\"\n\t}}\n}}\n",
                steam.display()
            ),
        )
        .unwrap();
        let logs = "steamapps/compatdata/438100/pfx/drive_c/users/steamuser/AppData/LocalLow/VRChat/VRChat";
        assert_eq!(
            folders_of(home.path()),
            [
                steam.join(logs),
                Path::new("/mnt/My Games").join(logs),
                home.path().join(".steam/steam").join(logs),
                home.path()
                    .join(".var/app/com.valvesoftware.Steam/.local/share/Steam")
                    .join(logs),
            ]
        );
    }
}
