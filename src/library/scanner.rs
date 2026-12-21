use std::cmp::Ordering;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use walkdir::WalkDir;

const SUPPORTED_EXTENSIONS: &[&str] = &[
    "aac", "aif", "aiff", "flac", "m4a", "mp3", "ogg", "opus", "wav", "wma",
];

#[derive(Debug, Clone)]
pub(super) struct DiscoveredTrack {
    pub(super) path: PathBuf,
    pub(super) relative_path: PathBuf,
    pub(super) size: u64,
    pub(super) modified_ns: i64,
    pub(super) file_identity: Option<String>,
}

/// Whether a file's identity comes with what the walk has of it anyway.
/// Where it does not it takes an open of the file, which [`scan`] spares
/// the files it is told are known.
const IDENTITY_COMES_WITH_THE_WALK: bool = cfg!(not(windows));

/// Every supported file under `directory`, which is the library folder
/// `root` or a folder inside it. What cannot be read is left out, and a
/// `directory` that is gone holds nothing.
///
/// Size and time are what the folder's listing says of the file, which on
/// Windows takes no open of it. The listing can lag behind a file that is
/// still being written; the watcher has the folder scanned again once the
/// writes go quiet.
///
/// The identity does take an open there, so a file that `known` answers
/// for, asked with its path, size and time, is left without one: whoever
/// knows it has its identity from an earlier scan. That gives up seeing
/// another file put at a known path that is as large and as old to the
/// 100 ns. It is taken for the file that was there until it changes.
pub(super) fn scan(
    root: &Path,
    directory: &Path,
    known: impl Fn(&Path, u64, i64) -> bool,
) -> Vec<DiscoveredTrack> {
    let mut tracks = Vec::new();
    for result in WalkDir::new(directory).follow_links(false).min_depth(1) {
        let entry = match result {
            Ok(entry) => entry,
            Err(error) => {
                // A folder that is gone is what the scan is here to find.
                if error.depth() > 0 {
                    eprintln!("Library scan skipped an entry: {error}");
                }
                continue;
            }
        };
        if !entry.file_type().is_file() || !is_supported_audio(entry.path()) {
            continue;
        }
        // Links are not followed, so this is the entry's own: on Windows
        // what the listing returned, elsewhere one `lstat`.
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let path = entry.into_path();
        let Ok(relative_path) = path.strip_prefix(root) else {
            continue;
        };
        let relative_path = relative_path.to_path_buf();
        let (size, modified_ns) = (metadata.len(), modified_ns(&metadata));
        let file_identity = (IDENTITY_COMES_WITH_THE_WALK || !known(&path, size, modified_ns))
            .then(|| file_identity(&path, &metadata))
            .flatten();

        tracks.push(DiscoveredTrack {
            path,
            relative_path,
            size,
            modified_ns,
            file_identity,
        });
    }

    tracks.sort_by(|left, right| {
        compare_ascii_case_insensitive(&left.relative_path, &right.relative_path)
            .then_with(|| left.relative_path.cmp(&right.relative_path))
    });
    tracks
}

/// How large the file at `path` is and when it was last written, as a
/// scan tells them of a track ([`DiscoveredTrack`]); none when no file is
/// there.
pub(crate) fn fingerprint(path: &Path) -> Option<(u64, i64)> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    metadata
        .is_file()
        .then(|| (metadata.len(), modified_ns(&metadata)))
}

/// When the file was last written, in nanoseconds since 1970, and 0 when
/// that is not told.
pub(crate) fn modified_ns(metadata: &Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| {
            duration.as_nanos().min(i64::MAX as u128) as i64
        })
}

/// What names the file itself rather than where it is, so that a renamed
/// or moved file is known again: the device and the inode.
#[cfg(unix)]
pub(super) fn file_identity(_path: &Path, metadata: &Metadata) -> Option<String> {
    use std::os::unix::fs::MetadataExt;

    Some(format!("{}:{}", metadata.dev(), metadata.ino()))
}

