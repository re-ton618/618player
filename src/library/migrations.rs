//! The library database's schema, as a list of steps. `PRAGMA user_version`
//! counts the steps a database has had; opening one runs the rest, each in
//! a transaction with its count, so a step that fails leaves the database
//! at the step before.
//!
//! A step is never changed once a build with it has shipped: what comes
//! after is another step.

use rusqlite::{Connection, Transaction};

type Migration = fn(&Transaction<'_>) -> rusqlite::Result<()>;

const MIGRATIONS: &[Migration] = &[
    baseline,
    library_model,
    play_counts,
    listening_history,
    track_identifiers,
    dismissed_duplicates,
    track_features,
    lyrics_lookups,
    several_values,
    track_loudness,
    opinions,
    smart_playlists,
    track_lyrics,
];

/// Brings `connection`'s schema up to this build's. A database a newer
/// build has stepped further is refused rather than guessed at.
pub(super) fn migrate(connection: &mut Connection) -> rusqlite::Result<()> {
    let version: u32 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let version = version as usize;
    if version > MIGRATIONS.len() {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "the library database is of schema {version}, newer than this build's {}",
            MIGRATIONS.len()
        )));
    }
    for (index, migration) in MIGRATIONS.iter().enumerate().skip(version) {
        let transaction = connection.transaction()?;
        migration(&transaction)?;
        transaction.pragma_update(None, "user_version", index as u32 + 1)?;
        transaction.commit()?;
    }
    Ok(())
}

/// The schema the builds before versioning made in place, whose
/// databases all say version 0. One of those has its tables already,
/// the oldest without the two columns added since; a new one has nothing.
fn baseline(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS tracks (
             id INTEGER PRIMARY KEY,
             path TEXT NOT NULL UNIQUE,
             relative_path TEXT NOT NULL,
             size INTEGER NOT NULL,
             modified_ns INTEGER NOT NULL,
             file_identity TEXT,
             present INTEGER NOT NULL DEFAULT 1,
             title TEXT NOT NULL,
             artist TEXT,
             album TEXT,
             year INTEGER,
             duration_ms INTEGER,
             track_number INTEGER,
             disc_number INTEGER,
             metadata_state INTEGER NOT NULL,
             metadata_error TEXT
         );

         CREATE TABLE IF NOT EXISTS playlists (
             id INTEGER PRIMARY KEY,
             name TEXT NOT NULL,
             created_at INTEGER NOT NULL DEFAULT (unixepoch()),
             updated_at INTEGER NOT NULL DEFAULT (unixepoch())
         );

         CREATE TABLE IF NOT EXISTS playlist_tracks (
             playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
             track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
             position INTEGER NOT NULL,
             PRIMARY KEY (playlist_id, position)
         );

         CREATE INDEX IF NOT EXISTS playlist_tracks_track_id
              ON playlist_tracks(track_id);",
    )?;
    for (column, definition) in [
        ("file_identity", "TEXT"),
        ("present", "INTEGER NOT NULL DEFAULT 1"),
    ] {
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('tracks') WHERE name = ?1)",
            [column],
            |row| row.get(0),
        )?;
        if !exists {
            transaction.execute_batch(&format!(
                "ALTER TABLE tracks ADD COLUMN {column} {definition}"
            ))?;
        }
    }
    Ok(())
}

