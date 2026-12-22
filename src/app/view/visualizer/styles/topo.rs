//! Topo: a topographic map of a land that changes where it lies, whose
//! contours answer how loud the sound is and, a little, its pitch.
//!
//! The louder it has been lately, the steeper the land and the more
//! contours it has, and the faster its hills rise, sink, join and part in
//! place, so that however long a song stays loud the view fills with new
//! land. The louder this moment, the
//! further every contour is pushed downhill: the map breathes with the
//! beat. Every strong rise in the sound (a kick, a horn coming in) raises
//! a hill somewhere of its own, the stronger the wider: rings born
//! at its top that spread out, lit, and sink back into the land.
//!
//! The light comes three ways: up the land as loud as it has been lately,
//! higher with each beat over that; along each height its own pitch, the
//! bass in the valleys and the treble on the tops; and on every new hill
//! while it stands. Contours under it are lit in the accent, those above
//! it faint. With nothing playing the land drifts on, barely.

use std::f32::consts::TAU;
use std::time::Duration;

use nsh_core::prelude::*;

use super::super::canvas::{hash, Scene};
use super::Design;
use crate::app::visualizer::{BANDS, GUST_SECONDS};

/// How large a piece of the land the view shows (its height, as the land
/// is measured); how far the land is folded into itself; how much of the
/// heights from bottom to top it spans (the noise it is made of keeps near
/// its middle; eased toward the bottom and the top, never flat at them); how fast it changes, of the picture's drift.
const TOPO_SPAN: f32 = 2.6;
const TOPO_WARP: f32 = 1.4;
const TOPO_RELIEF: f32 = 2.0;
const TOPO_DRIFT: f32 = 0.12;
/// How many contours the land has from bottom to top in silence, and how
/// many more when it has been as loud as it gets.
const TOPO_LINES_QUIET: f32 = 10.0;
const TOPO_LINES_LOUD: f32 = 5.0;
/// How far, of the way between two contours, the loudest moment pushes
/// them downhill.
const TOPO_SURGE: f32 = 0.6;
/// Every how many contours one is drawn bolder.
const TOPO_INDEX: i32 = 4;
/// How high up the land the light reaches in silence, how much higher as
/// loud as it has been lately, and how much higher again for each beat
/// over that.
const TOPO_FLOOD_LOW: f32 = 0.05;
const TOPO_FLOOD_AIR: f32 = 0.2;
const TOPO_FLOOD_BEAT: f32 = 1.0;
/// How much louder than the song has been lately a band is before the
/// contours at its height light, and how much they light at most.
const TOPO_PITCH_FROM: f32 = 0.15;
const TOPO_PITCH_LIGHT: f32 = 0.5;
/// How high up the land the contours are lit with nothing playing, the
/// rings round its highest tops, and how much; less as the music gets loud.
const TOPO_SUMMIT: f32 = 0.82;
const TOPO_SUMMIT_LIGHT: f32 = 0.8;
/// The hill a gust of full strength raises: how tall, of the land; how
/// wide, as the land is measured; in how many seconds it gets most of the
/// way up; how far from round it is; how much of the view, across and
/// down, hills rise in; how strong a gust is before it raises one.
const TOPO_HILL_RISE: f32 = 0.35;
const TOPO_HILL_REACH: f32 = 0.45;
const TOPO_HILL_GROW: f32 = 0.15;
const TOPO_HILL_ROUGH: f32 = 0.9;
const TOPO_HILL_ACROSS: f32 = 0.8;
const TOPO_HILL_LEAST: f32 = 0.35;

