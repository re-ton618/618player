//! Halo: the spectrum as spokes around a ring that swells with the bass,
//! the waveform circling inside it.

use std::f32::consts::{PI, TAU};

use nsh_core::prelude::*;

use super::super::canvas::Scene;
use super::Design;
use crate::app::visualizer::BANDS;

/// The ring, of the shorter side, and how much it swells with the
/// bass; the longest spoke, of the shorter side; how much of its slot a
/// spoke fills.
const RADIUS: f32 = 0.2;
const SWELL: f32 = 0.18;
const REACH: f32 = 0.26;
const FILL: f32 = 0.6;

pub(super) static DESIGN: Design = Design {
    floats: &[
        ("RADIUS", RADIUS),
        ("SWELL", SWELL),
        ("REACH", REACH),
        ("FILL", FILL),
    ],
    ..Design::new(include_str!("halo.wgsl"), sketch)
};

/// Spokes around a ring, mirrored either side, over a disc lit by the bass.
fn sketch(mut painter: Painter, scene: &Scene<'_>) -> Painter {
    let Scene {
        picture,
        width,
        height,
        accent,
        ..
    } = *scene;
    let [bass, _, _, whole] = picture.energy;
    let short = width.min(height);
    let (cx, cy) = (width / 2.0, height / 2.0);
    let radius = short * RADIUS * (1.0 + SWELL * bass);
    let slot = PI / BANDS as f32;
    let gap = 3.0;
    painter = painter
        .fill_color(accent.opacity(0.06 + 0.3 * bass))
        .begin_path()
        .arc(cx, cy, radius, 0.0, TAU)
        .fill()
        .stroke_color(accent.opacity(0.5 + 0.5 * whole))
        .line_width(1.5)
        .stroke()
        .line_width((radius * slot * FILL).max(1.0));
    for (band, (&value, &peak)) in picture.bands.iter().zip(&picture.peaks).enumerate() {
        let reach = (value * REACH * short).max(2.0);
        for side in [-1.0_f32, 1.0] {
            let angle = side * (band as f32 + 0.5) * slot;
            let (dx, dy) = (angle.sin(), -angle.cos());
            let at = |out: f32| (cx + dx * (radius + out), cy + dy * (radius + out));
            let ((x0, y0), (x1, y1)) = (at(gap), at(gap + reach));
            painter = painter
                .stroke_color(accent.opacity(0.35 + 0.65 * value))
                .begin_path()
                .move_to(x0, y0)
                .line_to(x1, y1)
                .stroke();
            if peak > 0.0 {
                let held = gap + peak * REACH * short;
                let ((x0, y0), (x1, y1)) = (at(held + 2.0), at(held + 4.0));
                painter = painter
                    .stroke_color(accent)
                    .begin_path()
                    .move_to(x0, y0)
                    .line_to(x1, y1)
                    .stroke();
            }
        }
    }
    painter
}
