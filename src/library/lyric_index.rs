//! The lyrics of every song of the library, for the Lyric Finder to search:
//! a thread of its own that is there while the tab is open.
//!
//! It holds the words of all songs in memory, ready to be looked through.
//! What a song has of its own, in the `.lrc` beside it or in its tags, is
//! kept in the database, a row a song (`track_lyrics`), so that a file is
//! read once until it or its `.lrc` is another: a visit searches what is
//! kept at once, lists each folder for the `.lrc`s in it, and reads what is
//! new or changed. A song with no words of its own has those that were
//! looked up for it ([`super::lrclib`]), as Now Playing shows them.
//!
//! What it is told is taken up between two files: a search is answered one
//! file later at most, and once the handle is gone it keeps what it has read
//! and ends.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvError, Sender, TryRecvError};
use std::time::{Duration, Instant};

use rusqlite::{params, Connection, OptionalExtension, Statement};

use super::cache::{self, CacheResult};
use super::listens::Moment;
use super::lrclib::{self, Found, Question};
use super::lyric_search::{Phrase, Sung};
use super::lyrics::{self, Lyrics};
use super::scanner;

/// How many songs that were read are kept in one go: a transaction for each
/// would take longer than reading it, and one for all would be lost with
/// the tab.
const BATCH: usize = 64;
/// How often it says how far it is while it reads.
const TOLD_EVERY: Duration = Duration::from_millis(100);

/// A song whose lyrics are to be searched, as the library knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Song {
    pub(crate) track: i64,
    pub(crate) path: PathBuf,
    /// Which file it is of: one that is another by either is read again.
    pub(crate) size: u64,
    pub(crate) modified_ns: i64,
    /// What the lists sort it by as they sort by title.
    pub(crate) title_key: String,
    /// What LRCLIB would be asked about it; none when it cannot be.
    pub(crate) question: Option<Question>,
}

/// What the thread tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Told {
    /// Of the songs whose own lyrics are to be read, so many are.
    Reading { read: usize, of: usize },
    /// All of them are read. `unasked` are those without lyrics that LRCLIB
    /// can be asked about, and was not in the last week.
    Read {
        with: usize,
        without: usize,
        unasked: Vec<i64>,
    },
    /// What the search of this number found, best first. Told again under
    /// the same number it is more of it, found in lyrics that came since:
    /// it goes behind what was told before.
    Found { search: u64, hits: Vec<Hit> },
}

/// A song a phrase is sung in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hit {
    pub(crate) track: i64,
    /// The line it is in as it is written, with those it runs on into.
    pub(crate) said: String,
    /// When that line starts; none of lyrics without times.
    pub(crate) at_ms: Option<u64>,
}

/// What the thread is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    /// The songs there are: at first, and whenever the library is another.
    Songs(Vec<Song>),
    /// Looks for the phrase in place of the one before; for none, nothing is
    /// looked for any more, and nothing told.
    Search { search: u64, phrase: Option<Phrase> },
    /// These words were found for the track, which had none.
    Found { track: i64, words: String },
}

/// The handle of the thread, which ends when this is dropped.
pub(crate) struct LyricIndex {
    commands: Sender<Command>,
}

impl LyricIndex {
    /// Starts it on the user's library, whose database is there by now. It
    /// reports through `tell` until that returns false.
    pub(crate) fn spawn(tell: impl FnMut(Told) -> bool + Send + 'static) -> Self {
        Self::spawn_at(cache::database_path(), tell)
    }

    fn spawn_at(database: PathBuf, tell: impl FnMut(Told) -> bool + Send + 'static) -> Self {
        let (commands, received) = mpsc::channel();
        let worker = Worker {
            commands: received,
            tell,
            listening: true,
            songs: Vec::new(),
            visit: None,
            unwritten: Vec::new(),
            asked: None,
            standing: None,
            fresh: Vec::new(),
        };
        let started = std::thread::Builder::new()
            .name("lyrics".to_owned())
            .spawn(move || {
                if let Err(error) = worker.run(&database) {
                    crate::platform::report_error(&format!("Reading lyrics failed: {error}"));
                }
                // The words of all songs went with the worker.
                crate::platform::give_memory_back();
            });
        if let Err(error) = started {
            crate::platform::report_error(&format!("Lyrics thread failed to start: {error}"));
        }
        Self { commands }
    }

    pub(crate) fn send(&self, command: Command) {
        // It only goes away before this when it failed, and said so.
        let _ = self.commands.send(command);
    }
}

/// A song, and what is known of its lyrics.
struct Entry {
    song: Song,
    /// When the `.lrc` beside it was written, as its words were read.
    lrc: Option<i64>,
    /// Whether its folder was looked through for that `.lrc` in this visit.
    listed: bool,
    words: Words,
}

