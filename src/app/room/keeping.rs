//! Whether the guests of a room this player hosts may keep what plays in
//! it: the user's choice in Settings, kept beside the workspace as a line
//! of text.

use std::path::PathBuf;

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

/// What the user chose last; at first, that they may.
pub(super) fn saved() -> bool {
    match CHOICE.load_from(&keeping_path()) {
        Ok(keeping) => keeping.unwrap_or(true),
        Err(error) => {
            eprintln!("Room keeping restore failed: {error}");
            true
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
    fn the_choice_round_trips_and_a_new_file_lets_guests_keep() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nested/keeping.txt");
        assert_eq!(CHOICE.load_from(&path).unwrap(), None);
        for keeping in [false, true] {
            CHOICE.save_to(&path, keeping).unwrap();
            assert_eq!(CHOICE.load_from(&path).unwrap(), Some(keeping));
        }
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
