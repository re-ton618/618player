//! Settings taken out of the app and back in: a backup, a file of every
//! setting to take up again here or on another computer, and shared
//! preferences, a line of text with what a friend may take up (the theme,
//! the workspace, how things are shown, the library's folders). Both bundle
//! the settings' own files as they are kept, and the folders; taking one
//! up writes its files over the settings' and adds the folders that are on
//! this computer. A backup holds the playlists that fill themselves, too:
//! they are made of rules, which are for any library; the other playlists
//! are of this one's songs, and stay with it.
//!
//! ```text
//! 618player-settings-v1
//! kind=share
//! folder=/home/me/Music
//! file=theme-v1.txt 36
//! (the file's 36 bytes)
//! ```

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{
    albums, artists, crossfade, dates, deletion, equalizer, keybinds, leveling, lists, mini,
    status, tabs, volume_style,
};
use crate::library::smart::Kept;
use crate::library::{Leveling, Moment, m3u};

const HEADER: &str = "618player-settings-v1";
/// What starts shared preferences: the bundle, in base64 on one line.
const SHARE_PREFIX: &str = "618player-preferences:";
/// The most of a backup that is read: its files are a few kilobytes.
const MOST_BYTES: u64 = 4 * 1024 * 1024;
/// The playlists that fill themselves, as one of a backup's files: each a
/// line, its name and what it fills itself by. A build from before them
/// passes it over as a file it does not know.
const PLAYLISTS: &str = "smart-playlists-v1.txt";
const LAST_FILE: &str = "backup-v1.txt";
const LAST_HEADER: &str = "618player-backup-v1";

/// A backup, or shared preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Backup,
    Share,
}

impl Kind {
    const fn slug(self) -> &'static str {
        match self {
            Self::Backup => "backup",
            Self::Share => "share",
        }
    }

    fn from_slug(slug: &str) -> Option<Self> {
        [Self::Backup, Self::Share]
            .into_iter()
            .find(|kind| kind.slug() == slug)
    }

    fn carries(self, file: &File) -> bool {
        self == Self::Backup || file.shared
    }
}

struct File {
    /// Its name under `618player/`.
    name: &'static str,
    /// A friend may take it up.
    shared: bool,
}

/// The settings' files, and whether a friend may take each up. Left out:
/// the session (its tracks are this library's), what played in rooms, the
/// Mornye paired with (its key), the output device (this computer's), the
/// keys this install is known by and whom it syncs with (kept elsewhere
/// altogether: [`crate::platform::keys`]),
/// whether debug information is collected, and whether lyrics are looked up
/// online: only its own switch says that what plays may be sent, so that
/// nothing taken up here turns it on. Nor is what was chosen of trusted
/// friends, for the same reason: it says whom this player's room is shown
/// to and let into, and the friends themselves are this device's alone.
const FILES: [File; 25] = [
    File {
        name: "theme-v1.txt",
        shared: true,
    },
    File {
        name: "workspace-v2.txt",
        shared: true,
    },
    File {
        name: "keybinds-v1.txt",
        shared: true,
    },
    File {
        name: "volume-style-v1.txt",
        shared: true,
    },
    File {
        name: "waveform-v1.txt",
        shared: true,
    },
    File {
        name: "quality-box-v1.txt",
        shared: true,
    },
    File {
        name: "visualizer-v1.txt",
        shared: true,
    },
    File {
        name: "mini-v1.txt",
        shared: true,
    },
    File {
        name: "lists-v1.txt",
        shared: true,
    },
    File {
        name: "dates-v1.txt",
        shared: true,
    },
    File {
        name: "albums-v1.txt",
        shared: true,
    },
    File {
        name: "artists-v1.txt",
        shared: true,
    },
    File {
        name: "equalizer-v1.txt",
        shared: true,
    },
    File {
        name: "leveling-v1.txt",
        shared: true,
    },
    File {
        name: "crossfade-v1.txt",
        shared: true,
    },
    File {
        name: "listening-v1.txt",
        shared: true,
    },
    File {
        name: "updates-v1.txt",
        shared: true,
    },
    File {
        name: "deletion-v1.txt",
        shared: false,
    },
    File {
        name: "discord-v1.txt",
        shared: false,
    },
    File {
        name: "vrchat-v1.txt",
        shared: false,
    },
    File {
        name: "room-v1.txt",
        shared: false,
    },
    File {
        name: "room-delay-v1.txt",
        shared: false,
    },
    File {
        name: "room-keeping-v1.txt",
        shared: false,
    },
    File {
        name: "room-own-v1.txt",
        shared: false,
    },
    File {
        name: "room-votes-v1.txt",
        shared: false,
    },
];