/// The folders the library is made of, and what an audiophile's
/// library tells of a track. Tracks that were read before are read once
/// more for the new columns, keeping what they show until then.
fn library_model(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "CREATE TABLE folders (
             id INTEGER PRIMARY KEY,
             path TEXT NOT NULL UNIQUE
         );

         CREATE TABLE settings (
             key TEXT PRIMARY KEY,
             value TEXT NOT NULL
         );

         ALTER TABLE tracks ADD COLUMN folder_id INTEGER
             REFERENCES folders(id) ON DELETE SET NULL;
         ALTER TABLE tracks ADD COLUMN album_artist TEXT;
         ALTER TABLE tracks ADD COLUMN genre TEXT;
         ALTER TABLE tracks ADD COLUMN composer TEXT;
         ALTER TABLE tracks ADD COLUMN track_total INTEGER;
         ALTER TABLE tracks ADD COLUMN disc_total INTEGER;
         ALTER TABLE tracks ADD COLUMN compilation INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE tracks ADD COLUMN release_id TEXT;
         ALTER TABLE tracks ADD COLUMN sample_rate INTEGER;
         ALTER TABLE tracks ADD COLUMN bit_depth INTEGER;
         ALTER TABLE tracks ADD COLUMN channels INTEGER;
         ALTER TABLE tracks ADD COLUMN codec TEXT;
         ALTER TABLE tracks ADD COLUMN bitrate_kbps INTEGER;
         ALTER TABLE tracks ADD COLUMN track_gain_db REAL;
         ALTER TABLE tracks ADD COLUMN track_peak REAL;
         ALTER TABLE tracks ADD COLUMN album_gain_db REAL;
         ALTER TABLE tracks ADD COLUMN album_peak REAL;

         CREATE INDEX tracks_folder_id ON tracks(folder_id);

         UPDATE tracks SET metadata_state = 0 WHERE metadata_state IN (1, 3);",
    )
}

/// How many times each track was listened to.
fn play_counts(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction
        .execute_batch("ALTER TABLE tracks ADD COLUMN play_count INTEGER NOT NULL DEFAULT 0;")
}

/// Every listen, when it was and how much of it was heard
/// (`super::listens`). The track and the moment it started name one; its
/// end is NULL while it is under way, or when the app went without
/// saying.
fn listening_history(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "CREATE TABLE listens (
             id INTEGER PRIMARY KEY,
             track_id INTEGER NOT NULL,
             started_at INTEGER NOT NULL,
             utc_offset_min INTEGER NOT NULL,
             heard_ms INTEGER NOT NULL,
             counted INTEGER NOT NULL DEFAULT 0,
             ended INTEGER,
             UNIQUE (track_id, started_at)
         );

         CREATE INDEX listens_started_at ON listens(started_at);",
    )
}

/// What tells a recording whatever file it is in
/// (`super::identity`): its ISRC and its MusicBrainz recording id. Tracks
/// that were read before are read once more for them, as in [`library_model`]:
/// keeping what they show until then, the absent ones when they are back.
/// A track whose tags could not be read has none to give, and is left.
fn track_identifiers(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "ALTER TABLE tracks ADD COLUMN isrc TEXT;
         ALTER TABLE tracks ADD COLUMN recording_id TEXT;

         UPDATE tracks SET metadata_state = 0 WHERE metadata_state = 1;",
    )
}

/// The sets of tracks the user said are not duplicates of each
/// other (`super::duplicates`), named by the ids of their tracks, which a
/// track keeps through every rescan.
fn dismissed_duplicates(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "CREATE TABLE dismissed_duplicates (
             set_id INTEGER NOT NULL,
             track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
             PRIMARY KEY (set_id, track_id)
         ) WITHOUT ROWID;

         CREATE INDEX dismissed_duplicates_track_id
             ON dismissed_duplicates(track_id);",
    )
}

/// What each track sounds like, as the analysis told it
/// ([`crate::audio::analysis`]), in a table of its own: the tracks are
/// not touched. A row says which file it was told of (its size and when
/// it was written) and by which version of the analysis; a file that
/// changed, or an analysis that did, is told again. Values are kept as
/// they were measured, each beside how sure it is. A file that could not
/// be analysed has a row too, with why, so that it is not tried on every
/// launch.
fn track_features(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "CREATE TABLE track_features (
             track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
             size INTEGER NOT NULL,
             modified_ns INTEGER NOT NULL,
             version INTEGER NOT NULL,
             analysed_at INTEGER NOT NULL DEFAULT (unixepoch()),
             bpm REAL,
             bpm_confidence REAL,
             loudness_db REAL,
             loudness_range_db REAL,
             brightness_hz REAL,
             energy REAL,
             key INTEGER,
             key_clarity REAL,
             error TEXT
         );",
    )
}

