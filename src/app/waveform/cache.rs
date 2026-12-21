//! The shapes read before, kept as files where the app keeps what it can
//! make again (`618player/waveforms` under the cache folder), so a file is
//! decoded for its shape once and not each time it plays. The library's
//! database knows nothing of them.
//!
//! A shape's file is named by what names its sound ([`Source`]: the path,
//! the size and when it was last written), so a file written again has a
//! shape of its own, and its old one is let go with the least lately
//! shown once there are more than [`MOST_KEPT`].

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use super::Source;
use crate::audio::waveform::{BUCKETS, Shape};

/// What a shape's file begins with: a later version's is not read.
const MAGIC: &[u8; 8] = b"618WAVE1";
const EXTENSION: &str = "wave";
/// What a shape's file is called while it is written.
const PART: &str = "part";
/// The shapes kept at most: 2 KB each, 8 MB of them.
const MOST_KEPT: usize = 4096;
/// How many fewer than that are left when the oldest are let go, so that
/// the folder is not listed again at each shape kept.
const SLACK: usize = 256;
/// How old a file left half written is before it is removed: a shape is
/// written in far less, so none this old is still being written, by this
/// run or another.
const ABANDONED: Duration = Duration::from_secs(60);
/// The bytes of a file's name that tell its source apart, in hex.
const NAME_BYTES: usize = 16;

/// Where the shapes are kept.
pub(super) fn folder() -> PathBuf {
    crate::platform::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/waveforms")
}

/// What the shape of `source` is called: by its path, its size and when
/// it was last written, so none of the three changes without the name.
fn name(source: &Source) -> String {
    let mut hasher = Sha256::new();
    hasher.update(source.path.as_os_str().as_encoded_bytes());
    // No path holds one: what follows is never read as more of it.
    hasher.update([0]);
    hasher.update(source.size.to_le_bytes());
    hasher.update(source.modified_ns.to_le_bytes());
    let hash = hasher.finalize();
    let hex: String = hash[..NAME_BYTES]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{hex}.{EXTENSION}")
}

/// The shape of `source` kept in `folder`, which is then the last shown;
/// none when there is none, or what is there is not one.
pub(super) fn load(folder: &Path, source: &Source) -> Option<Shape> {
    let path = folder.join(name(source));
    let bytes = fs::read(&path).ok()?;
    let levels = bytes.strip_prefix(MAGIC)?;
    if levels.len() != 2 * BUCKETS {
        return None;
    }
    let shape = Shape::of(
        levels
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect(),
    )?;
    // Shown now: the last to be let go. Where that cannot be written
    // down, it goes as early as it would have.
    if let Ok(file) = File::options().write(true).open(&path) {
        let _ = file.set_modified(SystemTime::now());
    }
    Some(shape)
}

/// How many shapes `folder` keeps, once the least lately shown beyond
/// [`MOST_KEPT`] and what runs that ended left half written are gone.
/// Listed when the reader starts: [`save`] keeps the count after.
pub(super) fn count(folder: &Path) -> usize {
    match prune(folder, MOST_KEPT, SLACK) {
        Ok(kept) => kept,
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                eprintln!("Waveform cache listing failed: {error}");
            }
            0
        }
    }
}

/// Keeps `shape` as that of `source` in `folder`, which `kept` shapes
/// were counted in ([`count`]), and lets the least lately shown go once
/// there are too many: only then is the folder listed.
pub(super) fn save(
    folder: &Path,
    source: &Source,
    shape: &Shape,
    kept: &mut usize,
) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let mut bytes = Vec::with_capacity(MAGIC.len() + 2 * BUCKETS);
    bytes.extend(MAGIC);
    for level in shape.levels() {
        bytes.extend(level.to_le_bytes());
    }
    // Whole or not at all: a run that is killed leaves no half of one
    // under its name, and what it leaves beside it a listing removes.
    let path = folder.join(name(source));
    let writing = path.with_extension(format!("{}.{PART}", std::process::id()));
    fs::write(&writing, bytes)?;
    if let Err(error) = fs::rename(&writing, &path) {
        let _ = fs::remove_file(&writing);
        return Err(error);
    }
    // One more even where it took the place of one: the folder is then
    // listed, and counted again, a little early.
    *kept += 1;
    if *kept > MOST_KEPT {
        *kept = prune(folder, MOST_KEPT, SLACK)?;
    }
    Ok(())
}

