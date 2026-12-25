//! Playlist files, `.m3u` and `.m3u8`: a path or a `file://` address a
//! line, each with an optional `#EXTINF` line before it that tells how
//! long the song is and what it is called.
//!
//! ```text
//! #EXTM3U
//! #PLAYLIST:Road Trip
//! #EXTINF:245,Someone - One
//! ../Music/Someone/One.flac
//! ```
//!
//! Other programs write them with either separator, from the list's
//! folder or from the root, in UTF-8 or in the letters of an old Windows,
//! and on computers whose folders are not this one's. A line is one of the
//! library's songs when it names its file, or when no file is where it
//! says and the end of its path is that of one song's file only. What is
//! read comes from anywhere: it is held to a size and a count, and nothing
//! it names is opened.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use icu_normalizer::DecomposingNormalizerBorrowed;

use super::track::Track;

/// The kinds of a playlist file, the one the app writes first.
pub(crate) const EXTENSIONS: [&str; 2] = ["m3u8", "m3u"];

/// The most a file may be, and the most songs it may name: many times
/// what a whole library written out comes to. Anything over it is no
/// playlist.
const MOST_BYTES: u64 = 16 << 20;
const MOST_SONGS: usize = 200_000;
/// The songs not found that are told of by name.
const MOST_LOST: usize = 10_000;
/// The characters of a path or a title that are told, and of a name.
const MOST_SAID: usize = 300;
const MOST_NAME: usize = 120;
/// The files that end alike one song is looked for among.
const MOST_ALIKE: usize = 64;
/// How far apart, in seconds, two lengths of one song may be written.
const SECONDS_APART: u64 = 2;
/// How many files of one name are kept apart by a number.
const MOST_NUMBERED: u32 = 99;
/// What Windows' Western letters have from 0x80 to 0x9f, where Latin-1 has
/// controls no file is named with.
const WINDOWS_LETTERS: [char; 32] = [
    '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8d}', '\u{17d}', '\u{8f}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\u{9d}', '\u{17e}', '\u{178}',
];

/// Where the paths of a list start that do not start at a root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Origin {
    /// In this folder, which the list is in.
    Folder(PathBuf),
    /// Nobody knows: the list is a copy the system made of the one picked
    /// (Android). They are tried from this folder, where the app writes
    /// its own lists, and then found by how they end.
    Lost(Option<PathBuf>),
}

impl Origin {
    /// That of the list picked as `path`.
    pub(crate) fn of(path: &Path) -> Self {
        if cfg!(target_os = "android") {
            Self::Lost(crate::platform::export_dir())
        } else {
            Self::Folder(path.parent().map(Path::to_path_buf).unwrap_or_default())
        }
    }

    fn folder(&self) -> Option<&Path> {
        match self {
            Self::Folder(folder) => Some(folder),
            Self::Lost(guess) => guess.as_deref(),
        }
    }
}

/// A song of a list whose file is not there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lost {
    /// What the list calls it, else its file's name.
    pub(crate) name: String,
    /// Its path as the list has it.
    pub(crate) path: String,
    /// The library knows it, and the playlist has it for when its file is
    /// back.
    pub(crate) kept: bool,
}

/// What a list holds of the library.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Imported {
    /// What the list calls itself, else its file's name.
    pub(crate) name: String,
    /// The songs it names, one named again counted again.
    pub(crate) songs: usize,
    /// The library's tracks among them, in its order and each once.
    pub(crate) tracks: Vec<i64>,
    /// The songs that were named before.
    pub(crate) repeats: usize,
    /// The songs the library does not have.
    pub(crate) unmatched: usize,
    /// Those of `tracks` whose files are not there now.
    pub(crate) absent: usize,
    /// The unmatched and the absent by name, in the list's order: the
    /// first [`MOST_LOST`] of them.
    pub(crate) lost: Vec<Lost>,
}

/// Reads the list at `path` and finds its songs among `tracks`.
pub(crate) fn import(path: &Path, origin: &Origin, tracks: &[Track]) -> Result<Imported, String> {
    let bytes = read(path)?;
    let text = decoded(&bytes);
    let list = parse(&text).ok_or("it names too many songs to be a playlist")?;
    let mut imported = matched(&list, origin, tracks);
    if imported.name.is_empty() {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        imported.name = one_line(&stem, MOST_NAME);
    }
    if imported.name.is_empty() {
        "Playlist".clone_into(&mut imported.name);
    }
    Ok(imported)
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    let said = |error: io::Error| error.to_string();
    // A pipe would be waited on for ever.
    if !fs::metadata(path).map_err(said)?.is_file() {
        return Err("it is not a file".to_owned());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MOST_BYTES + 1).read_to_end(&mut bytes))
        .map_err(said)?;
    if bytes.len() as u64 > MOST_BYTES {
        return Err("it is too large to be a playlist".to_owned());
    }
    Ok(bytes)
}

