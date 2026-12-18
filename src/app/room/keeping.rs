//! Whether the guests of a room this player hosts may keep what plays in
//! it: the user's choice in Settings, kept beside the workspace as a line
//! of text.

use std::fs;
use std::path::{Path, PathBuf};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-room-keeping-v1";

/// What the user chose last; at first, that they may.
pub(super) fn saved() -> bool {
    match load_from(&keeping_path()) {
        Ok(keeping) => keeping.unwrap_or(true),
        Err(error) => {
            eprintln!("Room keeping restore failed: {error}");
            true
        }
    }
}

/// Keeps the choice for the next launch.
pub(super) fn save(keeping: bool) {
    if let Err(error) = save_to(&keeping_path(), keeping) {
        eprintln!("Room keeping save failed: {error}");
    }
}

fn keeping_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/room-keeping-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<bool>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<bool> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown room keeping header".into());
    }
    match lines.next().and_then(|line| line.strip_prefix("guests=")) {
        Some("keep") => Ok(true),
        Some("listen") => Ok(false),
        _ => Err("missing guests line".into()),
    }
}

fn save_to(path: &Path, keeping: bool) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let guests = if keeping { "keep" } else { "listen" };
    fs::write(path, format!("{HEADER}\nguests={guests}\n"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_round_trips_and_a_new_file_lets_guests_keep() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nested/keeping.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        for keeping in [false, true] {
            save_to(&path, keeping).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(keeping));
        }
        assert!(parse("618player-room-keeping-v9\nguests=keep\n").is_err());
        assert!(parse(&format!("{HEADER}\nguests=all\n")).is_err());
        assert!(parse(&format!("{HEADER}\n")).is_err());
    }
}
