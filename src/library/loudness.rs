//! How loud each song was measured to be ([`crate::audio::loudness`]),
//! kept in the library database in a table of its own
//! ([`super::migrations`]) and never written to the files; and the
//! gains that come of it, a song's and its album's.
//!
//! Only songs without loudness tags are measured, as it takes every frame
//! of a file: the whole library's while the user has songs evened out, and
//! whatever they chose the few that are asked for by name ([`named`]). A
//! song whose tags have a gain and no peak is measured for the peak,
//! without which it could not be made louder ([`super::leveling`]). One
//! whose tags have its own gain and not its album's is not: it plays at
//! its own.
//!
//! A row is of one file as it was and of one version of the measure, as a
//! row of [`super::features`] is of the analysis. One that says why its
//! file told nothing is tried again a day later: every day where the file
//! could not even be opened, as its drive may be back by then, and
//! [`MOST_TRIES`] times in all where it was there and did not decode, which
//! a file that is broken never will.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::cache::{CacheResult, read_path};
use super::features::{FAILED_FOR, Job};
use super::leveling::{is_gain, is_peak, sql_lacks};
use super::track::{ReplayGain, Track};
use crate::audio::loudness::{Blocks, Measured, Unmeasured, VERSION};

/// What a song without a gain in its tags is brought to, in LUFS: the
/// level ReplayGain's own gains are to.
const REFERENCE: f64 = -18.0;
/// How many times a file that is there and does not decode is tried.
const MOST_TRIES: u32 = 3;

/// The songs that are there and whose tags have no gain or no peak, as
/// [`wanted`] has it. One whose tags are still to be read may have them.
fn sql_wanted() -> String {
    let lacks = sql_lacks("tracks.track_gain_db", "tracks.track_peak");
    format!("tracks.present AND tracks.metadata_state <> 0 AND {lacks}")
}

/// What makes one of them due: no row is of its file as it is and of this
/// version of the measure (`?1`), or the row says why nothing was told, is
/// from before `?2` and was not tried `?3` times yet.
const DUE: &str = "(told.track_id IS NULL
     OR told.version <> ?1
     OR told.size <> tracks.size
     OR told.modified_ns <> tracks.modified_ns
     OR (told.error IS NOT NULL AND told.tries < ?3 AND told.measured_at <= ?2))";

/// `what` of the songs that are wanted, each beside its row.
fn sql_of_wanted(what: &str) -> String {
    format!(
        "SELECT {what} FROM tracks
         LEFT JOIN track_loudness AS told ON told.track_id = tracks.id
         WHERE {}",
        sql_wanted()
    )
}

/// What a [`Job`] is made of.
const JOB: &str = "tracks.id, tracks.path, tracks.size, tracks.modified_ns";

/// How many songs have no loudness tags; how many of them are due, and of
/// how many it was not told, and is not tried again for now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Counts {
    pub(super) wanted: usize,
    pub(super) due: usize,
    pub(super) failed: usize,
}

/// The next `most` songs to measure at `now` (seconds since the Unix
/// epoch), the ones listened to most first.
pub(super) fn due(connection: &Connection, now: i64, most: usize) -> CacheResult<Vec<Job>> {
    let wanted = sql_of_wanted(JOB);
    let mut statement = connection.prepare(&format!(
        "{wanted} AND {DUE} ORDER BY tracks.play_count DESC, tracks.id LIMIT ?4"
    ))?;
    let before = now.saturating_sub(FAILED_FOR);
    let jobs = statement
        .query_map(params![VERSION, before, MOST_TRIES, most as i64], job)?
        .collect::<Result<_, _>>()?;
    Ok(jobs)
}

/// Those of the songs `named` that are to be measured at `now`, in their
/// order.
pub(super) fn named(connection: &Connection, now: i64, named: &[i64]) -> CacheResult<Vec<Job>> {
    let wanted = sql_of_wanted(JOB);
    let mut statement = connection.prepare(&format!("{wanted} AND {DUE} AND tracks.id = ?4"))?;
    let before = now.saturating_sub(FAILED_FOR);
    let mut jobs = Vec::with_capacity(named.len());
    for id in named {
        let due = params![VERSION, before, MOST_TRIES, id];
        jobs.extend(statement.query_row(due, job).optional()?);
    }
    Ok(jobs)
}