enum Words {
    /// Its files are to be read, or could not be: it may have some.
    Unread,
    /// It has none of its own, and none were found for it. Whether LRCLIB
    /// was asked, and what it answered still holds.
    Lacking { answered: bool },
    Sung(Sung),
}

/// What is left to do since the songs were told.
struct Visit {
    /// The songs of each folder that is to be listed, by their places.
    folders: Vec<Vec<usize>>,
    /// The songs whose files are to be read, by their places, and how many
    /// there were.
    unread: Vec<usize>,
    of: usize,
    /// When it last said how far it is.
    told: Option<Instant>,
}

/// The search that was answered last.
struct Standing {
    search: u64,
    phrase: Phrase,
    /// The songs that were told of: none is told twice while it is there.
    told: HashSet<i64>,
}

struct Worker<T> {
    commands: Receiver<Command>,
    tell: T,
    /// Whether anybody still listens to what it tells.
    listening: bool,
    /// By title, as hits are told.
    songs: Vec<Entry>,
    visit: Option<Visit>,
    /// The songs that were read and are not kept yet, by their places, with
    /// their words as they are written.
    unwritten: Vec<(usize, Option<String>)>,
    /// The search that is to be answered.
    asked: Option<(u64, Phrase)>,
    standing: Option<Standing>,
    /// The places of the songs that may have got words since the search that
    /// stands was answered.
    fresh: Vec<usize>,
}

impl<T: FnMut(Told) -> bool> Worker<T> {
    fn run(mut self, database: &Path) -> CacheResult<()> {
        let mut connection = cache::connect(database)?;
        while self.listening {
            let command = if self.visit.is_none() && self.asked.is_none() {
                self.commands.recv().map_err(|RecvError| TryRecvError::Disconnected)
            } else {
                self.commands.try_recv()
            };
            match command {
                Ok(Command::Songs(songs)) => self.take(&mut connection, songs)?,
                // Of several that wait the last counts.
                Ok(Command::Search { search, phrase }) => {
                    self.standing = None;
                    self.asked = phrase.map(|phrase| (search, phrase));
                }
                Ok(Command::Found { track, words }) => self.found(track, &words),
                Err(TryRecvError::Empty) => match self.asked.take() {
                    Some((search, phrase)) => self.answer(search, phrase),
                    None => self.go_on(&mut connection)?,
                },
                Err(TryRecvError::Disconnected) => break,
            }
        }
        self.write(&mut connection);
        Ok(())
    }

    fn tell(&mut self, told: Told) {
        if !(self.tell)(told) {
            self.listening = false;
        }
    }

    /// Makes `songs` the songs there are. What is known of those that are as
    /// they were stays, and what is kept of the others' files as they are
    /// now can be searched from here on. A folder is listed again only for
    /// songs that are new, changed or still unread: the library is told
    /// every few seconds while songs come in.
    fn take(&mut self, connection: &mut Connection, songs: Vec<Song>) -> CacheResult<()> {
        self.write(connection);
        let mut known: HashMap<i64, Entry> =
            self.songs.drain(..).map(|entry| (entry.song.track, entry)).collect();
        let mut kept = connection.prepare(
            "SELECT lrc_modified_ns, words FROM track_lyrics
             WHERE track_id = ?1 AND size = ?2 AND modified_ns = ?3",
        )?;
        let mut lookups = lrclib::lookups(connection)?;
        let now_ms = Moment::now().utc_ms;
        self.songs.reserve(songs.len());
        for song in songs {
            let mut entry = match known.remove(&song.track) {
                Some(entry) if entry.song == song => entry,
                _ => {
                    let of = params![song.track, song.size.cast_signed(), song.modified_ns];
                    let row = kept
                        .query_row(of, |row| Ok((row.get(0)?, row.get::<_, Option<String>>(1)?)))
                        .optional()?;
                    let (lrc, words) = match row {
                        Some((lrc, words)) => {
                            let words = words.and_then(|words| sung(&words));
                            (lrc, words.unwrap_or(Words::Lacking { answered: false }))
                        }
                        None => (None, Words::Unread),
                    };
                    Entry { song, lrc, listed: false, words }
                }
            };
            // One that had none may have been looked up since.
            if matches!(entry.words, Words::Lacking { .. }) {
                entry.words = looked_up(&mut lookups, &entry.song, now_ms)?;
            }
            self.songs.push(entry);
        }
        // Those that are left are gone: once back, they are told of anew.
        if let Some(standing) = &mut self.standing {
            standing.told.retain(|track| !known.contains_key(track));
        }
        self.songs.sort_by(|left, right| left.song.title_key.cmp(&right.song.title_key));
        let mut folders: HashMap<Option<&Path>, Vec<usize>> = HashMap::new();
        for (place, entry) in self.songs.iter().enumerate() {
            if entry.listed && !matches!(entry.words, Words::Unread) {
                continue;
            }
            folders.entry(entry.song.path.parent()).or_default().push(place);
        }
        self.visit = Some(Visit {
            folders: folders.into_values().collect(),
            unread: Vec::new(),
            of: 0,
            told: None,
        });
        self.fresh = (0..self.songs.len()).collect();
        self.tell_more();
        Ok(())
    }

