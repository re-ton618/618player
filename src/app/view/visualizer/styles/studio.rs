//! Studio: the spectrum's past painted as a spectrogram filling the tab,
//! the newest at the right.
//!
//! On the GPU: the spectrogram filling the view, the newest at its
//! right and the bass at its bottom, under a grid whose time lines move
//! with it.

use nsh_core::prelude::*;

use super::super::canvas::Scene;
use super::Design;
use crate::app::visualizer::{COLUMNS, ROWS};

/// The inset around the spectrogram, in points.
const STUDIO_INSET: f32 = 10.0;

pub(super) static DESIGN: Design = Design {
    floats: &[("STUDIO_INSET", STUDIO_INSET)],
    ..Design::new(include_str!("studio.wgsl"), sketch)
};

/// The past as cells of heat, filling the view.
fn sketch(mut painter: Painter, scene: &Scene<'_>) -> Painter {
    let Scene {
        picture,
        width,
        height,
        accent,
        ..
    } = *scene;
    let (left, top) = (STUDIO_INSET, STUDIO_INSET);
    let (right, bottom) = (width - STUDIO_INSET, height - STUDIO_INSET);
    let (room_x, room_y) = ((right - left).max(1.0), (bottom - top).max(1.0));
    let cell_x = room_x / (ROWS + 1) as f32;
    let cell_y = room_y / COLUMNS as f32;
    for column in 0..COLUMNS {
        let y = bottom - (column + 1) as f32 * cell_y;
        let now = picture.live(column);
        if now >= 0.02 {
            let wide = cell_x * picture.scroll;
            painter =
                painter
                    .fill_color(heat(accent, now))
                    .fill_rect(right - wide, y, wide, cell_y);
        }
        for row in 0..ROWS {
            let value = picture.kept(row, column);
            if value < 0.02 {
                continue;
            }
            let x = right - (row as f32 + 1.0 + picture.scroll) * cell_x;
            painter =
                painter
                    .fill_color(heat(accent, value))
                    .fill_rect(x, y, cell_x + 0.5, cell_y + 0.5);
        }
    }
    frame(painter, accent, (left, top), (right, bottom))
}

/// A spectrogram's color, 0 to 1: the accent, warmer and lighter the
/// louder.
fn heat(accent: Hsla, value: f32) -> Hsla {
    let value = value.clamp(0.0, 1.0);
    Hsla {
        h: (accent.h - 0.12 * value).rem_euclid(1.0),
        l: 0.2 + 0.65 * value,
        ..accent
    }
    .opacity(0.25 + 0.75 * value)
}

/// The edge of the box from `low` to `high`.
fn frame(painter: Painter, accent: Hsla, low: (f32, f32), high: (f32, f32)) -> Painter {
    painter
        .stroke_color(accent.opacity(0.5))
        .line_width(1.0)
        .begin_path()
        .move_to(low.0, low.1)
        .line_to(high.0, low.1)
        .line_to(high.0, high.1)
        .line_to(low.0, high.1)
        .close_path()
        .stroke()
}