/// What a backup or shared preferences hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Bundle {
    pub(super) kind: Kind,
    files: Vec<(&'static str, String)>,
    folders: Vec<PathBuf>,
    playlists: Vec<SmartPlaylist>,
}

/// A playlist that fills itself: its name, and by what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SmartPlaylist {
    pub(super) name: String,
    pub(super) smart: Kept,
}

impl SmartPlaylist {
    fn line(&self) -> String {
        json!({ "name": self.name, "smart": self.smart.text() }).to_string()
    }

    fn read(line: &str) -> Option<Self> {
        let kept: Value = serde_json::from_str(line).ok()?;
        Some(Self {
            name: kept["name"].as_str()?.to_owned(),
            smart: Kept::read(kept["smart"].as_str()?.to_owned()),
        })
    }
}

/// When the settings were last backed up, and what came of the last
/// backup, import or copy (Settings > About).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Status {
    pub(super) last: Option<Moment>,
    pub(super) said: Option<Said>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Said {
    Copied,
    /// Backed up to this file, where the user was not asked for one.
    Saved(PathBuf),
    Imported(Kind),
    Failed(Kind, String),
}

impl Status {
    /// What the row of `kind` says, and whether it is a warning.
    pub(super) fn line(&self, kind: Kind, dates: dates::Format) -> Option<(String, bool)> {
        match &self.said {
            Some(Said::Failed(of, why)) if *of == kind => return Some((why.clone(), true)),
            Some(Said::Imported(of)) if *of == kind => return Some(("Imported".to_owned(), false)),
            // Not under what name: a cell does not have the room.
            Some(Said::Saved(path)) if kind == Kind::Backup => {
                let folder = path.parent().and_then(Path::file_name).unwrap_or_default();
                return Some((format!("Saved in {}", folder.to_string_lossy()), false));
            }
            Some(Said::Copied) if kind == Kind::Share => {
                return Some(("Copied".to_owned(), false));
            }
            _ => {}
        }
        let last = self.last.filter(|_| kind == Kind::Backup)?;
        Some((
            format!("Last backed up {}", dates.write(last.local())),
            false,
        ))
    }
}

/// The settings as their files hold them once a bundle was taken up, and
/// the bundle's folders that are on this computer.
#[derive(Clone)]
pub(super) struct Restored {
    pub(super) theme: crate::theme::Choice,
    pub(super) status: status::State,
    pub(super) list_preferences: lists::Preferences,
    pub(super) dates: dates::Format,
    pub(super) deletion: deletion::Mode,
    pub(super) volume_style: volume_style::Style,
    pub(super) mini: mini::Preferences,
    pub(super) waveform: bool,
    pub(super) quality_box: bool,
    pub(super) equalizer: equalizer::State,
    pub(super) leveling: Leveling,
    pub(super) crossfade: u8,
    pub(super) listen_percent: u8,
    pub(super) albums: albums::Preferences,
    pub(super) artists: artists::Preferences,
    pub(super) keybinds: keybinds::Keybinds,
    pub(super) tabs: Option<tabs::State>,
    pub(super) folders: Vec<PathBuf>,
    pub(super) playlists: Vec<SmartPlaylist>,
}

impl std::fmt::Debug for Restored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Restored")
            .field("theme", &self.theme)
            .field("folders", &self.folders)
            .finish_non_exhaustive()
    }
}

fn directory() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player")
}

/// The settings `kind` carries and `folders`, bundled.
pub(super) fn collect(kind: Kind, folders: &[PathBuf]) -> String {
    collect_from(&directory(), kind, folders)
}

fn collect_from(directory: &Path, kind: Kind, folders: &[PathBuf]) -> String {
    let mut text = format!("{HEADER}\nkind={}\n", kind.slug());
    for path in folders.iter().filter_map(|folder| folder.to_str()) {
        if !path.contains('\n') {
            text.push_str(&format!("folder={path}\n"));
        }
    }
    for file in FILES.iter().filter(|file| kind.carries(file)) {
        if let Ok(contents) = fs::read_to_string(directory.join(file.name)) {
            // Counted as the app wrote it, with line feeds alone.
            let contents = contents.replace("\r\n", "\n");
            text.push_str(&format!(
                "file={} {}\n{contents}\n",
                file.name,
                contents.len()
            ));
        }
    }
    text
}

