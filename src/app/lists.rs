//! How the lists of tracks are drawn: the user's choices, kept beside the
//! workspace as a few lines of text, a choice a line. A line this version
//! does not know is passed over, and one that is missing is the default.

use std::fs;
use std::path::{Path, PathBuf};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-lists-v1";

/// How much a row of a list shows of its track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Density {
    /// A line of text, as short as it reads.
    Compact,
    /// Taller, with the track's cover in front.
    #[default]
    Detailed,
}

impl Density {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Detailed => "Detailed",
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Detailed => "detailed",
        }
    }

    fn from_slug(slug: &str) -> Option<Self> {
        [Self::Compact, Self::Detailed]
            .into_iter()
            .find(|density| density.slug() == slug)
    }
}

/// What the user chose of the lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Preferences {
    pub(super) density: Density,
}

/// What the user chose last, or the defaults.
pub(super) fn saved() -> Preferences {
    match load_from(&choice_path()) {
        Ok(preferences) => preferences.unwrap_or_default(),
        Err(error) => {
            eprintln!("List preferences restore failed: {error}");
            Preferences::default()
        }
    }
}

/// Keeps `preferences` for the next launch.
pub(super) fn save(preferences: Preferences) {
    if let Err(error) = save_to(&choice_path(), preferences) {
        eprintln!("List preferences save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/lists-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<Preferences>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<Preferences> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown lists header".into());
    }
    let mut preferences = Preferences::default();
    for line in lines {
        if let Some(slug) = line.strip_prefix("density=") {
            preferences.density = Density::from_slug(slug).ok_or("unknown density")?;
        }
    }
    Ok(preferences)
}

fn format(preferences: Preferences) -> String {
    format!("{HEADER}\ndensity={}\n", preferences.density.slug())
}

fn save_to(path: &Path, preferences: Preferences) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format(preferences))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn the_choices_round_trip_and_a_new_file_is_the_defaults() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/lists.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        assert_eq!(Preferences::default().density, Density::Detailed);

        for density in [Density::Compact, Density::Detailed] {
            let preferences = Preferences { density };
            save_to(&path, preferences).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(preferences));
        }
    }

    #[test]
    fn unknown_lines_are_passed_over_and_unknown_choices_are_not() {
        assert_eq!(
            parse(&format!("{HEADER}\n")).unwrap(),
            Preferences::default()
        );
        assert_eq!(
            parse(&format!("{HEADER}\nlater=thing\ndensity=compact\n")).unwrap(),
            Preferences {
                density: Density::Compact
            }
        );
        assert!(parse(&format!("{HEADER}\ndensity=roomy\n")).is_err());
        assert!(parse("618player-lists-v9\ndensity=compact\n").is_err());
    }
}
