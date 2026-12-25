//! Album-aware themes: what a cover's colors are like ([`Palette`]), and
//! which of the app's themes suits them best ([`for_cover`]).
//!
//! A cover is read in Oklab, where distances are as the eye sees them: its
//! average color is the tint it leaves overall (what a theme's background
//! is matched to), and its most vivid hue that covers a fair part of it is
//! its accent (what a theme's `primary` is matched to). Only themes as light
//! or dark as the user's own are weighed, so a cover never flashes a dark
//! app white, and the user's theme has a head start ([`KEEP`]): it stays
//! unless the cover clearly asks for another.

use std::f32::consts::TAU;
use std::sync::LazyLock;

use nsh_core::color::{Hsla, Rgba};

use super::Id;

/// The hues a cover's pixels are sorted into, 30° each.
const HUES: usize = 12;
/// The chroma above which a pixel has a hue at all; grays below it.
const CHROMATIC: f32 = 0.05;
/// The least share of a cover's pixels its accent covers: a speck of
/// color in a gray cover is not its accent.
const ACCENT_SHARE: f32 = 0.04;
/// The chroma at which a tint counts in full. A cover's average is grayer
/// than its pixels, and a dark theme's background is grayer still, so each
/// is measured against what is vivid for it.
const MOOD_REACH: f32 = 0.08;
const BACKGROUND_REACH: f32 = 0.035;
const ACCENT_REACH: f32 = 0.12;
/// How much the background and the accent count toward a theme's fit.
const BACKGROUND_WEIGHT: f32 = 0.5;
const ACCENT_WEIGHT: f32 = 0.5;
/// The user's theme's head start: a theme must fit the cover this much
/// better to be drawn instead.
const KEEP: f32 = 0.08;

/// A color in Oklab: lightness and two opponent axes, green–red and
/// blue–yellow.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Lab {
    l: f32,
    a: f32,
    b: f32,
}

impl Lab {
    /// The color of sRGB components in `0.0..=1.0`.
    fn from_srgb(r: f32, g: f32, b: f32) -> Self {
        let linear = |c: f32| {
            if c <= 0.040_45 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let (r, g, b) = (linear(r), linear(g), linear(b));
        let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_99 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        Self {
            l: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            a: 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            b: 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        }
    }

    fn from_hsla(color: Hsla) -> Self {
        let Rgba { r, g, b, .. } = Rgba::from(color);
        Self::from_srgb(r, g, b)
    }

    fn chroma(self) -> f32 {
        self.a.hypot(self.b)
    }

    /// Its hue as a point of the unit disc: toward its hue, as far out as
    /// its chroma is of `full`. Grays are at the middle.
    fn tint(self, full: f32) -> (f32, f32) {
        let chroma = self.chroma();
        if chroma <= f32::EPSILON {
            return (0.0, 0.0);
        }
        let reach = (chroma / full).min(1.0) / chroma;
        (self.a * reach, self.b * reach)
    }

    fn scaled(self, by: f32) -> Self {
        Self {
            l: self.l * by,
            a: self.a * by,
            b: self.b * by,
        }
    }

    fn plus(self, other: Self) -> Self {
        Self {
            l: self.l + other.l,
            a: self.a + other.a,
            b: self.b + other.b,
        }
    }
}

fn distance((x1, y1): (f32, f32), (x2, y2): (f32, f32)) -> f32 {
    (x1 - x2).hypot(y1 - y2)
}

/// What a cover is like, as a theme is chosen for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Palette {
    /// Its average color: the tint it leaves overall.
    mood: Lab,
    /// Its most vivid hue of those that cover a fair part of it; none for
    /// a cover in grays.
    accent: Option<Lab>,
}

/// The pixels of one hue: their colors summed, each by its chroma, and
/// how many there are.
#[derive(Clone, Copy, Default)]
struct Bin {
    sum: Lab,
    weight: f32,
    count: f32,
}