fn job(row: &Row<'_>) -> rusqlite::Result<Job> {
    Ok(Job {
        track_id: row.get(0)?,
        path: read_path(row, 1)?,
        size: row.get::<_, i64>(2)?.cast_unsigned(),
        modified_ns: row.get(3)?,
    })
}

/// How far the measuring is at `now`.
pub(super) fn counts(connection: &Connection, now: i64) -> CacheResult<Counts> {
    let before = now.saturating_sub(FAILED_FOR);
    let count = |row: &Row<'_>, index| Ok::<_, rusqlite::Error>(row.get::<_, i64>(index)? as usize);
    let counted = format!(
        "COUNT(*), COUNT(CASE WHEN {DUE} THEN 1 END),
         COUNT(CASE WHEN told.error IS NOT NULL AND NOT {DUE} THEN 1 END)"
    );
    let counts = connection
        .prepare(&sql_of_wanted(&counted))?
        .query_row(params![VERSION, before, MOST_TRIES], |row| {
            Ok(Counts {
                wanted: count(row, 0)?,
                due: count(row, 1)?,
                failed: count(row, 2)?,
            })
        })?;
    Ok(counts)
}

/// Keeps what was measured of `job`'s file, or why nothing was, in place
/// of what was kept of the song before. A song that went from the database
/// meanwhile is let go.
pub(super) fn store(
    connection: &Connection,
    job: &Job,
    told: &Result<Measured, Unmeasured>,
) -> CacheResult<()> {
    let measured = told.as_ref().ok();
    let (error, counts) = match told {
        Ok(_) => (None, false),
        Err(Unmeasured::Failed(why)) => (Some(why.as_str()), true),
        Err(Unmeasured::Unreachable(why)) => (Some(why.as_str()), false),
        // Nothing came of it, not even that it failed.
        Err(Unmeasured::Left) => return Ok(()),
    };
    connection.execute(
        "INSERT OR REPLACE INTO track_loudness
             (track_id, size, modified_ns, version, loudness, peak, blocks, error, tries)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                CASE WHEN ?9 THEN 1 + COALESCE(
                    (SELECT tries FROM track_loudness
                     WHERE track_id = ?1 AND size = ?2 AND modified_ns = ?3 AND version = ?4),
                    0) ELSE 0 END
         WHERE EXISTS (SELECT 1 FROM tracks WHERE id = ?1)",
        params![
            job.track_id,
            job.size.cast_signed(),
            job.modified_ns,
            VERSION,
            measured.and_then(|measured| measured.blocks.loudness()),
            measured.map(|measured| f64::from(measured.peak)),
            measured.map(|measured| measured.blocks.to_bytes()),
            error,
            counts,
        ],
    )?;
    Ok(())
}

/// The gains that come of all that was measured, for each of `tracks` that
/// there is something of. The table is read once, in the order it is in.
pub(super) fn all_gains(
    connection: &Connection,
    tracks: &HashMap<i64, Track>,
) -> CacheResult<Vec<(i64, ReplayGain)>> {
    let mut gathered = Gathered::of(tracks.values());
    let mut statement = connection.prepare(&format!("{} ORDER BY told.track_id", sql_kept()))?;
    let mut rows = statement.query([VERSION])?;
    while let Some(row) = rows.next()? {
        if let Some(track) = tracks.get(&row.get(0)?) {
            gathered.take(track, row)?;
        }
    }
    Ok(gathered.told)
}

/// The same of the track `id` alone and, where it is of an album, of the
/// other songs of that: its gain may be known now.
pub(super) fn gains(
    connection: &Connection,
    tracks: &HashMap<i64, Track>,
    id: i64,
) -> CacheResult<Vec<(i64, ReplayGain)>> {
    let Some(track) = tracks.get(&id) else {
        return Ok(Vec::new());
    };
    let songs: Vec<&Track> = if wants_album(track) {
        let same = |other: &&Track| other.album_identity() == track.album_identity();
        tracks.values().filter(same).collect()
    } else {
        vec![track]
    };
    let mut gathered = Gathered::of(songs.iter().copied());
    let mut statement = connection.prepare(&format!("{} AND told.track_id = ?2", sql_kept()))?;
    for song in songs {
        let mut rows = statement.query(params![VERSION, song.id])?;
        if let Some(row) = rows.next()? {
            gathered.take(song, row)?;
        }
    }
    Ok(gathered.told)
}

