//! How late this device's output is, as its user set it for the rooms it
//! listens to: headphones without a wire take a moment the player cannot
//! know of, and a room's track is then heard that much after the others
//! hear it. Kept beside the workspace as a line of text.

use std::fs;
use std::path::{Path, PathBuf};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-room-delay-v1";
/// The delay that can be set, either way, in milliseconds; and how far a
/// press moves it.
pub(super) const MOST: i32 = 400;
pub(super) const STEP: i32 = 10;

/// What the user set last; none at first.
pub(super) fn saved() -> i32 {
    match load_from(&delay_path()) {
        Ok(delay) => delay.unwrap_or(0),
        Err(error) => {
            eprintln!("Room delay restore failed: {error}");
            0
        }
    }
}

/// Keeps the delay for the next launch.
pub(super) fn save(delay: i32) {
    if let Err(error) = save_to(&delay_path(), delay) {
        eprintln!("Room delay save failed: {error}");
    }
}

fn delay_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/room-delay-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<i32>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<i32> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown room delay header".into());
    }
    let delay: i32 = lines
        .next()
        .and_then(|line| line.strip_prefix("milliseconds="))
        .ok_or("missing milliseconds line")?
        .parse()?;
    Ok(delay.clamp(-MOST, MOST))
}

fn save_to(path: &Path, delay: i32) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{HEADER}\nmilliseconds={delay}\n"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_delay_round_trips_and_is_no_more_than_can_be_set() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nested/delay.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        for delay in [0, 150, -40] {
            save_to(&path, delay).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(delay));
        }
        assert_eq!(parse(&format!("{HEADER}\nmilliseconds=9000\n")).unwrap(), MOST);
        assert!(parse("618player-room-delay-v9\nmilliseconds=10\n").is_err());
        assert!(parse(&format!("{HEADER}\nmilliseconds=soon\n")).is_err());
        assert!(parse(&format!("{HEADER}\n")).is_err());
    }
}