/// The text of a list: what its mark says it is written in, else UTF-8,
/// else, when it is not that, the Western letters old lists have.
fn decoded(bytes: &[u8]) -> Cow<'_, str> {
    let wide = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes
            .as_chunks()
            .0
            .iter()
            .map(|&pair| unit(pair))
            .collect();
        Cow::Owned(String::from_utf16_lossy(&units))
    };
    match bytes {
        [0xef, 0xbb, 0xbf, text @ ..] => String::from_utf8_lossy(text),
        [0xff, 0xfe, text @ ..] => wide(text, u16::from_le_bytes),
        [0xfe, 0xff, text @ ..] => wide(text, u16::from_be_bytes),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => Cow::Borrowed(text),
            Err(_) => Cow::Owned(
                bytes
                    .iter()
                    .map(|&byte| match byte {
                        0x80..=0x9f => WINDOWS_LETTERS[usize::from(byte - 0x80)],
                        byte => char::from(byte),
                    })
                    .collect(),
            ),
        },
    }
}

/// A song as a list names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Entry<'a> {
    path: &'a str,
    title: Option<&'a str>,
    seconds: Option<u64>,
}

#[derive(Debug, Default)]
struct List<'a> {
    name: Option<&'a str>,
    entries: Vec<Entry<'a>>,
}

/// The songs `text` names; none when they are over [`MOST_SONGS`]. A line
/// that starts with `#` and says nothing known is a comment.
fn parse(text: &str) -> Option<List<'_>> {
    let mut list = List::default();
    let mut next = Entry::default();
    for line in text.split(['\n', '\r']).map(str::trim) {
        if line.is_empty() {
            continue;
        }
        let Some(said) = line.strip_prefix('#') else {
            if list.entries.len() == MOST_SONGS {
                return None;
            }
            next.path = line;
            list.entries.push(std::mem::take(&mut next));
            continue;
        };
        let Some((tag, value)) = said.split_once(':') else {
            continue;
        };
        if tag.eq_ignore_ascii_case("EXTINF") {
            let (length, title) = value.split_once(',').unwrap_or((value, ""));
            // `-1` is a length nobody knows; `245.3` and attributes after
            // the number are written too.
            let digits = length.trim_start();
            let end = digits
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(digits.len());
            next.seconds = digits[..end].parse().ok().filter(|&seconds| seconds > 0);
            next.title = Some(title.trim()).filter(|title| !title.is_empty());
        } else if tag.eq_ignore_ascii_case("PLAYLIST") {
            list.name = Some(value.trim());
        }
    }
    Some(list)
}

fn matched(list: &List<'_>, origin: &Origin, tracks: &[Track]) -> Imported {
    let library = Songs::of(tracks);
    let mut imported = Imported {
        name: one_line(list.name.unwrap_or_default(), MOST_NAME),
        songs: list.entries.len(),
        ..Imported::default()
    };
    let mut held = HashSet::new();
    for entry in &list.entries {
        let found = library.find(entry, origin);
        if let Some(track) = found {
            if !held.insert(track.id) {
                imported.repeats += 1;
                continue;
            }
            imported.tracks.push(track.id);
            if track.present {
                continue;
            }
            imported.absent += 1;
        } else {
            imported.unmatched += 1;
        }
        if imported.lost.len() < MOST_LOST {
            let file = || entry.path.rsplit(['/', '\\']).next().unwrap_or_default();
            imported.lost.push(Lost {
                name: one_line(entry.title.unwrap_or_else(file), MOST_SAID),
                path: one_line(entry.path, MOST_SAID),
                kept: found.is_some(),
            });
        }
    }
    imported
}

/// Where a line says its song is.
struct Address<'a> {
    path: Cow<'a, [u8]>,
    /// It starts at a root or a drive, not at the list's folder.
    rooted: bool,
}

impl<'a> Address<'a> {
    fn plain(path: Cow<'a, [u8]>) -> Self {
        let rooted = path.first().is_some_and(is_separator) || starts_at_drive(&path);
        Self { path, rooted }
    }

    /// What `line` names; nothing for a song that is on no disk, as a
    /// radio station is.
    fn of(line: &'a str) -> Option<Self> {
        let scheme = "file:";
        if let Some((start, rest)) = line.split_at_checked(scheme.len())
            && start.eq_ignore_ascii_case(scheme)
            && rest.starts_with(['/', '\\'])
        {
            let rest = match rest.strip_prefix("//") {
                Some(rest) => match rest.split_at_checked("localhost".len()) {
                    Some((host, path)) if host.eq_ignore_ascii_case("localhost") => path,
                    _ if rest.starts_with('/') => rest,
                    // Another computer's.
                    _ => &line[scheme.len()..],
                },
                None => rest,
            };
            // `file:///C:/Music`, and `file://C:/Music` as it is miswritten.
            let drive = rest.trim_start_matches(['/', '\\']);
            let path = if starts_at_drive(drive.as_bytes()) {
                drive
            } else {
                rest
            };
            return Some(Self {
                path: unescaped(path).into(),
                rooted: true,
            });
        }
        let elsewhere = line.split_once("://").is_some_and(|(scheme, _)| {
            scheme.len() > 1 && scheme.bytes().all(|byte| byte.is_ascii_alphanumeric())
        });
        (!elsewhere).then(|| Self::plain(line.as_bytes().into()))
    }

