//! What this player calls itself in a room: what the user typed, kept
//! beside the workspace as a line of text.

use std::fs;
use std::path::{Path, PathBuf};

use super::{kept, MOST_NAME};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-room-v1";

/// The name the user typed last; none at first.
pub(super) fn saved() -> String {
    match load_from(&name_path()) {
        Ok(name) => name.unwrap_or_default(),
        Err(error) => {
            eprintln!("Room name restore failed: {error}");
            String::new()
        }
    }
}

/// Keeps `name` for the next launch.
pub(super) fn save(name: &str) {
    if let Err(error) = save_to(&name_path(), name) {
        eprintln!("Room name save failed: {error}");
    }
}

fn name_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/room-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<String>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<String> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown room header".into());
    }
    let name = lines
        .next()
        .and_then(|line| line.strip_prefix("name="))
        .ok_or("missing name line")?;
    Ok(kept(name, MOST_NAME))
}

fn save_to(path: &Path, name: &str) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // On its one line, whatever was typed.
    let name = kept(name, MOST_NAME);
    fs::write(path, format!("{HEADER}\nname={name}\n"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn the_name_round_trips_on_its_one_line() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/room.txt");
        assert_eq!(load_from(&path).unwrap(), None);

        for name in ["", "Ada", " Ada of the = sign "] {
            save_to(&path, name).unwrap();
            assert_eq!(load_from(&path).unwrap().as_deref(), Some(name));
        }
        save_to(&path, "Ada\nname=Eve").unwrap();
        assert_eq!(load_from(&path).unwrap().as_deref(), Some("Adaname=Eve"));

        assert_eq!(parse(&format!("{HEADER}\nname={}\n", "a".repeat(99))).unwrap().len(), MOST_NAME);
        assert!(parse("618player-room-v9\nname=Ada\n").is_err());
        assert!(parse(&format!("{HEADER}\n")).is_err());
    }
}
