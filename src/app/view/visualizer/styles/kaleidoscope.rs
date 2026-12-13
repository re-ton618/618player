//! Kaleidoscope: the plane folded by mirrors again and again into stars
//! and triangles, each fold's lines lit by a part of the spectrum, the
//! facets between them by the past.
//!
//! On the GPU: the plane folded into mirrored wedges that
//! turn with the drift, then folded into itself again and again, each
//! fold turned a little and smaller: straight mirror lines meeting in
//! stars and triangles, each fold's lit by a part of the spectrum, the
//! facets between them glowing with the past and squares where the lines
//! cross sparking with the treble.

use std::f32::consts::TAU;

use nsh_core::prelude::*;

use super::super::canvas::{spectrum, tinted, Scene};
use super::Design;

/// Its mirrored wedges; how far out the CPU's reaches, of
/// the shorter side; how many times the plane folds into itself.
const KALEIDOSCOPE_WEDGES: f32 = 8.0;
const KALEIDOSCOPE_REACH: f32 = 0.75;
const KALEIDOSCOPE_FOLDS: i32 = 6;

pub(super) static DESIGN: Design = Design {
    floats: &[
        ("KALEIDOSCOPE_WEDGES", KALEIDOSCOPE_WEDGES),
        ("KALEIDOSCOPE_REACH", KALEIDOSCOPE_REACH),
    ],
    integers: &[("KALEIDOSCOPE_FOLDS", KALEIDOSCOPE_FOLDS)],
    ..Design::new(include_str!("kaleidoscope.wgsl"), sketch)
};

/// Star polygons nested in one another, turning either way, the mirror
/// lines between the wedges through them: each lit by a part of the
/// spectrum, squares at their points sparking with the treble.
fn sketch(mut painter: Painter, scene: &Scene<'_>) -> Painter {
    let Scene {
        picture,
        width,
        height,
        accent,
        ..
    } = *scene;
    let short = width.min(height);
    let (cx, cy) = (width * 0.5, height * 0.5);
    let [bass, _, treble, _] = picture.energy;
    let wedges = KALEIDOSCOPE_WEDGES as usize;
    let wedge = TAU / KALEIDOSCOPE_WEDGES;
    let outer = KALEIDOSCOPE_REACH * short * 0.5 * (1.0 + 0.1 * bass);
    let spin = picture.drift * 0.05;
    for index in 0..wedges {
        let angle = spin + index as f32 * wedge;
        painter = painter
            .stroke_color(accent.opacity(0.25))
            .line_width(1.0)
            .begin_path()
            .move_to(cx, cy)
            .line_to(cx + angle.cos() * outer, cy + angle.sin() * outer)
            .stroke();
    }
    let folds = KALEIDOSCOPE_FOLDS as usize;
    for fold in 0..folds {
        let along = fold as f32 / folds as f32;
        let value = spectrum(picture, along + 0.08);
        let radius = outer * (fold + 1) as f32 / folds as f32;
        let turned = if fold % 2 == 0 { spin } else { -spin } + fold as f32 * 0.3;
        let point = |index: usize| {
            let angle = turned + index as f32 * wedge;
            (cx + angle.cos() * radius, cy + angle.sin() * radius)
        };
        let color = tinted(accent, along);
        let mut path = painter.begin_path().move_to(point(0).0, point(0).1);
        let mut at = 0;
        for _ in 0..wedges {
            at = (at + 3) % wedges;
            path = path.line_to(point(at).0, point(at).1);
        }
        painter = path
            .close_path()
            .stroke_color(color.opacity(0.3 + 0.7 * value))
            .line_width(1.0 + 2.0 * value)
            .stroke();
        let spark = 2.0 + 4.0 * treble;
        for index in 0..wedges {
            let (x, y) = point(index);
            painter = painter
                .fill_color(color.opacity(0.3 + 0.7 * treble))
                .fill_rect(x - spark * 0.5, y - spark * 0.5, spark, spark);
        }
    }
    painter
}
