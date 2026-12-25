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
//! library's songs when it names its file. When no file is where it says,
//! it is the song whose path ends as its does, if what the list calls it
//! fits; without a name to tell by, that is a guess, and told as one. What
//! is read comes from anywhere: it is held to a size and a count, and
//! nothing it names is opened.

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use icu_normalizer::DecomposingNormalizerBorrowed;

use super::identity::words;
use super::track::{Track, fallback_title};

/// The kinds of a playlist file, the one the app writes first.
pub(crate) const EXTENSIONS: [&str; 2] = ["m3u8", "m3u"];

/// The most a file may be, and the most songs it may name: many times
/// what a whole library written out comes to. Anything over it is no
/// playlist.
const MOST_BYTES: u64 = 16 << 20;
const MOST_SONGS: usize = 200_000;
/// The songs with something to tell that are told of by name.
const MOST_TOLD: usize = 10_000;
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

/// A song of a list that is not simply in the playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Told {
    /// What the list calls it, else its file's name.
    pub(crate) name: String,
    /// Its path as the list has it.
    pub(crate) path: String,
    pub(crate) why: Why,
}

/// What there is to tell of a song of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Why {
    /// No song of the library is it.
    Missing,
    /// Several may be, and nothing tells which: none was taken.
    Several,
    /// The library knows it, and the playlist has it for when its file is
    /// back.
    Absent,
    /// The song called this was taken for it by the names of its file and
    /// folder, with nothing else to tell by.
    Guess(String),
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
    /// The songs that were not found.
    pub(crate) unmatched: usize,
    /// Those of `tracks` whose files are not there now.
    pub(crate) absent: usize,
    /// Those of `tracks` that are guesses.
    pub(crate) guesses: usize,
    /// All of these by name, in the list's order: the first [`MOST_TOLD`]
    /// of them.
    pub(crate) told: Vec<Told>,
    /// There are more of them than that.
    pub(crate) untold: bool,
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

/// The text of a list: what its mark says it is written in, else UTF-8
/// and, for a line that is not that, the Western letters old lists have. A
/// line apart: one bad byte is no reason to misread the others.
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
    let bytes = match bytes {
        [0xff, 0xfe, text @ ..] => return wide(text, u16::from_le_bytes),
        [0xfe, 0xff, text @ ..] => return wide(text, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, text @ ..] => text,
        text => text,
    };
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(text);
    }
    let mut text = String::with_capacity(bytes.len());
    for line in bytes.split_inclusive(|byte| matches!(byte, b'\n' | b'\r')) {
        match std::str::from_utf8(line) {
            Ok(line) => text.push_str(line),
            Err(_) => text.extend(line.iter().map(|&byte| match byte {
                0x80..=0x9f => WINDOWS_LETTERS[usize::from(byte - 0x80)],
                byte => char::from(byte),
            })),
        }
    }
    Cow::Owned(text)
}

/// A song as a list names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Entry<'a> {
    path: &'a str,
    title: Option<&'a str>,
    seconds: Option<u64>,
}

impl<'a> Entry<'a> {
    /// The name of its file.
    fn file(&self) -> &'a str {
        self.path.rsplit(['/', '\\']).next().unwrap_or_default()
    }

    /// What the list calls the song in words, folded; nothing when that is
    /// only its file's name, as programs write that read no tags.
    fn said(&self) -> Option<String> {
        let said = words(self.title?);
        let file = self.file();
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        (!said.is_empty() && said != words(stem)).then_some(said)
    }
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
        let why = match found {
            Found::Song(track) | Found::Guess(track) => {
                if !held.insert(track.id) {
                    imported.repeats += 1;
                    continue;
                }
                imported.tracks.push(track.id);
                imported.absent += usize::from(!track.present);
                match found {
                    Found::Guess(_) => {
                        imported.guesses += 1;
                        Why::Guess(called(track))
                    }
                    _ if !track.present => Why::Absent,
                    _ => continue,
                }
            }
            Found::Several => {
                imported.unmatched += 1;
                Why::Several
            }
            Found::Nothing => {
                imported.unmatched += 1;
                Why::Missing
            }
        };
        if imported.told.len() == MOST_TOLD {
            imported.untold = true;
            continue;
        }
        imported.told.push(Told {
            name: one_line(entry.title.unwrap_or_else(|| entry.file()), MOST_SAID),
            path: one_line(entry.path, MOST_SAID),
            why,
        });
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