/// What is kept of the songs that are wanted, of their files as they are
/// now and this version (`?1`): each one's own numbers, whether it told
/// nothing, and the blocks of those alone whose album's gain is asked for.
fn sql_kept() -> String {
    format!(
        "SELECT told.track_id, told.loudness, told.peak, told.error IS NOT NULL,
                CASE WHEN tracks.album IS NOT NULL AND {} THEN told.blocks END
         FROM track_loudness AS told
         CROSS JOIN tracks ON tracks.id = told.track_id
         WHERE told.version = ?1 AND told.size = tracks.size
           AND told.modified_ns = tracks.modified_ns AND {}",
        sql_lacks("tracks.album_gain_db", "tracks.album_peak"),
        sql_wanted(),
    )
}

/// The gains of songs, and of their albums, as their rows are gone
/// through. An album's is of all its blocks, and is told once every one of
/// its songs without loudness tags is measured, so that it does not move
/// from one song to the next while they are.
struct Gathered<'a> {
    albums: HashMap<&'a str, Album>,
    told: Vec<(i64, ReplayGain)>,
}

/// An album some of whose songs are still to come.
#[derive(Default)]
struct Album {
    /// How many of its songs those are.
    left: usize,
    blocks: Blocks,
    peak: f64,
    /// Where in what is told its songs are that were.
    songs: Vec<usize>,
}

impl<'a> Gathered<'a> {
    fn of(tracks: impl Iterator<Item = &'a Track>) -> Self {
        let mut left: HashMap<&str, usize> = HashMap::new();
        for track in tracks.filter(|track| track.present && wanted(track) && wants_album(track)) {
            *left.entry(track.album_identity()).or_default() += 1;
        }
        Self {
            albums: left
                .into_iter()
                .map(|(album, left)| (album, Album { left, ..Album::default() }))
                .collect(),
            told: Vec::new(),
        }
    }

    /// Takes the row of `track`: one that tells nothing is not waited for
    /// by its album.
    fn take(&mut self, track: &'a Track, row: &Row<'_>) -> CacheResult<()> {
        let (loudness, peak): (Option<f64>, Option<f64>) = (row.get(1)?, row.get(2)?);
        let failed: bool = row.get(3)?;
        if !failed {
            self.told.push((
                track.id,
                ReplayGain {
                    track_gain_db: loudness.map(|loudness| REFERENCE - loudness),
                    track_peak: peak,
                    ..ReplayGain::default()
                },
            ));
        }
        if !wants_album(track) {
            return Ok(());
        }
        let Entry::Occupied(mut entry) = self.albums.entry(track.album_identity()) else {
            return Ok(());
        };
        let album = entry.get_mut();
        album.left = album.left.saturating_sub(1);
        if !failed {
            let blocks = row.get_ref(4)?.as_blob_or_null()?;
            if let Some(blocks) = blocks.and_then(Blocks::from_bytes) {
                album.blocks.add(&blocks);
            }
            album.peak = album.peak.max(peak.unwrap_or_default());
            album.songs.push(self.told.len() - 1);
        }
        if album.left == 0 {
            // Let go at once: there may be thousands of them.
            let album = entry.remove();
            if let Some(loudness) = album.blocks.loudness() {
                for song in album.songs {
                    let (_, gain) = &mut self.told[song];
                    gain.album_gain_db = Some(REFERENCE - loudness);
                    gain.album_peak = Some(album.peak);
                }
            }
        }
        Ok(())
    }
}

/// Whether `track`'s tags have no gain or no peak: the songs that are
/// measured.
fn wanted(track: &Track) -> bool {
    let tags = &track.replay_gain;
    !(tags.track_gain_db.as_ref().is_some_and(is_gain) && tags.track_peak.as_ref().is_some_and(is_peak))
}

/// Whether `track` is of an album its tags have no gain or no peak of.
fn wants_album(track: &Track) -> bool {
    let tags = &track.replay_gain;
    !track.album_identity().is_empty()
        && !(tags.album_gain_db.as_ref().is_some_and(is_gain)
            && tags.album_peak.as_ref().is_some_and(is_peak))
}

#[cfg(test)]
pub(super) mod tests {
    use tempfile::TempDir;

    use super::super::cache::Cache;
    use super::super::features;
    use super::super::features::tests::{file, library};
    use super::super::track::{Metadata, MetadataState, TrackUpdate};
    use super::*;
    use crate::audio::loudness::tests::{measured, sine};

