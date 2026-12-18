//! How a track's file is deleted: to the system's trash, where it can be
//! taken back from, or off the disk for good. The user's choice, kept
//! beside the workspace as a few lines of text; a line this version does
//! not know is passed over, and one that is missing is the default.

use std::fs;
use std::path::{Path, PathBuf};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-deletion-v1";

/// Moving a file to the system's trash, as the system calls it.
const TO_TRASH: &str = if cfg!(windows) {
    "Move to Recycle Bin"
} else {
    "Move to Trash"
};

/// Where a file the user deletes goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Mode {
    /// To the Recycle Bin (Windows) or the Trash, at once.
    #[default]
    Trash,
    /// Off the disk for good, once the user is sure.
    Permanent,
}

impl Mode {
    const ALL: [Self; 2] = [Self::Trash, Self::Permanent];

    const fn slug(self) -> &'static str {
        match self {
            Self::Trash => "trash",
            Self::Permanent => "permanent",
        }
    }

    /// The choice in Settings: "Move to Trash" ("Move to Recycle Bin" on
    /// Windows) or "Delete permanently".
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "a phone deletes no files")
    )]
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Trash => TO_TRASH,
            Self::Permanent => "Delete permanently",
        }
    }

    /// What a track's menu offers: the move to the trash, or the deletion
    /// that asks first.
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "a phone deletes no files")
    )]
    pub(super) const fn action(self) -> &'static str {
        match self {
            Self::Trash => TO_TRASH,
            Self::Permanent => "Delete from Disk\u{2026}",
        }
    }
}

/// How the user had files deleted last, or the default.
pub(super) fn saved() -> Mode {
    match load_from(&choice_path()) {
        Ok(mode) => mode.unwrap_or_default(),
        Err(error) => {
            eprintln!("Deletion choice restore failed: {error}");
            Mode::default()
        }
    }
}

/// Keeps `mode` for the next launch.
pub(super) fn save(mode: Mode) {
    if let Err(error) = save_to(&choice_path(), mode) {
        eprintln!("Deletion choice save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/deletion-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<Mode>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<Mode> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown deletion header".into());
    }
    let mut mode = Mode::default();
    for line in lines {
        if let Some(("mode", slug)) = line.split_once('=') {
            mode = Mode::ALL
                .into_iter()
                .find(|mode| mode.slug() == slug)
                .ok_or("unknown deletion mode")?;
        }
    }
    Ok(mode)
}

fn text(mode: Mode) -> String {
    format!("{HEADER}\nmode={}\n", mode.slug())
}

fn save_to(path: &Path, mode: Mode) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text(mode))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn the_choice_round_trips_and_a_new_file_is_the_trash() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/deletion.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        assert_eq!(Mode::default(), Mode::Trash);

        for mode in Mode::ALL {
            save_to(&path, mode).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(mode));
        }
    }

    #[test]
    fn unknown_lines_are_passed_over_and_unknown_modes_are_not() {
        assert_eq!(parse(&format!("{HEADER}\n")).unwrap(), Mode::Trash);
        assert_eq!(
            parse(&format!("{HEADER}\nlater=thing\nmode=permanent\n")).unwrap(),
            Mode::Permanent
        );
        assert!(parse(&format!("{HEADER}\nmode=shred\n")).is_err());
        assert!(parse("618player-deletion-v9\nmode=trash\n").is_err());
    }

    #[test]
    fn the_menu_asks_before_deleting_for_good() {
        assert_eq!(Mode::Permanent.action(), "Delete from Disk\u{2026}");
        assert_eq!(Mode::Permanent.label(), "Delete permanently");
        let trash = if cfg!(windows) {
            "Move to Recycle Bin"
        } else {
            "Move to Trash"
        };
        assert_eq!(Mode::Trash.action(), trash);
        assert_eq!(Mode::Trash.label(), trash);
    }
}