impl Palette {
    /// The palette of straight 8-bit RGBA pixels; none when every pixel is
    /// see-through.
    pub(crate) fn of(rgba: &[u8]) -> Option<Self> {
        let mut sum = Lab::default();
        let mut count = 0.0_f32;
        let mut bins = [Bin::default(); HUES];
        for pixel in rgba.as_chunks::<4>().0 {
            if pixel[3] < 128 {
                continue;
            }
            let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(|c| f32::from(c) / 255.0);
            let lab = Lab::from_srgb(r, g, b);
            sum = sum.plus(lab);
            count += 1.0;
            let chroma = lab.chroma();
            if chroma >= CHROMATIC {
                let hue = lab.b.atan2(lab.a).rem_euclid(TAU);
                let bin = &mut bins[((hue / TAU * HUES as f32) as usize).min(HUES - 1)];
                // Vivid pixels say more of a hue than dull ones.
                bin.sum = bin.sum.plus(lab.scaled(chroma));
                bin.weight += chroma;
                bin.count += 1.0;
            }
        }
        if count == 0.0 {
            return None;
        }
        // A hue on the line between two bins is one hue: each bin is
        // weighed with half of its neighbors.
        let around = |at: usize| {
            let [before, after] = [(at + HUES - 1) % HUES, (at + 1) % HUES].map(|i| bins[i]);
            let half = |bin: Bin| Bin {
                sum: bin.sum.scaled(0.5),
                weight: bin.weight * 0.5,
                count: bin.count * 0.5,
            };
            [bins[at], half(before), half(after)]
                .into_iter()
                .fold(Bin::default(), |all, bin| Bin {
                    sum: all.sum.plus(bin.sum),
                    weight: all.weight + bin.weight,
                    count: all.count + bin.count,
                })
        };
        let accent = (0..HUES)
            .filter(|&at| bins[at].count / count >= ACCENT_SHARE)
            .map(around)
            .max_by(|one, other| one.weight.total_cmp(&other.weight))
            .map(|bin| bin.sum.scaled(1.0 / bin.weight));
        Some(Self {
            mood: sum.scaled(1.0 / count),
            accent,
        })
    }

    /// How far `look` is from suiting the cover: 0 suits it best.
    fn misfit(&self, look: &Look) -> f32 {
        let background = distance(
            self.mood.tint(MOOD_REACH),
            look.background.tint(BACKGROUND_REACH),
        );
        let accent = match self.accent {
            Some(accent) => distance(accent.tint(ACCENT_REACH), look.primary.tint(ACCENT_REACH)),
            // A cover in grays: a quiet accent suits it.
            None => distance((0.0, 0.0), look.primary.tint(ACCENT_REACH)),
        };
        BACKGROUND_WEIGHT * background + ACCENT_WEIGHT * accent
    }
}

/// What of a theme is matched to a cover, as it is drawn (its light or its
/// dark colors, as it is light or dark).
struct Look {
    id: Id,
    background: Lab,
    primary: Lab,
}

/// Every theme's look, read once.
static LOOKS: LazyLock<Vec<Look>> = LazyLock::new(|| {
    Id::ALL
        .into_iter()
        .filter_map(|id| {
            let theme = nsh_base::Theme::from_json(id.json()).ok()?;
            let drawn = |color: nsh_core::element::AdaptiveColor| {
                Lab::from_hsla(if id.is_light() {
                    color.light
                } else {
                    color.dark
                })
            };
            Some(Look {
                id,
                background: drawn(theme.background),
                primary: drawn(theme.primary),
            })
        })
        .collect()
});

/// The theme of those as light or dark as `chosen` that suits `palette`
/// best, `chosen` itself unless another clearly suits it better.
pub(crate) fn pick(palette: &Palette, chosen: Id) -> Id {
    LOOKS
        .iter()
        .filter(|look| look.id.is_light() == chosen.is_light())
        .map(|look| {
            let head_start = if look.id == chosen { KEEP } else { 0.0 };
            (look.id, palette.misfit(look) - head_start)
        })
        .min_by(|(_, one), (_, other)| one.total_cmp(other))
        .map_or(chosen, |(id, _)| id)
}