    /// Takes up words that were found for a song without any.
    fn found(&mut self, track: i64, words: &str) {
        let place = self.songs.iter().position(|entry| entry.song.track == track);
        if let Some(place) = place
            && let Some(words) = sung(words)
        {
            self.songs[place].words = words;
            self.fresh.push(place);
            self.tell_more();
        }
    }

    /// Lists the next folder, else reads the next song, else says that all
    /// of them are read.
    fn go_on(&mut self, connection: &mut Connection) -> CacheResult<()> {
        let Some(visit) = &mut self.visit else {
            return Ok(());
        };
        if let Some(folder) = visit.folders.pop() {
            self.list(&folder);
            return Ok(());
        }
        let read = visit.of - visit.unread.len();
        let Some(place) = visit.unread.pop() else {
            self.finish(connection);
            return Ok(());
        };
        if visit.told.is_none_or(|told| told.elapsed() >= TOLD_EVERY) {
            visit.told = Some(Instant::now());
            let of = visit.of;
            self.tell(Told::Reading { read, of });
            self.tell_more();
        }
        self.read(connection, place)
    }

    /// Finds which songs of a folder, `places`, are to be read: those that
    /// were not, and those whose `.lrc` is new, another or gone. Of a folder
    /// that cannot be listed what is known stays.
    fn list(&mut self, places: &[usize]) {
        let Some(visit) = &mut self.visit else { return };
        let folder = places.first().and_then(|&place| self.songs[place].song.path.parent());
        let lrcs = folder.and_then(|folder| lrcs(folder).ok());
        for &place in places {
            let entry = &mut self.songs[place];
            entry.listed = lrcs.is_some();
            let lrc = match &lrcs {
                Some(lrcs) => {
                    entry.song.path.file_stem().and_then(|name| lrcs.get(&loose(name))).copied()
                }
                None => entry.lrc,
            };
            if matches!(entry.words, Words::Unread) || entry.lrc != lrc {
                entry.lrc = lrc;
                // Words that are there when it is read were found meanwhile.
                entry.words = Words::Unread;
                visit.unread.push(place);
                visit.of += 1;
            }
        }
    }

    /// Reads the words the song at `place` has of its own. Without any, those
    /// that were found for it stay.
    fn read(&mut self, connection: &mut Connection, place: usize) -> CacheResult<()> {
        let entry = &mut self.songs[place];
        let (written, lyrics) = match own(&entry.song.path, entry.lrc.is_some()) {
            Ok(own) => own.unzip(),
            Err(error) => {
                eprintln!("Lyrics of {} failed: {error}", entry.song.path.display());
                return Ok(());
            }
        };
        if let Some(lyrics) = lyrics {
            entry.words = Words::Sung(Sung::of(&lyrics));
        } else if !matches!(entry.words, Words::Sung(_)) {
            let mut lookups = lrclib::lookups(connection)?;
            entry.words = looked_up(&mut lookups, &entry.song, Moment::now().utc_ms)?;
        }
        self.fresh.push(place);
        self.unwritten.push((place, written));
        if self.unwritten.len() >= BATCH {
            self.write(connection);
        }
        Ok(())
    }

    /// Everything is read: says so, and which songs LRCLIB is to be asked
    /// about.
    fn finish(&mut self, connection: &mut Connection) {
        self.visit = None;
        self.write(connection);
        self.tell_more();
        let (mut with, mut without, mut unasked) = (0, 0, Vec::new());
        for Entry { song, words, .. } in &self.songs {
            match words {
                Words::Unread => {}
                Words::Sung(_) => with += 1,
                Words::Lacking { answered } => {
                    without += 1;
                    if !answered && song.question.is_some() {
                        unasked.push(song.track);
                    }
                }
            }
        }
        self.tell(Told::Read { with, without, unasked });
    }

