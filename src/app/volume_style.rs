//! How the playback bar shows the volume (a computer's; a phone's bar has
//! none): a speaker and a slider, a cell that opens one, a ring, or a slider
//! alone. The user's choice, kept beside the workspace as a few lines of
//! text; a line this version does not know is passed over, and one that is
//! missing is the default.

use std::fs;
use std::path::{Path, PathBuf};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-volume-style-v1";

/// How the playback bar shows the volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Style {
    /// A speaker that tells how loud it is, and a slider beside it.
    #[default]
    Traditional,
    /// A cell with the number, that opens a slider above it.
    Minimal,
    /// A ring that fills as a clock's hand goes round, the number inside
    /// it a moment after it changes.
    Radial,
    /// A slider alone, the number over it while it is used.
    SliderMinimal,
}

impl Style {
    /// Every style, in the order Settings offers them.
    pub(super) const ALL: [Self; 4] = [
        Self::Traditional,
        Self::Minimal,
        Self::Radial,
        Self::SliderMinimal,
    ];

    const fn slug(self) -> &'static str {
        match self {
            Self::Traditional => "traditional",
            Self::Minimal => "minimal",
            Self::Radial => "radial",
            Self::SliderMinimal => "slider-minimal",
        }
    }

    /// The choice in Settings.
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "a phone's bar has no volume")
    )]
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Traditional => "Traditional",
            Self::Minimal => "Minimal",
            Self::Radial => "Radial",
            Self::SliderMinimal => "Slider minimal",
        }
    }
}

/// How the user had the volume shown last, or the default.
pub(super) fn saved() -> Style {
    match load_from(&choice_path()) {
        Ok(style) => style.unwrap_or_default(),
        Err(error) => {
            eprintln!("Volume style restore failed: {error}");
            Style::default()
        }
    }
}

/// Keeps `style` for the next launch.
pub(super) fn save(style: Style) {
    if let Err(error) = save_to(&choice_path(), style) {
        eprintln!("Volume style save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/volume-style-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<Style>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<Style> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown volume style header".into());
    }
    let mut style = Style::default();
    for line in lines {
        if let Some(("style", slug)) = line.split_once('=') {
            style = Style::ALL
                .into_iter()
                .find(|style| style.slug() == slug)
                .ok_or("unknown volume style")?;
        }
    }
    Ok(style)
}

fn text(style: Style) -> String {
    format!("{HEADER}\nstyle={}\n", style.slug())
}

fn save_to(path: &Path, style: Style) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text(style))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn the_choice_round_trips_and_a_new_file_is_traditional() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/volume-style.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        assert_eq!(Style::default(), Style::Traditional);

        for style in Style::ALL {
            save_to(&path, style).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(style));
        }
    }

    #[test]
    fn unknown_lines_are_passed_over_and_unknown_styles_are_not() {
        assert_eq!(parse(&format!("{HEADER}\n")).unwrap(), Style::Traditional);
        assert_eq!(
            parse(&format!("{HEADER}\nlater=thing\nstyle=radial\n")).unwrap(),
            Style::Radial
        );
        assert!(parse(&format!("{HEADER}\nstyle=knob\n")).is_err());
        assert!(parse("618player-volume-style-v9\nstyle=radial\n").is_err());
    }
}