    /// A stereo tone this loud, in LUFS, for `seconds`.
    pub(in crate::library) fn tone(loudness: f64, seconds: f64) -> Measured {
        let level = 10.0_f64.powf(loudness / 20.0);
        measured(48_000, 2, &sine(48_000, 2, 1_000.0, level, seconds))
    }

    /// As [`library`], with the tags of each file read: of the album
    /// `album`, with these gains.
    pub(in crate::library) fn tagged(
        songs: &[(&str, Option<&str>, ReplayGain)],
    ) -> CacheResult<(TempDir, Cache, i64)> {
        let names: Vec<&str> = songs.iter().map(|(name, ..)| *name).collect();
        let (directory, mut cache, folder) = library(&names)?;
        let mut updates = Vec::new();
        for track in cache.tracks() {
            let named = |(name, ..): &&(&str, _, _)| track.path.ends_with(name);
            let (name, album, replay_gain) = songs.iter().find(named).expect("a song");
            updates.push(TrackUpdate {
                id: track.id,
                metadata: Metadata {
                    title: (*name).to_owned(),
                    album: album.map(str::to_owned),
                    replay_gain: *replay_gain,
                    ..Metadata::default()
                },
                metadata_state: MetadataState::Ready,
                metadata_error: None,
            });
        }
        cache.store_updates(&updates)?;
        Ok((directory, cache, folder))
    }

    const NONE: ReplayGain = ReplayGain {
        track_gain_db: None,
        track_peak: None,
        album_gain_db: None,
        album_peak: None,
    };
    const OF_TRACK: ReplayGain = ReplayGain {
        track_gain_db: Some(-7.5),
        track_peak: Some(0.5),
        ..NONE
    };
    const FULL: ReplayGain = ReplayGain {
        album_gain_db: Some(-6.0),
        album_peak: Some(1.0),
        ..OF_TRACK
    };

    /// The files due, by name.
    fn names(cache: &Cache, now: i64) -> Vec<String> {
        let jobs = due(cache.connection(), now, 100).unwrap();
        let counted = counts(cache.connection(), now).unwrap();
        assert_eq!(counted.due, jobs.len());
        files(&jobs)
    }

