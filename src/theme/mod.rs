//! The app's design tokens: one of the [`Id`] themes (shadcn `cssVars`),
//! drawn through `nsh_base::theme()`, and the app's own tokens by name.
//! Every color is read through `theme()`, so [`apply`] redraws the whole
//! app in another theme while it runs.
//!
//! The 618 roles map onto them as: `background` BACKGROUND, `card`
//! SURFACE, `popover` PANEL, `border` BORDER, `foreground` TEXT,
//! `muted-foreground` TEXT_MUTED, `text-faint` TEXT_FAINT, `primary`
//! ACCENT, `destructive` DANGER, `success` and `warning`.

use std::fs;
use std::path::{Path, PathBuf};

use nsh_base::theme;
use nsh_core::prelude::*;

mod adaptive;

pub(crate) use adaptive::for_cover;

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const CHOICE_HEADER: &str = "618player-theme-v1";

/// Every line in the app is one point wide.
pub(crate) const CHROME_BORDER_WIDTH: f32 = 1.0;

/// Declares [`Id`] from one line per theme: its variant, its name, the
/// slug it is saved as, its file and whether it is light. The first is
/// the default.
macro_rules! themes {
    (
        $default:ident: $default_label:literal, $default_slug:literal, $default_file:literal, $default_light:literal;
        $( $variant:ident: $label:literal, $slug:literal, $file:literal, $light:literal; )*
    ) => {
        /// A theme the app can be drawn in: 618's own, and ports of
        /// popular editor themes.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub(crate) enum Id {
            #[default]
            $default,
            $( $variant, )*
        }

        impl Id {
            /// Every theme, in the order Settings lists them.
            pub(crate) const ALL: [Self; 1 + [$( $slug ),*].len()] =
                [Self::$default, $( Self::$variant, )*];

            pub(crate) const fn label(self) -> &'static str {
                match self {
                    Self::$default => $default_label,
                    $( Self::$variant => $label, )*
                }
            }

            pub(crate) const fn slug(self) -> &'static str {
                match self {
                    Self::$default => $default_slug,
                    $( Self::$variant => $slug, )*
                }
            }

            pub(crate) const fn is_light(self) -> bool {
                match self {
                    Self::$default => $default_light,
                    $( Self::$variant => $light, )*
                }
            }

            const fn json(self) -> &'static str {
                match self {
                    Self::$default => include_str!($default_file),
                    $( Self::$variant => include_str!($file), )*
                }
            }
        }
    };
}