/// What names the file itself rather than where it is, so that a renamed
/// or moved file is known again: the volume's serial number and the
/// file's index on it. NTFS keeps the index through renames and moves
/// within the volume and does not hand it to another file; FAT and exFAT
/// make one up from where the file's entry is, which a rename may change.
#[cfg(windows)]
pub(super) fn file_identity(path: &Path, _metadata: &Metadata) -> Option<String> {
    let handle = winapi_util::Handle::from_path_any(path).ok()?;
    let information = winapi_util::file::information(&handle).ok()?;
    let index = information.file_index();
    (index != 0).then(|| format!("{:x}:{index:x}", information.volume_serial_number()))
}

#[cfg(not(any(unix, windows)))]
pub(super) fn file_identity(_path: &Path, _metadata: &Metadata) -> Option<String> {
    None
}

pub(super) fn supports_embedded_metadata(path: &Path) -> bool {
    !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("wma"))
}

pub(super) fn is_supported_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            SUPPORTED_EXTENSIONS
                .iter()
                .any(|supported| extension.eq_ignore_ascii_case(supported))
        })
}

/// `path` as the file system tells paths apart: Windows does not mind
/// their case, so there two spellings of one path give one key.
pub(super) fn path_key(path: &Path) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    } else {
        path.to_path_buf()
    }
}

/// Whether `path` is `directory` or somewhere under it.
pub(super) fn is_within(path: &Path, directory: &Path) -> bool {
    path_key(path).starts_with(path_key(directory))
}

