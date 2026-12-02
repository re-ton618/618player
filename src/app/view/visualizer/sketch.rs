//! The newer styles on the CPU, where no shader draws them: simpler
//! pictures of the same, on a canvas, from the constants their programs
//! share (`super::styles`).

use nsh_core::prelude::*;

use super::styles::*;
use super::TAU;
use crate::app::visualizer::{Picture, BANDS, COLUMNS, ROWS};

/// Segmented bars under their caps, faint above, reflected on the floor.
pub(super) fn bars(
    mut painter: Painter,
    picture: &Picture,
    (width, height): (f32, f32),
    accent: Hsla,
) -> Painter {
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

/// The lines of the past from the farthest, each hiding what is behind it
/// under a fill of the ground.
pub(super) fn mesh(
    mut painter: Painter,
    picture: &Picture,
    (width, height): (f32, f32),
    accent: Hsla,
    ground: Hsla,
) -> Painter {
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

/// The past as cells of heat, filling the view.
pub(super) fn studio(
    mut painter: Painter,
    picture: &Picture,
    (width, height): (f32, f32),
    accent: Hsla,
) -> Painter {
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

/// Square rings of dots from the middle, each a part of the spectrum, as
/// big as it is loud above the noise floor, lit by the bass rippling out.
pub(super) fn dots(
    mut painter: Painter,
    picture: &Picture,
    (width, height): (f32, f32),
    accent: Hsla,
) -> Painter {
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

/// Star polygons nested in one another, turning either way, the mirror
/// lines between the wedges through them: each lit by a part of the
/// spectrum, squares at their points sparking with the treble.
pub(super) fn kaleidoscope(
    mut painter: Painter,
    picture: &Picture,
    (width, height): (f32, f32),
    accent: Hsla,
) -> Painter {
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

/// How far `value` is above the dots' noise floor, smoothly, 0 to 1.
fn gated(value: f32) -> f32 {
    let t = ((value - DOT_FLOOR) / (1.0 - DOT_FLOOR)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The spectrum along `x`, 0 the lowest band to 1 the highest.
fn spectrum(picture: &Picture, x: f32) -> f32 {
    let at = x.clamp(0.0, 1.0) * (BANDS - 1) as f32;
    let below = at.floor() as usize;
    let next = (below + 1).min(BANDS - 1);
    lerp(picture.bands[below], picture.bands[next], at.fract())
}

/// Column `column` `age` rows ago, as the programs read it.
fn past(picture: &Picture, age: f32, column: usize) -> f32 {
    let scroll = picture.scroll;
    if age <= scroll {
        return lerp(
            picture.live(column),
            picture.kept(0, column),
            age / scroll.max(1e-3),
        );
    }
    let a = age - scroll;
    let row = a.floor() as usize;
    let gone = (a - (ROWS - 1) as f32).clamp(0.0, 1.0);
    lerp(
        picture.kept(row, column),
        picture.kept(row + 1, column),
        a.fract(),
    ) * (1.0 - gone)
}

/// The accent turned `along` the rainbow a little.
fn tinted(accent: Hsla, along: f32) -> Hsla {
    Hsla {
        h: (accent.h + along * 0.35).rem_euclid(1.0),
        ..accent
    }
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

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