// The default's file is also named by `nsh.json`'s `"theme"`. Dark ones
// first, then light.
themes! {
    DarkModern: "Dark Modern", "dark-modern", "../../themes/dark-modern.json", false;
    Graphite: "Graphite", "graphite", "../../theme.json", false;
    OneDarkPro: "One Dark Pro", "one-dark-pro", "../../themes/one-dark-pro.json", false;
    Dracula: "Dracula", "dracula", "../../themes/dracula.json", false;
    Monokai: "Monokai", "monokai", "../../themes/monokai.json", false;
    Nord: "Nord", "nord", "../../themes/nord.json", false;
    GitHubDark: "GitHub Dark", "github-dark", "../../themes/github-dark.json", false;
    TokyoNight: "Tokyo Night", "tokyo-night", "../../themes/tokyo-night.json", false;
    CatppuccinMocha: "Catppuccin Mocha", "catppuccin-mocha", "../../themes/catppuccin-mocha.json", false;
    GruvboxDark: "Gruvbox Dark", "gruvbox-dark", "../../themes/gruvbox-dark.json", false;
    SolarizedDark: "Solarized Dark", "solarized-dark", "../../themes/solarized-dark.json", false;
    NightOwl: "Night Owl", "night-owl", "../../themes/night-owl.json", false;
    RosePine: "Ros\u{e9} Pine", "rose-pine", "../../themes/rose-pine.json", false;
    AyuDark: "Ayu Dark", "ayu-dark", "../../themes/ayu-dark.json", false;
    AyuMirage: "Ayu Mirage", "ayu-mirage", "../../themes/ayu-mirage.json", false;
    MonokaiPro: "Monokai Pro", "monokai-pro", "../../themes/monokai-pro.json", false;
    MonokaiProSpectrum: "Monokai Pro Spectrum", "monokai-pro-spectrum", "../../themes/monokai-pro-spectrum.json", false;
    Palenight: "Palenight", "palenight", "../../themes/palenight.json", false;
    Material: "Material", "material", "../../themes/material.json", false;
    MaterialDarker: "Material Darker", "material-darker", "../../themes/material-darker.json", false;
    MaterialOcean: "Material Ocean", "material-ocean", "../../themes/material-ocean.json", false;
    Synthwave84: "SynthWave '84", "synthwave-84", "../../themes/synthwave-84.json", false;
    ShadesOfPurple: "Shades of Purple", "shades-of-purple", "../../themes/shades-of-purple.json", false;
    Cobalt2: "Cobalt2", "cobalt2", "../../themes/cobalt2.json", false;
    Andromeda: "Andromeda", "andromeda", "../../themes/andromeda.json", false;
    Noctis: "Noctis", "noctis", "../../themes/noctis.json", false;
    Panda: "Panda", "panda", "../../themes/panda.json", false;
    GruvboxMaterialDark: "Gruvbox Material Dark", "gruvbox-material-dark", "../../themes/gruvbox-material-dark.json", false;
    KanagawaWave: "Kanagawa Wave", "kanagawa-wave", "../../themes/kanagawa-wave.json", false;
    KanagawaDragon: "Kanagawa Dragon", "kanagawa-dragon", "../../themes/kanagawa-dragon.json", false;
    EverforestDark: "Everforest Dark", "everforest-dark", "../../themes/everforest-dark.json", false;
    Horizon: "Horizon", "horizon", "../../themes/horizon.json", false;
    Moonlight: "Moonlight", "moonlight", "../../themes/moonlight.json", false;
    TokyoNightStorm: "Tokyo Night Storm", "tokyo-night-storm", "../../themes/tokyo-night-storm.json", false;
    CatppuccinFrappe: "Catppuccin Frapp\u{e9}", "catppuccin-frappe", "../../themes/catppuccin-frappe.json", false;
    CatppuccinMacchiato: "Catppuccin Macchiato", "catppuccin-macchiato", "../../themes/catppuccin-macchiato.json", false;
    RosePineMoon: "Ros\u{e9} Pine Moon", "rose-pine-moon", "../../themes/rose-pine-moon.json", false;
    BlulocoDark: "Bluloco Dark", "bluloco-dark", "../../themes/bluloco-dark.json", false;
    CityLights: "City Lights", "city-lights", "../../themes/city-lights.json", false;
    AuraDark: "Aura Dark", "aura-dark", "../../themes/aura-dark.json", false;
    Darcula: "Darcula", "darcula", "../../themes/darcula.json", false;
    Cyberpunk: "Cyberpunk", "cyberpunk", "../../themes/cyberpunk.json", false;
    Hopscotch: "Hopscotch", "hopscotch", "../../themes/hopscotch.json", false;
    Omni: "Omni", "omni", "../../themes/omni.json", false;
    BeardedArc: "Bearded Arc", "bearded-arc", "../../themes/bearded-arc.json", false;
    GitHubDarkDimmed: "GitHub Dark Dimmed", "github-dark-dimmed", "../../themes/github-dark-dimmed.json", false;
    DarkPlus: "Dark+", "dark-plus", "../../themes/dark-plus.json", false;
    OceanicNext: "Oceanic Next", "oceanic-next", "../../themes/oceanic-next.json", false;
    Mariana: "Mariana", "mariana", "../../themes/mariana.json", false;
    Poimandres: "Poimandres", "poimandres", "../../themes/poimandres.json", false;
    Vesper: "Vesper", "vesper", "../../themes/vesper.json", false;
    Snazzy: "Snazzy", "snazzy", "../../themes/snazzy.json", false;
    LaserWave: "LaserWave", "laserwave", "../../themes/laserwave.json", false;
    TomorrowNight: "Tomorrow Night", "tomorrow-night", "../../themes/tomorrow-night.json", false;
    TomorrowNightBlue: "Tomorrow Night Blue", "tomorrow-night-blue", "../../themes/tomorrow-night-blue.json", false;
    KimbieDark: "Kimbie Dark", "kimbie-dark", "../../themes/kimbie-dark.json", false;
    Iceberg: "Iceberg", "iceberg", "../../themes/iceberg.json", false;
    Zenburn: "Zenburn", "zenburn", "../../themes/zenburn.json", false;
    VitesseDark: "Vitesse Dark", "vitesse-dark", "../../themes/vitesse-dark.json", false;
    IndigoHour: "Indigo Hour", "indigo-hour", "../../themes/indigo-hour.json", false;
    CedarSmoke: "Cedar Smoke", "cedar-smoke", "../../themes/cedar-smoke.json", false;
    MoonHaze: "Moon Haze", "moon-haze", "../../themes/moon-haze.json", false;
    KyotoDusk: "Kyoto Dusk", "kyoto-dusk", "../../themes/kyoto-dusk.json", false;
    HarborDawn: "Harbor Dawn", "harbor-dawn", "../../themes/harbor-dawn.json", false;
    MossLight: "Moss Light", "moss-light", "../../themes/moss-light.json", false;
    AuroraField: "Aurora Field", "aurora-field", "../../themes/aurora-field.json", false;
    SageHorizon: "Sage Horizon", "sage-horizon", "../../themes/sage-horizon.json", false;
    KelpForest: "Kelp Forest", "kelp-forest", "../../themes/kelp-forest.json", false;
    LowTide: "Low Tide", "low-tide", "../../themes/low-tide.json", false;
    LanternDusk: "Lantern Dusk", "lantern-dusk", "../../themes/lantern-dusk.json", false;
    TottoriDunes: "Tottori Dunes", "tottori-dunes", "../../themes/tottori-dunes.json", false;
    AutumnRidge: "Autumn Ridge", "autumn-ridge", "../../themes/autumn-ridge.json", false;
    PlumEmber: "Plum Ember", "plum-ember", "../../themes/plum-ember.json", false;
    ShrineGate: "Shrine Gate", "shrine-gate", "../../themes/shrine-gate.json", false;
    RedHorizon: "Red Horizon", "red-horizon", "../../themes/red-horizon.json", false;
    GitHubLight: "GitHub Light", "github-light", "../../themes/github-light.json", true;
    OneLight: "One Light", "one-light", "../../themes/one-light.json", true;
    SolarizedLight: "Solarized Light", "solarized-light", "../../themes/solarized-light.json", true;
    CatppuccinLatte: "Catppuccin Latte", "catppuccin-latte", "../../themes/catppuccin-latte.json", true;
    AyuLight: "Ayu Light", "ayu-light", "../../themes/ayu-light.json", true;
    MaterialLighter: "Material Lighter", "material-lighter", "../../themes/material-lighter.json", true;
    GruvboxLight: "Gruvbox Light", "gruvbox-light", "../../themes/gruvbox-light.json", true;
    GruvboxMaterialLight: "Gruvbox Material Light", "gruvbox-material-light", "../../themes/gruvbox-material-light.json", true;
    KanagawaLotus: "Kanagawa Lotus", "kanagawa-lotus", "../../themes/kanagawa-lotus.json", true;
    EverforestLight: "Everforest Light", "everforest-light", "../../themes/everforest-light.json", true;
    TokyoNightDay: "Tokyo Night Day", "tokyo-night-day", "../../themes/tokyo-night-day.json", true;
    RosePineDawn: "Ros\u{e9} Pine Dawn", "rose-pine-dawn", "../../themes/rose-pine-dawn.json", true;
    Alucard: "Alucard", "alucard", "../../themes/alucard.json", true;
    BlulocoLight: "Bluloco Light", "bluloco-light", "../../themes/bluloco-light.json", true;
    LightOwl: "Light Owl", "light-owl", "../../themes/light-owl.json", true;
    LightModern: "Light Modern", "light-modern", "../../themes/light-modern.json", true;
    LightPlus: "Light+", "light-plus", "../../themes/light-plus.json", true;
    Tomorrow: "Tomorrow", "tomorrow", "../../themes/tomorrow.json", true;
    QuietLight: "Quiet Light", "quiet-light", "../../themes/quiet-light.json", true;
    VitesseLight: "Vitesse Light", "vitesse-light", "../../themes/vitesse-light.json", true;
}

