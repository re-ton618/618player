//! What the analysis told of each track, kept in the library database in
//! a table of its own ([`super::migrations`], step 5), and what goes with
//! it there: whether the user paused the analysis, and the mixes made
//! for the day.
//!
//! A row is of one file as it was (its size and when it was written) and
//! of one version of the analysis. A track whose row is of neither any
//! more is due again; so is one with no row. A file that could not be
//! analysed has a row saying why, and is left alone until it changes or
//! for a day ([`FAILED_FOR`]): what failed may have been a drive that was
//! away or a file another program held.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::NaiveDate;
use rusqlite::{params, Connection, OptionalExtension};

use super::cache::{read_path, CacheResult};
use super::mixes::{Mix, Rule};
use crate::audio::analysis::{Features, Key};

/// The setting that says the user paused the analysis.
const PAUSED: &str = "analysis_paused";
/// The setting that holds the mixes of the day they were last made on.
const MIXES: &str = "mixes";

/// A track to analyse: its file, and what tells it apart as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Job {
    pub(super) track_id: i64,
    pub(super) path: PathBuf,
    pub(super) size: u64,
    pub(super) modified_ns: i64,
}

/// How long, in seconds, a file the analysis failed on is left alone
/// before it is tried again.
pub(super) const FAILED_FOR: i64 = 24 * 60 * 60;

/// What makes a track that is there due: no row is of its file as it is
/// and of this version of the analysis (`?1`), or the row says why the
/// file could not be analysed and is from before `?2`. A macro, so that
/// the queries it is part of are constants.
macro_rules! due {
    () => {
        "told.track_id IS NULL
         OR told.version <> ?1
         OR told.size <> tracks.size
         OR told.modified_ns <> tracks.modified_ns
         OR (told.error IS NOT NULL AND told.analysed_at <= ?2)"
    };
}

const DUE_JOBS: &str = concat!(
    "SELECT tracks.id, tracks.path, tracks.size, tracks.modified_ns
     FROM tracks
     LEFT JOIN track_features AS told ON told.track_id = tracks.id
     WHERE tracks.present AND (",
    due!(),
    ")
     ORDER BY tracks.play_count DESC, tracks.id LIMIT ?3"
);

const COUNTS: &str = concat!(
    "SELECT COUNT(*), COUNT(CASE WHEN ",
    due!(),
    " THEN 1 END)
     FROM tracks
     LEFT JOIN track_features AS told ON told.track_id = tracks.id
     WHERE tracks.present"
);

/// How many tracks are there, and how many of them are due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Counts {
    pub(super) present: usize,
    pub(super) due: usize,
}

/// The time now, in seconds since the Unix epoch, as the database's
/// `unixepoch()` tells it.
pub(super) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs().cast_signed())
}

/// When a failure from before is old enough to be tried again, `now`
/// being in seconds since the Unix epoch.
fn failed_before(now: i64) -> i64 {
    now.saturating_sub(FAILED_FOR)
}