/// What came of looking up the lyrics of tracks that have none
/// (`super::lrclib`): when it was asked and what, and the words where they
/// could not be put beside the song. A row without words says there were
/// none to find, so that it is not asked at every play.
fn lyrics_lookups(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "CREATE TABLE lyrics_lookups (
             track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
             asked_at INTEGER NOT NULL,
             query TEXT NOT NULL,
             instrumental INTEGER NOT NULL,
             words TEXT
         );",
    )
}

/// Every value of a tag that has several (`super::values`): the artists
/// and album artists of a track where its `artist` and `album_artist` do
/// not list them. The `artist` and the `genre` of a track list every
/// value from here on. Tracks that were read before are read once more
/// for them, as in [`track_identifiers`].
fn several_values(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "ALTER TABLE tracks ADD COLUMN artists TEXT;
         ALTER TABLE tracks ADD COLUMN album_artists TEXT;

         UPDATE tracks SET metadata_state = 0 WHERE metadata_state = 1;",
    )
}

/// How loud each song was measured to be ([`crate::audio::loudness`]), for
/// playing songs as loud as each other where their tags do not say how, in
/// a table of its own as the analysis has: the tags' gains stay the tags'.
/// The blocks are what an album's gain is made of. A file that could not be
/// measured has a row with why, and how many times it was tried.
fn track_loudness(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "CREATE TABLE track_loudness (
             track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
             size INTEGER NOT NULL,
             modified_ns INTEGER NOT NULL,
             version INTEGER NOT NULL,
             measured_at INTEGER NOT NULL DEFAULT (unixepoch()),
             loudness REAL,
             peak REAL,
             blocks BLOB,
             error TEXT,
             tries INTEGER NOT NULL DEFAULT 0
         );",
    )
}

/// What the user thinks of each track (`super::opinion`): whether
/// it is a favourite, and its stars, 1 to 5, NULL without any. Beside each
/// is when it last changed, taking it back included, in milliseconds since
/// 1970; NULL while it never did.
fn opinions(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "ALTER TABLE tracks ADD COLUMN favourite INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE tracks ADD COLUMN favourite_changed_ms INTEGER;
         ALTER TABLE tracks ADD COLUMN rating INTEGER;
         ALTER TABLE tracks ADD COLUMN rating_changed_ms INTEGER;",
    )
}

/// What a playlist that fills itself does so by (`super::smart`), as text;
/// NULL of one filled by hand. Such a one has no rows in `playlist_tracks`.
fn smart_playlists(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch("ALTER TABLE playlists ADD COLUMN smart TEXT;")
}

/// The words each track has of its own, for the Lyric Finder to search
/// (`super::lyric_index`), in a table of its own: as they are written in the
/// `.lrc` beside its file or in its tags, NULL when it has none. A row says
/// which file it was read of (its size and when it was written) and when the
/// `.lrc` was written, NULL without one; a track whose files are others by
/// now is read again. A file that could not be read has no row.
fn track_lyrics(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "CREATE TABLE track_lyrics (
             track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
             size INTEGER NOT NULL,
             modified_ns INTEGER NOT NULL,
             lrc_modified_ns INTEGER,
             words TEXT
         );",
    )
}

#[cfg(test)]
pub(super) mod tests {
    use rusqlite::Connection;
    use tempfile::tempdir;

    use super::*;

    /// What the last build before versioning ran on every open, word for
    /// word: the schema its databases have.
    pub(in crate::library) const UNVERSIONED_SCHEMA: &str = "
        CREATE TABLE IF NOT EXISTS tracks (
            id INTEGER PRIMARY KEY,
            path TEXT NOT NULL UNIQUE,
            relative_path TEXT NOT NULL,
            size INTEGER NOT NULL,
            modified_ns INTEGER NOT NULL,
            file_identity TEXT,
            present INTEGER NOT NULL DEFAULT 1,
            title TEXT NOT NULL,
            artist TEXT,
            album TEXT,
            year INTEGER,
            duration_ms INTEGER,
            track_number INTEGER,
            disc_number INTEGER,
            metadata_state INTEGER NOT NULL,
            metadata_error TEXT
        );