    fn files(jobs: &[Job]) -> Vec<String> {
        jobs.iter()
            .map(|job| job.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    fn job(cache: &Cache, name: &str) -> Job {
        let track = cache.tracks().into_iter().find(|track| track.path.ends_with(name)).unwrap();
        Job {
            track_id: track.id,
            path: track.path.clone(),
            size: track.size,
            modified_ns: track.modified_ns,
        }
    }

    fn told(cache: &Cache, name: &str) -> Option<ReplayGain> {
        let id = job(cache, name).track_id;
        let of_it = |gains: Vec<(i64, ReplayGain)>| {
            gains.into_iter().find(|(track, _)| *track == id).map(|(_, gain)| gain)
        };
        let gain = of_it(gains(cache.connection(), cache.by_id(), id).unwrap());
        // The same, asked for alone and among them all.
        assert_eq!(of_it(all_gains(cache.connection(), cache.by_id()).unwrap()), gain);
        gain
    }

    fn near(told: Option<f64>, wanted: f64) -> bool {
        told.is_some_and(|told| (told - wanted).abs() < 0.11)
    }

    #[test]
    fn only_songs_without_loudness_tags_are_measured() -> CacheResult<()> {
        let opus = ReplayGain {
            track_gain_db: Some(2.0),
            album_gain_db: Some(1.0),
            ..NONE
        };
        let (_directory, cache, _) = tagged(&[
            ("none.flac", Some("Album"), NONE),
            ("full.flac", Some("Album"), FULL),
            ("track.flac", Some("Album"), OF_TRACK),
            ("single.flac", None, OF_TRACK),
            ("gains.opus", None, opus),
        ])?;
        let now = features::now();
        assert_eq!(names(&cache, now), ["none.flac", "gains.opus"]);
        assert_eq!(counts(cache.connection(), now)?.wanted, 2);

        // One whose tags are not read yet may have them all.
        let (_directory, unread, _) = library(&["a.flac"])?;
        assert_eq!(names(&unread, now), Vec::<String>::new());
        Ok(())
    }

    #[test]
    fn a_tag_that_says_nonsense_is_measured_as_one_that_is_missing() -> CacheResult<()> {
        let of = |gain: f64, peak: f64| ReplayGain {
            track_gain_db: Some(gain),
            track_peak: Some(peak),
            album_gain_db: Some(gain),
            album_peak: Some(peak),
        };
        let nonsense = [
            of(4.0, 0.0),
            of(4.0, -0.5),
            of(4.0, 32_767.0),
            of(500.0, 0.5),
            of(-500.0, 0.5),
            of(f64::INFINITY, 0.5),
        ];
        let sense = [of(4.0, 0.5), of(-100.0, 10.0), of(100.0, 1e-6)];
        for (tags, measured) in
            nonsense.map(|tags| (tags, true)).into_iter().chain(sense.map(|tags| (tags, false)))
        {
            let (_directory, cache, _) =
                tagged(&[("a.flac", Some("Album"), tags), ("b.flac", Some("Album"), NONE)])?;
            let due = names(&cache, features::now());
            assert_eq!(due.contains(&"a.flac".to_owned()), measured, "{tags:?}");
            for name in due {
                store(cache.connection(), &job(&cache, &name), &Ok(tone(-30.0, 2.0)))?;
            }
            // Its album's gain is asked for as its own is, and it counts
            // for the album where it is measured.
            let gain = told(&cache, "a.flac");
            assert_eq!(gain.is_some(), measured, "{tags:?}");
            assert!(gain.is_none_or(|gain| near(gain.album_gain_db, 12.0)), "{gain:?}");
            assert!(near(told(&cache, "b.flac").unwrap().album_gain_db, 12.0));
        }
        Ok(())
    }

    #[test]
    fn all_that_is_known_is_read_in_one_go_and_blocks_only_where_an_album_wants_them(
    ) -> CacheResult<()> {
        let songs: Vec<(String, Option<&str>, ReplayGain)> = (0..40)
            .map(|place| {
                let album = [None, Some("One"), Some("Two")][place % 3];
                (format!("{place}.flac"), album, NONE)
            })
            .collect();
        let songs: Vec<_> =
            songs.iter().map(|(name, album, tags)| (name.as_str(), *album, *tags)).collect();
        let (_directory, cache, _) = tagged(&songs)?;
        for due in due(cache.connection(), features::now(), 100)? {
            store(cache.connection(), &due, &Ok(tone(-30.0, 1.0)))?;
        }
        let gains = all_gains(cache.connection(), cache.by_id())?;
        assert_eq!(gains.len(), 40);
        assert!(gains.is_sorted_by_key(|(id, _)| *id));

        // The table is gone through from its start, and each song found by
        // its id: nothing is sorted, and nothing looked for in it.
        let mut plan = cache
            .connection()
            .prepare(&format!("EXPLAIN QUERY PLAN {} ORDER BY told.track_id", sql_kept()))?;
        let steps: Vec<String> =
            plan.query_map([VERSION], |row| row.get(3))?.collect::<Result<_, _>>()?;
        let [scan, search] = &steps[..] else {
            panic!("it takes two steps: {steps:?}");
        };
        assert!(scan.starts_with("SCAN told") && search.starts_with("SEARCH tracks"), "{steps:?}");

        let mut kept = cache.connection().prepare(&sql_kept())?;
        let with_blocks = kept
            .query_map([VERSION], |row| Ok((row.get(0)?, row.get::<_, Option<Vec<u8>>>(4)?.is_some())))?
            .collect::<Result<Vec<(i64, bool)>, _>>()?;
        for (id, blocks) in with_blocks {
            assert_eq!(blocks, !cache.by_id()[&id].album_identity().is_empty());
        }
        Ok(())
    }

    #[test]
    fn a_song_asked_for_by_name_is_due_until_it_is_measured() -> CacheResult<()> {
        let (_directory, cache, _) = tagged(&[
            ("a.flac", None, NONE),
            ("b.flac", None, NONE),
            ("full.flac", Some("Album"), FULL),
        ])?;
        let ids = ["b.flac", "full.flac", "a.flac"].map(|name| job(&cache, name).track_id);
        let asked =
            |ids: &[i64]| files(&named(cache.connection(), features::now(), ids).unwrap());
        // In the order they are asked for; not one whose tags say it all,
        // nor one the library does not have.
        assert_eq!(asked(&ids), ["b.flac", "a.flac"]);
        assert_eq!(asked(&[999]), Vec::<String>::new());
        store(cache.connection(), &job(&cache, "b.flac"), &Ok(tone(-20.0, 1.0)))?;
        assert_eq!(asked(&ids), ["a.flac"]);
        Ok(())
    }

    #[test]
    fn a_measured_song_has_a_gain_to_the_reference_until_its_file_changes() -> CacheResult<()> {
        let (directory, mut cache, folder) = tagged(&[("a.flac", None, NONE)])?;
        assert_eq!(told(&cache, "a.flac"), None);
        store(cache.connection(), &job(&cache, "a.flac"), &Ok(tone(-30.0, 3.0)))?;

        let gain = told(&cache, "a.flac").unwrap();
        assert!(near(gain.track_gain_db, 12.0), "{gain:?}");
        assert!((gain.track_peak.unwrap() - 10.0_f64.powf(-1.5)).abs() < 1e-3, "{gain:?}");
        assert_eq!((gain.album_gain_db, gain.album_peak), (None, None));
        assert!(names(&cache, i64::MAX).is_empty());
        // The tags are left as they were read.
        assert_eq!(cache.tracks()[0].replay_gain, NONE);

        let root = directory.path();
        cache.reconcile(folder, &[root.to_path_buf()], vec![file(root, "a.flac", 11)])?;
        assert_eq!(told(&cache, "a.flac"), None);
        Ok(())
    }

    #[test]
    fn silence_is_measured_once_and_has_no_gain() -> CacheResult<()> {
        let (_directory, cache, _) = tagged(&[("a.flac", Some("Album"), NONE)])?;
        let silence = measured(48_000, 2, &vec![0.0; 48_000 * 4]);
        store(cache.connection(), &job(&cache, "a.flac"), &Ok(silence))?;
        assert!(names(&cache, i64::MAX).is_empty());
        let gain = told(&cache, "a.flac").unwrap();
        assert_eq!((gain.track_gain_db, gain.album_gain_db), (None, None));
        Ok(())
    }

    #[test]
    fn an_albums_gain_is_of_all_its_blocks_once_every_song_without_tags_is_measured(
    ) -> CacheResult<()> {
        let (_directory, cache, _) = tagged(&[
            ("loud.flac", Some("Album"), NONE),
            ("quiet.flac", Some("Album"), NONE),
            ("broken.flac", Some("Album"), NONE),
            ("tagged.flac", Some("Album"), FULL),
            ("track.flac", Some("Album"), OF_TRACK),
            ("other.flac", Some("Other"), NONE),
        ])?;
        let keep = |name: &str, told: Result<Measured, Unmeasured>| {
            store(cache.connection(), &job(&cache, name), &told)
        };
        keep("loud.flac", Ok(tone(-10.0, 3.0)))?;
        keep("quiet.flac", Ok(tone(-40.0, 9.0)))?;
        // One is still to be measured: each has its own gain alone.
        let gain = told(&cache, "loud.flac").unwrap();
        assert!(near(gain.track_gain_db, -8.0) && gain.album_gain_db.is_none(), "{gain:?}");

        // It tells nothing, and is not waited for any longer; nor are the
        // ones whose tags have a gain.
        keep("broken.flac", Err(Unmeasured::Failed("no sound".to_owned())))?;
        for (name, own) in [("loud.flac", -8.0), ("quiet.flac", 22.0)] {
            let gain = told(&cache, name).unwrap();
            assert!(near(gain.track_gain_db, own), "{gain:?}");
            // The quiet song is so far under the loud one that it is a
            // pause in the album: a mean of the two would say +7.
            assert!(near(gain.album_gain_db, -8.0), "{gain:?}");
            assert!((gain.album_peak.unwrap() - 10.0_f64.powf(-0.5)).abs() < 5e-3, "{gain:?}");
        }
        assert_eq!(told(&cache, "tagged.flac"), None);
        assert_eq!(told(&cache, "track.flac"), None);
        assert_eq!(told(&cache, "other.flac"), None);
        Ok(())
    }

    #[test]
    fn a_file_that_does_not_decode_is_given_up_and_one_that_is_away_never() -> CacheResult<()> {
        let (directory, mut cache, folder) =
            tagged(&[("away.flac", None, NONE), ("broken.flac", None, NONE)])?;
        let fail = |cache: &Cache, name: &str, told: Unmeasured| {
            store(cache.connection(), &job(cache, name), &Err(told)).unwrap();
        };
        let away = || Unmeasured::Unreachable("drive away".to_owned());
        let broken = || Unmeasured::Failed("no sound".to_owned());
        let (now, later) = (features::now(), features::now() + FAILED_FOR + 60);
        for _ in 1..MOST_TRIES {
            fail(&cache, "away.flac", away());
            fail(&cache, "broken.flac", broken());
            assert!(names(&cache, now).is_empty());
            assert_eq!(names(&cache, later), ["away.flac", "broken.flac"]);
            let told = |due, failed| Counts { wanted: 2, due, failed };
            assert_eq!(counts(cache.connection(), now)?, told(0, 2));
            // To be tried again, one has not failed yet.
            assert_eq!(counts(cache.connection(), later)?, told(2, 0));
        }
        for _ in 0..5 {
            fail(&cache, "away.flac", away());
            fail(&cache, "broken.flac", broken());
            assert_eq!(names(&cache, later), ["away.flac"]);
            assert_eq!(counts(cache.connection(), later)?.failed, 1);
        }
        assert_eq!(told(&cache, "broken.flac"), None);

        // Written again, it is another file, with its tries before it.
        let root = directory.path();
        let files = vec![file(root, "away.flac", 10), file(root, "broken.flac", 21)];
        let again = cache.reconcile(folder, &[root.to_path_buf()], files)?;
        assert_eq!(again.jobs.len(), 1);
        cache.connection().execute("UPDATE tracks SET metadata_state = 1", [])?;
        assert_eq!(names(&cache, now), ["broken.flac"]);
        fail(&cache, "broken.flac", broken());
        assert_eq!(names(&cache, later), ["away.flac", "broken.flac"]);
        Ok(())
    }

    #[test]
    fn a_file_that_was_left_or_is_gone_leaves_no_row() -> CacheResult<()> {
        let (_directory, cache, _) = tagged(&[("a.flac", None, NONE)])?;
        let mut gone = job(&cache, "a.flac");
        store(cache.connection(), &gone, &Err(Unmeasured::Left))?;
        gone.track_id = 999;
        store(cache.connection(), &gone, &Ok(tone(-20.0, 1.0)))?;
        let rows: i64 = cache
            .connection()
            .query_row("SELECT COUNT(*) FROM track_loudness", [], |row| row.get(0))?;
        assert_eq!(rows, 0);
        Ok(())
    }

    /// The level each of the files at `paths` plays at in track mode, from
    /// its tags and from what a scan of it told and the database kept.
    fn scanned(paths: &[std::path::PathBuf]) -> Vec<i32> {
        use super::super::leveling::{Gains, Leveling};
        use super::super::metadata::{MetadataJob, extract};

        let names: Vec<&str> =
            paths.iter().map(|path| path.file_name().unwrap().to_str().unwrap()).collect();
        let (_directory, mut cache, _) = library(&names).unwrap();
        let updates: Vec<TrackUpdate> = names
            .iter()
            .zip(paths)
            .map(|(name, path)| extract(&MetadataJob { id: job(&cache, name).track_id, path: path.clone() }))
            .collect();
        cache.store_updates(&updates).unwrap();
        for job in due(cache.connection(), features::now(), 100).unwrap() {
            let path = paths.iter().find(|path| path.file_name() == job.path.file_name()).unwrap();
            let told = crate::audio::loudness::measure_file(path, &|| false);
            assert!(told.is_ok(), "{told:?}");
            store(cache.connection(), &job, &told).unwrap();
        }
        let tracks = cache.tracks();
        let measured: HashMap<i64, ReplayGain> =
            all_gains(cache.connection(), cache.by_id()).unwrap().into_iter().collect();
        names
            .iter()
            .map(|name| {
                let track = tracks.iter().find(|track| track.path.ends_with(name)).unwrap();
                Gains::of(&track.replay_gain, measured.get(&track.id)).level(Leveling::Track)
            })
            .collect()
    }

    /// How loud what the output is given of `path` at `level` is, and how
    /// high it goes at its samples: as the engine makes it, at 48 kHz.
    fn heard(path: &std::path::Path, level: i32) -> (f64, f32) {
        let heard = crate::audio::test_played(path, level, 48_000, 2);
        let highest = heard.iter().fold(0.0_f32, |highest, sample| highest.max(sample.abs()));
        (crate::audio::loudness::tests::loudness(48_000, 2, &heard), highest)
    }

    #[test]
    fn songs_scanned_and_songs_tagged_leave_the_engine_as_loud_as_each_other_and_unclipped() {
        use lofty::config::WriteOptions;
        use lofty::tag::{ItemKey, Tag, TagExt, TagType};

        let folder = tempfile::tempdir().unwrap();
        let file = |name: &str, samples: Vec<f32>| {
            let path = folder.path().join(name);
            std::fs::write(&path, crate::audio::test_wav(44_100, &samples)).unwrap();
            path
        };
        let tag = |path: &std::path::Path, gain: &str, peak: &str| {
            let mut tag = Tag::new(TagType::Id3v2);
            tag.insert_text(ItemKey::ReplayGainTrackGain, gain.to_owned());
            tag.insert_text(ItemKey::ReplayGainTrackPeak, peak.to_owned());
            tag.save_to_path(path, WriteOptions::default()).unwrap();
        };
        // Three pitches at once, held for three seconds; as loud as `level`.
        let chord = |level: f64| -> Vec<f32> {
            let tones = [220.0, 1_000.0, 3_100.0].map(|pitch| sine(44_100, 1, pitch, level, 3.0));
            (0..tones[0].len()).map(|frame| tones.iter().map(|tone| tone[frame]).sum()).collect()
        };
        let loud = file("loud.wav", chord(0.3));
        let quiet = file("quiet.wav", chord(0.004));
        // Its gain is what it takes, worked out from how loud it is.
        let tagged = file("tagged.wav", chord(0.1));
        let gain = REFERENCE - heard(&tagged, 0).0;
        tag(&tagged, &format!("{gain:+.2} dB"), "0.300000");
        // As quiet, but for a click now and then near full scale.
        let mut clicks = chord(0.004);
        for click in clicks.chunks_mut(20_000) {
            click[..3].fill(0.5);
        }
        let clicks = file("clicks.wav", clicks);
        // A tag that is wrong: it is not this program's to know better.
        let wrong = file("wrong.wav", chord(0.1));
        tag(&wrong, "-7.50 dB", "0.988");
        let paths = [loud, quiet, tagged, clicks, wrong];

        let levels = scanned(&paths);
        let apart = heard(&paths[0], 0).0 - heard(&paths[1], 0).0;
        assert!(apart > 30.0, "{apart}");
        for (path, level) in paths.iter().zip(&levels).take(3) {
            let (loudness, highest) = heard(path, *level);
            assert!((loudness - REFERENCE).abs() < 0.1, "{path:?} at {level}: {loudness} LUFS");
            assert!(highest < 1.0, "{path:?} at {level}: {highest}");
        }
        // The clicks leave no room for the rest to be as loud: they are let
        // up to a decibel under full scale, and no further.
        let (loudness, highest) = heard(&paths[3], levels[3]);
        assert!(loudness < REFERENCE - 5.0, "{loudness} LUFS");
        assert!((0.86..0.9).contains(&highest), "{highest}");
        // A tag is taken as it is written, whatever the file is.
        let apart = heard(&paths[4], levels[4]).0 - heard(&paths[4], 0).0;
        assert_eq!(levels[4], -750);
        assert!((apart + 7.5).abs() < 0.06, "{apart}");
    }

    /// Songs of the user's: `PLAYER_LEVEL_FILES="a.mp3;b.flac" cargo
    /// test -- --ignored --nocapture levels_of_real_songs`.
    #[test]
    #[ignore = "needs PLAYER_LEVEL_FILES"]
    fn levels_of_real_songs() {
        let files = std::env::var("PLAYER_LEVEL_FILES").expect("PLAYER_LEVEL_FILES is set");
        let paths: Vec<std::path::PathBuf> = files.split(';').map(Into::into).collect();
        for (path, level) in paths.iter().zip(scanned(&paths)) {
            let ((was, _), (loudness, highest)) = (heard(path, 0), heard(path, level));
            println!("{path:?}: {was:.2} LUFS, at {level}: {loudness:.2} LUFS up to {highest:.4}");
            assert!(highest <= 1.0 && (loudness - was - f64::from(level) / 100.0).abs() < 0.1);
        }
    }
}