/// Lets the least lately shown shapes of `folder` go, down to `slack`
/// fewer than `most`, once there are more than `most`, and removes what
/// was left half written ([`ABANDONED`]). What is neither is left alone.
/// Returns how many shapes are left.
fn prune(folder: &Path, most: usize, slack: usize) -> io::Result<usize> {
    let mut kept = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let part = match path.extension().and_then(|extension| extension.to_str()) {
            Some(EXTENSION) => false,
            Some(PART) => true,
            _ => continue,
        };
        let modified = entry.metadata().and_then(|metadata| metadata.modified());
        if part {
            let abandoned = modified
                .as_ref()
                .is_ok_and(|when| when.elapsed().is_ok_and(|age| age > ABANDONED));
            if abandoned {
                let _ = fs::remove_file(path);
            }
            continue;
        }
        kept.push((modified.unwrap_or(SystemTime::UNIX_EPOCH), path));
    }
    if kept.len() <= most {
        return Ok(kept.len());
    }
    kept.sort();
    let left = most.saturating_sub(slack);
    let going = kept.len() - left;
    for (_, path) in kept.into_iter().take(going) {
        let _ = fs::remove_file(path);
    }
    Ok(left)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tempfile::tempdir;

    use super::*;

    fn source(path: &str, size: u64, modified_ns: i64) -> Source {
        Source {
            path: PathBuf::from(path),
            size,
            modified_ns,
        }
    }

    /// A shape that rises by `step` a level.
    fn shape(step: u16) -> Shape {
        Shape::of((0..BUCKETS as u16).map(|level| level * step).collect()).unwrap()
    }

    /// Says `path` was last shown `seconds` after 2001.
    fn shown_at(path: &Path, seconds: u64) {
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000 + seconds);
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(when).unwrap();
    }

    fn shapes_in(folder: &Path) -> usize {
        fs::read_dir(folder)
            .unwrap()
            .filter(|entry| {
                let path = entry.as_ref().unwrap().path();
                path.extension()
                    .is_some_and(|extension| extension == EXTENSION)
            })
            .count()
    }

    #[test]
    fn a_shape_is_named_by_its_files_path_size_and_time() {
        let song = source("/music/song.flac", 1_000, 5);
        assert_eq!(name(&song), name(&source("/music/song.flac", 1_000, 5)));
        // 32 hex digits, and nothing of the path.
        let named = name(&song);
        assert_eq!(named.len(), 2 * NAME_BYTES + 1 + EXTENSION.len());
        assert!(named.ends_with(".wave"));
        assert!(!named.contains("song"));

        let others = [
            source("/music/song2.flac", 1_000, 5),
            source("/music/song.flac", 1_001, 5),
            source("/music/song.flac", 1_000, 6),
            // What ends a path keeps it apart from its size.
            source("/music/song.flac\u{1}", 0, 5),
        ];
        for other in &others {
            assert_ne!(name(&song), name(other), "{other:?}");
        }
    }

    #[test]
    fn a_shape_kept_is_read_again_for_the_same_file_only() {
        let directory = tempdir().unwrap();
        let folder = directory.path().join("nested/waveforms");
        let song = source("/music/song.flac", 1_000, 5);
        assert_eq!(load(&folder, &song), None);

        let mut kept = 0;
        save(&folder, &song, &shape(3), &mut kept).unwrap();
        assert_eq!(load(&folder, &song), Some(shape(3)));
        // Written again since: its shape is not the one kept.
        assert_eq!(load(&folder, &source("/music/song.flac", 1_000, 6)), None);
        assert_eq!(load(&folder, &source("/music/song.flac", 999, 5)), None);
        assert_eq!(load(&folder, &source("/music/other.flac", 1_000, 5)), None);

        // Kept again, the newer one is what is read; nothing half written
        // is left beside it.
        save(&folder, &song, &shape(7), &mut kept).unwrap();
        assert_eq!(load(&folder, &song), Some(shape(7)));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    }

    #[test]
    fn what_is_no_shape_is_not_read_as_one() {
        let directory = tempdir().unwrap();
        let folder = directory.path();
        let song = source("/music/song.flac", 1_000, 5);
        save(folder, &song, &shape(1), &mut 0).unwrap();
        let path = folder.join(name(&song));
        let whole = fs::read(&path).unwrap();
        assert_eq!(whole.len(), MAGIC.len() + 2 * BUCKETS);

        // Cut short, too long, of another version, and empty.
        fs::write(&path, &whole[..whole.len() - 1]).unwrap();
        assert_eq!(load(folder, &song), None);
        fs::write(&path, [whole.as_slice(), &[0, 0]].concat()).unwrap();
        assert_eq!(load(folder, &song), None);
        let mut later = whole.clone();
        later[7] = b'2';
        fs::write(&path, later).unwrap();
        assert_eq!(load(folder, &song), None);
        fs::write(&path, b"").unwrap();
        assert_eq!(load(folder, &song), None);

        fs::write(&path, whole).unwrap();
        assert_eq!(load(folder, &song), Some(shape(1)));
    }

    #[test]
    fn the_least_lately_shown_go_once_there_are_too_many() {
        let directory = tempdir().unwrap();
        let folder = directory.path();
        let songs: Vec<Source> = (0..10)
            .map(|id| source("/music/song.flac", id, 5))
            .collect();
        let mut kept = 0;
        for (at, song) in songs.iter().enumerate() {
            save(folder, song, &shape(1), &mut kept).unwrap();
            shown_at(&folder.join(name(song)), at as u64);
        }
        fs::write(folder.join("notes.txt"), b"not a shape").unwrap();

        // As many as may be kept: none goes.
        assert_eq!(prune(folder, 10, 3).unwrap(), 10);
        assert_eq!(shapes_in(folder), 10);

        // The first is shown again, and is the newest now.
        assert!(load(folder, &songs[0]).is_some());
        // One too many: down to three fewer than the most, oldest first.
        assert_eq!(prune(folder, 9, 3).unwrap(), 6);
        assert_eq!(shapes_in(folder), 6);
        for (at, song) in songs.iter().enumerate() {
            let kept = folder.join(name(song)).exists();
            assert_eq!(kept, at == 0 || at >= 5, "song {at}");
        }
        assert!(folder.join("notes.txt").exists());
    }

    #[test]
    fn what_a_run_left_half_written_goes_and_what_is_being_written_stays() {
        let directory = tempdir().unwrap();
        let folder = directory.path();
        save(folder, &source("/music/song.flac", 1, 5), &shape(1), &mut 0).unwrap();
        let left = folder.join(format!("{}.1.{PART}", "a".repeat(2 * NAME_BYTES)));
        let writing = folder.join(format!("{}.2.{PART}", "b".repeat(2 * NAME_BYTES)));
        fs::write(&left, b"half").unwrap();
        fs::write(&writing, b"half").unwrap();
        shown_at(&left, 0);

        assert_eq!(count(folder), 1);
        assert!(!left.exists());
        assert!(writing.exists());
        assert_eq!(shapes_in(folder), 1);
    }
}