        CREATE TABLE IF NOT EXISTS playlists (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            created_at INTEGER NOT NULL DEFAULT (unixepoch()),
            updated_at INTEGER NOT NULL DEFAULT (unixepoch())
        );

        CREATE TABLE IF NOT EXISTS playlist_tracks (
            playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
            track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            PRIMARY KEY (playlist_id, position)
        );

        CREATE INDEX IF NOT EXISTS playlist_tracks_track_id
             ON playlist_tracks(track_id);";

    /// Brings a new database to the schema of the last build before the
    /// identifiers: every step before theirs, whichever those are.
    pub(in crate::library) fn before_identifiers(connection: &mut Connection) {
        before(connection, track_identifiers);
    }

    /// Runs on a new database every step before `step`.
    fn before(connection: &mut Connection, step: Migration) {
        let step = MIGRATIONS
            .iter()
            .position(|other| std::ptr::fn_addr_eq(*other, step))
            .unwrap();
        for migration in &MIGRATIONS[..step] {
            let transaction = connection.transaction().unwrap();
            migration(&transaction).unwrap();
            transaction.commit().unwrap();
        }
        connection
            .pragma_update(None, "user_version", step as u32)
            .unwrap();
    }

    fn version(connection: &Connection) -> usize {
        connection
            .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
            .unwrap() as usize
    }

