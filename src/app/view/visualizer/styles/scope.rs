//! Scope: the waveform as an oscilloscope traces it, a glowing beam on a
//! grid.

use nsh_core::prelude::*;

use super::super::canvas::Scene;
use super::Design;
use crate::app::visualizer::WAVE;

/// How far the trace, edge to edge, swings either side of the
/// middle, of the height.
const SWING: f32 = 0.36;

pub(super) static DESIGN: Design = Design {
    floats: &[("SWING", SWING)],
    ..Design::new(include_str!("scope.wgsl"), sketch)
};

/// The waveform over the middle line, in a glow.
fn sketch(painter: Painter, scene: &Scene<'_>) -> Painter {
    let Scene {
        picture,
        width,
        height,
        accent,
        ..
    } = *scene;
    let [bass, _, _, whole] = picture.energy;
    let middle = height * 0.5;
    let step = width / (WAVE - 1) as f32;
    let mut painter = painter
        .fill_color(accent.opacity(0.15))
        .fill_rect(0.0, middle - 0.5, width, 1.0)
        .begin_path();
    for (index, &value) in picture.wave.iter().enumerate() {
        let (x, y) = (index as f32 * step, middle - value * SWING * height);
        painter = if index == 0 {
            painter.move_to(x, y)
        } else {
            painter.line_to(x, y)
        };
    }
    painter
        .stroke_color(accent.opacity(0.2 + 0.2 * whole))
        .line_width(4.0 + 6.0 * bass)
        .stroke()
        .stroke_color(accent)
        .line_width(1.0 + 1.5 * whole)
        .stroke()
}