/// The theme for a cover of straight 8-bit RGBA pixels ([`pick`]):
/// `chosen` for one that is all see-through.
pub(crate) fn for_cover(rgba: &[u8], chosen: Id) -> Id {
    Palette::of(rgba).map_or(chosen, |palette| pick(&palette, chosen))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cover of one color, `0xRRGGBB`, of 16 pixels.
    fn solid(hex: u32) -> Vec<u8> {
        let [_, r, g, b] = hex.to_be_bytes();
        [r, g, b, 255].repeat(16)
    }

    fn look(id: Id) -> &'static Look {
        LOOKS.iter().find(|look| look.id == id).unwrap()
    }

    fn hue(lab: Lab) -> f32 {
        lab.b.atan2(lab.a).rem_euclid(TAU)
    }

    fn hue_apart(one: f32, other: f32) -> f32 {
        let apart = (one - other).rem_euclid(TAU);
        apart.min(TAU - apart)
    }

    /// How far two colors are from each other, as drawn in a theme that is
    /// light or not.
    fn apart(light: bool, one: nsh_core::element::AdaptiveColor, other: nsh_core::element::AdaptiveColor) -> f32 {
        let lab = |color: nsh_core::element::AdaptiveColor| {
            Lab::from_hsla(if light { color.light } else { color.dark })
        };
        let (one, other) = (lab(one), lab(other));
        ((one.l - other.l).powi(2) + (one.a - other.a).powi(2) + (one.b - other.b).powi(2)).sqrt()
    }

    #[test]
    fn what_the_word_room_says_by_its_color_is_told_apart_in_every_theme() {
        for id in Id::ALL {
            let theme = nsh_base::Theme::from_json(id.json()).unwrap();
            // As `success`, `warning` and `waiting` are, and the word at rest.
            let [with, behind, waiting] =
                [theme.color("success").unwrap(), theme.color("warning").unwrap(), theme.destructive];
            for (one, other) in [(with, behind), (with, waiting), (behind, waiting)] {
                let apart = apart(id.is_light(), one, other);
                assert!(apart > 0.06, "{}: {apart}", id.slug());
            }
            for one in [with, behind, waiting] {
                let apart = apart(id.is_light(), one, theme.muted_foreground);
                assert!(apart > 0.04, "{}: {apart}", id.slug());
            }
        }
    }

    #[test]
    fn every_theme_has_a_look() {
        assert_eq!(LOOKS.len(), Id::ALL.len());
    }

    #[test]
    fn oklab_agrees_with_its_reference() {
        let white = Lab::from_srgb(1.0, 1.0, 1.0);
        assert!((white.l - 1.0).abs() < 1e-3 && white.chroma() < 1e-3);
        let red = Lab::from_srgb(1.0, 0.0, 0.0);
        assert!((red.l - 0.628).abs() < 1e-2, "{red:?}");
        assert!((red.a - 0.225).abs() < 1e-2 && (red.b - 0.126).abs() < 1e-2);
    }

    #[test]
    fn a_vivid_cover_draws_a_theme_of_its_hue() {
        for hex in [0x1e66f5_u32, 0xe5484d, 0x30a46c, 0x8e4ec6] {
            let [_, r, g, b] = hex.to_be_bytes();
            let cover = Lab::from_srgb(
                f32::from(r) / 255.0,
                f32::from(g) / 255.0,
                f32::from(b) / 255.0,
            );
            let id = for_cover(&solid(hex), Id::default());
            assert!(!id.is_light(), "{hex:06x}: {}", id.slug());
            // Its accent or its background, whichever is nearer: a green
            // cover may well draw a teal background and a lime accent.
            let Look {
                background,
                primary,
                ..
            } = *look(id);
            let apart =
                hue_apart(hue(primary), hue(cover)).min(hue_apart(hue(background), hue(cover)));
            assert!(apart < TAU / 8.0, "{hex:06x}: {} is {apart} off", id.slug());
        }
    }

    #[test]
    fn a_light_theme_stays_light() {
        for hex in [0x1e66f5, 0xe5484d, 0x202020, 0xf0f0f0] {
            assert!(for_cover(&solid(hex), Id::GitHubLight).is_light());
        }
    }

    #[test]
    fn a_gray_cover_draws_a_quiet_accent() {
        let palette = Palette::of(&solid(0x6b6b6b)).unwrap();
        assert_eq!(palette.accent, None);
        let id = pick(&palette, Id::default());
        let chroma = look(id).primary.chroma();
        assert!(
            chroma <= look(Id::default()).primary.chroma(),
            "{}: {chroma}",
            id.slug()
        );
    }

    #[test]
    fn a_speck_of_color_is_no_accent() {
        let mut cover = solid(0x404040).repeat(40);
        cover.extend([255, 0, 0, 255]);
        assert_eq!(Palette::of(&cover).unwrap().accent, None);
    }

    #[test]
    fn a_see_through_cover_keeps_the_chosen_theme() {
        assert_eq!(for_cover(&[255, 0, 0, 0].repeat(16), Id::Nord), Id::Nord);
        assert_eq!(for_cover(&[], Id::Nord), Id::Nord);
    }

    #[test]
    fn the_chosen_theme_wins_what_suits_it_as_well() {
        // Its own colors suit it best of all.
        for id in [Id::Dracula, Id::Nord, Id::GruvboxDark, Id::SolarizedLight] {
            let Look {
                background,
                primary,
                ..
            } = *look(id);
            let palette = Palette {
                mood: background,
                accent: Some(primary),
            };
            assert_eq!(pick(&palette, id), id, "{}", id.slug());
        }
    }
}