/// What a line was found to be.
#[derive(Debug, Clone, Copy)]
enum Found<'a> {
    Song(&'a Track),
    /// This one by the end of its path, with nothing else to tell by.
    Guess(&'a Track),
    /// Any of several.
    Several,
    Nothing,
}

/// The library's tracks, to be found by path. Those of a folder that was
/// taken out of the library are not among them.
struct Songs<'a> {
    tracks: &'a [Track],
    by_path: HashMap<Vec<u8>, usize>,
    /// Every path [`from_the_end`], sorted: made for the first song that
    /// is not where its list says.
    by_end: OnceCell<Vec<(String, usize)>>,
    /// Where the files of tracks really are, by way of any link, of those
    /// that were asked.
    really: RefCell<HashMap<i64, Option<PathBuf>>>,
}

impl<'a> Songs<'a> {
    fn of(tracks: &'a [Track]) -> Self {
        let mut songs = Self {
            tracks,
            by_path: HashMap::with_capacity(tracks.len()),
            by_end: OnceCell::new(),
            really: RefCell::default(),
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

    fn find(&self, entry: &Entry<'_>, origin: &Origin) -> Found<'a> {
        let Some(address) = Address::of(entry.path) else {
            return Found::Nothing;
        };
        let found = self.find_at(&address, entry, origin);
        if let Found::Song(_) | Found::Guess(_) = found {
            return found;
        }
        // Some write the paths of a list as they would an address's.
        let plain = unescaped(entry.path);
        if plain == entry.path.as_bytes() {
            return found;
        }
        match self.find_at(&Address::plain(plain.into()), entry, origin) {
            Found::Nothing => found,
            other => other,
        }
    }

    fn find_at(&self, address: &Address<'_>, entry: &Entry<'_>, origin: &Origin) -> Found<'a> {
        let parts = address.parts(origin.folder());
        if let Some(&at) = self.by_path.get(&key(&parts)) {
            return Found::Song(&self.tracks[at]);
        }
        let whole = from_the_end(&parts);
        let (shared, near) = self.ending_as(&whole);
        if shared == 0 {
            return Found::Nothing;
        }
        // A file that is where the list says is that song and no other:
        // the library's only when both are one file, by way of a link.
        if let Some(Ok(named)) = address.on_disk(origin).map(fs::canonicalize) {
            let named_key = key(&settled(split(named.as_os_str().as_encoded_bytes())));
            let linked = || near.iter().copied().find(|track| self.is_really(track, &named));
            let track = self.by_path.get(&named_key).map(|&at| &self.tracks[at]);
            return track.or_else(linked).map_or(Found::Nothing, Found::Song);
        }
        // The path all the same, in other letters: a list of a system that
        // minds no case, or writes accents apart.
        let same: Vec<_> = self.called_whole(&whole).collect();
        match same[..] {
            [] => {}
            [track] => return Found::Song(track),
            _ => return Found::Several,
        }

        // By what the list says alone: where it lies tells of its songs
        // only while they are there.
        let sought = from_the_end(&address.parts(None));
        let (shared, near) = if sought == whole {
            (shared, near)
        } else {
            self.ending_as(&sought)
        };
        let all = !address.rooted && matches!(origin, Origin::Lost(_)) && shared == sought.len();
        if shared == 0 || (sought[..shared].matches('/').count() < 2 && !all) {
            return Found::Nothing;
        }
        if near.len() > MOST_ALIKE {
            return Found::Several;
        }
        // Not a song of another length, nor one that is called otherwise;
        // of several, one that is there, then one that is surely it.
        let said = entry.said();
        let mut fitting: Vec<(&Track, bool)> = near
            .into_iter()
            .filter(|track| lasts(track, entry.seconds))
            .filter_map(|track| Some((track, fits(track, said.as_deref())?)))
            .collect();
        narrow(&mut fitting, |(track, _)| track.present);
        narrow(&mut fitting, |&(_, surely)| surely);
        match fitting[..] {
            [] => Found::Nothing,
            [(track, true)] => Found::Song(track),
            [(track, false)] => Found::Guess(track),
            _ => Found::Several,
        }
    }

    fn ends(&self) -> &[(String, usize)] {
        self.by_end.get_or_init(|| {
            let mut ends: Vec<_> = self
                .parts()
                .map(|(at, parts)| (from_the_end(&parts), at))
                .collect();
            ends.sort_unstable();
            ends
        })
    }

    /// The tracks whose paths share the most with `sought`, a path
    /// [`from_the_end`], and how much of it that is: no more than one over
    /// [`MOST_ALIKE`] of them.
    fn ending_as(&self, sought: &str) -> (usize, Vec<&'a Track>) {
        let ends = self.ends();
        // The path that shares the most with it is beside its place.
        let place = ends.partition_point(|(end, _)| end.as_str() < sought);
        let beside = ends[place.saturating_sub(1)..].iter().take(2);
        let shared = beside
            .map(|(end, _)| shared_parts(end, sought))
            .max()
            .unwrap_or(0);
        if shared == 0 {
            return (0, Vec::new());
        }
        let alike = &sought[..shared];
        let first = ends.partition_point(|(end, _)| end.as_str() < alike);
        let near = ends[first..]
            .iter()
            .take_while(|(end, _)| end.starts_with(alike))
            .take(MOST_ALIKE + 1)
            .map(|&(_, at)| &self.tracks[at])
            .collect();
        (shared, near)
    }

    /// The tracks whose whole path is `whole`, a path [`from_the_end`].
    fn called_whole(&self, whole: &str) -> impl Iterator<Item = &'a Track> {
        let ends = self.ends();
        let first = ends.partition_point(|(end, _)| end.as_str() < whole);
        ends[first..]
            .iter()
            .take_while(move |(end, _)| end == whole)
            .map(|&(_, at)| &self.tracks[at])
    }

    /// Whether the file of `track` is the one at `named`, a path without
    /// links.
    fn is_really(&self, track: &Track, named: &Path) -> bool {
        let mut really = self.really.borrow_mut();
        let path = really
            .entry(track.id)
            .or_insert_with(|| fs::canonicalize(&track.path).ok());
        path.as_deref() == Some(named)
    }
}

/// Whether `track`, whose path ends as the list says, is what the list
/// calls `said`: surely when its title and one it is by are in that, not
/// at all when its title is not, and a guess (false) while there is no
/// title to tell by.
fn fits(track: &Track, said: Option<&str>) -> Option<bool> {
    let Some(said) = said else {
        return Some(false);
    };
    let together = |text: &str| text.replace(' ', "");
    let title = words(&track.title);
    // "ACDC" is "AC/DC", when that is all there is.
    let whole = together(said) == together(&title);
    if title.is_empty() || !(whole || holds(said, &title)) {
        // A track without a title goes by its file, which fits already.
        return (title.is_empty() || track.title == fallback_title(&track.path)).then_some(false);
    }
    let mut by = track.artists().chain(track.album_artists()).map(words);
    let named = by.any(|name| {
        let name = name.strip_prefix("the ").unwrap_or(&name);
        !name.is_empty() && holds(said, name)
    });
    Some(whole || named)
}

/// Whether `text` has the words of `wanted` one after another.
fn holds(text: &str, wanted: &str) -> bool {
    format!(" {text} ").contains(&format!(" {wanted} "))
}

/// Keeps those of several that `are`, if any is.
fn narrow<T>(found: &mut Vec<T>, are: impl Fn(&T) -> bool) {
    if found.len() > 1 && found.iter().any(&are) {
        found.retain(are);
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
        return replace(&path, |file| file.write_all(text.as_bytes()))
            .map(|()| path)
            .map_err(|error| error.to_string());
    }
    let path = if named {
        path
    } else {
        let mut whole = path.into_os_string();
        whole.push(format!(".{}", EXTENSIONS[0]));
        PathBuf::from(whole)
    };
    write_new(path, text.as_bytes())
}

/// Writes `contents` to a file of its own at `path`, numbered when one of
/// that name is there: a phone lets the app write over none that another
/// app made, or this one before it was installed again. Tells where it wrote.
pub(crate) fn write_new(path: PathBuf, contents: &[u8]) -> Result<PathBuf, String> {
    let kind = path.extension().map(|kind| format!(".{}", kind.to_string_lossy())).unwrap_or_default();
    let stem = path.with_extension("").into_os_string();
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
        return match file.write_all(contents) {
            Ok(()) => Ok(path),
            Err(error) => {
                // Half a file is none.
                let _ = fs::remove_file(&path);
                Err(error.to_string())
            }
        };
    }
    Err("too many files of that name are there".to_owned())
}

