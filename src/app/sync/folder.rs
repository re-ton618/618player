//! The folder of the library that songs another device sends are put in,
//! where there are several: the user's choice, kept beside the workspace as
//! a few lines of text. It is this device's own, and in no backup.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const HEADER: &str = "618player-sync-v1";

/// The folder the user chose last, if any.
pub(super) fn saved() -> Option<PathBuf> {
    load_from(&choice_path()).unwrap_or_else(|error| {
        eprintln!("Sync folder restore failed: {error}");
        None
    })
}

/// Keeps `folder` for the next launch.
pub(in crate::app) fn save(folder: &Path) {
    if let Err(error) = save_to(&choice_path(), folder) {
        eprintln!("Sync folder save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/sync-v1.txt")
}

fn load_from(path: &Path) -> io::Result<Option<PathBuf>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err(io::Error::other("unknown sync folder header"));
    }
    Ok(lines.find_map(|line| line.strip_prefix("folder=")).map(PathBuf::from))
}

fn save_to(path: &Path, folder: &Path) -> io::Result<()> {
    // One whose name is no text, or two lines of it, is chosen again.
    let Some(folder) = folder.to_str().filter(|folder| !folder.contains(['\n', '\r'])) else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{HEADER}\nfolder={folder}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_round_trips_and_a_new_file_has_none() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested/sync.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        save_to(&path, Path::new("/music/a=b c")).unwrap();
        assert_eq!(load_from(&path).unwrap(), Some(PathBuf::from("/music/a=b c")));
        save_to(&path, Path::new("/music/a\nb")).unwrap();
        assert_eq!(load_from(&path).unwrap(), Some(PathBuf::from("/music/a=b c")));
        fs::write(&path, "618player-sync-v9\nfolder=/x\n").unwrap();
        assert!(load_from(&path).is_err());
    }
}
