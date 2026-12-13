//! Mesh: the spectrum's past as a wireframe landscape, the bass in its
//! middle, rolling away to a horizon that glows with the bass.
//!
//! On the GPU: line by line from the nearest, each a row of the past
//! across the columns (the bass in the middle, mirrored), hidden where a
//! nearer line rises over it; the first line above a point closes the
//! face it lies on.

use nsh_core::prelude::*;

use super::super::canvas::Scene;
use super::Design;
use crate::app::visualizer::{COLUMNS, ROWS};

/// The nearest line's depth and how much deeper each row of the
/// past lies; the camera's height; the tallest spike; the columns apart;
/// the horizon, of the height from the top; the focal length, of the
/// height; how fast the lines fade into the distance, a row.
const MESH_NEAR: f32 = 1.0;
const MESH_STEP: f32 = 0.28;
const MESH_CAMERA: f32 = 0.9;
const MESH_HEIGHT: f32 = 1.1;
const MESH_SPACING: f32 = 0.045;
const MESH_HORIZON: f32 = 0.34;
const MESH_FOCAL: f32 = 1.1;
const MESH_FOG: f32 = 0.03;
/// The lines drawn, every other row of the past, then flat ones out
/// to the horizon.
const MESH_LINES: i32 = 46;

pub(super) static DESIGN: Design = Design {
    floats: &[
        ("MESH_NEAR", MESH_NEAR),
        ("MESH_STEP", MESH_STEP),
        ("MESH_CAMERA", MESH_CAMERA),
        ("MESH_HEIGHT", MESH_HEIGHT),
        ("MESH_SPACING", MESH_SPACING),
        ("MESH_HORIZON", MESH_HORIZON),
        ("MESH_FOCAL", MESH_FOCAL),
        ("MESH_FOG", MESH_FOG),
    ],
    integers: &[("MESH_LINES", MESH_LINES)],
    ..Design::new(include_str!("mesh.wgsl"), sketch)
};

/// The lines of the past from the farthest, each hiding what is behind it
/// under a fill of the ground.
fn sketch(mut painter: Painter, scene: &Scene<'_>) -> Painter {
    let Scene {
        picture,
        width,
        height,
        accent,
        ground,
    } = *scene;
    let focal = height * MESH_FOCAL;
    let horizon = height * MESH_HORIZON;
    let parity = (picture.rows % 2) as i32;
    let reach = COLUMNS as i32 - 1;
    painter = painter
        .fill_color(accent.opacity(0.12 + 0.3 * picture.energy[0]))
        .fill_rect(0.0, horizon - 1.0, width, 2.0);
    for line in (-1..MESH_LINES).rev() {
        let row = (line >= 0).then(|| (2 * line + parity) as usize);
        let age = row.map_or(0.0, |row| row as f32 + picture.scroll);
        let z = MESH_NEAR + age * MESH_STEP;
        let value = |column: usize| match row {
            None => picture.live(column),
            Some(row) if row < ROWS => picture.kept(row, column),
            Some(_) => 0.0,
        };
        let screen = |across: f32, value: f32| {
            (
                width * 0.5 + across * focal / z,
                horizon + (MESH_CAMERA - value * MESH_HEIGHT) * focal / z,
            )
        };
        let flat = screen(0.0, 0.0).1;
        let points: Vec<(f32, f32)> = (-reach..=reach)
            .map(|column| {
                screen(
                    column as f32 * MESH_SPACING,
                    value(column.unsigned_abs() as usize),
                )
            })
            .collect();
        let loudest = (0..COLUMNS).map(value).fold(0.0, f32::max);
        let fog = (-age * MESH_FOG).exp();

        let mut path = painter.begin_path().move_to(0.0, flat);
        for &(x, y) in &points {
            path = path.line_to(x, y);
        }
        painter = path
            .line_to(width, flat)
            .line_to(width, height)
            .line_to(0.0, height)
            .close_path()
            .fill_color(ground)
            .fill();
        let mut path = painter.begin_path().move_to(0.0, flat);
        for &(x, y) in &points {
            path = path.line_to(x, y);
        }
        painter = path
            .line_to(width, flat)
            .stroke_color(accent.opacity(fog * (0.35 + 0.65 * loudest)))
            .line_width(1.0)
            .stroke();
    }
    painter
}