/// Has the file at `path` hold what `write` writes, whole or not at all:
/// it is written beside it, and takes its place once it is on the disk.
fn replace(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    // Where a link leads: the link stays.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut scratch = path.file_name().unwrap_or_default().to_os_string();
    scratch.push(format!(".{}.tmp", std::process::id()));
    let scratch = path.with_file_name(scratch);
    let done = File::create(&scratch)
        .and_then(|mut file| write(&mut file).and_then(|()| file.sync_all()))
        .and_then(|()| fs::rename(&scratch, &path));
    if done.is_err() {
        let _ = fs::remove_file(&scratch);
    }
    done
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
        // A bad byte is its own line's.
        let one_bad = [&b"Bj\xf6rk\n"[..], "Sigur Rós\n".as_bytes()].concat();
        assert_eq!(decoded(&one_bad), "Björk\nSigur Rós\n");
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
        let told = |name: &str, path: &str, why| Told {
            name: name.to_owned(),
            path: path.to_owned(),
            why,
        };
        assert_eq!(
            read.told,
            [
                told("Someone - Gone", "x/gone.flac", Why::Missing),
                told("b.flac", "b.flac", Why::Absent),
                told("a.flac", "http://radio/a.flac", Why::Missing),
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
            let read = read_in_lists(line, &tracks);
            assert_eq!((read.tracks, read.guesses), (vec![1], 1), "{line}");
        }
        // A file's name alone says too little, and a folder that is another
        // makes it another song; so does another length.
        assert!(read_in_lists("01 Jóga.flac", &tracks).tracks.is_empty());
        assert!(read_in_lists("E:\\Live\\01 Jóga.flac", &tracks).tracks.is_empty());
        let mut timed = tracks.clone();
        timed[2].duration_ms = Some(200_900);
        let of = |seconds| format!("#EXTINF:{seconds},\nE:\\Else\\CD1\\01.flac");
        assert_eq!(read_in_lists(&of(201), &timed).tracks, [3]);
        assert!(read_in_lists(&of(90), &timed).tracks.is_empty());
    }

    #[test]
    fn a_song_found_by_part_of_its_path_is_what_the_list_calls_it_or_told_as_a_guess() {
        let mut tracks = library(&["/music/Queen/CD1/01.flac"]);
        let mut called = |artist: Option<&str>, title: &str| {
            tracks[0].artist = artist.map(str::to_owned);
            tracks[0].title = title.to_owned();
            tracks.clone()
        };
        let read = |said: &str, tracks: &[Track]| {
            let read = read_in_lists(&format!("{said}\nD:\\Rips\\CD1\\01.flac"), tracks);
            (read.tracks.len(), read.guesses)
        };
        let (sure, guess, not_it) = ((1, 0), (1, 1), (0, 0));

        let queen = called(Some("Queen"), "Bohemian Rhapsody");
        assert_eq!(read("#EXTINF:-1,Abba - Waterloo", &queen), not_it);
        assert_eq!(read("#EXTINF:-1,Queen - BOHÉMIAN rhapsody!", &queen), sure);
        assert_eq!(read("#EXTINF:-1,Bohemian Rhapsody", &queen), sure);
        assert_eq!(read("#EXTINF:-1,Bohemian Rhapsody (Remastered) - Queen", &queen), sure);
        // Of someone else, nothing to tell by, and only the file's name.
        assert_eq!(read("#EXTINF:-1,Abba - Bohemian Rhapsody", &queen), guess);
        assert_eq!(read("#EXTM3U", &queen), guess);
        assert_eq!(read("#EXTINF:-1,01", &queen), guess);
        // A title within another word is no title.
        let one = called(Some("The Band"), "One");
        assert_eq!(read("#EXTINF:-1,Band - Stoned", &one), not_it);
        assert_eq!(read("#EXTINF:-1,Band - One", &one), sure);
        // A track without a title of its own.
        let untagged = called(None, "01");
        assert_eq!(read("#EXTINF:-1,Abba - Waterloo", &untagged), guess);

        let told = read_in_lists("E:\\CD1\\01.flac", &queen).told;
        assert_eq!(told[0].why, Why::Guess("Queen - Bohemian Rhapsody".to_owned()));
        // The file the list names, whatever it calls it.
        let own = read_in_lists("#EXTINF:-1,x\n../music/Queen/CD1/01.flac", &queen);
        assert_eq!((own.tracks.len(), own.guesses), (1, 0));
    }

    #[test]
    fn a_list_beside_its_songs_finds_them_in_other_letters_and_no_others() {
        let tracks = library(&[
            "/lists/J\u{f3}ga.flac",
            "/lists/Sub/one.FLAC",
            "/music/lists/two.flac",
        ]);
        for (line, id) in [("Jo\u{301}ga.flac", 1), ("JÓGA.flac", 1), ("sub/ONE.flac", 2)] {
            let read = read_in_lists(&format!("#EXTINF:-1,x\n{line}"), &tracks);
            assert_eq!((read.tracks, read.guesses), (vec![id], 0), "{line}");
        }
        // Its folder's name is not enough to know another's song by.
        assert_eq!(read_in_lists("two.flac", &tracks).unmatched, 1);
        // Two files that differ in nothing else: either may be meant.
        let twice = library(&["/lists/a.flac", "/lists/A.FLAC"]);
        assert_eq!(read_in_lists("A.flac", &twice).told[0].why, Why::Several);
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
        let read = read_as_a_copy("three.flac", &tracks);
        assert!(read.tracks.is_empty() && read.told[0].why == Why::Several);
        let mut titled = tracks;
        titled[4].title = "Three".to_owned();
        titled[4].artist = Some("D".to_owned());
        let said = "#EXTINF:-1,D - Three\nthree.flac";
        let read = read_as_a_copy(said, &titled);
        assert_eq!((read.tracks, read.guesses), (vec![5], 0));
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
            let linked = read("linked/Album/one.flac");
            assert_eq!((linked.tracks, linked.guesses), (vec![1], 0));
            // A list opened in the linked folder, its songs beside it.
            let origin = Origin::Folder(root.join("linked/Album"));
            let beside = matched(&parse("one.flac").unwrap(), &origin, &tracks);
            assert_eq!(beside.tracks, [1]);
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
        assert_eq!(import().unwrap().told[0].path.len(), MOST_SAID);
        fs::write(&path, "a\n".repeat(MOST_SONGS + 1)).unwrap();
        assert!(import().is_err());
        File::create(&path).unwrap().set_len(MOST_BYTES + 1).unwrap();
        assert!(import().is_err());
        assert!(super::import(folder.path(), &origin, &tracks).is_err());
    }

    #[test]
    fn the_songs_not_found_that_are_named_have_an_end_and_all_are_counted() {
        let read = read_in_lists(&"gone.flac\n".repeat(MOST_TOLD + 5), &[]);
        assert_eq!((read.unmatched, read.told.len()), (MOST_TOLD + 5, MOST_TOLD));
        assert!(read.untold);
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
    fn a_list_that_cannot_be_written_whole_leaves_the_one_that_was_there() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("a.m3u8");
        fs::write(&path, "mine").unwrap();
        let failed = replace(&path, |file| {
            file.write_all(b"half")?;
            Err(io::Error::other("the disk is full"))
        });
        assert!(failed.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "mine");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);

        assert_eq!(export("Mix", &[], path.clone(), false).unwrap(), path);
        assert!(fs::read_to_string(&path).unwrap().starts_with("#EXTM3U"));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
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