    /// Keeps the songs that were read. Those that cannot be kept are read
    /// again at the next visit.
    fn write(&mut self, connection: &mut Connection) {
        if self.unwritten.is_empty() {
            return;
        }
        if let Err(error) = keep(connection, &self.songs, &self.unwritten) {
            crate::platform::report_error(&format!("Lyrics could not be kept: {error}"));
        }
        self.unwritten.clear();
    }

    /// Looks through all songs for `phrase`.
    fn answer(&mut self, search: u64, phrase: Phrase) {
        self.fresh.clear();
        let hits = hits_in(&phrase, self.songs.iter());
        self.standing = Some(Standing {
            search,
            phrase,
            told: hits.iter().map(|hit| hit.track).collect(),
        });
        self.tell(Told::Found { search, hits });
    }

    /// Tells what the search that stands finds in the words that came since.
    fn tell_more(&mut self) {
        let mut fresh = std::mem::take(&mut self.fresh);
        let Some(Standing { search, phrase, told }) = &mut self.standing else {
            return;
        };
        fresh.sort_unstable();
        fresh.dedup();
        let songs = fresh.iter().map(|&place| &self.songs[place]);
        let hits = hits_in(phrase, songs.filter(|entry| !told.contains(&entry.song.track)));
        if !hits.is_empty() {
            told.extend(hits.iter().map(|hit| hit.track));
            let search = *search;
            self.tell(Told::Found { search, hits });
        }
    }
}

/// The songs `phrase` is sung in, in their order: first those where it is in
/// whole words.
fn hits_in<'a>(phrase: &Phrase, songs: impl Iterator<Item = &'a Entry>) -> Vec<Hit> {
    let mut hits: Vec<(bool, Hit)> = songs
        .filter_map(|entry| {
            let Words::Sung(sung) = &entry.words else {
                return None;
            };
            let place = phrase.place(sung)?;
            let hit = Hit {
                track: entry.song.track,
                said: place.said,
                at_ms: place.at_ms,
            };
            Some((place.whole, hit))
        })
        .collect();
    hits.sort_by_key(|(whole, _)| Reverse(*whole));
    hits.into_iter().map(|(_, hit)| hit).collect()
}

/// Words as they are written, ready to be searched; none when they read as
/// no lyrics.
fn sung(written: &str) -> Option<Words> {
    lyrics::parse(written).map(|lyrics| Words::Sung(Sung::of(&lyrics)))
}

/// What was looked up for a song without words of its own, if that is of
/// what its tags say now.
fn looked_up(lookups: &mut Statement<'_>, song: &Song, now_ms: i64) -> rusqlite::Result<Words> {
    let kept = lrclib::kept_of(lookups, song.track)?;
    let kept = kept.filter(|kept| kept.is_of(song.question.as_ref()));
    let words = kept.as_ref().and_then(|kept| match &kept.found {
        Found::Words(words) => sung(words),
        Found::Nothing | Found::Instrumental => None,
    });
    let answered = kept.is_some_and(|kept| kept.holds(now_ms));
    Ok(words.unwrap_or(Words::Lacking { answered }))
}

/// The words the song at `path` has of its own, as they are written and as
/// they read: as [`lyrics::load`], but an `.lrc` is looked for only where
/// there is one, and one that cannot be read may have some.
fn own(path: &Path, lrc: bool) -> Result<Option<(String, Lyrics)>, String> {
    if lrc && let Some(own) = lyrics::beside(path).map_err(|error| error.to_string())? {
        return Ok(Some(own));
    }
    lyrics::in_tags(path)
}

/// When each `.lrc` in `folder` was written, by its name ([`loose`]): the
/// later, of two that share one.
fn lrcs(folder: &Path) -> std::io::Result<HashMap<String, i64>> {
    let mut lrcs = HashMap::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = PathBuf::from(entry.file_name());
        let is_lrc = name.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("lrc"));
        if is_lrc
            && let Some(name) = name.file_stem()
            && let Ok(metadata) = entry.metadata()
        {
            let written = scanner::modified_ns(&metadata);
            let latest = lrcs.entry(loose(name)).or_insert(written);
            *latest = written.max(*latest);
        }
    }
    Ok(lrcs)
}

/// The name of a file without its extension, whatever its case. Whether an
/// `.lrc` of another case is the song's is the file system's to say, when it
/// is opened.
fn loose(name: &OsStr) -> String {
    name.to_string_lossy().to_lowercase()
}