    fn columns(connection: &Connection, table: &str) -> Vec<String> {
        connection
            .prepare("SELECT name FROM pragma_table_info(?1)")
            .unwrap()
            .query_map([table], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn a_database_of_the_unversioned_build_upgrades_in_place_keeping_its_ids() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("library.sqlite3");
        {
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch("PRAGMA foreign_keys = ON;")
                .unwrap();
            connection.execute_batch(UNVERSIONED_SCHEMA).unwrap();
            connection
                .execute_batch(
                    "INSERT INTO tracks (id, path, relative_path, size, modified_ns, title,
                                         artist, album, year, duration_ms, track_number,
                                         disc_number, metadata_state, present)
                     VALUES (7, '/music/a.flac', 'a.flac', 10, 20, 'A', 'Artist', 'Album',
                             1999, 1000, 1, 1, 1, 1),
                            (42, '/music/b.wma', 'b.wma', 11, 21, 'B', NULL, NULL,
                             NULL, NULL, NULL, NULL, 2, 1),
                            (99, '/music/gone.flac', 'gone.flac', 12, 22, 'Gone', NULL, NULL,
                             NULL, NULL, NULL, NULL, 3, 0);
                     INSERT INTO playlists (id, name) VALUES (1, 'Kept');
                     INSERT INTO playlist_tracks (playlist_id, track_id, position)
                     VALUES (1, 42, 0), (1, 7, 1), (1, 99, 2);",
                )
                .unwrap();
            assert_eq!(version(&connection), 0);
        }

        let mut connection = Connection::open(&path).unwrap();
        migrate(&mut connection).unwrap();

        assert_eq!(version(&connection), MIGRATIONS.len());
        let tracks: Vec<(i64, String, Option<String>, i64, bool)> = connection
            .prepare("SELECT id, title, artist, metadata_state, present FROM tracks ORDER BY id")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        // Every id and what it showed is kept. Read tracks are due to be
        // read again for the new columns; a WMA's file-name title is not.
        assert_eq!(
            tracks,
            [
                (7, "A".to_owned(), Some("Artist".to_owned()), 0, true),
                (42, "B".to_owned(), None, 2, true),
                (99, "Gone".to_owned(), None, 0, false),
            ]
        );
        let playlist: Vec<i64> = connection
            .prepare("SELECT track_id FROM playlist_tracks ORDER BY position")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(playlist, [42, 7, 99]);
        let track_columns = columns(&connection, "tracks");
        for column in [
            "folder_id",
            "album_artist",
            "genre",
            "composer",
            "track_total",
            "disc_total",
            "compilation",
            "release_id",
            "sample_rate",
            "bit_depth",
            "channels",
            "codec",
            "bitrate_kbps",
            "track_gain_db",
            "track_peak",
            "album_gain_db",
            "album_peak",
        ] {
            assert!(track_columns.iter().any(|name| name == column), "{column}");
        }
        assert_eq!(columns(&connection, "folders"), ["id", "path"]);

        // Opened again, nothing is left to run and nothing changes.
        migrate(&mut connection).unwrap();
        assert_eq!(version(&connection), MIGRATIONS.len());
        assert_eq!(
            connection
                .query_row("SELECT COUNT(*) FROM tracks", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            3
        );
    }

    #[test]
    fn a_library_read_before_identifiers_is_due_to_be_read_once_more() {
        let mut connection = Connection::open_in_memory().unwrap();
        before_identifiers(&mut connection);
        assert!(!columns(&connection, "tracks").contains(&"isrc".to_owned()));
        connection
            .execute_batch(
                "INSERT INTO tracks (id, path, relative_path, size, modified_ns, title, artist,
                                     duration_ms, metadata_state, metadata_error, present,
                                     play_count)
                 VALUES (1, '/music/read.flac', 'read.flac', 1, 1, 'Read', 'Artist', 1000,
                         1, NULL, 1, 7),
                        (2, '/music/new.flac', 'new.flac', 1, 1, 'new', NULL, NULL,
                         0, NULL, 1, 0),
                        (3, '/music/old.wma', 'old.wma', 1, 1, 'old', NULL, NULL,
                         2, NULL, 1, 0),
                        (4, '/music/broken.flac', 'broken.flac', 1, 1, 'broken', NULL, NULL,
                         3, 'not audio', 1, 0),
                        (5, '/music/gone.flac', 'gone.flac', 1, 1, 'Gone', 'Artist', 1000,
                         1, NULL, 0, 2);",
            )
            .unwrap();

        migrate(&mut connection).unwrap();

        assert_eq!(version(&connection), MIGRATIONS.len());
        type Row = (i64, String, Option<String>, i64, i64, Option<String>, Option<String>);
        let tracks: Vec<Row> = connection
            .prepare(
                "SELECT id, title, artist, metadata_state, play_count, isrc, recording_id
                 FROM tracks ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        // The read tracks are due again, showing what they showed; a file
        // with no tags to read, or none that could be, is left as it is.
        let artist = || Some("Artist".to_owned());
        assert_eq!(
            tracks,
            [
                (1, "Read".to_owned(), artist(), 0, 7, None, None),
                (2, "new".to_owned(), None, 0, 0, None, None),
                (3, "old".to_owned(), None, 2, 0, None, None),
                (4, "broken".to_owned(), None, 3, 0, None, None),
                (5, "Gone".to_owned(), artist(), 0, 2, None, None),
            ]
        );
        let error: Option<String> = connection
            .query_row("SELECT metadata_error FROM tracks WHERE id = 4", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(error.as_deref(), Some("not audio"));
    }

    #[test]
    fn a_library_read_before_several_values_is_due_to_be_read_once_more() {
        let mut connection = Connection::open_in_memory().unwrap();
        let step = MIGRATIONS
            .iter()
            .position(|step| std::ptr::fn_addr_eq(*step, several_values as Migration))
            .unwrap();
        for migration in &MIGRATIONS[..step] {
            let transaction = connection.transaction().unwrap();
            migration(&transaction).unwrap();
            transaction.commit().unwrap();
        }
        connection
            .execute_batch(
                "INSERT INTO tracks (id, path, relative_path, size, modified_ns, title, artist,
                                     metadata_state)
                 VALUES (1, '/music/read.flac', 'read.flac', 1, 1, 'Read', 'Artist', 1),
                        (2, '/music/old.wma', 'old.wma', 1, 1, 'old', NULL, 2),
                        (3, '/music/broken.flac', 'broken.flac', 1, 1, 'broken', NULL, 3);",
            )
            .unwrap();
        let transaction = connection.transaction().unwrap();
        several_values(&transaction).unwrap();
        transaction.commit().unwrap();

        type Row = (Option<String>, Option<String>, Option<String>, i64);
        let tracks: Vec<Row> = connection
            .prepare("SELECT artist, artists, album_artists, metadata_state FROM tracks ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            tracks,
            [
                (Some("Artist".to_owned()), None, None, 0),
                (None, None, None, 2),
                (None, None, None, 3),
            ]
        );
    }

    #[test]
    fn the_oldest_unversioned_database_gains_its_two_missing_columns() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE tracks (
                     id INTEGER PRIMARY KEY,
                     path TEXT NOT NULL UNIQUE,
                     relative_path TEXT NOT NULL,
                     size INTEGER NOT NULL,
                     modified_ns INTEGER NOT NULL,
                     title TEXT NOT NULL,
                     artist TEXT,
                     album TEXT,
                     year INTEGER,
                     duration_ms INTEGER,
                     track_number INTEGER,
                     disc_number INTEGER,
                     metadata_state INTEGER NOT NULL,
                     metadata_error TEXT
                 );
                 INSERT INTO tracks (id, path, relative_path, size, modified_ns, title,
                                     metadata_state)
                 VALUES (5, '/music/a.flac', 'a.flac', 1, 2, 'A', 1);",
            )
            .unwrap();