    /// Its parts from the root, as far as is known: from `folder` when it
    /// starts there.
    fn parts<'b>(&'b self, folder: Option<&'b Path>) -> Vec<&'b [u8]> {
        let folder = folder.map(|folder| folder.as_os_str().as_encoded_bytes());
        let from = match folder {
            Some(folder) if !self.rooted => folder,
            // `\Music` is on the drive the list is on.
            Some(folder) if starts_at_drive(folder) && !self.on_network() => {
                if starts_at_drive(&self.path) { &[] } else { &folder[..2] }
            }
            _ => &[],
        };
        settled(split(from).chain(split(&self.path)))
    }

    /// It names a computer, `\\server\share`: one a stranger's list names
    /// is never asked for anything.
    fn on_network(&self) -> bool {
        self.path.iter().take(2).filter(|byte| is_separator(byte)).count() == 2
    }

    /// The path to look for its file at, where that can be told.
    fn on_disk(&self, origin: &Origin) -> Option<PathBuf> {
        let path = PathBuf::from(String::from_utf8_lossy(&self.path).replace('\\', "/"));
        match origin {
            _ if self.on_network() => None,
            // One that starts at a root goes there from any folder.
            Origin::Folder(folder) => Some(folder.join(path)),
            Origin::Lost(_) => self.rooted.then_some(path),
        }
    }
}

const fn is_separator(byte: &u8) -> bool {
    matches!(byte, b'/' | b'\\')
}

fn starts_at_drive(path: &[u8]) -> bool {
    matches!(path, [letter, b':'] | [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
}

/// `text` with its `%20`s read; a `%` before anything else is itself.
fn unescaped(text: &str) -> Vec<u8> {
    let digit = |byte: Option<&u8>| byte.and_then(|&byte| char::from(byte).to_digit(16));
    let bytes = text.as_bytes();
    let mut read = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        match (byte, digit(bytes.get(at + 1)), digit(bytes.get(at + 2))) {
            (b'%', Some(high), Some(low)) => {
                read.push((high * 16 + low) as u8);
                at += 3;
            }
            _ => {
                read.push(byte);
                at += 1;
            }
        }
    }
    read
}

/// The parts of a path, whichever way its separators lean.
fn split(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.split(is_separator)
        .filter(|part| !part.is_empty() && *part != b".")
}

/// `parts` with every `..` taken with what it leaves; one that climbs out
/// of what is known is dropped.
fn settled<'a>(parts: impl Iterator<Item = &'a [u8]>) -> Vec<&'a [u8]> {
    let mut settled = Vec::new();
    for part in parts {
        if part == b".." {
            settled.pop();
        } else {
            settled.push(part);
        }
    }
    settled
}

/// What tells one path from another here: Windows does not mind its case.
fn key(parts: &[&[u8]]) -> Vec<u8> {
    let key = parts.join(&b'/');
    if cfg!(windows) {
        String::from_utf8_lossy(&key).to_lowercase().into_bytes()
    } else {
        key
    }
}

/// A path from its file back, each part in lower case and its accents
/// apart from their letters, as macOS writes them: paths that end alike
/// start alike this way, and are neighbours once sorted.
fn from_the_end(parts: &[&[u8]]) -> String {
    let mut end = String::new();
    for part in parts.iter().rev() {
        end.extend(
            DecomposingNormalizerBorrowed::new_nfd()
                .normalize_iter(String::from_utf8_lossy(part).chars())
                .flat_map(char::to_lowercase),
        );
        end.push('/');
    }
    end
}

/// The library's tracks, to be found by path. Those of a folder that was
/// taken out of the library are not among them.
struct Songs<'a> {
    tracks: &'a [Track],
    by_path: HashMap<Vec<u8>, usize>,
    /// Every path [`from_the_end`], sorted: made for the first song that
    /// is not where its list says.
    by_end: OnceCell<Vec<(String, usize)>>,
}

impl<'a> Songs<'a> {
    fn of(tracks: &'a [Track]) -> Self {
        let mut songs = Self {
            tracks,
            by_path: HashMap::with_capacity(tracks.len()),
            by_end: OnceCell::new(),
        };
        for (at, parts) in songs.parts() {
            songs.by_path.insert(key(&parts), at);
        }
        songs
    }