/// Keeps what was read of the songs at the places `read`, in place of what
/// was kept of them before. One that went from the database meanwhile is let
/// go.
fn keep(
    connection: &mut Connection,
    songs: &[Entry],
    read: &[(usize, Option<String>)],
) -> rusqlite::Result<()> {
    let transaction = connection.transaction()?;
    {
        let mut insert = transaction.prepare(
            "INSERT OR REPLACE INTO track_lyrics
                 (track_id, size, modified_ns, lrc_modified_ns, words)
             SELECT ?1, ?2, ?3, ?4, ?5
             WHERE EXISTS (SELECT 1 FROM tracks WHERE id = ?1)",
        )?;
        for (place, written) in read {
            let Entry { song, lrc, .. } = &songs[*place];
            let size = song.size.cast_signed();
            insert.execute(params![song.track, size, song.modified_ns, lrc, written])?;
        }
    }
    transaction.commit()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::{Arc, Mutex};

    use lofty::config::WriteOptions;
    use lofty::tag::{ItemKey, Tag, TagExt, TagType};
    use tempfile::TempDir;

    use super::super::cache::Cache;
    use super::super::features::tests::library;
    use super::super::lrclib::Lookup;
    use super::super::test_track;
    use super::*;

    /// How long a test waits for the thread before it fails.
    const PATIENCE: Duration = Duration::from_secs(20);

    /// A library of real files without lyrics, and what a test's threads
    /// tell of them.
    struct Finder {
        home: TempDir,
        cache: Cache,
        songs: Vec<Song>,
        index: Arc<Mutex<Option<LyricIndex>>>,
        told: Receiver<Told>,
    }

    impl Finder {
        /// The songs have the names of their files for titles, and ids from
        /// 1 on.
        fn of(names: &[&str]) -> Self {
            let (home, cache, _) = library(names).unwrap();
            let sound = crate::audio::test_wav(8_000, &[0_i16; 8]);
            let mut songs = Vec::new();
            for track in cache.tracks() {
                fs::write(&track.path, &sound).unwrap();
                songs.push(Song {
                    track: track.id,
                    size: track.size,
                    modified_ns: track.modified_ns,
                    title_key: track.title_key().to_owned(),
                    question: Some(question(track.id)),
                    path: track.path.clone(),
                });
            }
            songs.sort_by_key(|song| song.track);
            Self {
                home,
                cache,
                songs,
                index: Arc::default(),
                told: mpsc::channel().1,
            }
        }

        /// Opens the tab, in place of the one that was open.
        fn open(&mut self) {
            self.open_and(|_| {});
        }

        /// As [`Self::open`], and does `first` before the first song is read.
        fn open_and(&mut self, first: impl FnOnce(&mut Option<LyricIndex>) + Send + 'static) {
            self.close();
            let (tell, told) = mpsc::channel();
            self.told = told;
            let mut index = self.index.lock().unwrap();
            let (own, mut first) = (Arc::clone(&self.index), Some(first));
            let opened = LyricIndex::spawn_at(self.home.path().join("library.sqlite3"), move |told| {
                if matches!(told, Told::Reading { .. })
                    && let Some(first) = first.take()
                {
                    first(&mut own.lock().unwrap());
                }
                tell.send(told).is_ok()
            });
            opened.send(Command::Songs(self.songs.clone()));
            *index = Some(opened);
        }

        /// Closes the tab, and waits until its thread has ended.
        fn close(&mut self) {
            *self.index.lock().unwrap() = None;
            while self.told.recv_timeout(PATIENCE).is_ok() {}
        }

        fn to<T>(&self, what: impl FnOnce(&LyricIndex) -> T) -> T {
            what(self.index.lock().unwrap().as_ref().unwrap())
        }

        fn told(&self) -> Told {
            self.told.recv_timeout(PATIENCE).unwrap()
        }

        /// Waits until all is read: how many songs were, with and without
        /// lyrics, and those to ask about.
        fn read(&self) -> (usize, usize, usize, Vec<i64>) {
            let mut files = 0;
            loop {
                match self.told() {
                    Told::Reading { of, .. } => files = of,
                    Told::Read { with, without, unasked } => return (files, with, without, sorted(unasked)),
                    Told::Found { .. } => {}
                }
            }
        }

        /// The hits the next word of the search has.
        fn hits(&self, search: u64) -> Vec<Hit> {
            loop {
                if let Told::Found { search: of, hits } = self.told() {
                    assert_eq!(of, search);
                    return hits;
                }
            }
        }

        fn find(&self, typed: &str) -> Vec<Hit> {
            self.to(|index| index.send(Command::Search { search: 7, phrase: Phrase::of(typed) }));
            self.hits(7)
        }

        fn found(&self, typed: &str) -> Vec<i64> {
            tracks(&self.find(typed))
        }

        fn lrc(&self, song: usize) -> PathBuf {
            self.songs[song].path.with_extension("lrc")
        }

        fn tag(&self, song: usize, words: &str) {
            let mut tag = Tag::new(TagType::Id3v2);
            tag.insert_text(ItemKey::Lyrics, words.to_owned());
            tag.save_to_path(&self.songs[song].path, WriteOptions::default()).unwrap();
        }

        /// What LRCLIB told of a song, kept as the library keeps it.
        fn look_up(&self, song: usize, asked: Question, found: Found, days_ago: i64) {
            let at = Moment::now().utc_ms - days_ago * 24 * 60 * 60 * 1_000;
            let lookup = Lookup::new(asked, found, at);
            lrclib::keep(self.cache.connection(), self.songs[song].track, &lookup).unwrap();
        }
    }

    fn question(id: i64) -> Question {
        let mut track = test_track(id, PathBuf::from("song.wav"), None);
        track.artist = Some("Someone".to_owned());
        track.duration_ms = Some(180_000);
        Question::of(&track).unwrap()
    }

    fn sorted(mut tracks: Vec<i64>) -> Vec<i64> {
        tracks.sort_unstable();
        tracks
    }

    fn tracks(hits: &[Hit]) -> Vec<i64> {
        hits.iter().map(|hit| hit.track).collect()
    }

    /// Writes an `.lrc` of another time than any before it.
    fn write_lrc(path: &Path, words: &str, written_s: u64) {
        fs::write(path, words).unwrap();
        let written = std::time::UNIX_EPOCH + Duration::from_secs(written_s);
        fs::File::options().write(true).open(path).unwrap().set_modified(written).unwrap();
    }

    #[test]
    fn words_are_found_beside_the_songs_in_their_tags_and_among_those_looked_up() {
        // No reader here takes the tags of a WMA.
        let names = ["beside.wav", "both.wav", "tags.wav", "kept.wav", "other.wav", "none.wma"];
        let mut finder = Finder::of(&names);
        write_lrc(&finder.lrc(0), "[00:07.50]Paper boats go down the river", 1);
        write_lrc(&finder.lrc(1), "[00:01.00]Paper boats in the harbour", 1);
        finder.tag(1, "Paper boats in the tags");
        finder.tag(2, "The kettle hums\nPaper boats on the sill");
        let words = |words: &str| Found::Words(words.to_owned());
        finder.look_up(3, question(4), words("[00:02.00]Paper boats at night"), 30);
        // What was found for other tags is of another song.
        finder.look_up(4, question(99), words("Paper boats elsewhere"), 0);

        finder.open();
        assert_eq!(finder.read(), (6, 4, 2, vec![5, 6]));
        let expected = [
            (1, "Paper boats go down the river", Some(7_500)),
            (2, "Paper boats in the harbour", Some(1_000)),
            (4, "Paper boats at night", Some(2_000)),
            (3, "Paper boats on the sill", None),
        ];
        let expected = expected.map(|(track, said, at_ms)| Hit {
            track,
            said: said.to_owned(),
            at_ms,
        });
        assert_eq!(finder.find("paper boats"), expected);

        // The next visit reads nothing, and finds the same.
        finder.open();
        assert_eq!(finder.told(), Told::Read { with: 4, without: 2, unasked: vec![6, 5] });
        assert_eq!(finder.find("paper boats"), expected);
    }

    #[test]
    fn only_songs_whose_files_are_others_are_read_again() {
        let mut finder = Finder::of(&["a.wav", "b.wav", "c.wav", "d.wav", "e.wav"]);
        for (song, words) in ["One lantern", "Two lanterns", "Three lanterns"].iter().enumerate() {
            write_lrc(&finder.lrc(song), words, 1);
        }
        finder.tag(1, "Tags of a lantern");
        finder.open();
        assert_eq!(finder.read(), (5, 3, 2, vec![4, 5]));

        // One is written anew, one is taken away, one comes, and one song
        // is another file.
        write_lrc(&finder.lrc(0), "One candle", 2);
        fs::remove_file(finder.lrc(1)).unwrap();
        write_lrc(&finder.lrc(3), "Four lanterns", 1);
        finder.tag(4, "Five lanterns");
        finder.songs[4].modified_ns += 1;
        // Told the songs again, an open tab looks at the one that is another,
        // and through no folder for the rest.
        finder.to(|index| index.send(Command::Songs(finder.songs.clone())));
        assert_eq!(finder.read(), (1, 4, 1, vec![4]));
        assert_eq!(sorted(finder.found("lantern")), [1, 2, 3, 5]);
        for files in [3, 0] {
            finder.open();
            assert_eq!(finder.read(), (files, 5, 0, vec![]));
            assert_eq!(finder.found("candle"), [1]);
            assert_eq!(finder.found("tags of a lantern"), [2]);
            assert_eq!(sorted(finder.found("lantern")), [2, 3, 4, 5]);
        }

        // Told them again before all folders were, it still looks at them.
        fs::remove_file(finder.lrc(0)).unwrap();
        finder.open();
        finder.to(|index| index.send(Command::Songs(finder.songs.clone())));
        assert_eq!(finder.read(), (1, 4, 1, vec![1]));
        assert!(finder.found("candle").is_empty());
    }

    #[test]
    fn a_file_that_cannot_be_read_is_tried_again_and_not_told_to_have_no_lyrics() {
        let mut finder = Finder::of(&["a.wav", "b.wav", "c.wav"]);
        let sound = fs::read(&finder.songs[0].path).unwrap();
        fs::write(&finder.songs[0].path, "no sound").unwrap();
        // It is there, and no file that can be read.
        fs::create_dir(finder.lrc(1)).unwrap();
        for files in [3, 2] {
            finder.open();
            assert_eq!(finder.read(), (files, 0, 1, vec![3]));
        }
        fs::write(&finder.songs[0].path, sound).unwrap();
        finder.tag(0, "The snow has a colour");
        fs::remove_dir(finder.lrc(1)).unwrap();
        write_lrc(&finder.lrc(1), "Snow on the sill", 1);
        finder.open();
        assert_eq!(finder.read(), (2, 2, 1, vec![3]));
        assert_eq!(sorted(finder.found("snow")), [1, 2]);
    }

    #[test]
    fn a_song_is_to_be_asked_about_unless_it_was_in_the_last_week_or_cannot_be() {
        let mut finder = Finder::of(&["a.wav", "b.wav", "c.wav", "d.wav", "e.wav"]);
        finder.look_up(0, question(1), Found::Nothing, 6);
        finder.look_up(1, question(2), Found::Nothing, 8);
        finder.look_up(2, question(77), Found::Instrumental, 0);
        finder.songs[3].question = None;
        finder.open();
        assert_eq!(finder.read(), (5, 0, 5, vec![2, 3, 5]));
        // Asked about since, it is not again.
        finder.look_up(4, question(5), Found::Instrumental, 0);
        finder.to(|index| index.send(Command::Songs(finder.songs.clone())));
        assert_eq!(finder.read(), (0, 0, 5, vec![2, 3]));
    }

    #[test]
    fn closed_half_way_the_next_visit_goes_on_where_it_was() {
        let names: Vec<String> = (0..5).map(|n| format!("{n}.wav")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut finder = Finder::of(&names);
        for song in 0..5 {
            finder.tag(song, "The clock is slow");
        }
        // The song it is at is read to its end.
        finder.open_and(|index| *index = None);
        assert_eq!(finder.told(), Told::Reading { read: 0, of: 5 });
        assert!(finder.told.recv_timeout(PATIENCE).is_err());
        finder.open();
        assert_eq!(finder.read(), (4, 5, 0, vec![]));
        assert_eq!(finder.found("clock is slow").len(), 5);
    }

    #[test]
    fn a_search_is_answered_while_it_reads_and_what_is_read_later_goes_behind() {
        let names: Vec<String> = (0..200).map(|n| format!("{n}.wav")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut finder = Finder::of(&names);
        for song in 0..200 {
            write_lrc(&finder.lrc(song), "The clock is slow", 1);
        }
        finder.open_and(|index| {
            let index = index.as_ref().unwrap();
            index.send(Command::Search { search: 1, phrase: Phrase::of("kettle") });
            index.send(Command::Search { search: 2, phrase: Phrase::of("clock") });
        });
        // Of the two that waited the last is answered, one song later.
        assert_eq!(finder.told(), Told::Reading { read: 0, of: 200 });
        let mut found = match finder.told() {
            Told::Found { search: 2, hits } => tracks(&hits),
            told => panic!("{told:?}"),
        };
        assert_eq!(found.len(), 1);
        loop {
            match finder.told() {
                Told::Found { search, hits } => {
                    assert_eq!(search, 2);
                    found.extend(tracks(&hits));
                }
                Told::Reading { .. } => {}
                Told::Read { .. } => break,
            }
        }
        assert_eq!(sorted(found), (1..=200).collect::<Vec<_>>());
    }

    #[test]
    fn whole_words_go_before_parts_of_words_and_then_the_titles_say() {
        let mut finder = Finder::of(&["d.wav", "c.wav", "b.wav", "a.wav"]);
        for (song, words) in ["A lamp", "Lamplight", "The lamp", "Lampshade"].iter().enumerate() {
            finder.tag(song, words);
        }
        finder.open();
        finder.read();
        assert_eq!(finder.found("lamp"), [3, 1, 4, 2]);
    }

    #[test]
    fn words_that_are_found_are_searched_at_once_and_a_song_is_told_once() {
        let mut finder = Finder::of(&["a.wav", "b.wav", "c.wav"]);
        finder.tag(1, "A garden of stones");
        finder.open();
        finder.read();
        assert_eq!(finder.found("garden"), [2]);
        finder.to(|index| {
            index.send(Command::Found { track: 3, words: "[00:09.00]The garden sleeps".to_owned() });
            index.send(Command::Found { track: 99, words: "The garden of nobody".to_owned() });
        });
        let more = finder.hits(7);
        assert_eq!((tracks(&more), more[0].at_ms), (vec![3], Some(9_000)));

        // The library put them beside the song, and another song is gone.
        write_lrc(&finder.lrc(2), "[00:09.00]The garden sleeps", 1);
        finder.songs.remove(1);
        finder.songs[1].modified_ns += 1;
        finder.to(|index| index.send(Command::Songs(finder.songs.clone())));
        assert_eq!(finder.told(), Told::Reading { read: 0, of: 1 });
        assert_eq!(finder.told(), Told::Read { with: 1, without: 1, unasked: vec![1] });
        assert_eq!(finder.found("garden"), [3]);
    }

    #[test]
    fn a_song_that_went_away_and_came_back_is_told_again_to_the_search_that_stands() {
        let mut finder = Finder::of(&["a.wav", "b.wav"]);
        finder.tag(0, "A garden of stones");
        finder.tag(1, "The garden sleeps");
        finder.open();
        finder.read();
        assert_eq!(finder.found("garden"), [1, 2]);
        finder.to(|index| {
            index.send(Command::Songs(finder.songs[1..].to_vec()));
            index.send(Command::Songs(finder.songs.clone()));
        });
        // The one that stayed is not.
        assert_eq!(tracks(&finder.hits(7)), [1]);
    }

    #[test]
    fn a_search_that_is_taken_back_is_not_looked_for_any_more() {
        let mut finder = Finder::of(&["a.wav"]);
        finder.open();
        finder.read();
        assert!(finder.found("garden").is_empty());
        finder.to(|index| {
            index.send(Command::Search { search: 8, phrase: None });
            index.send(Command::Found { track: 1, words: "The garden sleeps".to_owned() });
            index.send(Command::Songs(finder.songs.clone()));
        });
        assert_eq!(finder.told(), Told::Read { with: 1, without: 0, unasked: vec![] });
    }

    #[test]
    fn what_was_read_goes_with_its_track() {
        let mut finder = Finder::of(&["a.wav", "b.wav"]);
        finder.open();
        finder.read();
        let connection = finder.cache.connection();
        connection.execute("DELETE FROM tracks WHERE id = 1", []).unwrap();
        let left: Vec<i64> = connection
            .prepare("SELECT track_id FROM track_lyrics")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(left, [2]);
        // Told of it still, the thread keeps nothing for it.
        finder.open();
        assert_eq!(finder.read(), (1, 0, 2, vec![1, 2]));
    }

    /// `cargo test --release --lib scale_of_the_lyrics -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement, not a check"]
    fn scale_of_the_lyrics_of_10_000_songs() {
        const SONGS: usize = 10_000;
        let names: Vec<String> = (0..SONGS).map(|n| format!("{n}.wav")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut finder = Finder::of(&names);
        let words = ["paper", "boats", "river", "lantern", "kettle", "the", "slow", "garden", "of", "stone"];
        for song in 0..SONGS {
            let line = |n: usize| {
                let said: Vec<&str> = (0..7).map(|word| words[(song * 7 + n * 3 + word * word) % 10]).collect();
                format!("[{:02}:{:02}.00]{}\n", n / 10, n * 6 % 60, said.join(" "))
            };
            write_lrc(&finder.lrc(song), &(0..40).map(line).collect::<String>(), 1);
        }
        let started = Instant::now();
        finder.open();
        assert_eq!(finder.read().0, SONGS);
        println!("first visit, all read: {:?}", started.elapsed());
        let started = Instant::now();
        finder.open();
        let opened = finder.found("nowhere to be found").len();
        println!("second visit, all can be searched: {:?}", started.elapsed());
        assert_eq!((opened, finder.read().0), (0, 0));
        println!("second visit, all folders looked through: {:?}", started.elapsed());
        for typed in ["nowhere to be found", "lantern kettle", "th", "paper boats river lantern"] {
            let started = Instant::now();
            let hits = finder.find(typed).len();
            println!("search for {typed:?}: {:?}, {hits} songs", started.elapsed());
        }
    }
}
