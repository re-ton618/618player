//! Meadow: a photo of barley in the wind, drawn in ASCII: each cell of
//! text a stroke turned as the strands under it turn. They sway like a
//! school of fish, stirring where they stand; every sudden rise in the
//! sound, a drum or a clap or a horn coming in, is a gust from the right
//! (or now and then from the bottom left) that turns stretches of the
//! whole field at once, and they swing back and settle.
//!
//! On the GPU: its photo ([`field`]) in ASCII, as living-ascii draws its
//! own: a field of strands, each cell of text ([`glyphs`]) a stroke of the
//! strand on top of it. The strands lie in rows along the way the photo's
//! run, end to end; a cell works out which it is on and how far up it, so
//! that the cells of one strand turn as one blade, more toward its tip,
//! each strand its own way. It runs at rest as the photo's strands run at
//! its middle, and carries the photo where it stood at rest, so that the
//! photo sways with it.
//!
//! In still air the strands stir where they stand, like a school of fish:
//! whole regions turn together one way and then another, smaller ones
//! ruffle within them, the whole leans a little and each strand adds a
//! motion of its own, none of it crossing the field. With nothing playing
//! they go on so, slower and dim.
//!
//! The sound blows on them in gusts ([`Picture::gusts`]): every sudden
//! rise of it, a drum or a clap or a horn coming in, is a gust the frame
//! it is heard, from the right or now and then from the bottom left. A
//! gust comes from nowhere in the view and crosses nothing: it falls on
//! ragged stretches of the whole field at once, the more of it the
//! stronger but never all of it, and in its lee only half as hard; it
//! turns their strands toward the way it blows (flat, from the right; up
//! and over, from below), those square to it the most; they swing back
//! and settle, each at its own pace. A faint sheen and glints go over
//! them as they turn, and a little of the accent. How loud it has been
//! lately stirs the whole more, the mids ruffle it, and tufts flutter
//! while it is loud.
//!
//! [`Picture::gusts`]: crate::app::visualizer::Picture::gusts
//!
//! The cell draws the stroke of its strand's heading (or, where no strand
//! shows, a dot of the density ramp), its color solved so that the cell
//! averages to the field's.

use std::f32::consts::TAU;
use std::time::Duration;

use nsh_core::prelude::*;

use super::super::canvas::Scene;
use super::Design;

mod field;
mod glyphs;

/// How wide and how long a strand is, in pixels of its glyphs, and
/// how much of it, from its root, lies under the next one's tip, where the
/// ground shows; how far its picture sways with it, of the photo's height;
/// how far behind the root its tip turns in still air, in seconds; how
/// much the strands stir in still air, how much more when it has been
/// loud, how much more their ruffle at full mids, and how far tufts of
/// them flutter when it is loud this moment, in radians; how far, in
/// radians, a gust of full strength turns the strands square to it, and
/// in how many seconds they settle; where the sun is, in radians up from
/// the right; the light the photo's median is brought to, in linear
/// light, when the sound is loud (taken in full light, it would draw
/// every cell a heavy stroke on a bright glow, and no strand would read),
/// and how much its tones are spread about it.
const MEADOW_STRAND_WIDTH: f32 = 7.0;
const MEADOW_STRAND_LENGTH: f32 = 70.0;
const MEADOW_BARE: f32 = 0.1;
const MEADOW_LENGTH: f32 = 0.05;
const MEADOW_LAG: f32 = 0.36;
const MEADOW_CALM: f32 = 0.16;
const MEADOW_AIR: f32 = 0.8;
const MEADOW_MIDS: f32 = 0.4;
const MEADOW_FLUTTER: f32 = 0.3;
const MEADOW_BEAT: f32 = 1.6;
const MEADOW_SETTLE: f32 = 0.3;
const MEADOW_SUN: f32 = 2.27;
const MEADOW_EXPOSURE: f32 = 0.105;
const MEADOW_CONTRAST: f32 = 1.15;

pub(super) static DESIGN: Design = Design {
    floats: &[
        ("MEADOW_STRAND_WIDTH", MEADOW_STRAND_WIDTH),
        ("MEADOW_STRAND_LENGTH", MEADOW_STRAND_LENGTH),
        ("MEADOW_BARE", MEADOW_BARE),
        ("MEADOW_LENGTH", MEADOW_LENGTH),
        ("MEADOW_LAG", MEADOW_LAG),
        ("MEADOW_CALM", MEADOW_CALM),
        ("MEADOW_AIR", MEADOW_AIR),
        ("MEADOW_MIDS", MEADOW_MIDS),
        ("MEADOW_FLUTTER", MEADOW_FLUTTER),
        ("MEADOW_BEAT", MEADOW_BEAT),
        ("MEADOW_SETTLE", MEADOW_SETTLE),
        ("MEADOW_SUN", MEADOW_SUN),
        ("MEADOW_EXPOSURE", MEADOW_EXPOSURE),
        ("MEADOW_CONTRAST", MEADOW_CONTRAST),
    ],
    prelude: || field::wgsl() + &glyphs::wgsl(),
    backdrop: field::picture,
    idles: Some(Duration::from_millis(33)),
    ..Design::new(include_str!("meadow.wgsl"), sketch)
};

