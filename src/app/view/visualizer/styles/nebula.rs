//! Nebula: a cloud that folds into itself with the mids and beats with the
//! bass, drifting faster the louder; with nothing playing it drifts on,
//! barely.

use std::f32::consts::TAU;
use std::time::Duration;

use nsh_core::prelude::*;

use super::super::canvas::Scene;
use super::Design;
use crate::app::visualizer::BANDS;

pub(super) static DESIGN: Design = Design {
    idles: Some(Duration::from_millis(100)),
    ..Design::new(include_str!("nebula.wgsl"), sketch)
};

/// Glowing clouds that wander with the drift and swell with their bands.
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
        let color = Hsla {
            h: (accent.h + cloud as f32 * 0.07 + drift * 0.01).fract(),
            ..accent
        };
        for layer in 0..LAYERS {
            let scale = 1.0 - layer as f32 / LAYERS as f32 * 0.75;
            painter = painter
                .fill_color(color.opacity(0.04 + 0.1 * value + 0.05 * whole))
                .begin_path()
                .arc(x, y, radius * scale, 0.0, TAU)
                .fill();
        }
    }
    painter
}