/// `playlists` as one of a backup's files; nothing without any.
fn playlists_file(playlists: &[SmartPlaylist]) -> String {
    if playlists.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = playlists.iter().map(SmartPlaylist::line).collect();
    let lines = lines.join("\n");
    format!("file={PLAYLISTS} {}\n{lines}\n", lines.len())
}

/// Shared preferences: the settings a friend may take up and `folders`,
/// on one line to paste.
pub(super) fn share_code(folders: &[PathBuf]) -> String {
    format!(
        "{SHARE_PREFIX}{}",
        encode(collect(Kind::Share, folders).as_bytes())
    )
}

/// The bundle a backup's text or shared preferences hold. The files a
/// bundle of its kind does not carry, and those the app does not know,
/// are passed over.
pub(super) fn read(text: &str) -> Result<Bundle, String> {
    let text = text.trim_start_matches('\u{feff}');
    let text = match text.trim().strip_prefix(SHARE_PREFIX) {
        Some(code) => decode(code)
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .ok_or("Not shared preferences")?,
        None => text.to_owned(),
    };
    // A backup an editor saved with its own line endings.
    let text = text.replace("\r\n", "\n");
    let mut rest = text.as_str();
    if next_line(&mut rest) != HEADER {
        return Err("Not 618 Player settings".to_owned());
    }
    let kind = next_line(&mut rest)
        .strip_prefix("kind=")
        .and_then(Kind::from_slug)
        .ok_or("Settings of an unknown kind")?;
    let mut bundle = Bundle {
        kind,
        files: Vec::new(),
        folders: Vec::new(),
        playlists: Vec::new(),
    };
    while !rest.is_empty() {
        let line = next_line(&mut rest);
        if let Some(path) = line.strip_prefix("folder=") {
            if !path.is_empty() {
                bundle.folders.push(PathBuf::from(path));
            }
            continue;
        }
        let Some(entry) = line.strip_prefix("file=") else {
            if line.is_empty() {
                continue;
            }
            return Err("Damaged settings".to_owned());
        };
        let (name, length) = entry.rsplit_once(' ').ok_or("Damaged settings")?;
        let length = length.parse::<usize>().map_err(|_| "Damaged settings")?;
        let contents = rest.get(..length).ok_or("Damaged settings")?;
        rest = &rest[length..];
        rest = rest.strip_prefix('\n').unwrap_or(rest);
        if name == PLAYLISTS && kind == Kind::Backup {
            bundle.playlists.extend(contents.lines().filter_map(SmartPlaylist::read));
        } else if let Some(file) = FILES
            .iter()
            .find(|file| file.name == name && kind.carries(file))
        {
            bundle.files.push((file.name, contents.to_owned()));
        }
    }
    Ok(bundle)
}

impl Bundle {
    /// The bundle with only what a friend may take up: what is pasted may
    /// be anyone's.
    pub(super) fn only_shared(mut self) -> Self {
        if self.kind == Kind::Backup {
            self.files
                .retain(|(name, _)| FILES.iter().any(|file| file.name == *name && file.shared));
            self.playlists.clear();
            self.kind = Kind::Share;
        }
        self
    }
}

fn next_line<'a>(rest: &mut &'a str) -> &'a str {
    let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
    *rest = after;
    line
}

/// Writes the bundle's files over the settings' own, each whole beside
/// it then put in its place, and reads the settings back with the
/// bundle's folders that are on this computer.
pub(super) fn take_up(bundle: &Bundle) -> Result<Restored, String> {
    write_files(&directory(), bundle).map_err(|error| error.to_string())?;
    let tabs = match super::tab_store::load() {
        Ok(tabs) => tabs,
        Err(error) => {
            eprintln!("Workspace restore failed: {error}");
            None
        }
    };
    Ok(Restored {
        theme: crate::theme::saved(),
        status: status::State::restored(),
        list_preferences: lists::saved(),
        dates: dates::saved(),
        deletion: deletion::saved(),
        volume_style: volume_style::saved(),
        mini: mini::saved(),
        waveform: super::waveform::saved(),
        quality_box: super::quality::saved(),
        equalizer: equalizer::saved(),
        leveling: leveling::saved(),
        crossfade: crossfade::saved(),
        listen_percent: super::listening::saved(),
        albums: albums::saved(),
        artists: artists::saved(),
        keybinds: keybinds::saved(),
        tabs,
        folders: present(&bundle.folders),
        playlists: bundle.playlists.clone(),
    })
}