fn compare_ascii_case_insensitive(left: &Path, right: &Path) -> Ordering {
    left.as_os_str()
        .to_string_lossy()
        .bytes()
        .map(|byte| byte.to_ascii_lowercase())
        .cmp(
            right
                .as_os_str()
                .to_string_lossy()
                .bytes()
                .map(|byte| byte.to_ascii_lowercase()),
        )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    /// A scan for a library that knows none of the files.
    fn scan(root: &Path, directory: &Path) -> Vec<DiscoveredTrack> {
        super::scan(root, directory, |_, _, _| false)
    }

    #[test]
    fn accepts_supported_extensions_case_insensitively() {
        for path in [
            "track.flac",
            "track.MP3",
            "track.Wav",
            "track.ogg",
            "track.OPUS",
            "track.m4a",
            "track.AAC",
            "track.wma",
        ] {
            assert!(is_supported_audio(Path::new(path)), "rejected {path}");
        }
    }

    #[test]
    fn wma_uses_fallback_metadata() {
        assert!(!supports_embedded_metadata(Path::new("track.wma")));
        assert!(supports_embedded_metadata(Path::new("track.flac")));
    }

    #[test]
    fn recursively_discovers_fingerprinted_supported_files() -> std::io::Result<()> {
        let root = tempdir()?;
        let nested = root.path().join("Artist").join("Album");
        fs::create_dir_all(&nested)?;
        fs::write(root.path().join("z-last.MP3"), [1, 2, 3])?;
        fs::write(nested.join("A-first.flac"), [1])?;
        fs::write(nested.join("cover.jpg"), [])?;

        let tracks = scan(root.path(), root.path());

        assert_eq!(tracks.len(), 2);
        assert_eq!(
            tracks[0].relative_path,
            PathBuf::from("Artist").join("Album").join("A-first.flac")
        );
        assert_eq!(tracks[0].size, 1);
        assert!(tracks[0].path.is_absolute());
        #[cfg(any(unix, windows))]
        assert!(tracks[0].file_identity.is_some());
        assert_eq!(tracks[1].relative_path, PathBuf::from("z-last.MP3"));

        Ok(())
    }

    #[test]
    fn a_folder_inside_the_root_is_scanned_with_paths_from_the_root() -> std::io::Result<()> {
        let root = tempdir()?;
        let album = root.path().join("Artist").join("Album");
        fs::create_dir_all(&album)?;
        fs::write(album.join("1.flac"), [1])?;
        fs::write(root.path().join("elsewhere.flac"), [1])?;

        let tracks = scan(root.path(), &album);

        assert_eq!(tracks.len(), 1);
        assert_eq!(
            tracks[0].relative_path,
            PathBuf::from("Artist").join("Album").join("1.flac")
        );
        assert!(scan(root.path(), &root.path().join("gone")).is_empty());
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn a_file_keeps_its_identity_when_renamed_and_moved() -> std::io::Result<()> {
        let root = tempdir()?;
        let other = root.path().join("other");
        fs::create_dir(&other)?;
        fs::write(root.path().join("old.flac"), [1, 2])?;
        fs::write(root.path().join("bystander.flac"), [1, 2])?;
        let before = scan(root.path(), root.path());
        let identity = |tracks: &[DiscoveredTrack], name: &str| {
            tracks
                .iter()
                .find(|track| track.path.file_name().is_some_and(|file| file == name))
                .and_then(|track| track.file_identity.clone())
                .unwrap_or_else(|| panic!("{name} has an identity"))
        };

        fs::rename(root.path().join("old.flac"), other.join("new.flac"))?;
        let after = scan(root.path(), root.path());

        assert_eq!(identity(&before, "old.flac"), identity(&after, "new.flac"));
        assert_ne!(
            identity(&after, "new.flac"),
            identity(&after, "bystander.flac")
        );
        Ok(())
    }

    #[test]
    fn the_listing_says_of_a_file_what_the_file_says_of_itself() -> std::io::Result<()> {
        let root = tempdir()?;
        let nested = root.path().join("Artist");
        fs::create_dir(&nested)?;
        let paths = [root.path().join("1.flac"), nested.join("2.flac")];
        fs::write(&paths[0], [1, 2, 3])?;
        fs::write(&paths[1], [])?;

        let tracks = scan(root.path(), root.path());

        assert_eq!(tracks.len(), paths.len());
        for (track, path) in tracks.iter().zip(&paths) {
            let metadata = path.metadata()?;
            assert_eq!(&track.path, path);
            assert_eq!(track.size, metadata.len());
            assert_eq!(track.modified_ns, modified_ns(&metadata));
            assert_ne!(track.modified_ns, 0);
        }
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn a_known_file_is_left_without_an_identity_where_that_takes_an_open() -> std::io::Result<()> {
        let root = tempdir()?;
        fs::write(root.path().join("known.flac"), [1, 2])?;
        fs::write(root.path().join("new.flac"), [1, 2, 3])?;
        let asked = std::cell::RefCell::new(Vec::new());

        let tracks = super::scan(root.path(), root.path(), |path, size, modified_ns| {
            asked
                .borrow_mut()
                .push((path.to_path_buf(), size, modified_ns));
            path.ends_with("known.flac")
        });

        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].relative_path, PathBuf::from("known.flac"));
        assert_eq!(
            tracks[0].file_identity.is_some(),
            IDENTITY_COMES_WITH_THE_WALK
        );
        assert!(tracks[1].file_identity.is_some());
        // Asked with what the scan tells of the file, and only where the
        // answer spares an open.
        let mut asked = asked.into_inner();
        asked.sort();
        let told: Vec<_> = tracks
            .iter()
            .map(|track| (track.path.clone(), track.size, track.modified_ns))
            .collect();
        assert_eq!(
            asked,
            if IDENTITY_COMES_WITH_THE_WALK {
                Vec::new()
            } else {
                told
            }
        );
        Ok(())
    }

    #[test]
    fn paths_are_within_their_folders_whole_names_only() {
        assert!(is_within(Path::new("/music/a/1.flac"), Path::new("/music")));
        assert!(is_within(Path::new("/music"), Path::new("/music")));
        assert!(!is_within(Path::new("/music2/1.flac"), Path::new("/music")));
        assert_eq!(
            is_within(Path::new("/Music/1.flac"), Path::new("/music")),
            cfg!(windows)
        );
    }
}