    fn parts(&self) -> impl Iterator<Item = (usize, Vec<&'a [u8]>)> + use<'a> {
        let tracks = self.tracks.iter().enumerate();
        tracks
            .filter(|(_, track)| track.folder_id.is_some())
            .map(|(at, track)| {
                let path = track.path.as_os_str().as_encoded_bytes();
                (at, settled(split(path)))
            })
    }

    fn find(&self, entry: &Entry<'_>, origin: &Origin) -> Option<&'a Track> {
        let address = Address::of(entry.path)?;
        self.find_at(&address, entry, origin).or_else(|| {
            // Some write the paths of a list as they would an address's.
            let plain = unescaped(entry.path);
            if plain == entry.path.as_bytes() {
                return None;
            }
            self.find_at(&Address::plain(plain.into()), entry, origin)
        })
    }

    fn find_at(
        &self,
        address: &Address<'_>,
        entry: &Entry<'_>,
        origin: &Origin,
    ) -> Option<&'a Track> {
        let whole = key(&address.parts(origin.folder()));
        if let Some(&at) = self.by_path.get(&whole) {
            return Some(&self.tracks[at]);
        }
        let track = self.ending_as(address, entry, origin)?;
        // A file that is where the list says is that song and no other:
        // the library's only when both are one file, by way of a link.
        match address.on_disk(origin).map(fs::canonicalize) {
            Some(Ok(named)) => fs::canonicalize(&track.path)
                .is_ok_and(|path| path == named)
                .then_some(track),
            _ => Some(track),
        }
    }

    /// The one track whose path ends as the address does: in its file and
    /// the folder that is in at least, or, when nobody knows where the
    /// list was, in all the list says.
    fn ending_as(
        &self,
        address: &Address<'_>,
        entry: &Entry<'_>,
        origin: &Origin,
    ) -> Option<&'a Track> {
        let ends = self.by_end.get_or_init(|| {
            let mut ends: Vec<_> = self
                .parts()
                .map(|(at, parts)| (from_the_end(&parts), at))
                .collect();
            ends.sort_unstable();
            ends
        });
        let sought = from_the_end(&address.parts(None));
        // The path that shares the most with it is beside its place.
        let place = ends.partition_point(|(end, _)| *end < sought);
        let shared = ends[place.saturating_sub(1)..]
            .iter()
            .take(2)
            .map(|(end, _)| shared_parts(end, &sought))
            .max()?;
        let alike = &sought[..shared];
        let all = !address.rooted && matches!(origin, Origin::Lost(_)) && shared == sought.len();
        if alike.is_empty() || (alike.matches('/').count() < 2 && !all) {
            return None;
        }
        let first = ends.partition_point(|(end, _)| end.as_str() < alike);
        let mut found: Vec<&Track> = ends[first..]
            .iter()
            .take_while(|(end, _)| end.starts_with(alike))
            .take(MOST_ALIKE + 1)
            .map(|&(_, at)| &self.tracks[at])
            .collect();
        if found.len() > MOST_ALIKE {
            return None;
        }
        // Not a song of another length; and of several, one that is there,
        // then the one that is called what the list calls it.
        found.retain(|track| lasts(track, entry.seconds));
        narrow(&mut found, |track| track.present);
        narrow(&mut found, |track| {
            entry
                .title
                .is_some_and(|title| title == track.title || title == called(track))
        });
        match found[..] {
            [track] => Some(track),
            _ => None,
        }
    }
}

/// Keeps those of several that `are`, if any is.
fn narrow(found: &mut Vec<&Track>, are: impl Fn(&Track) -> bool) {
    if found.len() > 1 && found.iter().any(|track| are(track)) {
        found.retain(|track| are(track));
    }
}

/// How much of two paths [`from_the_end`] is the same, in whole parts.
fn shared_parts(one: &str, other: &str) -> usize {
    let same = one
        .bytes()
        .zip(other.bytes())
        .take_while(|(one, other)| one == other)
        .count();
    let parts = &one.as_bytes()[..same];
    parts
        .iter()
        .rposition(|&byte| byte == b'/')
        .map_or(0, |at| at + 1)
}

fn lasts(track: &Track, seconds: Option<u64>) -> bool {
    match (track.duration_ms, seconds) {
        (Some(ms), Some(seconds)) => (ms / 1_000).abs_diff(seconds) <= SECONDS_APART,
        _ => true,
    }
}

/// "Someone - One", as lists call a song; its title alone when nobody is
/// named.
fn called(track: &Track) -> String {
    let title = match track.artist.as_deref() {
        Some(artist) if !artist.is_empty() => format!("{artist} - {}", track.title),
        _ => track.title.clone(),
    };
    one_line(&title, MOST_SAID)
}

/// `text` on one line, at most `most` characters of it.
fn one_line(text: &str, most: usize) -> String {
    let line: String = text
        .trim()
        .chars()
        .take(most)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    line.trim().to_owned()
}