pub(super) static DESIGN: Design = Design {
    floats: &[
        ("TOPO_SPAN", TOPO_SPAN),
        ("TOPO_WARP", TOPO_WARP),
        ("TOPO_RELIEF", TOPO_RELIEF),
        ("TOPO_DRIFT", TOPO_DRIFT),
        ("TOPO_LINES_QUIET", TOPO_LINES_QUIET),
        ("TOPO_LINES_LOUD", TOPO_LINES_LOUD),
        ("TOPO_SURGE", TOPO_SURGE),
        ("TOPO_FLOOD_LOW", TOPO_FLOOD_LOW),
        ("TOPO_FLOOD_AIR", TOPO_FLOOD_AIR),
        ("TOPO_FLOOD_BEAT", TOPO_FLOOD_BEAT),
        ("TOPO_PITCH_FROM", TOPO_PITCH_FROM),
        ("TOPO_PITCH_LIGHT", TOPO_PITCH_LIGHT),
        ("TOPO_SUMMIT", TOPO_SUMMIT),
        ("TOPO_SUMMIT_LIGHT", TOPO_SUMMIT_LIGHT),
        ("TOPO_HILL_RISE", TOPO_HILL_RISE),
        ("TOPO_HILL_REACH", TOPO_HILL_REACH),
        ("TOPO_HILL_GROW", TOPO_HILL_GROW),
        ("TOPO_HILL_ROUGH", TOPO_HILL_ROUGH),
        ("TOPO_HILL_ACROSS", TOPO_HILL_ACROSS),
        ("TOPO_HILL_LEAST", TOPO_HILL_LEAST),
    ],
    integers: &[("TOPO_INDEX", TOPO_INDEX)],
    idles: Some(Duration::from_millis(33)),
    ..Design::new(include_str!("topo.wgsl"), sketch)
};

/// How tall the hill a gust of `strength` raises stands `age` seconds
/// after it landed, of the land, and how wide it is, as the land is
/// measured: as the program's `hill`.
fn hill(strength: f32, age: f32) -> (f32, f32) {
    let over = (strength - TOPO_HILL_LEAST).max(0.0) / (1.0 - TOPO_HILL_LEAST);
    if over == 0.0 {
        return (0.0, 0.0);
    }
    let grown = 1.0 - (-age / TOPO_HILL_GROW).exp();
    let left = (1.0 - age / GUST_SECONDS).max(0.0);
    let tall = TOPO_HILL_RISE * (0.4 + 0.6 * over) * grown * left * left.sqrt();
    let wide = TOPO_HILL_REACH * (0.5 + 0.7 * strength) * (0.6 + 0.8 * age / GUST_SECONDS);
    (tall, wide)
}

/// How high up the land the light reaches: as the program's `flood`.
fn flood(air: f32, whole: f32) -> f32 {
    TOPO_FLOOD_LOW + TOPO_FLOOD_AIR * air + TOPO_FLOOD_BEAT * (whole - air).max(0.0)
}

/// A few hills drifting by and one for each gust, as wobbling rings of
/// contours, numbered and lit as the GPU's are.
fn sketch(mut painter: Painter, scene: &Scene<'_>) -> Painter {
    const HILLS: usize = 3;
    let Scene {
        picture,
        width,
        height,
        accent,
        ..
    } = *scene;
    let lines = TOPO_LINES_QUIET + TOPO_LINES_LOUD * picture.air;
    let surge = picture.loud * TOPO_SURGE;
    let flood = flood(picture.air, picture.energy[3]);
    let unit = height / TOPO_SPAN;
    let drift = picture.drift * TOPO_DRIFT;
    let shine = |at: f32| {
        let band = picture.bands[((at * (BANDS - 1) as f32) as usize).min(BANDS - 1)];
        let pitch = ((band - picture.air - TOPO_PITCH_FROM) / 0.3).clamp(0.0, 1.0);
        let summit = if at > TOPO_SUMMIT {
            (1.0 - picture.air) * TOPO_SUMMIT_LIGHT
        } else {
            0.0
        };
        if at < flood {
            1.0
        } else {
            (pitch * TOPO_PITCH_LIGHT).max(summit)
        }
    };
    for hill in 0..HILLS {
        let own = hill as f32 + 1.0;
        let phase = own * 2.1 + drift;
        let cx = width * (0.15 + 0.7 * hash(own, 0.5)) + width * 0.05 * phase.sin();
        let cy = height * (0.2 + 0.6 * hash(0.5, own)) + height * 0.05 * (phase * 0.7).cos();
        let reach = width.max(height) * 0.45 * (0.6 + 0.4 * hash(own, own));
        for k in 1..=lines.ceil() as i32 {
            let at = (k as f32 - surge) / lines;
            if (0.0..1.0).contains(&at) {
                let radius = reach * (1.0 - at);
                painter = rings(
                    painter,
                    (cx, cy),
                    radius,
                    phase + at * 2.0,
                    accent,
                    k,
                    shine(at),
                );
            }
        }
    }
    for &[_, strength, own, age] in &picture.gusts {
        if strength <= 0.0 {
            continue;
        }
        let (tall, wide) = self::hill(strength, age);
        let cx = width * (0.5 + (hash(own, 0.5) - 0.5) * TOPO_HILL_ACROSS);
        let cy = height * (0.5 + (hash(0.5, own) - 0.5) * TOPO_HILL_ACROSS);
        let count = (tall * lines).floor() as i32;
        for ring in 1..=count {
            // Where the hill stands that high: how far from its top.
            let share = ring as f32 / (tall * lines);
            let radius = wide * unit * (-share.ln()).max(0.0).sqrt();
            let lit = if tall > 0.18 { 1.0 } else { 0.0 };
            painter = rings(painter, (cx, cy), radius, own, accent, ring, lit);
        }
    }
    painter
}

