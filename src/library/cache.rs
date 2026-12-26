//! The library database, and the picture of it that scans are reconciled
//! against: every track it has, by id, by path and by file identity.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, Row, Statement, Transaction, TransactionBehavior, params};

use super::duplicates::{Dismissed, merged_playlist};
use super::listens::{Listen, ListenEnd, Moment};
use super::metadata::MetadataJob;
use super::migrations;
use super::opinion::{Opinion, Rating, Said};
use super::scanner::{DiscoveredTrack, is_within, path_key, supports_embedded_metadata};
use super::Playlist;
use super::smart::Kept;
use super::track::{FileRecord, Metadata, MetadataState, ReplayGain, Track, TrackUpdate};

pub(super) type CacheResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// Of each track that was ever listened to, by id: when it first was, on
/// the wall clock where it was, and how many of its listens counted.
pub(super) type Listened = HashMap<i64, (i64, u32)>;

/// The setting that says the first run's folder was added: a user who
/// removes every folder is not given the Music folder again.
const FOLDERS_SEEDED: &str = "folders_seeded";

/// What a scan changed of the library.
#[derive(Default)]
pub(super) struct Reconciled {
    /// Every track that is new, moved, changed, back or gone absent.
    pub(super) changed: Vec<Track>,
    /// The tracks whose tags are due to be read.
    pub(super) jobs: Vec<i64>,
}

pub(super) struct Cache {
    connection: Connection,
    tracks: HashMap<i64, Track>,
    /// By [`path_key`], absent tracks included: a file that comes back
    /// where it was is the track it was.
    by_path: HashMap<PathBuf, i64>,
    by_identity: HashMap<String, Vec<i64>>,
    /// What [`Self::tracks_and_listened`] tells of the listens: read when
    /// it is first asked, then kept as listens are recorded.
    listened: Option<Listened>,
    /// The tracks whose listens were moved to another copy of their song
    /// in this run, and that copy (`merging`): a listen of one that was
    /// under way is that copy's.
    merged_into: HashMap<i64, i64>,
}

/// Where the database of the user's library is.
pub(super) fn database_path() -> PathBuf {
    crate::platform::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/library.sqlite3")
}

/// A connection to the library's database at `path`: the library's own, the
/// analysis' or the Lyric Finder's.
///
/// Every transaction writes. One begun as a reader fails outright
/// ("database is locked") when another connection is writing as it turns to
/// its first write: waiting could not help it, as what it read would be
/// stale. Begun as a writer, it waits its turn.
pub(super) fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let mut connection = Connection::open(path)?;
    connection.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")?;
    connection.set_transaction_behavior(TransactionBehavior::Immediate);
    Ok(connection)
}

impl Cache {
    /// The user's library, with the system's Music folder in it on the
    /// first run.
    pub(super) fn open() -> CacheResult<Self> {
        let database = database_path();
        if let Some(directory) = database.parent() {
            fs::create_dir_all(directory)?;
        }
        let mut cache = Self::open_at(&database)?;
        cache.seed(crate::platform::audio_dir())?;
        Ok(cache)
    }

    pub(super) fn open_at(path: &Path) -> CacheResult<Self> {
        let mut connection = connect(path)?;
        connection.execute_batch("PRAGMA journal_mode = WAL;")?;
        migrations::migrate(&mut connection)?;
        let mut cache = Self {
            connection,
            tracks: HashMap::new(),
            by_path: HashMap::new(),
            by_identity: HashMap::new(),
            listened: None,
            merged_into: HashMap::new(),
        };
        cache.load()?;
        Ok(cache)
    }