impl Id {
    pub(crate) fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.slug() == slug)
    }
}

/// Draws the app in `id`, however it was started (`cargo run` reads no
/// `nsh.json`): what read `theme()` is drawn again.
pub(crate) fn apply(id: Id) {
    set_color_scheme(if id.is_light() {
        Appearance::Light
    } else {
        Appearance::Dark
    });
    match nsh_base::tokens_of(Some(id.json())) {
        Ok(tokens) => set_tokens(tokens),
        Err(error) => eprintln!("Theme {} failed: {error}", id.slug()),
    }
}

/// What the user chose of the theme: one, and whether the album art
/// picks one instead while a track with a cover plays ([`for_cover`]);
/// the chosen one is drawn when it does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Choice {
    pub(crate) id: Id,
    pub(crate) adaptive: bool,
}

/// The theme the user chose last, or the default.
pub(crate) fn saved() -> Choice {
    match load_from(&choice_path()) {
        Ok(choice) => choice.unwrap_or_default(),
        Err(error) => {
            eprintln!("Theme restore failed: {error}");
            Choice::default()
        }
    }
}

/// Keeps `choice` for the next launch.
pub(crate) fn save(choice: Choice) {
    if let Err(error) = save_to(&choice_path(), choice) {
        eprintln!("Theme save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/theme-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<Choice>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut lines = contents.lines();
    if lines.next() != Some(CHOICE_HEADER) {
        return Err("unknown theme header".into());
    }
    let slug = lines
        .next()
        .and_then(|line| line.strip_prefix("theme="))
        .ok_or("missing theme line")?;
    let id = Id::from_slug(slug).ok_or_else(|| format!("unknown theme {slug:?}"))?;
    // Saved since album-aware themes came; off in a file from before.
    let adaptive = match lines.next().and_then(|line| line.strip_prefix("adaptive=")) {
        None | Some("0") => false,
        Some("1") => true,
        Some(other) => return Err(format!("unknown adaptive {other:?}").into()),
    };
    Ok(Some(Choice { id, adaptive }))
}

fn save_to(path: &Path, choice: Choice) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(
        path,
        format!(
            "{CHOICE_HEADER}\ntheme={}\nadaptive={}\n",
            choice.id.slug(),
            u8::from(choice.adaptive)
        ),
    )?;
    Ok(())
}

/// Placeholders and glyphs: quieter than `muted-foreground`.
pub(crate) fn text_faint() -> AdaptiveColor {
    let theme = theme();
    theme.color("text-faint").unwrap_or(theme.muted_foreground)
}

/// Needs a look, being waited for; the minimize button's hover.
pub(crate) fn warning() -> AdaptiveColor {
    let theme = theme();
    theme.color("warning").unwrap_or(theme.foreground)
}

/// Done, on, connected; the maximize button's hover.
pub(crate) fn success() -> AdaptiveColor {
    let theme = theme();
    theme.color("success").unwrap_or(theme.foreground)
}

/// Somebody waits for the user. Not the accent, which in some themes is one of
/// the two above.
pub(crate) fn waiting() -> AdaptiveColor {
    theme().destructive
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn every_theme_parses_with_the_app_tokens() {
        for id in Id::ALL {
            let theme = nsh_base::Theme::from_json(id.json())
                .unwrap_or_else(|error| panic!("{} parses: {error}", id.slug()));
            for token in ["text-faint", "warning", "success"] {
                assert!(theme.color(token).is_some(), "{} {token}", id.slug());
            }
        }
    }

    #[test]
    fn slugs_name_one_theme_each() {
        for id in Id::ALL {
            assert_eq!(Id::from_slug(id.slug()), Some(id));
        }
        assert_eq!(Id::from_slug("solarized"), None);
    }

    #[test]
    fn the_choice_round_trips_and_a_bad_one_is_refused() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/theme.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        for id in Id::ALL {
            for adaptive in [false, true] {
                let choice = Choice { id, adaptive };
                save_to(&path, choice).unwrap();
                assert_eq!(load_from(&path).unwrap(), Some(choice));
            }
        }
        // A file from before album-aware themes.
        fs::write(&path, format!("{CHOICE_HEADER}\r\ntheme=nord\r\n")).unwrap();
        let nord = Choice {
            id: Id::Nord,
            adaptive: false,
        };
        assert_eq!(load_from(&path).unwrap(), Some(nord));
        for bad in [
            "theme=nord\n",
            "618player-theme-v1\ntheme=paper\n",
            "618player-theme-v1\ntheme=nord\nadaptive=yes\n",
            "",
        ] {
            fs::write(&path, bad).unwrap();
            assert!(load_from(&path).is_err(), "accepted {bad:?}");
        }
    }
}