/// A wobbling ring around `(cx, cy)`, the `k`th contour, lit `lit`.
fn rings(
    mut painter: Painter,
    (cx, cy): (f32, f32),
    radius: f32,
    phase: f32,
    accent: Hsla,
    k: i32,
    lit: f32,
) -> Painter {
    const POINTS: usize = 48;
    let index = k % TOPO_INDEX == 0;
    let faint = if index { 0.35 } else { 0.18 };
    let shown = if index { 1.0 } else { 0.6 };
    let color = accent.opacity(faint + (shown - faint) * lit);
    let point = |i: usize| {
        let angle = i as f32 / POINTS as f32 * TAU;
        let wobble =
            1.0 + 0.14 * (3.0 * angle + phase).sin() + 0.07 * (5.0 * angle - phase * 1.3).sin();
        (
            cx + angle.cos() * radius * wobble * 1.4,
            cy + angle.sin() * radius * wobble * 0.7,
        )
    };
    let (x, y) = point(0);
    painter = painter
        .stroke_color(color)
        .line_width(if index { 1.4 } else { 0.8 })
        .begin_path()
        .move_to(x, y);
    for i in 1..=POINTS {
        let (x, y) = point(i);
        painter = painter.line_to(x, y);
    }
    painter.stroke()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hill_rises_at_once_spreads_and_is_gone_with_its_gust() {
        let tall = |age: f32| hill(1.0, age).0;
        let wide = |age: f32| hill(1.0, age).1;
        assert_eq!(tall(0.0), 0.0);
        assert!(tall(0.2) > 0.5 * TOPO_HILL_RISE, "{}", tall(0.2));
        assert!(
            tall(0.3) > tall(0.8) && tall(0.8) > tall(1.1),
            "{}",
            tall(0.8)
        );
        assert_eq!(tall(GUST_SECONDS), 0.0);
        assert!(wide(0.0) < wide(0.6) && wide(0.6) < wide(GUST_SECONDS));
        // A kick raises a taller, wider hill than a clap; the faintest
        // rises raise none.
        assert!(hill(1.0, 0.3).0 > hill(0.6, 0.3).0);
        assert!(hill(1.0, 0.3).1 > hill(0.6, 0.3).1);
        assert_eq!(hill(0.3, 0.3).0, 0.0);
    }

    #[test]
    fn the_light_climbs_with_the_beat_not_with_loudness_alone() {
        // Loud a long while: not all of the land is lit.
        assert!(flood(0.9, 0.9) < 0.6, "{}", flood(0.9, 0.9));
        // A beat over it lights higher.
        assert!(flood(0.6, 0.9) > flood(0.6, 0.6) + 0.25);
        // Loud a long while, the light stays in the valleys.
        assert!(flood(0.9, 0.9) < 0.3, "{}", flood(0.9, 0.9));
        assert!(flood(0.0, 0.0) > 0.0);
    }
}
