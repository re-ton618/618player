//! Bloom: Nebula's cloud as thin smoke that the sound colors. Every sudden
//! rise in it, a drum or a clap or a horn coming in, is a bloom of a color
//! of its own somewhere in the cloud, which unfurls along the folds and
//! fades; the stronger, the wider. With nothing playing the smoke drifts
//! on, barely.
//!
//! On the GPU: the cloud as Nebula folds it, drifting faster the louder
//! and folding with the mids, but thin and in the accent alone, the
//! rainbow coming into it only as it has been loud a while. The sound
//! blooms in it ([`Picture::gusts`]): each gust is a bloom where its own
//! number says and in the color that number gives (each a long way round
//! the rainbow from the one before), the frame it is heard. It follows the
//! folds rather than lying round on them, fills wisps of the smoke that
//! are its own, with bright strands down the folds and a pale heart while
//! it is new, and is gone by the time the gust is.
//!
//! [`Picture::gusts`]: crate::app::visualizer::Picture::gusts

use std::f32::consts::TAU;
use std::time::Duration;

use nsh_core::prelude::*;

use super::super::canvas::{hash, Scene};
use super::Design;
use crate::app::visualizer::{BANDS, GUST_SECONDS};

/// How much of the cloud shows as smoke; how far a bloom of full strength
/// reaches, as the cloud is measured (the view is 2.4 of it high), and in
/// how many seconds it gets most of the way; how much of
/// the view, across and down, blooms fall in; how far round the rainbow
/// each bloom's color is from the one before: the golden ratio's share of
/// it, so that no few of them are alike.
const BLOOM_SMOKE: f32 = 0.55;
const BLOOM_REACH: f32 = 0.85;
const BLOOM_GROW: f32 = 0.28;
const BLOOM_ACROSS: f32 = 0.84;
const BLOOM_DOWN: f32 = 0.8;
const BLOOM_HUES: f32 = 0.618_034;

pub(super) static DESIGN: Design = Design {
    floats: &[
        ("BLOOM_SMOKE", BLOOM_SMOKE),
        ("BLOOM_REACH", BLOOM_REACH),
        ("BLOOM_GROW", BLOOM_GROW),
        ("BLOOM_ACROSS", BLOOM_ACROSS),
        ("BLOOM_DOWN", BLOOM_DOWN),
        ("BLOOM_HUES", BLOOM_HUES),
    ],
    idles: Some(Duration::from_millis(100)),
    ..Design::new(include_str!("bloom.wgsl"), sketch)
};

/// How far round the rainbow the bloom numbered `own` is, 0 to 1.
fn hue(own: f32) -> f32 {
    (own * BLOOM_HUES).fract()
}

/// How much of itself a bloom shows `age` seconds after it landed, 0 to 1:
/// there at once, gone by the time its gust is.
fn lit(age: f32) -> f32 {
    (1.0 - (-(age + 0.012) / 0.03).exp()) * (1.0 - age / GUST_SECONDS).max(0.0).powf(1.6)
}

/// How far a bloom of `strength` reaches `age` seconds after it landed, of
/// the view's height.
fn reach(strength: f32, age: f32) -> f32 {
    let grown = 1.0 - (-age / BLOOM_GROW).exp();
    BLOOM_REACH * (0.4 + 0.6 * strength) * (0.25 + 0.75 * grown) / 2.4
}

/// Nebula's clouds, dim and in the accent; over them each gust as a glow
/// of its own color where the GPU's bloom is, growing and fading as that
/// does.
fn sketch(mut painter: Painter, scene: &Scene<'_>) -> Painter {
    const CLOUDS: usize = 7;
    const LAYERS: usize = 4;
    let Scene {
        picture,
        width,
        height,
        accent,
        ..
    } = *scene;
    let [bass, _, _, whole] = picture.energy;
    let drift = picture.drift;
    let short = width.min(height);
    for cloud in 0..CLOUDS {
        let phase = cloud as f32 * 0.9;
        let wander = (drift * 0.23 + phase).sin() * (drift * 0.11 + phase * 1.7).cos();
        let x = width * (0.5 + 0.32 * wander);
        let y = height * (0.5 + 0.3 * (drift * 0.19 + phase * 1.3).cos());
        let value = picture.bands[cloud * BANDS / CLOUDS];
        let radius = short * (0.1 + 0.12 * value + 0.1 * bass);
        for layer in 0..LAYERS {
            let scale = 1.0 - layer as f32 / LAYERS as f32 * 0.75;
            painter = painter
                .fill_color(accent.opacity(0.02 + 0.05 * value + 0.03 * whole))
                .begin_path()
                .arc(x, y, radius * scale, 0.0, TAU)
                .fill();
        }
    }
    for &[_, strength, own, age] in &picture.gusts {
        if strength <= 0.0 {
            continue;
        }
        let x = width * (0.5 + (hash(own, 0.5) - 0.5) * BLOOM_ACROSS);
        let y = height * (0.5 + (hash(0.5, own) - 0.5) * BLOOM_DOWN);
        let radius = height * reach(strength, age);
        // The GPU's rainbow turns the other way from the color wheel.
        let color = Hsla {
            h: 1.0 - hue(own),
            s: 0.85,
            l: 0.55,
            ..accent
        };
        let shown = (0.35 + 0.65 * strength) * lit(age);
        for layer in 0..LAYERS {
            let scale = 1.0 - layer as f32 / LAYERS as f32 * 0.75;
            painter = painter
                .fill_color(color.opacity(0.22 * shown))
                .begin_path()
                .arc(x, y, radius * scale, 0.0, TAU)
                .fill();
        }
    }
    painter
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blooms_that_follow_one_another_are_far_apart_in_color() {
        // Round the rainbow: how far apart two colors are, at most a half.
        let apart = |a: f32, b: f32| {
            let around = (hue(a) - hue(b)).abs();
            around.min(1.0 - around)
        };
        for own in 0..4095 {
            let own = own as f32;
            assert!(apart(own, own + 1.0) > 0.3, "{own}");
            assert!(apart(own, own + 2.0) > 0.2, "{own}");
            assert!(apart(own, own + 3.0) > 0.1, "{own}");
        }
    }

    #[test]
    fn a_bloom_is_there_at_once_grows_and_is_gone_with_its_gust() {
        assert!(lit(0.0) > 0.3, "{}", lit(0.0));
        assert!(lit(0.1) > lit(0.6) && lit(0.6) > lit(1.1), "{}", lit(0.6));
        assert_eq!(lit(GUST_SECONDS), 0.0);
        assert!(reach(1.0, 0.0) < reach(1.0, 0.3) && reach(1.0, 0.3) < reach(1.0, 1.0));
        assert!(reach(0.2, 1.0) < reach(1.0, 1.0));
        // At its widest it is well inside the view.
        assert!(
            reach(1.0, GUST_SECONDS) < 0.4,
            "{}",
            reach(1.0, GUST_SECONDS)
        );
    }
}