        migrate(&mut connection).unwrap();

        let (identity, present): (Option<String>, bool) = connection
            .query_row(
                "SELECT file_identity, present FROM tracks WHERE id = 5",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((identity, present), (None, true));
    }

    #[test]
    fn a_new_database_gets_every_step_and_a_newer_one_is_refused() {
        let mut connection = Connection::open_in_memory().unwrap();
        migrate(&mut connection).unwrap();
        assert_eq!(version(&connection), MIGRATIONS.len());
        assert!(columns(&connection, "tracks").contains(&"album_artist".to_owned()));
        assert_eq!(
            columns(&connection, "listens"),
            [
                "id",
                "track_id",
                "started_at",
                "utc_offset_min",
                "heard_ms",
                "counted",
                "ended"
            ]
        );

        connection
            .pragma_update(None, "user_version", MIGRATIONS.len() as u32 + 1)
            .unwrap();
        assert!(migrate(&mut connection).is_err());
    }

    #[test]
    fn a_database_of_the_build_before_the_analysis_gains_its_table_and_loses_nothing() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        // As that build left it, with a track and a listen.
        before(&mut connection, track_features);
        connection
            .execute_batch(
                "INSERT INTO tracks (id, path, relative_path, size, modified_ns, title,
                                     metadata_state, play_count)
                 VALUES (7, '/music/a.flac', 'a.flac', 10, 20, 'A', 1, 3);
                 INSERT INTO listens (track_id, started_at, utc_offset_min, heard_ms, counted)
                 VALUES (7, 1000, 60, 5000, 1);",
            )
            .unwrap();
        let tracks_before = columns(&connection, "tracks");

        // That step alone: a later one may add to the tracks.
        let transaction = connection.transaction().unwrap();
        track_features(&transaction).unwrap();
        transaction.commit().unwrap();
        let steps = version(&connection) as u32 + 1;
        connection.pragma_update(None, "user_version", steps).unwrap();
        // The step adds its table and changes no other.
        assert_eq!(columns(&connection, "tracks"), tracks_before);
        migrate(&mut connection).unwrap();
        assert_eq!(version(&connection), MIGRATIONS.len());
        assert_eq!(
            columns(&connection, "track_features"),
            [
                "track_id",
                "size",
                "modified_ns",
                "version",
                "analysed_at",
                "bpm",
                "bpm_confidence",
                "loudness_db",
                "loudness_range_db",
                "brightness_hz",
                "energy",
                "key",
                "key_clarity",
                "error"
            ]
        );
        let kept: (String, u32, i64) = connection
            .query_row(
                "SELECT title, play_count, (SELECT COUNT(*) FROM listens) FROM tracks WHERE id = 7",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(kept, ("A".to_owned(), 3, 1));

        // One row a track, gone with its track; nothing analysed yet.
        let rows = |connection: &Connection| -> i64 {
            connection
                .query_row("SELECT COUNT(*) FROM track_features", [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(rows(&connection), 0);
        let insert = "INSERT INTO track_features (track_id, size, modified_ns, version, bpm)
                      VALUES (?1, 10, 20, 1, 120.0)";
        connection.execute(insert, [7]).unwrap();
        assert!(connection.execute(insert, [7]).is_err());
        assert!(connection.execute(insert, [8]).is_err());
        connection.execute("DELETE FROM tracks WHERE id = 7", []).unwrap();
        assert_eq!(rows(&connection), 0);

        // The steps after it run, and then nothing is left to.
        migrate(&mut connection).unwrap();
        migrate(&mut connection).unwrap();
        assert_eq!(version(&connection), MIGRATIONS.len());
    }

    #[test]
    fn the_playlists_of_a_build_before_smart_ones_are_filled_by_hand() {
        let mut connection = Connection::open_in_memory().unwrap();
        before(&mut connection, smart_playlists);
        connection.execute("INSERT INTO playlists (id, name) VALUES (3, 'Mix')", []).unwrap();
        migrate(&mut connection).unwrap();
        let playlist: (String, Option<String>) = connection
            .query_row("SELECT name, smart FROM playlists WHERE id = 3", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(playlist, ("Mix".to_owned(), None));
    }

    #[test]
    fn the_tracks_of_a_build_before_opinions_have_none_and_are_not_read_again() {
        let mut connection = Connection::open_in_memory().unwrap();
        before(&mut connection, opinions);
        connection
            .execute_batch(
                "INSERT INTO tracks (id, path, relative_path, size, modified_ns, title,
                                     metadata_state, play_count)
                 VALUES (7, '/music/a.flac', 'a.flac', 10, 20, 'A', 1, 3);",
            )
            .unwrap();

        migrate(&mut connection).unwrap();

        type Row = (i64, u32, bool, Option<i64>, Option<i64>, Option<i64>);
        let track: Row = connection
            .query_row(
                "SELECT metadata_state, play_count, favourite, favourite_changed_ms, rating,
                        rating_changed_ms
                 FROM tracks WHERE id = 7",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(track, (1, 3, false, None, None, None));
    }

    #[test]
    fn a_database_of_the_build_before_the_loudness_gains_its_table_and_keeps_its_tags_gains() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        // The steps before it, and it alone: what a later one does to the
        // tracks is not its doing.
        let run = |connection: &mut Connection, step: Migration| {
            let transaction = connection.transaction().unwrap();
            step(&transaction).unwrap();
            transaction.commit().unwrap();
        };
        let loudness = track_loudness as Migration;
        for step in MIGRATIONS.iter().take_while(|step| !std::ptr::fn_addr_eq(**step, loudness)) {
            run(&mut connection, *step);
        }
        connection
            .execute_batch(
                "INSERT INTO tracks (id, path, relative_path, size, modified_ns, title,
                                     metadata_state, track_gain_db)
                 VALUES (7, '/music/a.flac', 'a.flac', 10, 20, 'A', 1, -7.5);
                 INSERT INTO track_features (track_id, size, modified_ns, version, energy)
                 VALUES (7, 10, 20, 1, 0.5);",
            )
            .unwrap();

        run(&mut connection, loudness);

        // What was analysed is not analysed again for it.
        let kept: (f64, i64, i64) = connection
            .query_row(
                "SELECT track_gain_db, metadata_state,
                        (SELECT COUNT(*) FROM track_features WHERE version = 1)
                 FROM tracks WHERE id = 7",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(kept, (-7.5, 1, 1));
        // A row goes with its track.
        let insert = "INSERT INTO track_loudness (track_id, size, modified_ns, version)
                      VALUES (?1, 10, 20, 1)";
        connection.execute(insert, [7]).unwrap();
        assert!(connection.execute(insert, [8]).is_err());
        connection.execute("DELETE FROM tracks WHERE id = 7", []).unwrap();
        let rows: i64 = connection
            .query_row("SELECT COUNT(*) FROM track_loudness", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }
}
