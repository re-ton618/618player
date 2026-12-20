//! How the picture is drawn: the user's choice of a style, kept beside
//! the workspace as a line of text.

use std::fs;
use std::path::{Path, PathBuf};

/// How the picture is drawn: the user's choice, scrolled through in this
/// order, kept beside the workspace as a line of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Style {
    /// A cloud that drifts and churns with the music.
    Nebula,
    /// The spectrum around a ring that beats with the bass.
    Halo,
    /// The waveform, as an oscilloscope traces it.
    Scope,
    /// The spectrum as segmented bars under falling caps, the waveform
    /// behind: the old players' look.
    Bars,
    /// The spectrum's past as a wireframe landscape rolling away to the
    /// horizon.
    Mesh,
    /// The spectrum's past painted as a studio's spectrogram.
    Studio,
    /// A field of barley in ASCII, every sudden rise in the sound a gust
    /// that turns its strands, which swing back and settle.
    Meadow,
    /// Nebula's cloud as thin smoke, every sudden rise in the sound a
    /// bloom of a color of its own that unfurls along its folds and fades.
    Bloom,
    /// A topographic map changing in place, its contours answering how
    /// loud it is: more of them the louder it has been, pushed downhill
    /// with each beat, a hill rising for every strong rise in the sound,
    /// lit as high up the land as the beats reach and along each height by
    /// its pitch. The one the app starts with.
    #[default]
    Topo,
}

const STYLE_HEADER: &str = "618player-visualizer-v1";

impl Style {
    pub(crate) const ALL: [Self; 9] = [
        Self::Nebula,
        Self::Halo,
        Self::Scope,
        Self::Bars,
        Self::Mesh,
        Self::Studio,
        Self::Meadow,
        Self::Bloom,
        Self::Topo,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Nebula => "Nebula",
            Self::Halo => "Halo",
            Self::Scope => "Scope",
            Self::Bars => "Bars",
            Self::Mesh => "Mesh",
            Self::Studio => "Studio",
            Self::Meadow => "Meadow",
            Self::Bloom => "Bloom",
            Self::Topo => "Topo",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Nebula => "nebula",
            Self::Halo => "halo",
            Self::Scope => "scope",
            Self::Bars => "bars",
            Self::Mesh => "mesh",
            Self::Studio => "studio",
            Self::Meadow => "meadow",
            Self::Bloom => "bloom",
            Self::Topo => "topo",
        }
    }

    /// Where it stands in [`Self::ALL`].
    pub(crate) fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|&style| style == self)
            .unwrap_or_default()
    }

    /// The style `by` places on (back when negative), round the end.
    pub(crate) fn step(self, by: isize) -> Self {
        let count = Self::ALL.len() as isize;
        Self::ALL[(self.index() as isize + by).rem_euclid(count) as usize]
    }

    /// The style the user chose last, or the default.
    pub(crate) fn saved() -> Self {
        match load_style(&style_path()) {
            Ok(style) => style.unwrap_or_default(),
            Err(error) => {
                eprintln!("Visualizer style restore failed: {error}");
                Self::default()
            }
        }
    }

    /// Keeps this style for the next launch.
    pub(crate) fn save(self) {
        if let Err(error) = save_style(&style_path(), self) {
            eprintln!("Visualizer style save failed: {error}");
        }
    }
}

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn style_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/visualizer-v1.txt")
}

fn load_style(path: &Path) -> StoreResult<Option<Style>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut lines = contents.lines();
    if lines.next() != Some(STYLE_HEADER) {
        return Err("unknown visualizer header".into());
    }
    let slug = lines
        .next()
        .and_then(|line| line.strip_prefix("style="))
        .ok_or("missing style line")?;
    Ok(Style::ALL.into_iter().find(|style| style.slug() == slug))
}

fn save_style(path: &Path, style: Style) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{STYLE_HEADER}\nstyle={}\n", style.slug()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_goes_round_the_styles() {
        assert_eq!(Style::default(), Style::Topo);
        assert_eq!(Style::Nebula.step(1), Style::Halo);
        assert_eq!(Style::Scope.step(1), Style::Bars);
        assert_eq!(Style::Studio.step(1), Style::Meadow);
        assert_eq!(Style::Meadow.step(1), Style::Bloom);
        assert_eq!(Style::Bloom.step(1), Style::Topo);
        assert_eq!(Style::Topo.step(1), Style::Nebula);
        assert_eq!(Style::Nebula.step(-1), Style::Topo);
        assert_eq!(Style::Halo.step(-10), Style::Nebula);
    }

    #[test]
    fn the_style_round_trips() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested/visualizer.txt");
        assert_eq!(load_style(&path).unwrap(), None);
        for style in Style::ALL {
            save_style(&path, style).unwrap();
            assert_eq!(load_style(&path).unwrap(), Some(style));
        }
        fs::write(&path, format!("{STYLE_HEADER}\nstyle=lasers\n")).unwrap();
        assert_eq!(load_style(&path).unwrap(), None);
        // A style no longer offered is the default.
        fs::write(&path, format!("{STYLE_HEADER}\nstyle=ridges\n")).unwrap();
        assert_eq!(load_style(&path).unwrap(), None);
        fs::write(&path, "618player-visualizer-v9\nstyle=halo\n").unwrap();
        assert!(load_style(&path).is_err());
    }
}