/// A field of short strokes, each turned as the grass under it stirs
/// where it stands, more the louder it has been; each gust turns stretches
/// of the whole field toward the way it blows, which swing back and settle,
/// and light with it; coarser than the GPU's.
fn sketch(mut painter: Painter, scene: &Scene<'_>) -> Painter {
    const CELL: f32 = 14.0;
    let Scene {
        picture,
        width,
        height,
        accent,
        ..
    } = *scene;
    let t = picture.clock;
    let wind = field::wind();
    let amp = MEADOW_CALM * (1.0 + MEADOW_AIR * picture.air);
    painter = painter
        .fill_color(Hsla { l: 0.08, ..accent })
        .fill_rect(0.0, 0.0, width, height);
    let columns = (width / CELL).ceil() as u32;
    let rows = (height / CELL).ceil() as u32;
    for row in 0..rows {
        for column in 0..columns {
            let (x, y) = ((column as f32 + 0.5) * CELL, (row as f32 + 0.5) * CELL);
            let (qx, qy) = (x / height, (height - y) / height);
            let id = jitter(column, row);
            let up = 0.3 + 0.7 * jitter(row + 911, column).sqrt();
            let phase = jitter(column + 577, row);
            // Still air, as the GPU's but of plain waves that stand.
            let z = t - MEADOW_LAG * up;
            let stir = (TAU * (1.1 * qx + 0.3 * (TAU * 0.8 * qy).sin()) + 0.9 * z).sin()
                * (TAU * (1.4 * qy + 0.3 * (TAU * 0.6 * qx).sin()) - 0.7 * z).sin();
            let ruffle = (TAU * (2.9 * qx - 1.3 * qy) + 1.6 * z).sin()
                * (TAU * (2.3 * qy + 1.1 * qx) - 1.3 * z).sin();
            let rest = wind + (id - 0.5) * 0.25;
            let (mut struck, mut beat) = (0.0_f32, 0.0_f32);
            for &[toward, strength, own, age] in &picture.gusts {
                if strength <= 0.0 {
                    continue;
                }
                // Where it falls, as the GPU's but of plain waves.
                let waves =
                    (TAU * (1.3 * qx + 0.618 * own)).sin() * (TAU * (1.7 * qy + 0.382 * own)).sin();
                let fallen = ((0.5 + 0.5 * waves - (0.62 - 0.22 * strength)) / 0.3).clamp(0.0, 1.0);
                let turn = (MEADOW_BEAT * (0.45 + 0.55 * strength) * (toward - rest).sin())
                    .clamp(-1.1, 1.1);
                let pressed = fallen
                    * (1.0 - (-(age + 0.012) / 0.02).exp())
                    * (-age / (MEADOW_SETTLE * (0.7 + 0.6 * id))).exp();
                struck += turn * pressed * (TAU * (0.5 + 0.5 * phase) * age).cos();
                beat += strength * pressed;
            }
            let bend =
                ((0.6 * stir + 0.4 * ruffle) * amp + struck).clamp(-1.45, 1.45) * up.powf(1.1);
            let heading = rest + bend;
            let hills = 0.5 + 0.5 * (TAU * (1.2 * qx + 0.7 * qy + 0.3 * (2.6 * qy).sin())).sin();
            let lum = hills * (0.6 + 0.4 * id) * up;
            let half = CELL * 0.45;
            let (dx, dy) = (heading.cos() * half, -heading.sin() * half);
            painter = painter
                .stroke_color(Hsla {
                    l: 0.12 + 0.45 * lum * (0.75 + 0.15 * beat.min(1.0)),
                    ..accent
                })
                .line_width(1.5)
                .begin_path()
                .move_to(x - dx, y - dy)
                .line_to(x + dx, y + dy)
                .stroke();
        }
    }
    painter
}

/// A number from 0 to 1 for `a` and `b`, the same each time.
fn jitter(a: u32, b: u32) -> f32 {
    let mut n = a.wrapping_mul(0x9e37_79b1) ^ b.wrapping_mul(0x85eb_ca6b);
    n = (n ^ (n >> 16)).wrapping_mul(0x7feb_352d);
    n = (n ^ (n >> 15)).wrapping_mul(0x846c_a68b);
    n ^= n >> 16;
    (n >> 8) as f32 / 16_777_216.0
}