/// Writes the playlist `name` of `tracks` to `path`, and tells where it
/// went. One without a list's kind gets it. `new` takes the place of no
/// file: the list goes beside one that is there, under a number.
pub(crate) fn export(
    name: &str,
    tracks: &[Track],
    path: PathBuf,
    new: bool,
) -> Result<PathBuf, String> {
    let named = path.extension().is_some_and(|kind| {
        EXTENSIONS
            .iter()
            .any(|known| kind.eq_ignore_ascii_case(known))
    });
    let text = written(name, tracks, path.parent().unwrap_or(Path::new("")));
    if named && !new {
        return fs::write(&path, text)
            .map(|()| path)
            .map_err(|error| error.to_string());
    }
    let mut stem = path.into_os_string();
    let mut kind = format!(".{}", EXTENSIONS[0]);
    if named {
        let whole = PathBuf::from(&stem);
        if let Some(extension) = whole.extension() {
            kind = format!(".{}", extension.to_string_lossy());
        }
        stem = whole.with_extension("").into_os_string();
    }
    for number in 1..=MOST_NUMBERED {
        let mut path = stem.clone();
        if number > 1 {
            path.push(format!(" ({number})"));
        }
        path.push(&kind);
        let path = PathBuf::from(path);
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        };
        return match file.write_all(text.as_bytes()) {
            Ok(()) => Ok(path),
            Err(error) => {
                // Half a list is none.
                let _ = fs::remove_file(&path);
                Err(error.to_string())
            }
        };
    }
    Err("too many files of that name are there".to_owned())
}

/// The list of `tracks` as it is written in `folder`.
fn written(name: &str, tracks: &[Track], folder: &Path) -> String {
    // The system climbs from where a link leads, not from the link: from a
    // folder reached through one, `..` is another folder than it reads as.
    let climbs = cfg!(windows) || folder.canonicalize().is_ok_and(|real| real == folder);
    let mut text = format!("#EXTM3U\n#PLAYLIST:{}\n", one_line(name, MOST_NAME));
    for track in tracks {
        let seconds = match track.duration_ms {
            Some(ms) if ms > 0 => ((ms + 500) / 1_000).to_string(),
            _ => "-1".to_owned(),
        };
        text.push_str(&format!(
            "#EXTINF:{seconds},{}\n{}\n",
            called(track),
            line_of(&track.path, folder, climbs)
        ));
    }
    text
}

/// The line that names the file at `path` in a list in `folder`: from that
/// folder, unless the two are on different drives or it would climb where
/// it may not (`climbs`).
fn line_of(path: &Path, folder: &Path, climbs: bool) -> String {
    let near = relative(path, folder).filter(|near| climbs || !near.starts_with(".."));
    let near = near.as_deref().unwrap_or(path);
    let Some(line) = near.to_str().filter(|line| !line.contains(['\n', '\r'])) else {
        return address_of(path);
    };
    // One that would be read as a comment, a root, a drive or an address,
    // or lose the space it starts with.
    let first = line.split(['/', '\\']).next().unwrap_or_default();
    let misread = near.is_relative()
        && (line.starts_with(['#', '\\']) || line.starts_with(char::is_whitespace) || first.contains(':'));
    if misread {
        format!(".{}{line}", std::path::MAIN_SEPARATOR)
    } else {
        line.to_owned()
    }
}

/// `path` from `folder`; none when no way leads there, as from one drive
/// to another.
fn relative(path: &Path, folder: &Path) -> Option<PathBuf> {
    let (mut to, mut from) = (path.components().peekable(), folder.components().peekable());
    let mut shared = false;
    while to.peek().is_some() && to.peek() == from.peek() {
        to.next();
        from.next();
        shared = true;
    }
    shared.then(|| from.map(|_| Component::ParentDir).chain(to).collect())
}

