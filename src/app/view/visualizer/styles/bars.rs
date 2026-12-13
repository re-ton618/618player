//! Bars: segmented bars under caps that hold and fall, the waveform behind
//! and a reflection under them, as the old players drew it.

use nsh_core::prelude::*;

use super::super::canvas::{tinted, Scene};
use super::Design;
use crate::app::visualizer::COLUMNS;

/// The floor, of the height from the top; the tallest bar, of the
/// height; the gap either side of a bar, of its slot; an LED cell, in
/// points.
const BAR_FLOOR: f32 = 0.8;
const BAR_TALL: f32 = 0.66;
const BAR_GAP: f32 = 0.12;
const BAR_CELL: f32 = 6.0;

pub(super) static DESIGN: Design = Design {
    floats: &[
        ("BAR_FLOOR", BAR_FLOOR),
        ("BAR_TALL", BAR_TALL),
        ("BAR_GAP", BAR_GAP),
        ("BAR_CELL", BAR_CELL),
    ],
    ..Design::new(include_str!("bars.wgsl"), sketch)
};

/// Segmented bars under their caps, faint above, reflected on the floor.
fn sketch(mut painter: Painter, scene: &Scene<'_>) -> Painter {
    let Scene {
        picture,
        width,
        height,
        accent,
        ..
    } = *scene;
    let base = height * BAR_FLOOR;
    let tall = height * BAR_TALL;
    let margin = width * 0.05;
    let slot = (width - 2.0 * margin) / COLUMNS as f32;
    let bar = slot * (1.0 - 2.0 * BAR_GAP);
    painter =
        painter
            .fill_color(accent.opacity(0.3))
            .fill_rect(margin, base, width - 2.0 * margin, 1.0);
    for column in 0..COLUMNS {
        let value = picture.live(column);
        let held = picture.peaks[2 * column].max(picture.peaks[2 * column + 1]);
        let color = tinted(accent, column as f32 / COLUMNS as f32);
        let x = margin + column as f32 * slot + slot * BAR_GAP;
        let lit = value * tall;
        painter = painter
            .fill_color(color.opacity(0.07))
            .fill_rect(x, base - tall, bar, tall - lit)
            .fill_color(color.opacity(0.55 + 0.45 * value))
            .fill_rect(x, base - lit, bar, lit)
            .fill_color(color.opacity(0.18))
            .fill_rect(x, base + 2.0, bar, lit * 0.3);
        if held > 0.0 {
            painter = painter
                .fill_color(color)
                .fill_rect(x, base - held * tall - 4.0, bar, 2.0);
        }
    }
    painter
}