/// The next `most` tracks due for `version` of the analysis at `now`
/// (seconds since the Unix epoch): the ones listened to most first, so
/// that the mixes of what the user plays come first.
pub(super) fn due(
    connection: &Connection,
    version: u32,
    now: i64,
    most: usize,
) -> CacheResult<Vec<Job>> {
    let mut statement = connection.prepare(DUE_JOBS)?;
    let jobs = statement
        .query_map(params![version, failed_before(now), most as i64], |row| {
            Ok(Job {
                track_id: row.get(0)?,
                path: read_path(row, 1)?,
                size: row.get::<_, i64>(2)?.cast_unsigned(),
                modified_ns: row.get(3)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(jobs)
}

/// How many tracks are there, and how many of them are due for `version`
/// of the analysis at `now`.
pub(super) fn counts(connection: &Connection, version: u32, now: i64) -> CacheResult<Counts> {
    let (present, due): (i64, i64) = connection
        .prepare(COUNTS)?
        .query_row(params![version, failed_before(now)], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
    Ok(Counts {
        present: present as usize,
        due: due as usize,
    })
}

/// Why nothing is kept of a file whose values are not all numbers: its
/// row would say the file is analysed, and [`all`] tells nothing of a
/// row without an energy.
const NOT_FINITE: &str = "what it told is no number";

/// Keeps what the analysis told of `job`'s file, or why it told nothing,
/// in place of what was kept of the track before: the row is a new one,
/// and its `analysed_at` is now. A track that went from the database
/// meanwhile is let go.
pub(super) fn store(
    connection: &Connection,
    job: &Job,
    version: u32,
    told: &Result<Features, String>,
) -> CacheResult<()> {
    let told: Result<&Features, &str> = match told {
        Ok(features) if features.finite() => Ok(features),
        Ok(_) => Err(NOT_FINITE),
        Err(why) => Err(why),
    };
    let features = told.ok();
    let value = |of: fn(&Features) -> f32| features.map(|features| f64::from(of(features)));
    connection.execute(
        "INSERT OR REPLACE INTO track_features
             (track_id, size, modified_ns, version, bpm, bpm_confidence, loudness_db,
              loudness_range_db, brightness_hz, energy, key, key_clarity, error)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13
         WHERE EXISTS (SELECT 1 FROM tracks WHERE id = ?1)",
        params![
            job.track_id,
            job.size.cast_signed(),
            job.modified_ns,
            version,
            value(|features| features.bpm),
            value(|features| features.bpm_confidence),
            value(|features| features.loudness_db),
            value(|features| features.loudness_range_db),
            value(|features| features.brightness_hz),
            value(|features| features.energy),
            features.and_then(|features| features.key).map(Key::code),
            value(|features| features.key_clarity),
            told.err(),
        ],
    )?;
    Ok(())
}

/// What `version` of the analysis told of every track that is there,
/// where it is of the file as it is now.
pub(super) fn all(connection: &Connection, version: u32) -> CacheResult<HashMap<i64, Features>> {
    let mut statement = connection.prepare(
        "SELECT told.track_id, told.bpm, told.bpm_confidence, told.loudness_db,
                told.loudness_range_db, told.brightness_hz, told.energy, told.key,
                told.key_clarity
         FROM track_features AS told
         JOIN tracks ON tracks.id = told.track_id
         WHERE tracks.present AND told.error IS NULL AND told.version = ?1
           AND told.size = tracks.size AND told.modified_ns = tracks.modified_ns
           AND told.energy IS NOT NULL",
    )?;
    let value = |row: &rusqlite::Row<'_>, index: usize| -> rusqlite::Result<f32> {
        Ok(row.get::<_, Option<f64>>(index)?.unwrap_or_default() as f32)
    };
    let features = statement
        .query_map([version], |row| {
            Ok((
                row.get(0)?,
                Features {
                    bpm: value(row, 1)?,
                    bpm_confidence: value(row, 2)?,
                    loudness_db: value(row, 3)?,
                    loudness_range_db: value(row, 4)?,
                    brightness_hz: value(row, 5)?,
                    energy: value(row, 6)?,
                    key: row.get::<_, Option<u8>>(7)?.and_then(Key::from_code),
                    key_clarity: value(row, 8)?,
                },
            ))
        })?
        .collect::<Result<_, _>>()?;
    Ok(features)
}

/// Whether the user paused the analysis.
pub(super) fn paused(connection: &Connection) -> CacheResult<bool> {
    Ok(setting(connection, PAUSED)?.is_some_and(|value| value == "1"))
}

pub(super) fn set_paused(connection: &Connection, paused: bool) -> CacheResult<()> {
    set(connection, PAUSED, if paused { "1" } else { "0" })
}

/// The mixes that were made for `day`, if the last made were for it:
/// what is on show stays through the day, and through a restart.
pub(super) fn kept_mixes(connection: &Connection, day: NaiveDate) -> CacheResult<Vec<Mix>> {
    let Some(kept) = setting(connection, MIXES)? else {
        return Ok(Vec::new());
    };
    let mut lines = kept.lines();
    if lines.next() != Some(day.to_string().as_str()) {
        return Ok(Vec::new());
    }
    Ok(lines
        .filter_map(|line| {
            let (rule, tracks) = line.split_once('\t')?;
            let tracks = tracks
                .split(',')
                .map(|id| id.parse().ok())
                .collect::<Option<Vec<i64>>>()?;
            Some(Mix {
                rule: Rule::from_slug(&unescaped(rule))?,
                tracks,
                cover: Vec::new(),
            })
        })
        .collect())
}

/// Keeps `mixes` as the ones made for `day`.
pub(super) fn keep_mixes(connection: &Connection, day: NaiveDate, mixes: &[Mix]) -> CacheResult<()> {
    let mut kept = day.to_string();
    for mix in mixes {
        let tracks: Vec<String> = mix.tracks.iter().map(i64::to_string).collect();
        kept.push('\n');
        escape(&mut kept, &mix.rule.slug());
        kept.push('\t');
        kept.push_str(&tracks.join(","));
    }
    set(connection, MIXES, &kept)
}

/// Adds `slug` to `kept` with the tab and the new line the kept mixes
/// are told apart by written as `\t` and `\n`, and a backslash as two: a
/// genre is spelled as its tags spell it, and may have any of them.
fn escape(kept: &mut String, slug: &str) {
    for character in slug.chars() {
        match character {
            '\\' => kept.push_str("\\\\"),
            '\t' => kept.push_str("\\t"),
            '\n' => kept.push_str("\\n"),
            other => kept.push(other),
        }
    }
}

/// The slug that was kept as `kept` ([`escape`]). A backslash before
/// anything else is itself, as it was kept before slugs were escaped.
fn unescaped(kept: &str) -> String {
    let mut slug = String::with_capacity(kept.len());
    let mut characters = kept.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            slug.push(character);
            continue;
        }
        match characters.next() {
            Some('t') => slug.push('\t'),
            Some('n') => slug.push('\n'),
            Some('\\') | None => slug.push('\\'),
            Some(other) => slug.extend(['\\', other]),
        }
    }
    slug
}

fn setting(connection: &Connection, key: &str) -> CacheResult<Option<String>> {
    Ok(connection
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()?)
}

fn set(connection: &Connection, key: &str, value: &str) -> CacheResult<()> {
    connection.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use std::path::Path;

    use tempfile::{tempdir, TempDir};

    use super::super::cache::Cache;
    use super::super::scanner::DiscoveredTrack;
    use super::*;

    /// A library of one folder with the files `names`, each as large as
    /// its place among them (from 1) times ten.
    pub(in crate::library) fn library(names: &[&str]) -> CacheResult<(TempDir, Cache, i64)> {
        let directory = tempdir()?;
        let mut cache = Cache::open_at(&directory.path().join("library.sqlite3"))?;
        let folder = cache.add_folder(directory.path())?.expect("a new folder");
        let files = names
            .iter()
            .enumerate()
            .map(|(place, name)| file(directory.path(), name, (place as u64 + 1) * 10))
            .collect();
        cache.reconcile(folder, &[directory.path().to_path_buf()], files)?;
        Ok((directory, cache, folder))
    }

    pub(in crate::library) fn file(root: &Path, name: &str, size: u64) -> DiscoveredTrack {
        DiscoveredTrack {
            path: root.join(name),
            relative_path: PathBuf::from(name),
            size,
            modified_ns: size as i64 * 2,
            file_identity: None,
        }
    }

    fn counted(present: usize, due: usize) -> Counts {
        Counts { present, due }
    }

    pub(in crate::library) fn told(bpm: f32) -> Features {
        Features {
            bpm,
            bpm_confidence: 0.75,
            loudness_db: -14.5,
            loudness_range_db: 6.25,
            brightness_hz: 1800.0,
            energy: 0.5,
            key: Some(Key::new(9, true)),
            key_clarity: 0.25,
        }
    }

    #[test]
    fn what_is_told_of_a_track_is_kept_and_the_track_is_due_no_more() -> CacheResult<()> {
        let (_directory, cache, _) = library(&["a.flac", "b.flac"])?;
        let connection = cache.connection();
        let jobs = due(connection, 1, now(), 10)?;
        assert_eq!(jobs.len(), 2);
        assert_eq!(counts(connection, 1, now())?, counted(2, 2));
        assert!(all(connection, 1)?.is_empty());

        store(connection, &jobs[0], 1, &Ok(told(120.0)))?;

        assert_eq!(due(connection, 1, now(), 10)?, jobs[1..]);
        assert_eq!(counts(connection, 1, now())?, counted(2, 1));
        assert_eq!(
            all(connection, 1)?,
            HashMap::from([(jobs[0].track_id, told(120.0))])
        );
        // No more than asked for.
        assert_eq!(due(connection, 1, now(), 0)?, []);
        Ok(())
    }

    #[test]
    fn a_file_that_could_not_be_analysed_is_left_alone_and_tells_nothing() -> CacheResult<()> {
        let (_directory, cache, _) = library(&["a.flac"])?;
        let connection = cache.connection();
        let jobs = due(connection, 1, now(), 10)?;

        store(connection, &jobs[0], 1, &Err("no audio".to_owned()))?;

        assert_eq!(due(connection, 1, now(), 10)?, []);
        assert_eq!(counts(connection, 1, now())?, counted(1, 0));
        assert!(all(connection, 1)?.is_empty());
        let error: String =
            connection.query_row("SELECT error FROM track_features", [], |row| row.get(0))?;
        assert_eq!(error, "no audio");
        Ok(())
    }

    #[test]
    fn values_that_are_no_numbers_are_kept_as_a_failure_not_as_a_track_with_none(
    ) -> CacheResult<()> {
        let (_directory, cache, _) = library(&["a.flac"])?;
        let connection = cache.connection();
        let jobs = due(connection, 1, now(), 10)?;
        let broken = Features {
            energy: f32::NAN,
            ..told(120.0)
        };

        store(connection, &jobs[0], 1, &Ok(broken))?;

        assert!(all(connection, 1)?.is_empty());
        let (error, bpm): (Option<String>, Option<f64>) =
            connection.query_row("SELECT error, bpm FROM track_features", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
        assert_eq!(error.as_deref(), Some(NOT_FINITE));
        assert_eq!(bpm, None);
        // As any failure, it is tried again a day on.
        assert_eq!(due(connection, 1, now() + FAILED_FOR + 60, 10)?, jobs);
        Ok(())
    }

    #[test]
    fn a_failure_is_tried_again_once_it_is_a_day_old_and_a_success_never() -> CacheResult<()> {
        let (_directory, cache, _) = library(&["a.flac", "b.flac"])?;
        let connection = cache.connection();
        let jobs = due(connection, 1, now(), 10)?;
        store(connection, &jobs[0], 1, &Err("drive away".to_owned()))?;
        store(connection, &jobs[1], 1, &Ok(told(120.0)))?;

        // Younger than the limit: waited out, and counted as analysed.
        let young = now() + FAILED_FOR - 60;
        assert_eq!(due(connection, 1, young, 10)?, []);
        assert_eq!(counts(connection, 1, young)?, counted(2, 0));

        // Older: due again, the success of any age still not.
        let old = now() + FAILED_FOR + 60;
        assert_eq!(due(connection, 1, old, 10)?, jobs[..1]);
        assert_eq!(counts(connection, 1, old)?, counted(2, 1));
        assert_eq!(due(connection, 1, i64::MAX, 10)?, jobs[..1]);

        store(connection, &jobs[0], 1, &Ok(told(90.0)))?;
        assert_eq!(due(connection, 1, i64::MAX, 10)?, []);
        assert_eq!(counts(connection, 1, i64::MAX)?, counted(2, 0));
        assert_eq!(all(connection, 1)?[&jobs[0].track_id].bpm, 90.0);
        Ok(())
    }

    #[test]
    fn a_file_that_keeps_failing_is_tried_once_a_day() -> CacheResult<()> {
        let (_directory, cache, _) = library(&["a.flac"])?;
        let connection = cache.connection();
        let jobs = due(connection, 1, now(), 10)?;
        store(connection, &jobs[0], 1, &Err("held".to_owned()))?;
        // A day on it is tried, and fails again: the new failure is of
        // now, and waits its own day.
        connection.execute(
            "UPDATE track_features SET analysed_at = analysed_at - ?1",
            [FAILED_FOR + 60],
        )?;
        assert_eq!(due(connection, 1, now(), 10)?, jobs);
        store(connection, &jobs[0], 1, &Err("held".to_owned()))?;
        assert_eq!(due(connection, 1, now(), 10)?, []);
        assert_eq!(counts(connection, 1, now())?, counted(1, 0));
        Ok(())
    }

    #[test]
    fn a_changed_file_and_another_version_of_the_analysis_make_a_track_due_again(
    ) -> CacheResult<()> {
        let (directory, mut cache, folder) = library(&["a.flac", "b.flac"])?;
        for job in due(cache.connection(), 1, now(), 10)? {
            store(cache.connection(), &job, 1, &Ok(told(120.0)))?;
        }
        assert_eq!(due(cache.connection(), 1, now(), 10)?, []);

        // Another analysis: everything again, and nothing of the old one.
        assert_eq!(due(cache.connection(), 2, now(), 10)?.len(), 2);
        assert!(all(cache.connection(), 2)?.is_empty());

        // The first file is written again; the second is as it was.
        let root = directory.path();
        let files = vec![file(root, "a.flac", 11), file(root, "b.flac", 20)];
        cache.reconcile(folder, &[root.to_path_buf()], files)?;
        let again = due(cache.connection(), 1, now(), 10)?;
        assert_eq!(again.len(), 1);
        assert_eq!((again[0].size, again[0].modified_ns), (11, 22));
        // What was told of the file as it was is not told of it now.
        assert_eq!(all(cache.connection(), 1)?.len(), 1);

        store(cache.connection(), &again[0], 1, &Ok(told(90.0)))?;
        assert_eq!(all(cache.connection(), 1)?[&again[0].track_id].bpm, 90.0);
        let rows: i64 =
            cache
                .connection()
                .query_row("SELECT COUNT(*) FROM track_features", [], |row| row.get(0))?;
        assert_eq!(rows, 2);
        Ok(())
    }

    #[test]
    fn a_file_that_is_gone_is_not_due_and_tells_nothing() -> CacheResult<()> {
        let (directory, mut cache, folder) = library(&["a.flac", "b.flac"])?;
        for job in due(cache.connection(), 1, now(), 10)? {
            store(cache.connection(), &job, 1, &Ok(told(120.0)))?;
        }
        let root = directory.path();
        cache.reconcile(folder, &[root.to_path_buf()], vec![file(root, "b.flac", 20)])?;

        assert_eq!(counts(cache.connection(), 1, now())?, counted(1, 0));
        assert_eq!(all(cache.connection(), 1)?.len(), 1);
        assert_eq!(due(cache.connection(), 2, now(), 10)?.len(), 1);
        Ok(())
    }

    #[test]
    fn what_is_told_of_a_track_the_database_no_longer_has_is_let_go() -> CacheResult<()> {
        let (_directory, cache, _) = library(&["a.flac"])?;
        let connection = cache.connection();
        let gone = Job {
            track_id: 999,
            path: PathBuf::from("/gone.flac"),
            size: 1,
            modified_ns: 1,
        };
        store(connection, &gone, 1, &Ok(told(120.0)))?;
        let rows: i64 =
            connection.query_row("SELECT COUNT(*) FROM track_features", [], |row| row.get(0))?;
        assert_eq!(rows, 0);
        Ok(())
    }

    #[test]
    fn the_pause_and_the_mixes_of_the_day_are_kept() -> CacheResult<()> {
        let (_directory, cache, _) = library(&[])?;
        let connection = cache.connection();
        assert!(!paused(connection)?);
        set_paused(connection, true)?;
        assert!(paused(connection)?);
        set_paused(connection, false)?;
        assert!(!paused(connection)?);

        let day = NaiveDate::from_ymd_opt(2024, 6, 15).unwrap();
        assert_eq!(kept_mixes(connection, day)?, []);
        let mixes = vec![
            Mix {
                rule: Rule::Genre("Hip-Hop/Rap".to_owned()),
                tracks: vec![3, 1, 2],
                cover: Vec::new(),
            },
            Mix {
                rule: Rule::Decade(1990),
                tracks: vec![7],
                cover: Vec::new(),
            },
        ];
        keep_mixes(connection, day, &mixes)?;
        assert_eq!(kept_mixes(connection, day)?, mixes);
        // They are that day's, and no other's.
        assert_eq!(kept_mixes(connection, day.succ_opt().unwrap())?, []);
        Ok(())
    }

    #[test]
    fn a_genre_with_a_tab_a_new_line_or_a_backslash_in_it_is_kept_as_it_is() -> CacheResult<()> {
        let (_directory, cache, _) = library(&[])?;
        let connection = cache.connection();
        let day = NaiveDate::from_ymd_opt(2024, 6, 15).unwrap();
        let mixes: Vec<Mix> = ["Hip\tHop", "Rock\nPop\r\n", "AC\\DC", "a\\tb\\", "\\\\n\t\\"]
            .iter()
            .zip(1..)
            .map(|(genre, track)| Mix {
                rule: Rule::Genre((*genre).to_owned()),
                tracks: vec![track, track + 10],
                cover: Vec::new(),
            })
            .collect();

        keep_mixes(connection, day, &mixes)?;

        assert_eq!(kept_mixes(connection, day)?, mixes);
        Ok(())
    }

    #[test]
    fn mixes_kept_before_their_genres_were_escaped_are_still_read() -> CacheResult<()> {
        let (_directory, cache, _) = library(&[])?;
        let connection = cache.connection();
        let day = NaiveDate::from_ymd_opt(2024, 6, 15).unwrap();
        set(connection, MIXES, "2024-06-15\ngenre:AC\\DC\t3,1\ndecade:1990\t7")?;

        let kept = kept_mixes(connection, day)?;

        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].rule, Rule::Genre("AC\\DC".to_owned()));
        assert_eq!(kept[0].tracks, [3, 1]);
        assert_eq!(kept[1].rule, Rule::Decade(1990));
        Ok(())
    }
}
