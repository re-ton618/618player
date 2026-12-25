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

const TO_TRASH_ASKING: &str = if cfg!(windows) {
    "Move to Recycle Bin\u{2026}"
} else {
    "Move to Trash\u{2026}"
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

    /// What the question before it is answered with.
    pub(super) const fn verb(self) -> &'static str {
        match self {
            Self::Trash => "Move",
            Self::Permanent => "Delete",
        }
    }

    /// What the menu of so many songs offers for their files: the move to
    /// the trash, or the deletion for good, which asks first, as either
    /// does for more than one.
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "a phone deletes no files")
    )]
    pub(super) const fn action(self, files: usize) -> &'static str {
        match self {
            Self::Trash if files > 1 => TO_TRASH_ASKING,
            Self::Trash => TO_TRASH,
            Self::Permanent => "Delete from Disk\u{2026}",
        }
    }
}

/// A track's file that is to be deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct File {
    pub(super) track: i64,
    pub(super) path: PathBuf,
    pub(super) title: String,
}

/// What is asked before `files` are deleted as `mode` says, and what is
/// said under it; nothing for one that goes to the trash.
pub(super) fn question(files: &[File], mode: Mode) -> Option<(String, String)> {
    let trash = if cfg!(windows) { "Recycle Bin" } else { "Trash" };
    let count = files.len();
    match (files, mode) {
        ([] | [_], Mode::Trash) => None,
        ([file], Mode::Permanent) => Some((
            format!("Delete \u{201c}{}\u{201d} from disk?", file.title),
            "The file is deleted for good; it cannot be taken back.".to_owned(),
        )),
        (_, Mode::Trash) => Some((
            format!("Move {count} files to the {trash}?"),
            format!("They can be taken back from the {trash}."),
        )),
        (_, Mode::Permanent) => Some((
            format!("Delete {count} files from disk?"),
            "The files are deleted for good; they cannot be taken back.".to_owned(),
        )),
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
    fn several_files_are_asked_about_once_by_how_many_they_are() {
        let files: Vec<File> = (0..3)
            .map(|track| File {
                track,
                path: PathBuf::from("/music/a.flac"),
                title: "A".to_owned(),
            })
            .collect();
        assert_eq!(question(&files[..1], Mode::Trash), None);
        let asked = |count: usize, mode| question(&files[..count], mode).unwrap().0;
        assert_eq!(asked(1, Mode::Permanent), "Delete \u{201c}A\u{201d} from disk?");
        assert_eq!(asked(3, Mode::Permanent), "Delete 3 files from disk?");
        assert!(asked(3, Mode::Trash).starts_with("Move 3 files to the "));
    }

    #[test]
    fn the_menu_asks_before_deleting_for_good() {
        assert_eq!(Mode::Permanent.action(1), "Delete from Disk\u{2026}");
        assert_eq!(Mode::Permanent.label(), "Delete permanently");
        let trash = if cfg!(windows) {
            "Move to Recycle Bin"
        } else {
            "Move to Trash"
        };
        assert_eq!(Mode::Trash.action(1), trash);
        // Several files are asked about wherever they go.
        assert_eq!(Mode::Trash.action(2), format!("{trash}\u{2026}"));
        assert_eq!(Mode::Trash.label(), trash);
    }
}