/// The folders of `folders` that are on this computer.
fn present(folders: &[PathBuf]) -> Vec<PathBuf> {
    folders
        .iter()
        .filter(|path| path.is_dir())
        .cloned()
        .collect()
}

fn write_files(directory: &Path, bundle: &Bundle) -> std::io::Result<()> {
    fs::create_dir_all(directory)?;
    for (name, contents) in &bundle.files {
        let path = directory.join(name);
        let scratch = path.with_extension("tmp");
        fs::write(&scratch, contents)?;
        fs::rename(&scratch, &path)?;
    }
    Ok(())
}

/// Writes a backup of every setting, `folders` and `playlists` to `path`,
/// or to a `new` file beside it when one is there, and keeps `at` as when
/// the settings were last backed up. Tells where it wrote.
pub(super) fn back_up(
    path: PathBuf,
    folders: &[PathBuf],
    playlists: &[SmartPlaylist],
    at: Moment,
    new: bool,
) -> Result<PathBuf, String> {
    let mut text = collect(Kind::Backup, folders);
    text.push_str(&playlists_file(playlists));
    let path = if new {
        m3u::write_new(path, text.as_bytes())?
    } else {
        fs::write(&path, text).map_err(|error| error.to_string())?;
        path
    };
    let last = format!(
        "{LAST_HEADER}\nutc_ms={}\noffset_min={}\n",
        at.utc_ms, at.offset_min
    );
    if let Err(error) = fs::write(directory().join(LAST_FILE), last) {
        eprintln!("Backup date save failed: {error}");
    }
    Ok(path)
}

/// When the settings were last backed up, if they were.
pub(super) fn last_backup() -> Option<Moment> {
    let contents = fs::read_to_string(directory().join(LAST_FILE)).ok()?;
    let mut lines = contents.lines();
    if lines.next() != Some(LAST_HEADER) {
        return None;
    }
    let mut field = |name: &str| {
        lines
            .next()
            .and_then(|line| line.strip_prefix(name))
            .and_then(|line| line.strip_prefix('='))
            .map(str::to_owned)
    };
    Some(Moment {
        utc_ms: field("utc_ms")?.parse().ok()?,
        offset_min: field("offset_min")?.parse().ok()?,
    })
}

/// The text of the backup at `path`: at most [`MOST_BYTES`] of it.
pub(super) fn read_file(path: &Path) -> Result<String, String> {
    use std::io::Read;

    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(MOST_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    String::from_utf8(bytes).map_err(|_| "Not 618 Player settings".to_owned())
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &byte)| n | u32::from(byte) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                text.push(char::from(ALPHABET[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                text.push('=');
            }
        }
    }
    text
}

