//! The picture drawn by the CPU, where no shader draws it: a style's
//! simpler picture of the same ([`Design::sketch`]) on a canvas, and what
//! those pictures read alike, as the programs do (`common.wgsl`).
//!
//! [`Design::sketch`]: super::styles::Design::sketch

use nsh_base::theme;
use nsh_core::prelude::*;

use super::resolved;
use super::styles::design;
use crate::app::visualizer::{Picture, Style};

/// What a style's picture is drawn from: what plays, the room it has, in
/// points, and the theme's colors.
pub(super) struct Scene<'a> {
    pub(super) picture: &'a Picture,
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) accent: Hsla,
    pub(super) ground: Hsla,
}

/// The picture drawn by the CPU: a simpler one of the same.
pub(super) fn cpu(style: Style, picture: Signal<Picture>) -> impl IntoElement {
    let sketch = design(style).sketch;
    let room = signal((0.0_f32, 0.0_f32));
    view()
        .flex_1()
        .min_h(px(0.0))
        .on_layout(move |frame: &Bounds<Points>| {
            room.set((frame.size.width.0, frame.size.height.0));
        })
        .child(
            canvas(move || {
                let accent = resolved(theme().primary);
                let ground = resolved(theme().background);
                let (width, height) = room.get();
                let painter = Painter::new();
                if width <= 0.0 || height <= 0.0 {
                    return painter;
                }
                picture.with(|picture| {
                    let scene = Scene {
                        picture,
                        width,
                        height,
                        accent,
                        ground,
                    };
                    sketch(painter, &scene)
                })
            })
            .flex_1(),
        )
}

/// The accent turned `along` the rainbow a little.
pub(super) fn tinted(accent: Hsla, along: f32) -> Hsla {
    Hsla {
        h: (accent.h + along * 0.35).rem_euclid(1.0),
        ..accent
    }
}

/// A number from 0 to 1 for a point, out of its bits, as the programs'
/// `hash`: what they place by a number of its own, the CPU's pictures
/// place where they do.
pub(super) fn hash(x: f32, y: f32) -> f32 {
    let mut n = x.to_bits().wrapping_mul(0x9e37_79b1) ^ y.to_bits().wrapping_mul(0x85eb_ca6b);
    n = (n ^ (n >> 16)).wrapping_mul(0x7feb_352d);
    n = (n ^ (n >> 15)).wrapping_mul(0x846c_a68b);
    n ^= n >> 16;
    (n >> 8) as f32 / 16_777_216.0
}
