//! Dots: square rings of dots, the bass in the middle and the treble at
//! the edge, growing with their part of the spectrum while each beat
//! ripples out through them.
//!
//! On the GPU: square rings of dots from the middle, each ring a
//! part of the spectrum (the bass in the middle, the treble at the edge),
//! its dots as big as it is loud above the noise floor; the bass as it
//! was ripples out through them as light, so that a beat spreads.

use std::f32::consts::TAU;

use nsh_core::prelude::*;

use super::super::canvas::{past, spectrum, tinted, Scene};
use super::Design;
use crate::app::visualizer::ROWS;

/// The cells across the shorter side; how loud a band is before its
/// dots grow (below it, the noise floor, nothing); how much of the past a
/// beat's ripple takes to reach the edge.
const DOT_CELLS: f32 = 24.0;
const DOT_FLOOR: f32 = 0.25;
const DOT_RIPPLE: f32 = 0.6;

pub(super) static DESIGN: Design = Design {
    floats: &[
        ("DOT_CELLS", DOT_CELLS),
        ("DOT_FLOOR", DOT_FLOOR),
        ("DOT_RIPPLE", DOT_RIPPLE),
    ],
    ..Design::new(include_str!("dots.wgsl"), sketch)
};

/// Square rings of dots from the middle, each a part of the spectrum, as
/// big as it is loud above the noise floor, lit by the bass rippling out.
fn sketch(mut painter: Painter, scene: &Scene<'_>) -> Painter {
    let Scene {
        picture,
        width,
        height,
        accent,
        ..
    } = *scene;
    let cell = (width.min(height) / DOT_CELLS).max(10.0);
    let (cx, cy) = (width * 0.5, height * 0.5);
    let across = (cx / cell).floor() as i32 + 1;
    let down = (cy / cell).floor() as i32 + 1;
    let rings = (width.max(height) * 0.5 / cell).floor().max(1.0);
    for y in -down..=down {
        for x in -across..=across {
            let along = (x.abs().max(y.abs()) as f32 / rings).min(1.0);
            let value = gated(spectrum(picture, along));
            let age = along * (ROWS - 1) as f32 * DOT_RIPPLE;
            let beat = gated(past(picture, age, 0).max(past(picture, age, 1)));
            let radius = cell * (0.08 + 0.34 * value);
            painter = painter
                .fill_color(tinted(accent, along).opacity(0.25 + 0.5 * value + 0.25 * beat))
                .begin_path()
                .arc(cx + x as f32 * cell, cy + y as f32 * cell, radius, 0.0, TAU)
                .fill();
        }
    }
    painter
}

/// How far `value` is above the dots' noise floor, smoothly, 0 to 1.
fn gated(value: f32) -> f32 {
    let t = ((value - DOT_FLOOR) / (1.0 - DOT_FLOOR)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