    /// Makes `folder` the library's first, unless a first was made before.
    pub(super) fn seed(&mut self, folder: Option<PathBuf>) -> CacheResult<()> {
        let seeded: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM settings WHERE key = ?1)",
            [FOLDERS_SEEDED],
            |row| row.get(0),
        )?;
        if seeded {
            return Ok(());
        }
        if let Some(folder) = folder {
            self.add_folder(&folder)?;
        }
        self.connection.execute(
            "INSERT INTO settings (key, value) VALUES (?1, '1')",
            [FOLDERS_SEEDED],
        )?;
        Ok(())
    }

    /// The library's folders, in the order they were added.
    pub(super) fn folders(&self) -> CacheResult<Vec<(i64, PathBuf)>> {
        let mut statement = self
            .connection
            .prepare("SELECT id, path FROM folders ORDER BY id")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, read_path(row, 1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Adds `path` to the library and gives its id; nothing when a folder
    /// of the library holds it already. Folders it holds itself are taken
    /// up into it: their tracks are found again under it, as they were.
    ///
    /// One folder holds another by where they are once every link on the
    /// way is followed, as well as by their paths as written: a folder
    /// that is there a second time through a link or another mount would
    /// have every file of it twice. One that is not there to be followed
    /// (a drive that is unplugged) is told by its path alone. The path is
    /// kept as it was given.
    pub(super) fn add_folder(&mut self, path: &Path) -> CacheResult<Option<i64>> {
        Ok(self.add_folder_telling(path)?.map(|(id, _)| id))
    }

    /// Adds `path` as [`Self::add_folder`] does, and gives with its id the
    /// tracks that went absent for it, for whoever is to tell of them.
    ///
    /// A folder taken up only by where it really is has its files under
    /// other paths than the new folder's scan finds them at. Its tracks
    /// go absent, as those of a folder that is removed do, so that the
    /// scan knows each file again as the track it was
    /// ([`Self::reconcile`]) and it keeps its id, its plays and its
    /// places in the playlists; left present, each would be taken for
    /// another file and found a second time.
    pub(super) fn add_folder_telling(
        &mut self,
        path: &Path,
    ) -> CacheResult<Option<(i64, Vec<Track>)>> {
        // A folder as it was given, and where it really is.
        type Place = (PathBuf, Option<PathBuf>);
        let place = |path: &Path| (path.to_path_buf(), std::fs::canonicalize(path).ok());
        let holds = |outer: &Place, inner: &Place| {
            is_within(&inner.0, &outer.0)
                || matches!((&outer.1, &inner.1), (Some(outer), Some(inner)) if is_within(inner, outer))
        };
        let folders: Vec<(i64, Place)> = self
            .folders()?
            .into_iter()
            .map(|(id, folder)| (id, place(&folder)))
            .collect();
        let added = place(path);
        if folders.iter().any(|(_, folder)| holds(folder, &added)) {
            return Ok(None);
        }
        // The folders taken up, each with whether its path as written is
        // elsewhere: it is held by where it really is alone.
        let taken: Vec<(i64, bool)> = folders
            .iter()
            .filter(|(_, folder)| holds(&added, folder))
            .map(|(id, folder)| (*id, !is_within(&folder.0, path)))
            .collect();
        let transaction = self.connection.transaction()?;
        for (inner, elsewhere) in &taken {
            if *elsewhere {
                transaction
                    .execute("UPDATE tracks SET present = 0 WHERE folder_id = ?1", [inner])?;
            }
            transaction.execute("DELETE FROM folders WHERE id = ?1", [inner])?;
        }
        let id = transaction.query_row(
            "INSERT INTO folders (path) VALUES (?1) RETURNING id",
            [path_to_bytes(path)],
            |row| row.get(0),
        )?;
        transaction.commit()?;

        let mut absent = Vec::new();
        for track in self.tracks.values_mut() {
            let of = |(inner, _): &&(i64, bool)| track.folder_id == Some(*inner);
            let Some(&(_, elsewhere)) = taken.iter().find(of) else {
                continue;
            };
            track.folder_id = None;
            if elsewhere && track.present {
                track.present = false;
                absent.push(track.clone());
            }
        }
        absent.sort_unstable_by_key(|track| track.id);
        Ok(Some((id, absent)))
    }

    /// Takes a folder out of the library. Its tracks stay in the database,
    /// absent, so that what names them still does if it is added again.
    pub(super) fn remove_folder(&mut self, id: i64) -> CacheResult<Vec<Track>> {
        let transaction = self.connection.transaction()?;
        transaction.execute("UPDATE tracks SET present = 0 WHERE folder_id = ?1", [id])?;
        // The tracks' `folder_id` goes with the row (`ON DELETE SET NULL`).
        transaction.execute("DELETE FROM folders WHERE id = ?1", [id])?;
        transaction.commit()?;

        let mut removed = Vec::new();
        for track in self.tracks.values_mut() {
            if track.folder_id == Some(id) {
                track.folder_id = None;
                if track.present {
                    track.present = false;
                    removed.push(track.clone());
                }
            }
        }
        removed.sort_unstable_by_key(|track| track.id);
        Ok(removed)
    }

    /// Every playlist, by name, each with its tracks in their order.
    pub(super) fn playlists(&self) -> CacheResult<Vec<Playlist>> {
        let mut statement = self
            .connection
            .prepare("SELECT id, name, smart FROM playlists ORDER BY name COLLATE NOCASE, id")?;
        let mut playlists: Vec<Playlist> = statement
            .query_map([], |row| {
                Ok(Playlist {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    tracks: Vec::new(),
                    // Whatever is there: a playlist is not lost to what it
                    // fills itself by being damaged.
                    smart: match row.get_ref(2)? {
                        ValueRef::Null => None,
                        ValueRef::Text(text) | ValueRef::Blob(text) => {
                            Some(Kept::read(String::from_utf8_lossy(text).into_owned()))
                        }
                        other => Some(Kept::read(format!("{other:?}"))),
                    },
                })
            })?
            .collect::<Result<_, _>>()?;
        let at: HashMap<i64, usize> = playlists
            .iter()
            .enumerate()
            .map(|(index, playlist)| (playlist.id, index))
            .collect();
        let mut statement = self.connection.prepare(
            "SELECT playlist_id, track_id FROM playlist_tracks ORDER BY playlist_id, position",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get(1)?)))?;
        for row in rows {
            let (playlist, track) = row?;
            if let Some(&index) = at.get(&playlist) {
                playlists[index].tracks.push(track);
            }
        }
        Ok(playlists)
    }

    /// Makes a playlist of `name` holding `tracks` (those the library
    /// knows, each once), and gives its id.
    pub(super) fn create_playlist(&mut self, name: &str, tracks: &[i64]) -> CacheResult<i64> {
        let mut order = Vec::new();
        self.append_known(&mut order, tracks);
        let transaction = self.connection.transaction()?;
        let id = transaction.query_row(
            "INSERT INTO playlists (name) VALUES (?1) RETURNING id",
            [name],
            |row| row.get(0),
        )?;
        write_playlist(&transaction, id, &order)?;
        transaction.commit()?;
        Ok(id)
    }

    /// Makes a playlist of `name` that fills itself by `smart`.
    pub(super) fn create_smart_playlist(&mut self, name: &str, smart: &Kept) -> CacheResult<()> {
        self.connection.execute(
            "INSERT INTO playlists (name, smart) VALUES (?1, ?2)",
            params![name, smart.text()],
        )?;
        Ok(())
    }

    /// Has the playlist, one that fills itself, do so by `smart`.
    pub(super) fn set_smart_playlist(&mut self, id: i64, smart: &Kept) -> CacheResult<()> {
        self.connection.execute(
            "UPDATE playlists SET smart = ?2, updated_at = unixepoch()
             WHERE id = ?1 AND smart IS NOT NULL",
            params![id, smart.text()],
        )?;
        Ok(())
    }

    /// Whether the playlist fills itself: no track is put in it by hand.
    fn fills_itself(&self, id: i64) -> CacheResult<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM playlists WHERE id = ?1 AND smart IS NOT NULL)",
            [id],
            |row| row.get(0),
        )?)
    }

    pub(super) fn rename_playlist(&mut self, id: i64, name: &str) -> CacheResult<()> {
        self.connection.execute(
            "UPDATE playlists SET name = ?2, updated_at = unixepoch() WHERE id = ?1",
            params![id, name],
        )?;
        Ok(())
    }

    /// Takes the playlist away; its tracks stay in the library.
    pub(super) fn delete_playlist(&mut self, id: i64) -> CacheResult<()> {
        // Its `playlist_tracks` go with it (`ON DELETE CASCADE`).
        self.connection
            .execute("DELETE FROM playlists WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Adds `tracks` to the end of the playlist; one it holds already
    /// stays where it is.
    pub(super) fn add_to_playlist(&mut self, id: i64, tracks: &[i64]) -> CacheResult<()> {
        let mut order = self.playlist_tracks(id)?;
        let before = order.len();
        self.append_known(&mut order, tracks);
        if order.len() == before || self.fills_itself(id)? {
            return Ok(());
        }
        let transaction = self.connection.transaction()?;
        write_playlist(&transaction, id, &order)?;
        transaction.commit()?;
        Ok(())
    }

    pub(super) fn remove_from_playlist(&mut self, id: i64, tracks: &[i64]) -> CacheResult<()> {
        let gone: HashSet<i64> = tracks.iter().copied().collect();
        let mut order = self.playlist_tracks(id)?;
        let before = order.len();
        order.retain(|held| !gone.contains(held));
        if order.len() == before {
            return Ok(());
        }
        let transaction = self.connection.transaction()?;
        write_playlist(&transaction, id, &order)?;
        transaction.commit()?;
        Ok(())
    }

    fn playlist_tracks(&self, id: i64) -> CacheResult<Vec<i64>> {
        let mut statement = self.connection.prepare(
            "SELECT track_id FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position",
        )?;
        let rows = statement.query_map([id], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Puts after `order` the tracks of `tracks` the library knows and
    /// `order` does not hold yet.
    fn append_known(&self, order: &mut Vec<i64>, tracks: &[i64]) {
        let mut held: HashSet<i64> = order.iter().copied().collect();
        for &track in tracks {
            if self.tracks.contains_key(&track) && held.insert(track) {
                order.push(track);
            }
        }
    }

    /// Keeps what is known of `listens`, all or none: the first word of one
    /// makes its row, the later ones bring it up to date. The word that
    /// first says it counted counts one more play of its track.
    ///
    /// What is known of one stays unless more of it was heard, or as much
    /// and it counts or ended since: the order a sync goes by as well
    /// (`compare::plays`). The tracks that have more plays now are given
    /// back.
    pub(super) fn merge_listens(&mut self, listens: &[Listen]) -> CacheResult<Vec<i64>> {
        // Of each of those tracks the first listen on the wall clock, how
        // many more counted, and the last of those.
        let mut written: HashMap<i64, (i64, u32, Option<i64>)> = HashMap::new();
        let transaction = self.connection.transaction()?;
        {
            let mut counted_before = transaction
                .prepare("SELECT counted FROM listens WHERE track_id = ?1 AND started_at = ?2")?;
            let mut write = transaction.prepare(
                "INSERT INTO listens (track_id, started_at, utc_offset_min, heard_ms, counted, ended)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (track_id, started_at) DO UPDATE SET
                     heard_ms = excluded.heard_ms,
                     counted = MAX(counted, excluded.counted),
                     ended = COALESCE(excluded.ended, ended)
                 WHERE (excluded.heard_ms, excluded.counted, COALESCE(excluded.ended, 0))
                     > (heard_ms, counted, COALESCE(ended, 0))",
            )?;
            for listen in listens {
                let id = merged(&self.merged_into, listen.track_id);
                let before: Option<bool> = counted_before
                    .query_row(params![id, listen.started.utc_ms], |row| row.get(0))
                    .optional()?;
                let rows = write.execute(params![
                    id,
                    listen.started.utc_ms,
                    listen.started.offset_min,
                    to_i64(listen.heard_ms),
                    listen.counted,
                    listen.end.map(ListenEnd::code),
                ])?;
                if rows == 0 {
                    continue;
                }
                let (first, counted, last) = written.entry(id).or_insert((i64::MAX, 0, None));
                if before.is_none() {
                    *first = (*first).min(listen.started.local_ms());
                }
                if listen.counted && before != Some(true) {
                    *counted += 1;
                    *last = (*last).max(Some(listen.started.utc_ms));
                }
            }
            let mut count =
                transaction.prepare("UPDATE tracks SET play_count = play_count + ?2 WHERE id = ?1")?;
            for (id, (_, counted, _)) in written.iter().filter(|(_, (_, counted, _))| *counted > 0) {
                count.execute(params![id, counted])?;
            }
        }
        transaction.commit()?;
        for (&id, &(first, counted, last)) in &written {
            if let Some(track) = self.tracks.get_mut(&id) {
                track.play_count = track.play_count.saturating_add(counted);
                track.last_played_ms = track.last_played_ms.max(last);
            }
            if let Some(listened) = &mut self.listened {
                let (first_before, counted_before) = listened.entry(id).or_insert((i64::MAX, 0));
                *first_before = (*first_before).min(first);
                *counted_before += counted;
            }
        }
        let counted = written.into_iter().filter(|(_, (_, counted, _))| *counted > 0);
        Ok(counted.map(|(id, _)| id).collect())
    }

    /// Keeps what was said of these tracks where it is the later word. What
    /// is said of a copy that was merged in this run is said of the copy
    /// that has its listens too; the tracks that changed though nobody
    /// named them are given back.
    pub(super) fn keep_opinions(&mut self, said: &[(i64, Opinion)]) -> CacheResult<Vec<i64>> {
        self.keep_said(said, |opinion| opinion)
    }

    /// As [`Self::keep_opinions`], of what another device said: nothing
    /// counts as said later than `now_ms`, neither there nor here.
    pub(super) fn settle_opinions(
        &mut self,
        said: &[(i64, Opinion)],
        now_ms: i64,
    ) -> CacheResult<Vec<i64>> {
        self.keep_said(said, |opinion| opinion.held_to(now_ms))
    }

    /// Keeps the later word of what is known and what was `said`, each as
    /// `held` has it.
    fn keep_said(
        &mut self,
        said: &[(i64, Opinion)],
        held: impl Fn(Opinion) -> Opinion,
    ) -> CacheResult<Vec<i64>> {
        let mut changed: HashMap<i64, Opinion> = HashMap::new();
        let mut unnamed = Vec::new();
        for &(id, opinion) in said {
            let into = merged(&self.merged_into, id);
            for of in [Some(id), (into != id).then_some(into)].into_iter().flatten() {
                let Some(track) = self.tracks.get(&of) else {
                    continue;
                };
                let known = changed.get(&of).copied().unwrap_or(track.opinion);
                let latest = held(known).latest(held(opinion));
                if latest != known {
                    changed.insert(of, latest);
                    if of != id && !unnamed.contains(&of) {
                        unnamed.push(of);
                    }
                }
            }
        }
        if changed.is_empty() {
            return Ok(unnamed);
        }
        let transaction = self.connection.transaction()?;
        write_opinions(&transaction, &changed)?;
        transaction.commit()?;
        self.take_opinions(&changed);
        Ok(unnamed)
    }

    /// Has the picture hold the opinions that were written.
    fn take_opinions(&mut self, written: &HashMap<i64, Opinion>) {
        for (id, &opinion) in written {
            if let Some(track) = self.tracks.get_mut(id) {
                track.opinion = opinion;
            }
        }
    }

    /// The listens that started at or after `from_utc_ms`, oldest first.
    pub(super) fn listens_since(&self, from_utc_ms: i64) -> CacheResult<Vec<Listen>> {
        let mut statement = self.connection.prepare(
            "SELECT track_id, started_at, utc_offset_min, heard_ms, counted, ended
             FROM listens WHERE started_at >= ?1 ORDER BY started_at, id",
        )?;
        let listens = statement
            .query_map([from_utc_ms], |row| {
                Ok(Listen {
                    track_id: row.get(0)?,
                    started: Moment {
                        utc_ms: row.get(1)?,
                        offset_min: row.get(2)?,
                    },
                    heard_ms: from_i64(row.get(3)?),
                    counted: row.get(4)?,
                    end: row.get::<_, Option<i64>>(5)?.and_then(ListenEnd::from_code),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(listens)
    }

    /// Every track of the database by id, absent ones too, and what was
    /// listened to of them. The listens are gone through for that once;
    /// after it every listen recorded keeps it true.
    pub(super) fn tracks_and_listened(
        &mut self,
    ) -> CacheResult<(&HashMap<i64, Track>, &Listened)> {
        let listened = match self.listened.take() {
            Some(listened) => listened,
            None => {
                let mut statement = self.connection.prepare(
                    "SELECT track_id, MIN(started_at + utc_offset_min * 60000), SUM(counted)
                     FROM listens GROUP BY track_id",
                )?;
                statement
                    .query_map([], |row| {
                        Ok((row.get(0)?, (row.get(1)?, row.get::<_, u32>(2)?)))
                    })?
                    .collect::<Result<_, _>>()?
            }
        };
        Ok((&self.tracks, self.listened.insert(listened)))
    }

    /// The files of `tracks`, copies merged in this run, were not removed
    /// after all: each is a track of its own again, and a listen of it
    /// from here on is its own. What was given to the copy that stays
    /// stays there.
    pub(super) fn duplicates_left(&mut self, tracks: &[i64]) {
        for track in tracks {
            self.merged_into.remove(track);
        }
    }

    /// Gives what belongs to each first track of `pairs` to the second, a
    /// copy of its song that stays, all or nothing:
    ///
    /// - in every playlist the copy that stays takes its place, unless
    ///   the playlist has that copy already ([`merged_playlist`]);
    /// - its listens become the other's, and its plays are added to the
    ///   other's. Listens are kept by track and moment, so one that the
    ///   copy that stays has at the same moment cannot be moved: it stays
    ///   where it is, with its play;
    /// - the copy that stays is a favourite if any copy was, and has a
    ///   rating if any copy had one ([`Opinion::merged`]).
    ///
    /// The tracks keep their rows. Of each whose plays changed, how many
    /// it has now.
    pub(super) fn merge_duplicates(
        &mut self,
        pairs: &[(i64, i64)],
    ) -> CacheResult<Vec<(i64, u32)>> {
        let pairs: Vec<(i64, i64)> = pairs
            .iter()
            .copied()
            .filter(|(from, into)| {
                from != into && self.tracks.contains_key(from) && self.tracks.contains_key(into)
            })
            .collect();
        let into: HashMap<i64, i64> = pairs.iter().copied().collect();
        let mut gone: HashMap<i64, Vec<Opinion>> = HashMap::new();
        for (from, into) in &pairs {
            gone.entry(*into).or_default().push(self.tracks[from].opinion);
        }
        let opinions: HashMap<i64, Opinion> = gone
            .into_iter()
            .filter_map(|(into, gone)| {
                let kept = self.tracks[&into].opinion;
                let merged = kept.merged(&gone);
                (merged != kept).then_some((into, merged))
            })
            .collect();
        let playlists = self.playlists()?;
        let mut plays: HashMap<i64, u32> = HashMap::new();
        let transaction = self.connection.transaction()?;
        for playlist in &playlists {
            if playlist.tracks.iter().any(|track| into.contains_key(track)) {
                let merged = merged_playlist(&playlist.tracks, &into);
                write_playlist(&transaction, playlist.id, &merged)?;
            }
        }
        {
            let mut give = transaction
                .prepare("UPDATE OR IGNORE listens SET track_id = ?2 WHERE track_id = ?1")?;
            let mut count_stayed = transaction
                .prepare("SELECT COUNT(*) FROM listens WHERE track_id = ?1 AND counted")?;
            for &(from, into) in &pairs {
                give.execute(params![from, into])?;
                let stayed: u32 = count_stayed.query_row([from], |row| row.get(0))?;
                let count = |plays: &HashMap<i64, u32>, id: i64| {
                    plays.get(&id).copied().unwrap_or(self.tracks[&id].play_count)
                };
                let stayed = stayed.min(count(&plays, from));
                let moved = count(&plays, from) - stayed;
                plays.insert(into, count(&plays, into).saturating_add(moved));
                plays.insert(from, stayed);
            }
            let mut set_plays =
                transaction.prepare("UPDATE tracks SET play_count = ?2 WHERE id = ?1")?;
            for (id, count) in &plays {
                set_plays.execute(params![id, count])?;
            }
        }
        write_opinions(&transaction, &opinions)?;
        transaction.commit()?;
        self.take_opinions(&opinions);
        let mut changed = Vec::new();
        for &id in plays.keys() {
            let last = self.last_played(id)?;
            if let Some(track) = self.tracks.get_mut(&id)
                && track.last_played_ms != last
            {
                track.last_played_ms = last;
            }
        }
        for (id, count) in plays {
            if let Some(track) = self.tracks.get_mut(&id)
                && track.play_count != count
            {
                track.play_count = count;
                changed.push((id, count));
            }
        }
        changed.sort_unstable();
        // Read again when the stats are next asked for.
        self.listened = None;
        for (from, into) in pairs {
            self.merged_into.remove(&into);
            self.merged_into.insert(from, into);
        }
        Ok(changed)
    }

    /// When the last listen of track `id` that counted started.
    fn last_played(&self, id: i64) -> CacheResult<Option<i64>> {
        Ok(self.connection.query_row(
            "SELECT MAX(started_at) FROM listens WHERE track_id = ?1 AND counted",
            [id],
            |row| row.get(0),
        )?)
    }

    /// The sets of tracks the user said are not duplicates of each other.
    pub(super) fn dismissed_duplicates(&self) -> CacheResult<Dismissed> {
        let mut statement = self
            .connection
            .prepare("SELECT set_id, track_id FROM dismissed_duplicates")?;
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(i64, i64)>, _>>()?;
        Ok(Dismissed::of(rows))
    }

    /// Keeps that `tracks` (those the library knows) are not duplicates of
    /// each other.
    pub(super) fn dismiss_duplicates(&mut self, tracks: &[i64]) -> CacheResult<()> {
        let mut known = Vec::new();
        self.append_known(&mut known, tracks);
        if known.len() < 2 {
            return Ok(());
        }
        let transaction = self.connection.transaction()?;
        let set: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(set_id), 0) + 1 FROM dismissed_duplicates",
            [],
            |row| row.get(0),
        )?;
        {
            let mut insert = transaction
                .prepare("INSERT INTO dismissed_duplicates (set_id, track_id) VALUES (?1, ?2)")?;
            for track in known {
                insert.execute(params![set, track])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Forgets every set that was dismissed.
    pub(super) fn restore_dismissed_duplicates(&mut self) -> CacheResult<()> {
        self.connection
            .execute("DELETE FROM dismissed_duplicates", [])?;
        Ok(())
    }

    /// Every track of the database by id, absent ones too.
    pub(super) fn by_id(&self) -> &HashMap<i64, Track> {
        &self.tracks
    }

    /// The database itself, for what is kept in it beside the tracks
    /// ([`super::features`]).
    pub(super) fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Every track of the database, absent ones too, in no order.
    pub(super) fn every_track(&self) -> impl Iterator<Item = &Track> {
        self.tracks.values()
    }

    /// A track of the database by id, absent or not.
    pub(super) fn track(&self, id: i64) -> Option<&Track> {
        self.tracks.get(&id)
    }

    /// Every track the database has, absent ones too.
    pub(super) fn tracks(&self) -> Vec<Track> {
        let mut tracks: Vec<_> = self.tracks.values().cloned().collect();
        tracks.sort_unstable_by_key(|track| track.id);
        tracks
    }

    /// The reading of `id`'s tags, when it is still due.
    pub(super) fn pending_job(&self, id: i64) -> Option<MetadataJob> {
        self.tracks
            .get(&id)
            .filter(|track| track.present && track.metadata_state == MetadataState::Pending)
            .map(|track| MetadataJob {
                id,
                path: track.path.clone(),
            })
    }

    /// Whether a file of `size` and `modified_ns` found at `path` is the
    /// one a present track was last seen as, with an identity on record. A
    /// scan need not ask such a file for its identity again:
    /// [`Self::refresh`] keeps the one the track has.
    pub(super) fn knows(&self, path: &Path, size: u64, modified_ns: i64) -> bool {
        self.by_path
            .get(&path_key(path))
            .and_then(|id| self.tracks.get(id))
            .is_some_and(|track| {
                track.present
                    && track.file_identity.is_some()
                    && track.matches_fingerprint(size, modified_ns)
            })
    }

    /// Takes what a scan found under `directories` of the folder `root`:
    /// the files there are (`discovered`), and by their absence the ones
    /// that are gone.
    ///
    /// A file is the track that was at its path; failing that the one of
    /// its file identity whose own file is no longer where it was (a
    /// rename or a move); failing that the only one gone of its size and
    /// time (a move to another volume, which gives a new identity); and
    /// otherwise a new track. A track nothing claims goes absent and keeps
    /// its row.
    pub(super) fn reconcile(
        &mut self,
        folder_id: i64,
        directories: &[PathBuf],
        discovered: Vec<DiscoveredTrack>,
    ) -> CacheResult<Reconciled> {
        let discovered_keys: HashSet<PathBuf> =
            discovered.iter().map(|file| path_key(&file.path)).collect();
        let directory_keys: Vec<PathBuf> = directories.iter().map(|path| path_key(path)).collect();
        // The tracks the scan should have found, and did not.
        let mut missing: HashSet<i64> = self
            .by_path
            .iter()
            .filter(|(key, id)| {
                self.tracks[id].present
                    && !discovered_keys.contains(*key)
                    && directory_keys
                        .iter()
                        .any(|directory| key.starts_with(directory))
            })
            .map(|(_, &id)| id)
            .collect();

        let mut touched = Vec::new();
        let mut jobs = Vec::new();
        let mut claimed = HashSet::new();
        let mut unknown = Vec::new();
        for file in discovered {
            match self.by_path.get(&path_key(&file.path)) {
                Some(&id) => {
                    claimed.insert(id);
                    self.refresh(id, file, folder_id, &mut touched, &mut jobs);
                }
                None => unknown.push(file),
            }
        }

        // Known by identity: a file that was renamed or moved.
        let mut strangers = Vec::new();
        for file in unknown {
            let moved = file
                .file_identity
                .as_ref()
                .and_then(|identity| self.by_identity.get(identity))
                .and_then(|ids| {
                    only(ids.iter().copied().filter(|id| {
                        let track = &self.tracks[id];
                        if claimed.contains(id) {
                            false
                        } else if missing.contains(id) {
                            true
                        } else if !track.present {
                            // Gone for a while: an inode may have been
                            // given to another file since.
                            track.matches_fingerprint(file.size, file.modified_ns)
                        } else {
                            // Seen elsewhere at its last scan: moved from
                            // there, unless that is a hard link to it.
                            !discovered_keys.contains(&path_key(&track.path))
                                && !track.path.exists()
                        }
                    }))
                });
            match moved {
                Some(id) => {
                    claimed.insert(id);
                    missing.remove(&id);
                    self.refresh(id, file, folder_id, &mut touched, &mut jobs);
                }
                None => strangers.push(file),
            }
        }

        // Known by size and time alone: only when one file and one track
        // that is gone agree, and no other does.
        let mut new_files = Vec::new();
        if !strangers.is_empty() {
            let mut gone: HashMap<(u64, i64), Vec<i64>> = HashMap::new();
            for track in self.tracks.values() {
                let is_gone = missing.contains(&track.id) || !track.present;
                if is_gone && track.size > 0 && !claimed.contains(&track.id) {
                    gone.entry((track.size, track.modified_ns))
                        .or_default()
                        .push(track.id);
                }
            }
            let mut found: HashMap<(u64, i64), usize> = HashMap::new();
            for file in &strangers {
                *found.entry((file.size, file.modified_ns)).or_default() += 1;
            }
            for file in strangers {
                let fingerprint = (file.size, file.modified_ns);
                let moved = (found[&fingerprint] == 1)
                    .then(|| gone.get(&fingerprint))
                    .flatten()
                    .and_then(|ids| only(ids.iter().copied()));
                match moved {
                    Some(id) => {
                        missing.remove(&id);
                        self.refresh(id, file, folder_id, &mut touched, &mut jobs);
                    }
                    None => new_files.push(file),
                }
            }
        }

        for &id in &missing {
            if let Some(track) = self.tracks.get_mut(&id) {
                track.present = false;
                touched.push(id);
            }
        }

        let mut added: Vec<Track> = new_files
            .into_iter()
            .map(|file| {
                let state = if supports_embedded_metadata(&file.path) {
                    MetadataState::Pending
                } else {
                    MetadataState::Fallback
                };
                Track::fallback(
                    FileRecord {
                        id: 0,
                        folder_id: Some(folder_id),
                        path: file.path,
                        relative_path: file.relative_path,
                        size: file.size,
                        modified_ns: file.modified_ns,
                        file_identity: file.file_identity,
                        present: true,
                    },
                    state,
                )
            })
            .collect();

        let written = write_records(&mut self.connection, &self.tracks, &touched, &mut added);
        if let Err(error) = written {
            // Nothing was written: the picture is the database's again.
            self.load()?;
            return Err(error.into());
        }

        let mut changed: Vec<Track> = touched.iter().map(|id| self.tracks[id].clone()).collect();
        for track in added {
            if track.metadata_state == MetadataState::Pending {
                jobs.push(track.id);
            }
            self.by_path.insert(path_key(&track.path), track.id);
            if let Some(identity) = &track.file_identity {
                self.by_identity
                    .entry(identity.clone())
                    .or_default()
                    .push(track.id);
            }
            changed.push(track.clone());
            self.tracks.insert(track.id, track);
        }
        Ok(Reconciled { changed, jobs })
    }

    /// Brings track `id` to what `file` says of it: where it is, that it is
    /// there, and that it is to be read again when the file changed.
    fn refresh(
        &mut self,
        id: i64,
        file: DiscoveredTrack,
        folder_id: i64,
        touched: &mut Vec<i64>,
        jobs: &mut Vec<i64>,
    ) {
        let track = self.tracks.get_mut(&id).expect("indexed tracks exist");
        let moved = track.path != file.path || track.relative_path != file.relative_path;
        // Another file at the path, though it is as large and as old.
        let replaced = track.path == file.path
            && file.file_identity.is_some()
            && track.file_identity.is_some()
            && track.file_identity != file.file_identity;
        let reread = !track.matches_fingerprint(file.size, file.modified_ns) || replaced;
        // A scan that could not tell the identity, or was spared asking
        // (see [`Self::knows`]), does not forget it.
        let identity = file.file_identity.or_else(|| track.file_identity.clone());
        let same = !reread
            && !moved
            && track.present
            && track.folder_id == Some(folder_id)
            && track.file_identity == identity;

        if !same {
            if track.file_identity != identity {
                if let Some(old) = &track.file_identity
                    && let Some(ids) = self.by_identity.get_mut(old)
                {
                    ids.retain(|&other| other != id);
                }
                if let Some(new) = &identity {
                    self.by_identity.entry(new.clone()).or_default().push(id);
                }
                track.file_identity = identity;
            }
            if moved {
                self.by_path.remove(&path_key(&track.path));
                self.by_path.insert(path_key(&file.path), id);
                track.relocate(file.path, file.relative_path);
            }
            if !track.present {
                // A copy that was merged, and whose file is back, is a track
                // of its own again.
                self.merged_into.remove(&id);
            }
            track.folder_id = Some(folder_id);
            track.present = true;
            track.size = file.size;
            track.modified_ns = file.modified_ns;
            if reread {
                track.metadata_state = if supports_embedded_metadata(&track.path) {
                    MetadataState::Pending
                } else {
                    MetadataState::Fallback
                };
                track.metadata_error = None;
            }
            touched.push(id);
        }
        if track.metadata_state == MetadataState::Pending {
            jobs.push(id);
        }
    }

    /// Marks absent every present track that is under none of `roots`:
    /// what a folder that is no longer the library's left behind.
    pub(super) fn mark_absent_outside(&mut self, roots: &[PathBuf]) -> CacheResult<Vec<Track>> {
        let roots: Vec<PathBuf> = roots.iter().map(|root| path_key(root)).collect();
        let stray: Vec<i64> = self
            .by_path
            .iter()
            .filter(|(key, id)| {
                self.tracks[id].present && !roots.iter().any(|root| key.starts_with(root))
            })
            .map(|(_, &id)| id)
            .collect();
        for id in &stray {
            if let Some(track) = self.tracks.get_mut(id) {
                track.present = false;
            }
        }
        if let Err(error) = write_records(&mut self.connection, &self.tracks, &stray, &mut []) {
            self.load()?;
            return Err(error.into());
        }
        let mut gone: Vec<Track> = stray.iter().map(|id| self.tracks[id].clone()).collect();
        gone.sort_unstable_by_key(|track| track.id);
        Ok(gone)
    }

    pub(super) fn store_updates(&mut self, updates: &[TrackUpdate]) -> CacheResult<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut statement = transaction.prepare(
                "UPDATE tracks SET
                    title = ?2, artist = ?3, album = ?4, album_artist = ?5, genre = ?6,
                    composer = ?7, year = ?8, duration_ms = ?9, track_number = ?10,
                    track_total = ?11, disc_number = ?12, disc_total = ?13, compilation = ?14,
                    release_id = ?15, sample_rate = ?16, bit_depth = ?17, channels = ?18,
                    codec = ?19, bitrate_kbps = ?20, track_gain_db = ?21, track_peak = ?22,
                    album_gain_db = ?23, album_peak = ?24, metadata_state = ?25,
                    metadata_error = ?26, isrc = ?27, recording_id = ?28, artists = ?29,
                    album_artists = ?30
                 WHERE id = ?1",
            )?;
            for update in updates {
                let metadata = &update.metadata;
                statement.execute(params![
                    update.id,
                    metadata.title,
                    metadata.artist,
                    metadata.album,
                    metadata.album_artist,
                    metadata.genre,
                    metadata.composer,
                    metadata.year,
                    metadata.duration_ms.map(to_i64),
                    metadata.track_number,
                    metadata.track_total,
                    metadata.disc_number,
                    metadata.disc_total,
                    metadata.compilation,
                    metadata.release_id,
                    metadata.sample_rate,
                    metadata.bit_depth,
                    metadata.channels,
                    metadata.codec,
                    metadata.bitrate_kbps,
                    metadata.replay_gain.track_gain_db,
                    metadata.replay_gain.track_peak,
                    metadata.replay_gain.album_gain_db,
                    metadata.replay_gain.album_peak,
                    update.metadata_state.as_i64(),
                    update.metadata_error,
                    metadata.isrc,
                    metadata.recording_id,
                    metadata.artists,
                    metadata.album_artists,
                ])?;
            }
        }
        transaction.commit()?;
        for update in updates {
            if let Some(track) = self.tracks.get_mut(&update.id) {
                track.apply(update.clone());
            }
        }
        Ok(())
    }

    /// Reads the picture from the database.
    fn load(&mut self) -> CacheResult<()> {
        let mut statement = self.connection.prepare("SELECT * FROM tracks")?;
        let at = TrackColumns::of(&statement)?;
        let rows = statement.query_map([], |row| {
            let mut track = Track::new(
                FileRecord {
                    id: row.get(at.id)?,
                    folder_id: row.get(at.folder_id)?,
                    path: read_path(row, at.path)?,
                    relative_path: read_path(row, at.relative_path)?,
                    size: from_i64(row.get(at.size)?),
                    modified_ns: row.get(at.modified_ns)?,
                    file_identity: row.get(at.file_identity)?,
                    present: row.get(at.present)?,
                },
                Metadata {
                    title: row.get(at.title)?,
                    artist: row.get(at.artist)?,
                    artists: row.get(at.artists)?,
                    album: row.get(at.album)?,
                    album_artist: row.get(at.album_artist)?,
                    album_artists: row.get(at.album_artists)?,
                    genre: row.get(at.genre)?,
                    composer: row.get(at.composer)?,
                    year: row.get(at.year)?,
                    duration_ms: row.get::<_, Option<i64>>(at.duration_ms)?.map(from_i64),
                    track_number: row.get(at.track_number)?,
                    track_total: row.get(at.track_total)?,
                    disc_number: row.get(at.disc_number)?,
                    disc_total: row.get(at.disc_total)?,
                    compilation: row.get(at.compilation)?,
                    release_id: row.get(at.release_id)?,
                    isrc: row.get(at.isrc)?,
                    recording_id: row.get(at.recording_id)?,
                    sample_rate: row.get(at.sample_rate)?,
                    bit_depth: row.get(at.bit_depth)?,
                    channels: row.get(at.channels)?,
                    codec: row.get(at.codec)?,
                    bitrate_kbps: row.get(at.bitrate_kbps)?,
                    replay_gain: ReplayGain {
                        track_gain_db: row.get(at.track_gain_db)?,
                        track_peak: row.get(at.track_peak)?,
                        album_gain_db: row.get(at.album_gain_db)?,
                        album_peak: row.get(at.album_peak)?,
                    },
                },
                MetadataState::from_i64(row.get(at.metadata_state)?),
                row.get(at.metadata_error)?,
            );
            track.play_count = row.get(at.play_count)?;
            track.opinion = Opinion {
                favourite: Said {
                    value: row.get(at.favourite)?,
                    changed_ms: row.get(at.favourite_changed_ms)?,
                },
                rating: Said {
                    value: row.get::<_, Option<i64>>(at.rating)?.and_then(Rating::of),
                    changed_ms: row.get(at.rating_changed_ms)?,
                },
            };
            Ok(track)
        })?;

        let (mut tracks, mut by_path) = (HashMap::new(), HashMap::new());
        let mut by_identity: HashMap<String, Vec<i64>> = HashMap::new();
        for track in rows {
            let track = track?;
            by_path.insert(path_key(&track.path), track.id);
            if let Some(identity) = &track.file_identity {
                by_identity
                    .entry(identity.clone())
                    .or_default()
                    .push(track.id);
            }
            tracks.insert(track.id, track);
        }
        drop(statement);
        // Out of the listens each time, so that it is never another than
        // they tell.
        let mut statement = self.connection.prepare(
            "SELECT track_id, MAX(started_at) FROM listens WHERE counted GROUP BY track_id",
        )?;
        let last_played = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        for row in last_played {
            let (id, last): (i64, i64) = row?;
            if let Some(track) = tracks.get_mut(&id) {
                track.last_played_ms = Some(last);
            }
        }
        drop(statement);
        (self.tracks, self.by_path, self.by_identity) = (tracks, by_path, by_identity);
        Ok(())
    }
}

/// Declares [`TrackColumns`] of the columns it is given.
macro_rules! track_columns {
    ($($column:ident,)+) => {
        /// Where the columns of `tracks` are in the rows of a statement,
        /// looked up by their names once for all of its rows. A column is
        /// never read by a number: two changes that each add one would both
        /// take the next, and one would be read as the other.
        struct TrackColumns {
            $($column: usize,)+
        }

        impl TrackColumns {
            /// Fails when the statement lacks one.
            fn of(statement: &Statement<'_>) -> rusqlite::Result<Self> {
                Ok(Self {
                    $($column: statement.column_index(stringify!($column))?,)+
                })
            }
        }
    };
}

track_columns! {
    id,
    folder_id,
    path,
    relative_path,
    size,
    modified_ns,
    file_identity,
    present,
    title,
    artist,
    album,
    album_artist,
    genre,
    composer,
    year,
    duration_ms,
    track_number,
    track_total,
    disc_number,
    disc_total,
    compilation,
    release_id,
    sample_rate,
    bit_depth,
    channels,
    codec,
    bitrate_kbps,
    track_gain_db,
    track_peak,
    album_gain_db,
    album_peak,
    metadata_state,
    metadata_error,
    play_count,
    isrc,
    recording_id,
    artists,
    album_artists,
    favourite,
    favourite_changed_ms,
    rating,
    rating_changed_ms,
}

/// The one item of `items`, when there is exactly one.
fn only(mut items: impl Iterator<Item = i64>) -> Option<i64> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

/// Writes the file records of `touched` and inserts `added`, giving those
/// their ids, all or nothing.
fn write_records(
    connection: &mut Connection,
    tracks: &HashMap<i64, Track>,
    touched: &[i64],
    added: &mut [Track],
) -> rusqlite::Result<()> {
    if touched.is_empty() && added.is_empty() {
        return Ok(());
    }
    let transaction = connection.transaction()?;
    {
        let mut update = transaction.prepare(
            "UPDATE tracks SET
                path = ?2, relative_path = ?3, folder_id = ?4, size = ?5, modified_ns = ?6,
                file_identity = ?7, present = ?8, title = ?9, metadata_state = ?10,
                metadata_error = ?11
             WHERE id = ?1",
        )?;
        for track in touched.iter().filter_map(|id| tracks.get(id)) {
            update.execute(params![
                track.id,
                path_to_bytes(&track.path),
                path_to_bytes(&track.relative_path),
                track.folder_id,
                to_i64(track.size),
                track.modified_ns,
                track.file_identity,
                track.present,
                track.title,
                track.metadata_state.as_i64(),
                track.metadata_error,
            ])?;
        }
        let mut insert = transaction.prepare(
            "INSERT INTO tracks (
                path, relative_path, folder_id, size, modified_ns, file_identity, present,
                title, metadata_state
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8)
             RETURNING id",
        )?;
        for track in added.iter_mut() {
            track.id = insert.query_row(
                params![
                    path_to_bytes(&track.path),
                    path_to_bytes(&track.relative_path),
                    track.folder_id,
                    to_i64(track.size),
                    track.modified_ns,
                    track.file_identity,
                    track.title,
                    track.metadata_state.as_i64(),
                ],
                |row| row.get(0),
            )?;
        }
    }
    transaction.commit()
}

/// The track a listen of track `id` is kept as: itself, or the copy of its
/// song that took its listens when it was merged in this run.
fn merged(merged_into: &HashMap<i64, i64>, mut id: i64) -> i64 {
    // No longer than the merges there were: a chain never closes.
    for _ in 0..merged_into.len() {
        match merged_into.get(&id) {
            Some(&into) => id = into,
            None => break,
        }
    }
    id
}

/// Writes what is thought of each of these tracks.
fn write_opinions(
    transaction: &Transaction<'_>,
    opinions: &HashMap<i64, Opinion>,
) -> rusqlite::Result<()> {
    let mut update = transaction.prepare(
        "UPDATE tracks SET
            favourite = ?2, favourite_changed_ms = ?3, rating = ?4, rating_changed_ms = ?5
         WHERE id = ?1",
    )?;
    for (id, Opinion { favourite, rating }) in opinions {
        update.execute(params![
            id,
            favourite.value,
            favourite.changed_ms,
            rating.value.map(Rating::stars),
            rating.changed_ms,
        ])?;
    }
    Ok(())
}

/// Makes `tracks` the whole of the playlist of `id`, in their order; a
/// playlist that is gone is left so.
fn write_playlist(transaction: &Transaction<'_>, id: i64, tracks: &[i64]) -> rusqlite::Result<()> {
    let touched = transaction.execute(
        "UPDATE playlists SET updated_at = unixepoch() WHERE id = ?1",
        [id],
    )?;
    if touched == 0 {
        return Ok(());
    }
    transaction.execute("DELETE FROM playlist_tracks WHERE playlist_id = ?1", [id])?;
    let mut insert = transaction.prepare(
        "INSERT INTO playlist_tracks (playlist_id, track_id, position) VALUES (?1, ?2, ?3)",
    )?;
    for (position, track) in tracks.iter().enumerate() {
        insert.execute(params![id, track, position as i64])?;
    }
    Ok(())
}

fn to_i64(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}

fn from_i64(value: i64) -> u64 {
    value.max(0) as u64
}

pub(super) fn read_path(row: &Row<'_>, index: usize) -> rusqlite::Result<PathBuf> {
    Ok(match row.get_ref(index)? {
        ValueRef::Blob(bytes) => PathBuf::from(bytes_to_os_string(bytes)),
        ValueRef::Text(bytes) => PathBuf::from(String::from_utf8_lossy(bytes).into_owned()),
        _ => unreachable!("path columns only contain text or blobs"),
    })
}

#[cfg(unix)]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    path.as_os_str().as_bytes().to_vec()
}

#[cfg(unix)]
fn bytes_to_os_string(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt;

    OsString::from_vec(bytes.to_vec())
}

#[cfg(windows)]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;

    path.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(windows)]
fn bytes_to_os_string(bytes: &[u8]) -> OsString {
    use std::os::windows::ffi::OsStringExt;

    let wide: Vec<_> = bytes
        .chunks_exact(2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
        .collect();
    OsString::from_wide(&wide)
}

#[cfg(not(any(unix, windows)))]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

#[cfg(not(any(unix, windows)))]
fn bytes_to_os_string(bytes: &[u8]) -> OsString {
    OsString::from(String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use tempfile::{TempDir, tempdir};

    use super::*;

    impl Cache {
        fn record_listen(&mut self, listen: &Listen) -> CacheResult<()> {
            self.merge_listens(std::slice::from_ref(listen)).map(drop)
        }
    }

    /// A library of one folder, which is the temporary directory itself.
    fn library() -> CacheResult<(TempDir, Cache, i64)> {
        let directory = tempdir()?;
        let mut cache = Cache::open_at(&directory.path().join("library.sqlite3"))?;
        let folder = cache.add_folder(directory.path())?.expect("a new folder");
        Ok((directory, cache, folder))
    }

    fn file(root: &Path, name: &str, size: u64, identity: Option<&str>) -> DiscoveredTrack {
        DiscoveredTrack {
            path: root.join(name),
            relative_path: PathBuf::from(name),
            size,
            modified_ns: size as i64 * 2,
            file_identity: identity.map(str::to_owned),
        }
    }

    fn scan(
        cache: &mut Cache,
        folder: i64,
        root: &Path,
        files: Vec<DiscoveredTrack>,
    ) -> Reconciled {
        cache
            .reconcile(folder, &[root.to_path_buf()], files)
            .expect("the scan is taken")
    }

    fn ready(id: i64, title: &str) -> TrackUpdate {
        TrackUpdate {
            id,
            metadata: Metadata {
                title: title.into(),
                artist: Some("Cached artist".into()),
                duration_ms: Some(1000),
                ..Metadata::default()
            },
            metadata_state: MetadataState::Ready,
            metadata_error: None,
        }
    }

    #[test]
    fn unchanged_files_reuse_cached_metadata() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let first = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "song.mp3", 10, None)],
        );
        assert_eq!(first.jobs.len(), 1);
        cache.store_updates(&[ready(first.changed[0].id, "Cached title")])?;

        let second = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "song.mp3", 10, None)],
        );

        assert!(second.jobs.is_empty());
        assert!(second.changed.is_empty());
        // Opened again, the database tells the same.
        drop(cache);
        let cache = Cache::open_at(&root.join("library.sqlite3"))?;
        let tracks = cache.tracks();
        assert_eq!(tracks[0].title, "Cached title");
        assert_eq!(tracks[0].artist.as_deref(), Some("Cached artist"));
        assert_eq!(tracks[0].folder_id, Some(folder));
        Ok(())
    }

    #[test]
    fn every_stored_field_round_trips() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let id = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "a.flac", 10, None)],
        )
        .changed[0]
            .id;
        let metadata = Metadata {
            title: "Title".into(),
            artist: Some("Artist feat. Guest".into()),
            artists: Some("Artist; Guest".into()),
            album: Some("Album".into()),
            album_artist: Some("Album artist".into()),
            album_artists: Some("Album artist; Another".into()),
            genre: Some("Genre; Other".into()),
            composer: Some("Composer".into()),
            year: Some(1977),
            duration_ms: Some(123_456),
            track_number: Some(2),
            track_total: Some(9),
            disc_number: Some(1),
            disc_total: Some(2),
            compilation: true,
            release_id: Some("release".into()),
            isrc: Some("USRC17607839".into()),
            recording_id: Some("b1a9c0e9-d987-4042-ae91-78d6a3267d69".into()),
            sample_rate: Some(96_000),
            bit_depth: Some(24),
            channels: Some(2),
            codec: Some("FLAC".into()),
            bitrate_kbps: Some(2_900),
            replay_gain: ReplayGain {
                track_gain_db: Some(-6.5),
                track_peak: Some(0.98),
                album_gain_db: Some(-7.25),
                album_peak: Some(1.0),
            },
        };
        cache.store_updates(&[TrackUpdate {
            id,
            metadata: metadata.clone(),
            metadata_state: MetadataState::Ready,
            metadata_error: None,
        }])?;

        drop(cache);
        let cache = Cache::open_at(&root.join("library.sqlite3"))?;
        let track = &cache.tracks()[0];

        assert_eq!(track.artist, metadata.artist);
        assert_eq!(track.artists().collect::<Vec<_>>(), ["Artist", "Guest"]);
        assert_eq!(track.album_artists().collect::<Vec<_>>(), ["Album artist", "Another"]);
        assert_eq!(track.album_artist, metadata.album_artist);
        assert_eq!(track.genre, metadata.genre);
        assert_eq!(track.composer, metadata.composer);
        assert_eq!((track.track_total, track.disc_total), (Some(9), Some(2)));
        assert!(track.compilation);
        assert_eq!(track.release_id, metadata.release_id);
        assert_eq!(track.isrc, metadata.isrc);
        assert_eq!(track.recording_id, metadata.recording_id);
        assert_eq!(
            (track.sample_rate, track.bit_depth, track.channels),
            (Some(96_000), Some(24), Some(2))
        );
        assert_eq!(track.codec.as_deref(), Some("FLAC"));
        assert_eq!(track.bitrate_kbps, Some(2_900));
        assert_eq!(track.replay_gain, metadata.replay_gain);
        assert_eq!(track.duration_ms, Some(123_456));
        Ok(())
    }

    #[test]
    fn a_library_read_before_identifiers_reads_its_files_once_more_and_no_more(
    ) -> CacheResult<()> {
        let directory = tempdir()?;
        let root = directory.path();
        let database = root.join("library.sqlite3");
        let files = || {
            vec![
                file(root, "a.flac", 10, Some("a")),
                file(root, "b.flac", 11, Some("b")),
                file(root, "c.wma", 12, Some("c")),
            ]
        };
        // The database as the build before the identifiers left it: a
        // folder, and its three files read.
        let (folder, a, b) = (1, 7, 42);
        {
            let mut connection = Connection::open(&database)?;
            migrations::tests::before_identifiers(&mut connection);
            connection.execute(
                "INSERT INTO folders (id, path) VALUES (?1, ?2)",
                params![folder, path_to_bytes(root)],
            )?;
            for (id, file, state) in [(a, 0, 1), (b, 1, 1), (b + 1, 2, 2)] {
                let file = &files()[file];
                let title = if id == a { "A" } else { "B" };
                connection.execute(
                    "INSERT INTO tracks (id, folder_id, path, relative_path, size, modified_ns,
                                         file_identity, present, title, artist, duration_ms,
                                         metadata_state)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, 'Cached artist', 1000, ?9)",
                    params![
                        id,
                        folder,
                        path_to_bytes(&file.path),
                        path_to_bytes(&file.relative_path),
                        to_i64(file.size),
                        file.modified_ns,
                        file.file_identity,
                        title,
                        state,
                    ],
                )?;
            }
            connection.execute_batch(
                "INSERT INTO playlists (id, name) VALUES (1, 'Kept');
                 INSERT INTO playlist_tracks (playlist_id, track_id, position)
                 VALUES (1, 42, 0), (1, 7, 1);",
            )?;
        }

        // Opened by this build, its tracks are the tracks they were and
        // show what they showed, and those with tags are due.
        let mut cache = Cache::open_at(&database)?;
        let tracks = cache.tracks();
        assert_eq!(
            tracks.iter().map(|track| track.id).collect::<Vec<_>>(),
            [a, b, a.max(b) + 1]
        );
        assert_eq!(tracks[0].title, "A");
        assert_eq!(tracks[0].artist.as_deref(), Some("Cached artist"));
        assert_eq!(tracks[0].isrc, None);
        assert_eq!(cache.playlists()?[0].tracks, [b, a]);
        let launch = scan(&mut cache, folder, root, files());
        let mut due = launch.jobs.clone();
        due.sort_unstable();
        assert_eq!(due, [a, b]);
        // Nothing of them changed that a list would show.
        assert!(launch.changed.is_empty());

        let read = |id: i64, title: &str, isrc: Option<&str>| {
            let mut update = ready(id, title);
            update.metadata.isrc = isrc.map(str::to_owned);
            update
        };
        cache.store_updates(&[read(a, "A", Some("USRC17607839")), read(b, "B", None)])?;

        // From then on a launch reads nothing: not the file that has an
        // identifier, nor the one that has none to give.
        for _ in 0..2 {
            drop(cache);
            cache = Cache::open_at(&database)?;
            let launch = scan(&mut cache, folder, root, files());
            assert!(launch.jobs.is_empty() && launch.changed.is_empty());
            let tracks = cache.tracks();
            assert_eq!(tracks[0].isrc.as_deref(), Some("USRC17607839"));
            assert_eq!(tracks[1].isrc, None);
        }
        Ok(())
    }

    #[test]
    fn plays_are_counted_and_survive_a_reopen_and_a_rescan() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let files = || vec![file(root, "a.flac", 10, None)];
        let id = scan(&mut cache, folder, root, files()).changed[0].id;
        assert_eq!(cache.tracks()[0].play_count, 0);

        let listen = |at: i64, heard_ms: u64, counted: bool, end: Option<ListenEnd>| Listen {
            track_id: id,
            started: Moment {
                utc_ms: at,
                offset_min: 60,
            },
            heard_ms,
            counted,
            end,
        };
        // A listen told again and again counts once, when it first says it
        // counted; one that never counts adds nothing.
        cache.record_listen(&listen(1_000, 15_000, false, None))?;
        cache.record_listen(&listen(1_000, 30_000, true, None))?;
        cache.record_listen(&listen(1_000, 90_000, true, Some(ListenEnd::Finished)))?;
        cache.record_listen(&listen(500_000, 40_000, true, Some(ListenEnd::Stopped)))?;
        cache.record_listen(&listen(900_000, 2_000, false, Some(ListenEnd::Skipped)))?;
        assert_eq!(cache.tracks()[0].play_count, 2);
        // Last played as it last counted, not as it was last begun.
        assert_eq!(cache.tracks()[0].last_played_ms, Some(500_000));

        drop(cache);
        let mut cache = Cache::open_at(&root.join("library.sqlite3"))?;
        assert_eq!(cache.tracks()[0].play_count, 2);
        assert_eq!(cache.tracks()[0].last_played_ms, Some(500_000));
        scan(&mut cache, folder, root, files());
        assert_eq!(cache.tracks()[0].play_count, 2);
        assert_eq!(
            cache.listens_since(0)?,
            [
                listen(1_000, 90_000, true, Some(ListenEnd::Finished)),
                listen(500_000, 40_000, true, Some(ListenEnd::Stopped)),
                listen(900_000, 2_000, false, Some(ListenEnd::Skipped)),
            ]
        );
        assert_eq!(cache.listens_since(500_001)?.len(), 1);
        // First heard at 01:00:01 on the wall clock an hour east.
        let listened = |cache: &mut Cache| -> CacheResult<Listened> {
            Ok(cache.tracks_and_listened()?.1.clone())
        };
        assert_eq!(listened(&mut cache)?, HashMap::from([(id, (3_601_000, 2))]));
        // What is recorded after that is known without reading it again,
        // and is what a reading of it tells.
        cache.record_listen(&listen(200, 5_000, false, None))?;
        cache.record_listen(&listen(200, 9_000, true, None))?;
        cache.record_listen(&listen(200, 9_500, true, Some(ListenEnd::Skipped)))?;
        assert_eq!(listened(&mut cache)?, HashMap::from([(id, (3_600_200, 3))]));
        drop(cache);
        let mut cache = Cache::open_at(&root.join("library.sqlite3"))?;
        assert_eq!(listened(&mut cache)?, HashMap::from([(id, (3_600_200, 3))]));
        Ok(())
    }

    #[test]
    fn wma_tracks_are_cached_without_parse_jobs() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();

        let scan = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "song.wma", 10, None)],
        );

        assert!(scan.jobs.is_empty());
        assert_eq!(scan.changed[0].metadata_state, MetadataState::Fallback);
        Ok(())
    }

    #[test]
    fn changed_files_are_queued_and_missing_files_go_absent_keeping_their_rows() -> CacheResult<()>
    {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let first = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "song.mp3", 10, None)],
        );
        let id = first.changed[0].id;
        cache.store_updates(&[ready(id, "Song")])?;
        cache
            .connection
            .execute("INSERT INTO playlists (name) VALUES ('Keep me')", [])?;
        let playlist_id = cache.connection.last_insert_rowid();
        cache.connection.execute(
            "INSERT INTO playlist_tracks (playlist_id, track_id, position)
             VALUES (?1, ?2, 0)",
            [playlist_id, id],
        )?;

        let changed = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "song.mp3", 11, None)],
        );
        assert_eq!(changed.jobs, [id]);
        assert_eq!(changed.changed[0].id, id);
        cache.store_updates(&[ready(id, "Song")])?;

        let removed = scan(&mut cache, folder, root, Vec::new());
        assert_eq!(removed.changed.len(), 1);
        assert!(!removed.changed[0].present);
        assert!(removed.jobs.is_empty());
        assert_eq!(
            cache.connection.query_row(
                "SELECT COUNT(*) FROM playlist_tracks WHERE track_id = ?1",
                [id],
                |row| row.get::<_, u32>(0),
            )?,
            1
        );

        // Back where it was, it is the track it was, with what it showed.
        let back = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "song.mp3", 11, None)],
        );
        assert_eq!(back.changed.len(), 1);
        assert_eq!(back.changed[0].id, id);
        assert!(back.changed[0].present);
        assert_eq!(back.changed[0].title, "Song");
        assert!(back.jobs.is_empty());
        Ok(())
    }

    #[test]
    fn filesystem_identity_preserves_track_id_across_rename() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let first = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "old.wma", 10, Some("device:file"))],
        );
        let original_id = first.changed[0].id;

        let renamed = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "new.wma", 10, Some("device:file"))],
        );

        assert_eq!(renamed.changed.len(), 1);
        assert_eq!(renamed.changed[0].id, original_id);
        assert_eq!(renamed.changed[0].path, root.join("new.wma"));
        assert_eq!(renamed.changed[0].title, "new");
        assert!(renamed.changed[0].present);
        drop(cache);
        let cache = Cache::open_at(&root.join("library.sqlite3"))?;
        assert_eq!(cache.tracks().len(), 1);
        assert_eq!(cache.tracks()[0].id, original_id);
        Ok(())
    }

    #[test]
    fn a_retagged_and_renamed_file_keeps_its_id_and_is_read_again() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let id = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "old.flac", 10, Some("volume:1"))],
        )
        .changed[0]
            .id;
        cache.store_updates(&[ready(id, "Old tags")])?;

        let renamed = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "new.flac", 12, Some("volume:1"))],
        );

        assert_eq!(renamed.changed[0].id, id);
        assert_eq!(renamed.jobs, [id]);
        Ok(())
    }

    #[test]
    fn a_rename_seen_in_two_scans_keeps_the_id() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let (from, to) = (root.join("from"), root.join("to"));
        let at = |folder: &Path| DiscoveredTrack {
            path: folder.join("song.flac"),
            relative_path: PathBuf::from("song.flac"),
            size: 10,
            modified_ns: 20,
            file_identity: Some("volume:1".into()),
        };
        let id = cache
            .reconcile(folder, std::slice::from_ref(&from), vec![at(&from)])?
            .changed[0]
            .id;

        // The folder it left is scanned first: it is gone...
        let left = cache.reconcile(folder, std::slice::from_ref(&from), Vec::new())?;
        assert!(!left.changed[0].present);
        // ...and then found where it went.
        let arrived = cache.reconcile(folder, std::slice::from_ref(&to), vec![at(&to)])?;

        assert_eq!(arrived.changed.len(), 1);
        assert_eq!(arrived.changed[0].id, id);
        assert!(arrived.changed[0].present);
        assert_eq!(cache.tracks().len(), 1);
        Ok(())
    }

    #[test]
    fn a_hard_link_to_a_present_file_is_a_track_of_its_own() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        fs::write(root.join("song.flac"), [1])?;
        let first = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "song.flac", 10, Some("volume:1"))],
        );

        let linked = scan(
            &mut cache,
            folder,
            root,
            vec![
                file(root, "link.flac", 10, Some("volume:1")),
                file(root, "song.flac", 10, Some("volume:1")),
            ],
        );

        assert_eq!(linked.changed.len(), 1);
        assert_ne!(linked.changed[0].id, first.changed[0].id);
        assert_eq!(cache.tracks().len(), 2);
        Ok(())
    }

    #[test]
    fn a_file_the_library_has_as_it_is_keeps_its_identity_unasked() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let first = scan(
            &mut cache,
            folder,
            root,
            vec![
                file(root, "bare.flac", 12, None),
                file(root, "song.flac", 10, Some("volume:1")),
            ],
        );
        let song = root.join("song.flac");
        let id = first
            .changed
            .iter()
            .find(|track| track.path == song)
            .expect("the song is new")
            .id;

        assert!(cache.knows(&song, 10, 20));
        // Changed, never told its identity, or not in the library.
        assert!(!cache.knows(&song, 11, 20));
        assert!(!cache.knows(&song, 10, 21));
        assert!(!cache.knows(&root.join("bare.flac"), 12, 24));
        assert!(!cache.knows(&root.join("new.flac"), 10, 20));

        // Scanned without its identity it is the track it was...
        let again = scan(
            &mut cache,
            folder,
            root,
            vec![
                file(root, "bare.flac", 12, None),
                file(root, "song.flac", 10, None),
            ],
        );
        assert!(again.changed.is_empty());
        // ...and is still followed by it when it moves.
        let moved = scan(
            &mut cache,
            folder,
            root,
            vec![
                file(root, "bare.flac", 12, None),
                file(root, "moved.flac", 10, Some("volume:1")),
            ],
        );
        assert_eq!(moved.changed.len(), 1);
        assert_eq!(moved.changed[0].id, id);

        // Gone, it is asked again when a file shows up where it was.
        scan(&mut cache, folder, root, Vec::new());
        assert!(!cache.knows(&root.join("moved.flac"), 10, 20));
        Ok(())
    }

    #[test]
    fn a_file_moved_to_another_volume_is_known_by_its_size_and_time() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let before = scan(
            &mut cache,
            folder,
            root,
            vec![
                file(root, "a.flac", 10, Some("old-volume:1")),
                file(root, "b.flac", 30, Some("old-volume:2")),
                file(root, "c.flac", 30, Some("old-volume:3")),
            ],
        );
        let id = |name: &str| {
            before
                .changed
                .iter()
                .find(|track| track.path.ends_with(name))
                .map(|track| track.id)
                .unwrap()
        };
        let read: Vec<TrackUpdate> = before
            .changed
            .iter()
            .map(|track| ready(track.id, "Read"))
            .collect();
        cache.store_updates(&read)?;

        let after = scan(
            &mut cache,
            folder,
            root,
            vec![
                file(root, "moved-a.flac", 10, Some("new-volume:7")),
                file(root, "moved-b.flac", 30, Some("new-volume:8")),
                file(root, "moved-c.flac", 30, Some("new-volume:9")),
            ],
        );

        let moved = |name: &str| {
            after
                .changed
                .iter()
                .find(|track| track.path.ends_with(name))
                .unwrap()
        };
        assert_eq!(moved("moved-a.flac").id, id("a.flac"));
        assert!(after.jobs.iter().all(|job| *job != id("a.flac")));
        // Two of one size and time cannot be told apart: both are new.
        for name in ["moved-b.flac", "moved-c.flac"] {
            assert!(moved(name).id != id("b.flac") && moved(name).id != id("c.flac"));
        }
        Ok(())
    }

    #[test]
    fn atomic_replacement_at_same_path_reuses_the_track_row() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let first = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "song.mp3", 10, Some("device:old-inode"))],
        );
        cache.store_updates(&[ready(first.changed[0].id, "Song")])?;

        let replacement = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "song.mp3", 10, Some("device:new-inode"))],
        );

        assert_eq!(replacement.changed[0].id, first.changed[0].id);
        assert_eq!(replacement.jobs.len(), 1);
        Ok(())
    }

    #[test]
    fn a_scan_of_one_folder_leaves_the_tracks_of_the_others_alone() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let in_folder = |folder: &str, name: &str| DiscoveredTrack {
            path: root.join(folder).join(name),
            relative_path: PathBuf::from(folder).join(name),
            size: 10,
            modified_ns: 20,
            file_identity: None,
        };
        scan(
            &mut cache,
            folder,
            root,
            vec![in_folder("a", "1.flac"), in_folder("ab", "1.flac")],
        );

        // "a" is empty now; "ab" only starts with the same letters.
        let rescan = cache.reconcile(folder, &[root.join("a")], Vec::new())?;

        assert_eq!(rescan.changed.len(), 1);
        assert_eq!(rescan.changed[0].path, root.join("a").join("1.flac"));
        assert_eq!(
            cache.tracks().iter().filter(|track| track.present).count(),
            1
        );
        Ok(())
    }

    #[test]
    fn removing_a_folder_hides_its_tracks_and_adding_it_again_brings_them_back() -> CacheResult<()>
    {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let id = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "song.mp3", 10, None)],
        )
        .changed[0]
            .id;
        cache.store_updates(&[ready(id, "Song")])?;

        let removed = cache.remove_folder(folder)?;
        assert_eq!(removed.len(), 1);
        assert!(!removed[0].present);
        assert!(cache.folders()?.is_empty());
        assert_eq!(cache.tracks().len(), 1);

        let again = cache.add_folder(root)?.expect("the folder is new again");
        let back = scan(
            &mut cache,
            again,
            root,
            vec![file(root, "song.mp3", 10, None)],
        );
        assert_eq!(back.changed[0].id, id);
        assert_eq!(back.changed[0].title, "Song");
        assert_eq!(back.changed[0].folder_id, Some(again));
        assert!(back.jobs.is_empty());
        Ok(())
    }

    #[test]
    fn folders_do_not_nest_and_the_first_run_is_seeded_once() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        // Inside one that is there: covered already.
        assert_eq!(cache.add_folder(&root.join("inner"))?, None);
        assert_eq!(cache.add_folder(root)?, None);

        // Around one that is there: it takes that one up.
        let outer = root.parent().expect("a temporary directory has a parent");
        let around = cache.add_folder(outer)?.expect("the outer folder is new");
        assert_eq!(cache.folders()?, [(around, outer.to_path_buf())]);
        assert!(
            cache
                .tracks()
                .iter()
                .all(|track| track.folder_id != Some(folder))
        );

        // Seeding happens once: an emptied library stays empty.
        cache.remove_folder(around)?;
        cache.seed(Some(root.to_path_buf()))?;
        assert_eq!(cache.folders()?.len(), 1);
        let seeded = cache.folders()?[0].0;
        cache.remove_folder(seeded)?;
        cache.seed(Some(root.to_path_buf()))?;
        assert!(cache.folders()?.is_empty());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_reached_through_a_link_is_the_folder_it_leads_to() -> CacheResult<()> {
        use std::os::unix::fs::symlink;

        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        std::fs::create_dir(root.join("inner"))?;
        let elsewhere = tempdir()?;
        let (link, into) = (elsewhere.path().join("link"), elsewhere.path().join("into"));
        symlink(root, &link)?;
        symlink(root.join("inner"), &into)?;
        // The library's folder by another path, and a folder inside it:
        // covered already, though no path says so.
        assert_eq!(cache.add_folder(&link)?, None);
        assert_eq!(cache.add_folder(&link.join("inner"))?, None);
        assert_eq!(cache.add_folder(&into)?, None);
        assert_eq!(cache.folders()?, [(folder, root.to_path_buf())]);

        // Around one that is there, by where it leads: it takes that one
        // up, and is kept as it was given. The tracks of the one taken up
        // are under other paths now: absent, until the scan of the new
        // folder finds each file again, as the track it was.
        cache.remove_folder(folder)?;
        let inner = cache.add_folder(&root.join("inner"))?.expect("the inner folder is new");
        let song = file(&root.join("inner"), "song.mp3", 10, Some("volume:1"));
        let known = scan(&mut cache, inner, &root.join("inner"), vec![song]).changed[0].id;
        let (around, absent) = cache.add_folder_telling(&link)?.expect("the folder around it is new");
        assert_eq!(cache.folders()?, [(around, link.clone())]);
        assert_eq!(absent.iter().map(|track| (track.id, track.present)).collect::<Vec<_>>(), [(known, false)]);
        let found = file(&link, "inner/song.mp3", 10, Some("volume:1"));
        let again = scan(&mut cache, around, &link, vec![found]).changed;
        assert_eq!(again.len(), 1);
        assert_eq!((again[0].id, again[0].present), (known, true));
        assert_eq!(again[0].path, link.join("inner/song.mp3"));
        assert_eq!(cache.tracks().len(), 1);

        // A link that leads nowhere, as a drive that is unplugged, is
        // told by its path: another folder, and itself when added again.
        let dangling = elsewhere.path().join("dangling");
        symlink(elsewhere.path().join("unplugged"), &dangling)?;
        let unplugged = cache.add_folder(&dangling)?.expect("a folder that is not there is new");
        assert_eq!(cache.add_folder(&dangling.join("album"))?, None);
        assert_eq!(cache.folders()?, [(around, link), (unplugged, dangling)]);
        Ok(())
    }

    #[test]
    fn tracks_under_no_folder_go_absent() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "song.mp3", 10, None)],
        );

        assert!(cache.mark_absent_outside(&[root.to_path_buf()])?.is_empty());
        let gone = cache.mark_absent_outside(&[root.join("elsewhere")])?;

        assert_eq!(gone.len(), 1);
        assert!(!gone[0].present);
        Ok(())
    }

    #[test]
    fn a_database_of_the_unversioned_build_keeps_its_ids_through_the_first_scan() -> CacheResult<()>
    {
        let directory = tempdir()?;
        let root = directory.path();
        let database = root.join("library.sqlite3");
        {
            let connection = Connection::open(&database)?;
            connection.execute_batch(migrations::tests::UNVERSIONED_SCHEMA)?;
            connection.execute(
                "INSERT INTO tracks (id, path, relative_path, size, modified_ns, title, artist,
                                     metadata_state)
                 VALUES (41, ?1, ?2, 10, 20, 'Tagged title', 'Artist', 1)",
                params![
                    path_to_bytes(&root.join("song.flac")),
                    path_to_bytes(Path::new("song.flac"))
                ],
            )?;
        }

        let mut cache = Cache::open_at(&database)?;
        cache.seed(Some(root.to_path_buf()))?;
        let folder = cache.folders()?[0].0;
        let first = scan(
            &mut cache,
            folder,
            root,
            vec![file(root, "song.flac", 10, Some("volume:1"))],
        );

        // The same row, now of the folder and known by its identity, shown
        // as it was until its tags are read for the new columns.
        assert_eq!(first.changed.len(), 1);
        let track = &first.changed[0];
        assert_eq!(track.id, 41);
        assert_eq!(track.title, "Tagged title");
        assert_eq!(track.folder_id, Some(folder));
        assert_eq!(track.file_identity.as_deref(), Some("volume:1"));
        assert_eq!(first.jobs, [41]);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_paths_round_trip_losslessly() -> CacheResult<()> {
        use std::os::unix::ffi::OsStringExt;

        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let file_name = OsString::from_vec(b"song-\xFF.mp3".to_vec());
        let audio_path = root.join(&file_name);
        let scan = cache.reconcile(
            folder,
            &[root.to_path_buf()],
            vec![DiscoveredTrack {
                path: audio_path.clone(),
                relative_path: PathBuf::from(file_name),
                size: 10,
                modified_ns: 20,
                file_identity: Some("device:non-utf8".into()),
            }],
        )?;

        assert_eq!(scan.changed[0].path, audio_path);
        drop(cache);
        let cache = Cache::open_at(&root.join("library.sqlite3"))?;
        assert_eq!(cache.tracks()[0].path, audio_path);
        Ok(())
    }

    #[test]
    fn playlists_keep_their_tracks_in_order_once_each_and_survive_a_reopen() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let scanned = scan(
            &mut cache,
            folder,
            root,
            ["a.mp3", "b.mp3", "c.mp3"]
                .iter()
                .enumerate()
                .map(|(index, name)| file(root, name, 10 + index as u64, None))
                .collect(),
        );
        let mut ids: Vec<i64> = scanned.changed.iter().map(|track| track.id).collect();
        ids.sort_unstable();
        let [a, b, c] = ids[..] else {
            panic!("three tracks")
        };

        // A track the library does not know is left out, a repeat too.
        let road = cache.create_playlist("road trip", &[c, a, c, 999])?;
        let chill = cache.create_playlist("Chill", &[])?;
        cache.add_to_playlist(road, &[a, b])?;
        cache.add_to_playlist(chill, &[b])?;
        let names = |cache: &Cache| -> CacheResult<Vec<(String, Vec<i64>)>> {
            Ok(cache
                .playlists()?
                .into_iter()
                .map(|playlist| (playlist.name, playlist.tracks))
                .collect())
        };
        // By name, whatever its case.
        assert_eq!(
            names(&cache)?,
            [
                ("Chill".to_owned(), vec![b]),
                ("road trip".to_owned(), vec![c, a, b])
            ]
        );

        cache.remove_from_playlist(road, &[a])?;
        cache.rename_playlist(road, "Road Trip")?;
        cache.delete_playlist(chill)?;
        // A playlist that is gone takes nothing.
        cache.add_to_playlist(chill, &[a])?;
        drop(cache);
        let cache = Cache::open_at(&root.join("library.sqlite3"))?;
        assert_eq!(names(&cache)?, [("Road Trip".to_owned(), vec![c, b])]);
        assert_eq!(
            cache.connection.query_row(
                "SELECT COUNT(*) FROM playlist_tracks WHERE playlist_id = ?1",
                [chill],
                |row| row.get::<_, u32>(0),
            )?,
            0
        );
        Ok(())
    }

    #[test]
    fn a_playlist_that_fills_itself_is_kept_as_its_rules_whatever_becomes_of_them() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let scanned = scan(&mut cache, folder, root, vec![file(root, "a.flac", 1, None)]);
        let a = scanned.changed[0].id;
        let kept = |limit: &str| {
            let text = r#"{"version":1,"rules":{"version":1,"all":true,"conditions":[]},"sort":{"by":"title","descending":false},"limit":LIMIT}"#;
            Kept::read(text.replace("LIMIT", limit))
        };
        assert!(kept("null").smart().is_some());
        cache.create_smart_playlist("Smart", &kept("null"))?;
        let hand = cache.create_playlist("By hand", &[a])?;
        let smart = cache.playlists()?.iter().find(|playlist| playlist.id != hand).unwrap().id;
        cache.set_smart_playlist(smart, &kept(r#"{"songs":5}"#))?;
        // Neither turns into the other.
        cache.set_smart_playlist(hand, &kept("null"))?;
        cache.add_to_playlist(smart, &[a])?;
        cache.rename_playlist(smart, "Zmart")?;

        drop(cache);
        let cache = Cache::open_at(&root.join("library.sqlite3"))?;
        let playlists = cache.playlists()?;
        assert_eq!((playlists[0].smart.is_none(), &playlists[0].tracks), (true, &vec![a]));
        assert_eq!((playlists[1].name.as_str(), playlists[1].tracks.len()), ("Zmart", 0));
        assert_eq!(playlists[1].smart, Some(kept(r#"{"songs":5}"#)));

        // What no build wrote, or a newer one did, loses no playlist.
        for damaged in ["'{'", "x'ff00'", "5", "'{\"version\":2}'", "''"] {
            cache.connection.execute(&format!("UPDATE playlists SET smart = {damaged} WHERE id = ?1"), [smart])?;
            let playlists = cache.playlists()?;
            assert_eq!(playlists.len(), 2, "{damaged}");
            assert!(playlists[1].smart.as_ref().unwrap().why().is_some(), "{damaged}");
        }
        Ok(())
    }

    #[test]
    fn merged_duplicates_give_their_playlists_listens_and_plays_to_the_copy_that_stays(
    ) -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let files = ["keep.flac", "copy.mp3", "other.mp3", "again.mp3"];
        let scanned = scan(
            &mut cache,
            folder,
            root,
            (0u64..).zip(files).map(|(at, name)| file(root, name, 10 + at, None)).collect(),
        );
        let id = |name: &str| {
            scanned.changed.iter().find(|track| track.path.ends_with(name)).unwrap().id
        };
        let (keep, copy, other, again) = (id(files[0]), id(files[1]), id(files[2]), id(files[3]));
        let both = cache.create_playlist("Both", &[copy, other, keep])?;
        let one = cache.create_playlist("One", &[other, copy])?;
        let neither = cache.create_playlist("Neither", &[other])?;
        let two = cache.create_playlist("Two", &[again, other, copy])?;

        let heard = |track_id: i64, at: i64, counted: bool| Listen {
            track_id,
            started: Moment {
                utc_ms: at,
                offset_min: 60,
            },
            heard_ms: 30_000,
            counted,
            end: Some(ListenEnd::Finished),
        };
        cache.record_listen(&heard(keep, 1_000, true))?;
        cache.record_listen(&heard(copy, 2_000, true))?;
        cache.record_listen(&heard(copy, 3_000, false))?;
        cache.record_listen(&heard(again, 500, true))?;
        // Both at one moment, which no player does: a listen is kept by
        // track and moment, so this one cannot be the other's as well.
        cache.record_listen(&heard(keep, 9_000, true))?;
        cache.record_listen(&heard(copy, 9_000, true))?;
        // The stats were asked for before: what they keep is made again.
        let _ = cache.tracks_and_listened()?;

        // A copy that is unknown, and a copy of itself, are nothing.
        let plays = cache.merge_duplicates(&[(copy, keep), (again, keep), (999, keep), (keep, keep)])?;
        assert_eq!(plays, [(keep, 4), (copy, 1), (again, 0)]);
        assert_eq!(cache.track(keep).unwrap().play_count, 4);
        assert_eq!(cache.track(copy).unwrap().play_count, 1);
        let last = |cache: &Cache, id: i64| cache.track(id).unwrap().last_played_ms;
        assert_eq!((last(&cache, keep), last(&cache, again)), (Some(9_000), None));

        // The copy that stays is where the other was, once.
        assert_eq!(cache.playlist_tracks(both)?, [other, keep]);
        assert_eq!(cache.playlist_tracks(one)?, [other, keep]);
        assert_eq!(cache.playlist_tracks(neither)?, [other]);
        assert_eq!(cache.playlist_tracks(two)?, [keep, other]);

        let of = |cache: &Cache, track: i64| -> CacheResult<Vec<i64>> {
            let listens = cache.listens_since(0)?;
            let of = listens.iter().filter(|listen| listen.track_id == track);
            Ok(of.map(|listen| listen.started.utc_ms).collect())
        };
        assert_eq!(of(&cache, keep)?, [500, 1_000, 2_000, 3_000, 9_000]);
        assert_eq!(of(&cache, copy)?, [9_000]);
        assert_eq!(of(&cache, again)?, Vec::<i64>::new());
        // No track has more plays than listens that counted: the stats
        // tell a new artist by that.
        let (tracks, listened) = cache.tracks_and_listened()?;
        assert_eq!(listened[&keep], (3_600_500, 4));
        assert_eq!(listened[&copy], (3_609_000, 1));
        assert!(!listened.contains_key(&again));
        for (id, (_, counted)) in listened {
            assert!(tracks[id].play_count <= *counted);
        }

        // A listen of a copy that went, told late, is the kept copy's.
        cache.record_listen(&heard(again, 20_000, true))?;
        assert_eq!(cache.track(keep).unwrap().play_count, 5);
        assert_eq!(cache.track(again).unwrap().play_count, 0);
        assert_eq!((last(&cache, keep), last(&cache, again)), (Some(20_000), None));
        assert_eq!(of(&cache, again)?, Vec::<i64>::new());

        // The tracks keep their rows, and all of it survives a reopen.
        drop(cache);
        let cache = Cache::open_at(&directory.path().join("library.sqlite3"))?;
        assert_eq!(cache.track(keep).unwrap().play_count, 5);
        assert_eq!(cache.playlist_tracks(both)?, [other, keep]);
        assert!(cache.track(copy).is_some());
        Ok(())
    }

    #[test]
    fn a_merged_copy_gives_its_heart_and_stars_and_what_is_said_of_it_late(
    ) -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let files = ["keep.flac", "copy.mp3", "other.mp3"];
        let scanned = scan(
            &mut cache,
            folder,
            root,
            (0u64..).zip(files).map(|(at, name)| file(root, name, 10 + at, None)).collect(),
        );
        let id = |name: &str| {
            scanned.changed.iter().find(|track| track.path.ends_with(name)).unwrap().id
        };
        let (keep, copy, other) = (id(files[0]), id(files[1]), id(files[2]));
        let favourite = |value, at| Opinion {
            favourite: Said {
                value,
                changed_ms: Some(at),
            },
            ..Opinion::default()
        };
        let rated = |stars, at| Opinion {
            rating: Said {
                value: Rating::of(stars),
                changed_ms: Some(at),
            },
            ..Opinion::default()
        };
        // Nobody but the named changed.
        assert!(cache
            .keep_opinions(&[(copy, favourite(true, 100)), (copy, rated(2, 100)), (keep, rated(4, 50))])?
            .is_empty());
        cache.merge_duplicates(&[(copy, keep)])?;
        let merged = favourite(true, 100).latest(rated(4, 50));
        assert_eq!(cache.track(keep).unwrap().opinion, merged);
        // The copy keeps its own, should its file be left after all.
        let of_copy = favourite(true, 100).latest(rated(2, 100));
        assert_eq!(cache.track(copy).unwrap().opinion, of_copy);

        // Said of the copy before the app knew: the song is told of too,
        // and nothing that was not said comes along.
        assert_eq!(cache.keep_opinions(&[(copy, favourite(false, 200))])?, [keep]);
        let taken_back = favourite(false, 200).latest(rated(4, 50));
        assert_eq!(cache.track(keep).unwrap().opinion, taken_back);
        assert_eq!(cache.track(other).unwrap().opinion, Opinion::default());

        cache.duplicates_left(&[copy]);
        assert!(cache.keep_opinions(&[(copy, rated(1, 300))])?.is_empty());
        assert_eq!(cache.track(keep).unwrap().opinion, taken_back);

        // What another device says holds against a word kept here from
        // before this clock was put right, and is kept as said by now.
        cache.keep_opinions(&[(other, rated(2, 9_000))])?;
        assert!(cache.settle_opinions(&[(other, rated(5, 1_000)), (999, rated(1, 1))], 1_000)?.is_empty());
        assert_eq!(cache.track(other).unwrap().opinion, rated(5, 1_000));
        cache.settle_opinions(&[(other, rated(3, 9_000))], 2_000)?;
        assert_eq!(cache.track(other).unwrap().opinion, rated(3, 2_000));
        assert!(cache.settle_opinions(&[(other, rated(4, 1_999))], 3_000)?.is_empty());

        drop(cache);
        let cache = Cache::open_at(&root.join("library.sqlite3"))?;
        assert_eq!(cache.track(keep).unwrap().opinion, taken_back);
        assert_eq!(cache.track(other).unwrap().opinion, rated(3, 2_000));
        assert_eq!(
            cache.track(copy).unwrap().opinion,
            favourite(false, 200).latest(rated(1, 300))
        );
        Ok(())
    }

    #[test]
    fn a_merged_copy_whose_file_comes_back_is_a_track_of_its_own_again() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let files = |names: &[&str]| -> Vec<DiscoveredTrack> {
            names
                .iter()
                .map(|name| file(root, name, 10 + name.len() as u64, None))
                .collect()
        };
        let both = ["keep.flac", "copy.mp3"];
        let scanned = scan(&mut cache, folder, root, files(&both));
        let id = |name: &str| {
            scanned.changed.iter().find(|track| track.path.ends_with(name)).unwrap().id
        };
        let (keep, copy) = (id("keep.flac"), id("copy.mp3"));
        let loved = Opinion {
            favourite: Opinion::default().favourite.changed(true, 100).unwrap(),
            rating: Opinion::default().rating.changed(Rating::of(5), 100).unwrap(),
        };
        cache.keep_opinions(&[(keep, loved)])?;
        cache.merge_duplicates(&[(copy, keep)])?;

        // Its file goes to the trash, and is taken back from there.
        scan(&mut cache, folder, root, files(&["keep.flac"]));
        assert!(!cache.track(copy).unwrap().present);
        scan(&mut cache, folder, root, files(&both));
        assert!(cache.track(copy).unwrap().present);

        // What is said and heard of it now is its own.
        let one_star = Opinion {
            rating: Opinion::default().rating.changed(Rating::of(1), 200).unwrap(),
            ..Opinion::default()
        };
        assert!(cache.keep_opinions(&[(copy, one_star)])?.is_empty());
        cache.record_listen(&Listen {
            track_id: copy,
            started: Moment {
                utc_ms: 300,
                offset_min: 0,
            },
            heard_ms: 30_000,
            counted: true,
            end: None,
        })?;
        assert_eq!(cache.track(keep).unwrap().opinion, loved);
        assert_eq!(cache.track(keep).unwrap().play_count, 0);
        assert_eq!(cache.track(copy).unwrap().opinion.rating, one_star.rating);
        assert_eq!(cache.track(copy).unwrap().play_count, 1);
        Ok(())
    }

    #[test]
    fn a_listen_is_kept_though_another_connection_writes_while_it_is_recorded() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let scanned = scan(&mut cache, folder, root, vec![file(root, "a.flac", 10, None)]);
        let id = scanned.changed[0].id;

        // A connection of its own, as the analysis has, in the middle of
        // a write that ends while the listen waits for its turn.
        let other = Connection::open(root.join("library.sqlite3"))?;
        other.execute_batch(
            "BEGIN IMMEDIATE; INSERT INTO settings (key, value) VALUES ('other', 'writing');",
        )?;
        let writer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            other.execute_batch("COMMIT")
        });
        cache.record_listen(&Listen {
            track_id: id,
            started: Moment {
                utc_ms: 1_000,
                offset_min: 0,
            },
            heard_ms: 30_000,
            counted: true,
            end: Some(ListenEnd::Finished),
        })?;
        writer.join().expect("the other connection wrote")?;

        assert_eq!(cache.track(id).unwrap().play_count, 1);
        assert_eq!(cache.listens_since(0)?.len(), 1);
        Ok(())
    }

    #[test]
    fn listens_of_another_device_count_once_and_only_as_far_as_they_say_more() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let names = ["keep.flac", "copy.mp3", "other.mp3"];
        let scanned = scan(
            &mut cache,
            folder,
            root,
            (0u64..).zip(names).map(|(at, name)| file(root, name, 10 + at, None)).collect(),
        );
        let id = |name: &str| {
            scanned.changed.iter().find(|track| track.path.ends_with(name)).unwrap().id
        };
        let (keep, copy, other) = (id(names[0]), id(names[1]), id(names[2]));
        // Plays from before there was a history, which stay.
        cache.connection.execute("UPDATE tracks SET play_count = 7 WHERE id = ?1", [other])?;
        drop(cache);
        let mut cache = Cache::open_at(&root.join("library.sqlite3"))?;
        cache.merge_duplicates(&[(copy, keep)])?;

        let heard = |track_id: i64, at: i64, heard_ms: u64, counted: bool, end| Listen {
            track_id,
            started: Moment {
                utc_ms: at,
                offset_min: 60,
            },
            heard_ms,
            counted,
            end,
        };
        let finished = Some(ListenEnd::Finished);
        cache.record_listen(&heard(keep, 1_000, 90, true, finished))?;
        cache.record_listen(&heard(other, 1_000, 20, false, Some(ListenEnd::Stopped)))?;
        let _ = cache.tracks_and_listened()?;

        // Shorter, or the same: nothing, though its zone or its end differ.
        let less = [
            heard(keep, 1_000, 89, true, Some(ListenEnd::Skipped)),
            heard(copy, 1_000, 90, true, None),
            Listen { started: Moment { utc_ms: 1_000, offset_min: 0 }, ..heard(keep, 1_000, 90, true, finished) },
        ];
        assert!(cache.merge_listens(&less)?.is_empty());
        // One that is new and does not count makes no more plays.
        assert!(cache.merge_listens(&[heard(other, 9_000, 3, false, Some(ListenEnd::Skipped))])?.is_empty());

        // Longer ones, new ones, one of a copy that went, and one twice.
        let more = [
            heard(other, 1_000, 80, true, None),
            heard(other, 5_000, 80, true, finished),
            heard(other, 5_000, 80, true, finished),
            heard(copy, 500, 90, true, finished),
        ];
        let mut changed = cache.merge_listens(&more)?;
        changed.sort_unstable();
        let mut expected = [keep, other];
        expected.sort_unstable();
        assert_eq!(changed, expected);
        assert!(cache.merge_listens(&more)?.is_empty());

        // All of it as a reading of the database tells it.
        let told = |cache: &mut Cache| -> CacheResult<_> {
            let of = |id: i64| {
                let track = cache.track(id).unwrap();
                (track.play_count, track.last_played_ms)
            };
            let tracks = [keep, copy, other].map(of);
            Ok((tracks, cache.listens_since(0)?, cache.tracks_and_listened()?.1.clone()))
        };
        let (tracks, listens, listened) = told(&mut cache)?;
        assert_eq!(tracks, [(2, Some(1_000)), (0, None), (9, Some(5_000))]);
        assert_eq!(
            listens,
            [
                heard(keep, 500, 90, true, finished),
                heard(keep, 1_000, 90, true, finished),
                // What only the shorter one said of it is not lost.
                heard(other, 1_000, 80, true, Some(ListenEnd::Stopped)),
                heard(other, 5_000, 80, true, finished),
                heard(other, 9_000, 3, false, Some(ListenEnd::Skipped)),
            ]
        );
        assert_eq!(listened, HashMap::from([(keep, (3_600_500, 2)), (other, (3_601_000, 2))]));
        drop(cache);
        let mut cache = Cache::open_at(&root.join("library.sqlite3"))?;
        assert_eq!(told(&mut cache)?, (tracks, listens, listened));
        Ok(())
    }

    #[test]
    fn a_merged_copy_whose_file_was_left_is_listened_to_as_itself_again() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let files = ["keep.flac", "copy.mp3"];
        let scanned = scan(
            &mut cache,
            folder,
            root,
            (0u64..).zip(files).map(|(at, name)| file(root, name, 10 + at, None)).collect(),
        );
        let id = |name: &str| {
            scanned.changed.iter().find(|track| track.path.ends_with(name)).unwrap().id
        };
        let (keep, copy) = (id(files[0]), id(files[1]));
        let heard = |track_id: i64, at: i64| Listen {
            track_id,
            started: Moment {
                utc_ms: at,
                offset_min: 0,
            },
            heard_ms: 30_000,
            counted: true,
            end: Some(ListenEnd::Finished),
        };
        let of = |cache: &Cache, track: i64| -> CacheResult<Vec<i64>> {
            let listens = cache.listens_since(0)?;
            let of = listens.iter().filter(|listen| listen.track_id == track);
            Ok(of.map(|listen| listen.started.utc_ms).collect())
        };
        cache.record_listen(&heard(copy, 1_000))?;
        cache.merge_duplicates(&[(copy, keep)])?;
        // Until its file is known to be left, the copy is taken for gone.
        cache.record_listen(&heard(copy, 2_000))?;
        assert_eq!(of(&cache, keep)?, [1_000, 2_000]);

        cache.duplicates_left(&[copy]);
        cache.record_listen(&heard(copy, 3_000))?;
        // What was given stays given; what is heard of it now is its own.
        assert_eq!(of(&cache, keep)?, [1_000, 2_000]);
        assert_eq!(of(&cache, copy)?, [3_000]);
        assert_eq!(cache.track(keep).unwrap().play_count, 2);
        assert_eq!(cache.track(copy).unwrap().play_count, 1);

        drop(cache);
        let cache = Cache::open_at(&directory.path().join("library.sqlite3"))?;
        assert_eq!(of(&cache, keep)?, [1_000, 2_000]);
        assert_eq!(of(&cache, copy)?, [3_000]);
        assert_eq!(cache.track(keep).unwrap().play_count, 2);
        assert_eq!(cache.track(copy).unwrap().play_count, 1);
        Ok(())
    }

    #[test]
    fn dismissed_duplicates_are_kept_as_sets_of_tracks_until_restored() -> CacheResult<()> {
        let (directory, mut cache, folder) = library()?;
        let root = directory.path();
        let scanned = scan(
            &mut cache,
            folder,
            root,
            (1u64..=4).map(|at| file(root, &format!("{at}.mp3"), at, None)).collect(),
        );
        let ids: Vec<i64> = scanned.changed.iter().map(|track| track.id).collect();
        assert!(!cache.dismissed_duplicates()?.covers(&ids[..2]));
        cache.dismiss_duplicates(&ids[..2])?;
        cache.dismiss_duplicates(&ids[1..])?;
        // One track, or tracks nobody knows, are no group.
        cache.dismiss_duplicates(&[ids[0]])?;
        cache.dismiss_duplicates(&[ids[0], 999])?;

        drop(cache);
        let mut cache = Cache::open_at(&directory.path().join("library.sqlite3"))?;
        let dismissed = cache.dismissed_duplicates()?;
        assert!(dismissed.covers(&ids[..2]));
        assert!(dismissed.covers(&ids[1..]));
        assert!(dismissed.covers(&ids[2..]));
        // Each set is its own: these four were never judged together.
        assert!(!dismissed.covers(&ids));
        assert!(!dismissed.covers(&[ids[0], ids[2]]));

        cache.restore_dismissed_duplicates()?;
        assert!(!cache.dismissed_duplicates()?.covers(&ids[..2]));
        Ok(())
    }
}