/// What `text` encodes; spaces and line breaks a paste added are passed
/// over.
fn decode(text: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    let digits = digits
        .iter()
        .rposition(|&digit| digit != b'=')
        .map_or(&digits[..0], |last| &digits[..=last]);
    if digits.len() % 4 == 1 {
        return None;
    }
    let mut bytes = Vec::with_capacity(digits.len() * 3 / 4);
    for chunk in digits.chunks(4) {
        let mut n = 0u32;
        for (i, &digit) in chunk.iter().enumerate() {
            let value = ALPHABET.iter().position(|&a| a == digit)?;
            n |= (value as u32) << (18 - 6 * i);
        }
        for i in 0..chunk.len() - 1 {
            bytes.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn base64_round_trips_every_length() {
        for length in 0..10u32 {
            let bytes: Vec<u8> = (0..length).map(|i| (i * 37 + 200) as u8).collect();
            assert_eq!(decode(&encode(&bytes)), Some(bytes));
        }
        assert_eq!(encode(b"Man"), "TWFu");
        assert_eq!(encode(b"Ma"), "TWE=");
        assert_eq!(decode("TW\nE="), Some(b"Ma".to_vec()));
        assert_eq!(decode("T"), None);
        assert_eq!(decode("TW!="), None);
    }

    #[test]
    fn a_backup_holds_the_playlists_that_fill_themselves_and_a_share_does_not() {
        let home = tempdir().unwrap();
        let playlist = |name: &str, smart: &str| SmartPlaylist {
            name: name.to_owned(),
            smart: Kept::read(smart.to_owned()),
        };
        // One that this build cannot read is another's to.
        let playlists = [playlist("Loved \"90s\"\nold", "{\"version\":9}"), playlist("é", "")];
        let mut text = collect_from(home.path(), Kind::Backup, &[]);
        text.push_str(&playlists_file(&playlists));
        let bundle = read(&text).unwrap();
        assert_eq!(bundle.playlists, playlists);
        assert!(bundle.files.is_empty());
        assert!(bundle.only_shared().playlists.is_empty());
        // Whoever says it is a share, a share has none.
        assert!(read(&text.replace("kind=backup", "kind=share")).unwrap().playlists.is_empty());
        // A line that is none is passed over.
        let damaged = text.replace("{\"name\":\"é\"", "{\"none\":\"é\"");
        assert_eq!(read(&damaged).unwrap().playlists, playlists[..1]);
        assert_eq!(playlists_file(&[]), "");
    }

    #[test]
    fn a_backup_carries_every_setting_and_a_share_only_what_a_friend_may_take_up() {
        let home = tempdir().unwrap();
        let from = home.path().join("from");
        fs::create_dir_all(&from).unwrap();
        fs::write(
            from.join("theme-v1.txt"),
            "618player-theme-v1\ntheme=nord\n",
        )
        .unwrap();
        fs::write(
            from.join("discord-v1.txt"),
            "618player-discord-v1\nshown=1\n",
        )
        .unwrap();
        let vrchat = "618player-vrchat-v1\nshown=true\n";
        fs::write(from.join("vrchat-v1.txt"), vrchat).unwrap();
        fs::write(from.join("session-v1.txt"), "618player-session-v1\n").unwrap();
        let folders = [PathBuf::from("/music"), PathBuf::from("/more music")];

        let backup = read(&collect_from(&from, Kind::Backup, &folders)).unwrap();
        assert_eq!(backup.kind, Kind::Backup);
        assert_eq!(backup.folders, folders);
        let names: Vec<_> = backup.files.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["theme-v1.txt", "discord-v1.txt", "vrchat-v1.txt"]);

        let share = collect_from(&from, Kind::Share, &folders);
        let code = format!("{SHARE_PREFIX}{}", encode(share.as_bytes()));
        assert!(!code.contains('\n'));
        let shared = read(&format!("  {code}\n")).unwrap();
        assert_eq!(shared.kind, Kind::Share);
        assert_eq!(shared.folders, folders);
        assert_eq!(
            shared.files,
            [(
                "theme-v1.txt",
                "618player-theme-v1\ntheme=nord\n".to_owned()
            )]
        );

        let to = home.path().join("to");
        write_files(&to, &backup).unwrap();
        assert_eq!(
            fs::read_to_string(to.join("discord-v1.txt")).unwrap(),
            "618player-discord-v1\nshown=1\n"
        );
        assert_eq!(fs::read_to_string(to.join("vrchat-v1.txt")).unwrap(), vrchat);
        assert!(!to.join("session-v1.txt").exists());
    }

    #[test]
    fn a_backup_carries_what_was_chosen_of_rooms_and_a_share_none_of_it() {
        let home = tempdir().unwrap();
        let rooms = [
            ("room-v1.txt", "618player-room-v1\nname=Ada\n"),
            ("room-delay-v1.txt", "618player-room-delay-v1\nmilliseconds=150\n"),
            ("room-keeping-v1.txt", "618player-room-keeping-v1\nguests=listen\n"),
            ("room-own-v1.txt", "618player-room-own-v1\nplays=host\n"),
            ("room-votes-v1.txt", "618player-room-votes-v1\nskip=one\n"),
        ];
        for (name, contents) in rooms {
            fs::write(home.path().join(name), contents).unwrap();
        }
        let backup = read(&collect_from(home.path(), Kind::Backup, &[])).unwrap();
        assert_eq!(backup.files, rooms.map(|(name, contents)| (name, contents.to_owned())));
        let share = read(&collect_from(home.path(), Kind::Share, &[])).unwrap();
        assert_eq!(share.files, []);
    }

    #[test]
    fn the_output_device_is_in_no_backup_and_is_taken_up_from_none() {
        let home = tempdir().unwrap();
        let contents = "618player-output-device-v1\nid=pulseaudio:usb\nname=Ada's DAC\n";
        fs::write(home.path().join("output-device-v1.txt"), contents).unwrap();
        for kind in [Kind::Backup, Kind::Share] {
            let text = collect_from(home.path(), kind, &[]);
            assert!(!text.contains("pulseaudio") && !text.contains("DAC"), "{text}");
            let forged = format!(
                "{HEADER}\nkind={}\nfile=output-device-v1.txt {}\n{contents}\n",
                kind.slug(),
                contents.len()
            );
            assert_eq!(read(&forged).unwrap().files, []);
        }
    }

    #[test]
    fn shared_preferences_take_up_no_file_a_friend_may_not_and_no_unknown_one() {
        let text = "618player-settings-v1\nkind=share\n\
                    file=discord-v1.txt 3\nyes\n\
                    file=../escape.txt 3\nbad\n\
                    file=dates-v1.txt 4\na\r\nb\r\n";
        let bundle = read(text).unwrap();
        assert_eq!(bundle.files, [("dates-v1.txt", "a\nb\n".to_owned())]);
    }

    #[test]
    fn no_backup_and_no_share_carries_or_turns_on_the_lyrics_lookup() {
        let home = tempdir().unwrap();
        let name = "lyrics-lookup-v1.txt";
        let on = "618player-lyrics-lookup-v1\nonline=on\n";
        fs::write(home.path().join(name), on).unwrap();
        for kind in [Kind::Backup, Kind::Share] {
            assert!(!collect_from(home.path(), kind, &[]).contains("lyrics-lookup"));

            // One that was made to carry it all the same.
            let made = format!(
                "{HEADER}\nkind={}\nfile={name} {}\n{on}\n",
                kind.slug(),
                on.len()
            );
            let code = format!("{SHARE_PREFIX}{}", encode(made.as_bytes()));
            for text in [made, code] {
                let bundle = read(&text).unwrap();
                assert_eq!(bundle.files, []);
                let to = tempdir().unwrap();
                write_files(to.path(), &bundle).unwrap();
                assert!(!to.path().join(name).exists());
            }
        }
    }

    #[test]
    fn no_backup_and_no_share_carries_or_turns_on_what_was_chosen_of_friends() {
        let home = tempdir().unwrap();
        let name = "friends-v1.txt";
        let shown = "618player-friends-choices-v1\nrooms=shown\njoining=let-in\n";
        fs::write(home.path().join(name), shown).unwrap();
        for kind in [Kind::Backup, Kind::Share] {
            assert!(!collect_from(home.path(), kind, &[]).contains("friends"));
            let made = format!(
                "{HEADER}\nkind={}\nfile={name} {}\n{shown}\n",
                kind.slug(),
                shown.len()
            );
            assert_eq!(read(&made).unwrap().files, []);
        }
    }

    #[test]
    fn what_is_not_settings_is_refused() {
        for bad in [
            "",
            "hello",
            "618player-settings-v1\nkind=everything\n",
            "618player-settings-v1\nkind=backup\nfile=theme-v1.txt 99\nshort\n",
            "618player-settings-v1\nkind=backup\nsomething else\n",
            "618player-preferences:@@@",
        ] {
            assert!(read(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn only_the_folders_on_this_computer_are_added() {
        let home = tempdir().unwrap();
        let here = home.path().join("music");
        fs::create_dir_all(&here).unwrap();
        let gone = home.path().join("gone");
        assert_eq!(present(&[gone, here.clone()]), [here]);
    }

    #[test]
    fn a_row_says_what_came_of_it_and_the_backups_when_it_was_last() {
        let dates = dates::Format::default();
        let last = Moment {
            utc_ms: 1_766_000_000_000,
            offset_min: 0,
        };
        let mut status = Status {
            last: Some(last),
            said: None,
        };
        let (said, warning) = status.line(Kind::Backup, dates).unwrap();
        assert!(said.starts_with("Last backed up ") && !warning);
        assert_eq!(status.line(Kind::Share, dates), None);

        status.said = Some(Said::Failed(
            Kind::Share,
            "Not shared preferences".to_owned(),
        ));
        assert_eq!(
            status.line(Kind::Share, dates),
            Some(("Not shared preferences".to_owned(), true))
        );
        assert!(status
            .line(Kind::Backup, dates)
            .unwrap()
            .0
            .starts_with("Last"));
        let saved = "/storage/emulated/0/Download/618player-settings.txt";
        status.said = Some(Said::Saved(saved.into()));
        let line = "Saved in Download".to_owned();
        assert_eq!(status.line(Kind::Backup, dates), Some((line, false)));
        status.said = Some(Said::Copied);
        assert_eq!(
            status.line(Kind::Share, dates),
            Some(("Copied".to_owned(), false))
        );
    }
}