/// The `file://` address of `path`, which holds what a line cannot: a line
/// break, or letters that are none in Unicode.
fn address_of(path: &Path) -> String {
    let mut address = "file://".to_owned();
    if !path.starts_with("/") {
        address.push('/');
    }
    for &byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'\\' if cfg!(windows) => address.push('/'),
            b'/' | b':' | b'-' | b'.' | b'_' | b'~' => address.push(char::from(byte)),
            byte if byte.is_ascii_alphanumeric() => address.push(char::from(byte)),
            byte => address.push_str(&format!("%{byte:02X}")),
        }
    }
    address
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::library::test_track;

    /// Tracks 1, 2 and so on, at `paths`.
    fn library(paths: &[&str]) -> Vec<Track> {
        (1..)
            .zip(paths)
            .map(|(id, path)| test_track(id, PathBuf::from(path), None))
            .collect()
    }

    /// What a list of `text` in `/lists` holds of `tracks`.
    fn read_in_lists(text: &str, tracks: &[Track]) -> Imported {
        let origin = Origin::Folder(PathBuf::from("/lists"));
        matched(&parse(text).unwrap(), &origin, tracks)
    }

    /// The same of a list nobody knows the folder of.
    fn read_as_a_copy(text: &str, tracks: &[Track]) -> Imported {
        let origin = Origin::Lost(Some(PathBuf::from("/storage/emulated/0/Download")));
        matched(&parse(text).unwrap(), &origin, tracks)
    }

    #[test]
    fn a_line_names_a_song_from_the_lists_folder_or_the_root_with_either_separator() {
        let tracks = library(&["/lists/a.flac", "/lists/sub/b.flac", "/music/c d.flac"]);
        for (line, id) in [
            ("a.flac", 1),
            ("./a.flac", 1),
            ("sub/../a.flac", 1),
            (".\\sub\\b.flac", 2),
            ("sub//b.flac", 2),
            ("../music/c d.flac", 3),
            ("..\\music\\c d.flac", 3),
            ("/music/c d.flac", 3),
            ("\\music\\c d.flac", 3),
            ("file:///music/c%20d.flac", 3),
            ("FILE://localhost/music/c%20d.flac", 3),
            ("file:/music/c%20d.flac", 3),
            ("../music/c%20d.flac", 3),
        ] {
            assert_eq!(read_in_lists(line, &tracks).tracks, [id], "{line}");
        }
    }

    #[test]
    fn a_list_is_read_whatever_ends_its_lines_and_whatever_else_it_says() {
        let tracks = library(&["/lists/a.flac", "/lists/b.flac", "/lists/50%.flac"]);
        let text = "#EXTM3U\r\n#PLAYLIST: Mix \r\n\r\n#EXTINF:12,One\r\na.flac\r\n# a note\r\n\
                    #EXTVLCOPT:network-caching=1000\r\n  b.flac  \r\n50%.flac\r\n#EXTINF:";
        let read = read_in_lists(text, &tracks);
        assert_eq!(read.name, "Mix");
        assert_eq!((read.songs, read.tracks), (3, vec![1, 2, 3]));
        assert_eq!(read_in_lists("a.flac\rb.flac", &tracks).tracks, [1, 2]);

        let list = parse("#EXTINF:-1 logo=\"x\",A, B\na\n#extinf:245.7,\nb\nc").unwrap();
        let said: Vec<_> = list.entries.iter().map(|e| (e.seconds, e.title)).collect();
        assert_eq!(said, [(None, Some("A, B")), (Some(245), None), (None, None)]);
    }

    #[test]
    fn a_list_is_read_in_utf_8_with_a_mark_or_without_and_else_in_western_letters() {
        assert_eq!(decoded("\u{feff}Björk".as_bytes()), "Björk");
        assert_eq!(decoded("Björk".as_bytes()), "Björk");
        assert_eq!(decoded(b"Bj\xf6rk \x96 Don\x92t"), "Björk \u{2013} Don\u{2019}t");
        assert_eq!(decoded(b"\xff\xfeB\0\xf6\0"), "Bö");
        assert_eq!(decoded(b"\xfe\xff\0B\0\xf6"), "Bö");
        assert_eq!(decoded(b""), "");
    }

    #[test]
    fn songs_not_found_are_named_and_repeats_are_dropped_and_counted() {
        let mut tracks = library(&["/lists/a.flac", "/lists/b.flac"]);
        tracks[1].present = false;
        let read = read_in_lists(
            "a.flac\n#EXTINF:9,Someone - Gone\nx/gone.flac\n./a.flac\nb.flac\nhttp://radio/a.flac",
            &tracks,
        );
        assert_eq!(read.tracks, [1, 2]);
        assert_eq!((read.songs, read.repeats), (5, 1));
        assert_eq!((read.unmatched, read.absent), (2, 1));
        let lost = |name: &str, path: &str, kept| Lost {
            name: name.to_owned(),
            path: path.to_owned(),
            kept,
        };
        assert_eq!(
            read.lost,
            [
                lost("Someone - Gone", "x/gone.flac", false),
                lost("b.flac", "b.flac", true),
                lost("a.flac", "http://radio/a.flac", false),
            ]
        );
    }

    #[test]
    fn a_song_of_a_folder_taken_out_of_the_library_is_not_found() {
        let mut tracks = library(&["/lists/a.flac"]);
        tracks[0].folder_id = None;
        tracks[0].present = false;
        let read = read_in_lists("a.flac", &tracks);
        assert!(read.tracks.is_empty());
        assert_eq!(read.unmatched, 1);
    }

    #[test]
    fn a_list_from_another_computer_finds_songs_by_their_file_and_its_folder() {
        let tracks = library(&[
            "/music/Björk/Homogenic/01 Jóga.flac",
            "/music/Other/Post/01 Jóga.flac",
            "/music/Someone/CD1/01.flac",
        ]);
        for line in [
            "C:\\Users\\Ada\\Music\\Björk\\Homogenic\\01 Jóga.flac",
            "file:///D:/music/BJÖRK/homogenic/01%20J%C3%B3ga.flac",
            // As macOS writes accents.
            "/Volumes/x/Homogenic/01 Jo\u{301}ga.flac",
        ] {
            assert_eq!(read_in_lists(line, &tracks).tracks, [1], "{line}");
        }
        // A file's name alone says too little, and a folder that is another
        // makes it another song; so does another length.
        assert!(read_in_lists("01 Jóga.flac", &tracks).tracks.is_empty());
        assert!(read_in_lists("E:\\Live\\01 Jóga.flac", &tracks).tracks.is_empty());
        let mut timed = tracks.clone();
        timed[2].duration_ms = Some(200_900);
        let of = |seconds| format!("#EXTINF:{seconds},x\nE:\\Else\\CD1\\01.flac");
        assert_eq!(read_in_lists(&of(201), &timed).tracks, [3]);
        assert!(read_in_lists(&of(90), &timed).tracks.is_empty());
    }

    #[test]
    fn a_copied_list_finds_songs_by_all_it_says_of_them() {
        let tracks = library(&[
            "/storage/emulated/0/Music/A/one.flac",
            "/storage/1234-ABCD/Music/A/one.flac",
            "/storage/emulated/0/Music/B/two.flac",
            "/storage/emulated/0/Music/C/three.flac",
            "/storage/emulated/0/Music/D/three.flac",
        ]);
        // The app's own list, written to Download.
        assert_eq!(read_as_a_copy("../Music/A/one.flac", &tracks).tracks, [1]);
        let other = "../../../1234-ABCD/Music/A/one.flac";
        assert_eq!(read_as_a_copy(other, &tracks).tracks, [2]);
        // One that lay beside its songs.
        assert_eq!(read_as_a_copy("two.flac", &tracks).tracks, [3]);
        assert_eq!(read_as_a_copy("B\\two.flac", &tracks).tracks, [3]);
        // Two songs it may be: neither, unless its title tells.
        assert!(read_as_a_copy("three.flac", &tracks).tracks.is_empty());
        let mut titled = tracks;
        titled[4].title = "Three".to_owned();
        titled[4].artist = Some("D".to_owned());
        let said = "#EXTINF:-1,D - Three\nthree.flac";
        assert_eq!(read_as_a_copy(said, &titled).tracks, [5]);
        // All it says is not so of any.
        assert!(read_as_a_copy("Z/two.flac", &titled).tracks.is_empty());
        assert!(read_as_a_copy("..", &titled).tracks.is_empty());
    }

    #[test]
    fn a_list_on_a_windows_drive_starts_there() {
        let folder = Some(Path::new("D:\\Lists"));
        let from = |line: &str| {
            let address = Address::of(line).unwrap();
            String::from_utf8(address.parts(folder).join(&b'/')).unwrap()
        };
        assert_eq!(from("a.mp3"), "D:/Lists/a.mp3");
        assert_eq!(from("..\\Music\\a.mp3"), "D:/Music/a.mp3");
        assert_eq!(from("\\Music\\a.mp3"), "D:/Music/a.mp3");
        assert_eq!(from("C:\\Music\\a.mp3"), "C:/Music/a.mp3");
        assert_eq!(from("file:///C:/Music/a%20b.mp3"), "C:/Music/a b.mp3");
        assert_eq!(from("file://C:/Music/a.mp3"), "C:/Music/a.mp3");
        assert_eq!(from("\\\\nas\\music\\a.mp3"), "nas/music/a.mp3");
        assert_eq!(from("file://nas/music/a.mp3"), "nas/music/a.mp3");
        // No computer a list names is asked for a file.
        let origin = Origin::Folder(PathBuf::from("/lists"));
        for line in ["\\\\nas\\music\\a.mp3", "file://nas/music/a.mp3"] {
            assert_eq!(Address::of(line).unwrap().on_disk(&origin), None);
        }
    }

    #[test]
    fn a_file_that_is_there_outside_the_library_is_not_taken_for_one_in_it() {
        let folder = tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let song = root.join("music/Album/one.flac");
        let other = root.join("other/Album/one.flac");
        for path in [&song, &other] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        let tracks = [test_track(1, song.clone(), None)];
        let origin = Origin::Folder(root.clone());
        let read = |line: &str| matched(&parse(line).unwrap(), &origin, &tracks);
        assert_eq!(read("other/Album/one.flac").unmatched, 1);
        assert_eq!(read("gone/Album/one.flac").tracks, [1]);
        // The same file by way of a link is that song.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("music"), root.join("linked")).unwrap();
            assert_eq!(read("linked/Album/one.flac").tracks, [1]);
        }
    }

    #[test]
    fn what_is_no_playlist_is_refused_or_holds_nothing() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("list.m3u");
        let origin = Origin::Folder(folder.path().to_path_buf());
        let tracks = library(&["/music/a.flac"]);
        let import = || import(&path, &origin, &tracks);

        assert!(import().is_err());
        let garbage: Vec<u8> = (0..200_000u32).map(|n| ((n * 7919) >> 3) as u8).collect();
        for bytes in [&b""[..], b"#", b"#EXTINF", b"\xef\xbb\xbf", b"%\n%4\n:\n//\n..\n\0", &garbage] {
            fs::write(&path, bytes).unwrap();
            assert!(import().unwrap().tracks.is_empty());
        }
        // One endless line is told of by its start.
        fs::write(&path, "x".repeat(4 << 20)).unwrap();
        assert_eq!(import().unwrap().lost[0].path.len(), MOST_SAID);
        fs::write(&path, "a\n".repeat(MOST_SONGS + 1)).unwrap();
        assert!(import().is_err());
        File::create(&path).unwrap().set_len(MOST_BYTES + 1).unwrap();
        assert!(import().is_err());
        assert!(super::import(folder.path(), &origin, &tracks).is_err());
    }

    #[test]
    fn the_songs_not_found_that_are_named_have_an_end_and_all_are_counted() {
        let read = read_in_lists(&"gone.flac\n".repeat(MOST_LOST + 5), &[]);
        assert_eq!((read.unmatched, read.lost.len()), (MOST_LOST + 5, MOST_LOST));
    }

    #[test]
    fn a_list_is_named_by_itself_and_else_by_its_file() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("Road Trip.m3u8");
        let origin = Origin::of(&path);
        for (text, name) in [("a", "Road Trip"), ("#PLAYLIST:", "Road Trip"), ("#PLAYLIST:Mix", "Mix")] {
            fs::write(&path, text).unwrap();
            assert_eq!(import(&path, &origin, &[]).unwrap().name, name);
        }
    }

    #[test]
    fn an_exported_playlist_imports_back_as_it_was() {
        let folder = tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut paths: Vec<PathBuf> = [
            "Lists/#1 Hits/one.flac",
            "Lists/ space/one.flac",
            "Lists/Mix: Two/one.flac",
            "Lists/one.flac",
            "Music/Sigur Rós/Ágætis byrjun/01.flac",
            "Music/100%25/a%20b.flac",
            "Music/a b.flac",
        ]
        .iter()
        .map(|path| root.join(path))
        .collect();
        #[cfg(unix)]
        {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt;

            paths.push(root.join("Music/line\nbreak\\.flac"));
            paths.push(root.join(OsStr::from_bytes(b"Music/Bj\xf6rk.flac")));
        }
        let mut tracks: Vec<Track> = (1..)
            .zip(&paths)
            .map(|(id, path)| test_track(id, path.clone(), None))
            .collect();
        tracks[0].title = "One\nand two".to_owned();
        tracks[0].duration_ms = Some(61_600);
        tracks[2].present = false;
        tracks.reverse();
        let ids: Vec<i64> = tracks.iter().map(|track| track.id).collect();

        let lists = root.join("Lists");
        fs::create_dir_all(&lists).unwrap();
        let path = export("Mix / Two", &tracks, lists.join("mix.m3u8"), false).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("#EXTM3U\n#PLAYLIST:Mix / Two\n"));
        assert!(text.contains("#EXTINF:62,One and two\n"));
        let read = import(&path, &Origin::Folder(lists), &tracks).unwrap();
        assert_eq!(read.name, "Mix / Two");
        assert_eq!(read.tracks, ids);
        assert_eq!((read.unmatched, read.repeats, read.absent), (0, 0, 1));
    }

    #[cfg(unix)]
    #[test]
    fn a_list_names_its_songs_from_where_it_is_saved_when_it_can() {
        let line = |path: &str, climbs| line_of(Path::new(path), Path::new("/home/a/Lists"), climbs);
        assert_eq!(line("/home/a/Lists/x/one.flac", true), "x/one.flac");
        assert_eq!(line("/home/a/Music/one.flac", true), "../Music/one.flac");
        assert_eq!(line("/home/a/Music/one.flac", false), "/home/a/Music/one.flac");
        assert_eq!(line("/home/a/Lists/x/one.flac", false), "x/one.flac");
        assert_eq!(line("/home/a/Lists/#1.flac", true), "./#1.flac");
        assert_eq!(line("/home/a/a\nb.flac", true), "file:///home/a/a%0Ab.flac");
        assert_eq!(relative(Path::new("a"), Path::new("b")), None);
    }

    #[test]
    fn a_list_takes_the_place_of_a_file_only_where_it_was_said_to() {
        let folder = tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        let save = |name: &str, new| export("Mix", &[], at(name), new).unwrap();

        assert_eq!(save("a.M3U", false), at("a.M3U"));
        assert_eq!(save("a.M3U", false), at("a.M3U"));
        assert_eq!(save("v1.5", false), at("v1.5.m3u8"));
        fs::write(at("v1.5.m3u8"), "mine").unwrap();
        assert_eq!(save("v1.5", false), at("v1.5 (2).m3u8"));
        assert_eq!(fs::read_to_string(at("v1.5.m3u8")).unwrap(), "mine");
        assert_eq!(save("b.m3u8", true), at("b.m3u8"));
        assert_eq!(save("b.m3u8", true), at("b (2).m3u8"));
        assert!(export("Mix", &[], at("none/a.m3u8"), false).is_err());
    }

    #[test]
    fn a_song_that_could_be_any_of_many_is_not_found() {
        let paths: Vec<String> = (0..=MOST_ALIKE).map(|n| format!("/music/{n}/CD1/01.flac")).collect();
        let mut tracks = library(&paths.iter().map(String::as_str).collect::<Vec<_>>());
        tracks[7].title = "Seven".to_owned();
        let line = "#EXTINF:-1,Seven\nE:\\x\\CD1\\01.flac";
        assert_eq!(read_as_a_copy(line, &tracks).unmatched, 1);
        tracks.pop();
        assert_eq!(read_as_a_copy(line, &tracks).tracks, [8]);
    }
}
