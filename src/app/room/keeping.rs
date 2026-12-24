//! Whether the guests of a room this player hosts may keep what plays in
//! it: the user's choice, in Settings and where a room is opened, kept
//! beside the workspace as a line of text.

use std::path::{Path, PathBuf};

use crate::settings::YesOrNo;

const HEADER: &str = "618player-room-keeping-v1";
/// The choice's file: whether the guests keep what plays or only listen.
const CHOICE: YesOrNo = YesOrNo {
    header: HEADER,
    key: "guests",
    yes: "keep",
    no: "listen",
    called: "room keeping",
};

/// What the user chose last; at first, that they only listen.
pub(super) fn saved() -> bool {
    saved_at(&keeping_path())
}

/// The choice in the file at `path`. Without one, or with one that cannot
/// be read, the host's files are not given away.
fn saved_at(path: &Path) -> bool {
    match CHOICE.load_from(path) {
        Ok(keeping) => keeping.unwrap_or(false),
        Err(error) => {
            eprintln!("Room keeping restore failed: {error}");
            false
        }
    }
}

/// Keeps the choice for the next launch.
pub(super) fn save(keeping: bool) {
    if let Err(error) = CHOICE.save_to(&keeping_path(), keeping) {
        eprintln!("Room keeping save failed: {error}");
    }
}

fn keeping_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/room-keeping-v1.txt")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guests_only_listen_until_the_user_chose_and_a_choice_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nested/keeping.txt");
        assert!(!saved_at(&path));
        for keeping in [false, true] {
            CHOICE.save_to(&path, keeping).unwrap();
            assert_eq!(saved_at(&path), keeping);
        }
        // A file that says nothing this player knows gives nothing away.
        std::fs::write(&path, "618player-room-keeping-v9\nguests=keep\n").unwrap();
        assert!(!saved_at(&path));
        assert!(CHOICE.parse("618player-room-keeping-v9\nguests=keep\n").is_err());
        assert!(CHOICE.parse(&format!("{HEADER}\nguests=all\n")).is_err());
        assert!(CHOICE.parse(&format!("{HEADER}\n")).is_err());
    }

    #[test]
    fn the_choice_is_written_and_read_as_the_file_has_always_been() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("keeping.txt");
        for (keeping, written) in [
            (true, "618player-room-keeping-v1\nguests=keep\n"),
            (false, "618player-room-keeping-v1\nguests=listen\n"),
        ] {
            CHOICE.save_to(&path, keeping).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), written.as_bytes());
            assert_eq!(CHOICE.parse(written).unwrap(), keeping);
        }
    }
}
