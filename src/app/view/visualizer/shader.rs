//! The picture drawn by the GPU: a style's program ([`Design::program`])
//! after what every program starts with (`common.wgsl`) and the constants
//! it shares with the CPU's drawing, fed what plays as its uniforms.
//!
//! [`Design::program`]: super::styles::Design::program

use std::f32::consts::TAU;

use nsh_base::theme;
use nsh_core::prelude::*;
use nsh_core::shader::{Shader, UniformValue};

use super::resolved;
use super::styles::{design, Design};
use crate::app::visualizer::{
    Picture, Style, BANDS, COLUMNS, GUSTS, GUST_SECONDS, HISTORY, ROWS, WAVE,
};

/// The spectrum's past goes to a shader three values to a number, eight
/// bits each: its uniforms hold at most 4 KiB, too few for a number each.
const PER_WORD: usize = 3;
const HISTORY_QUADS: usize = HISTORY.div_ceil(PER_WORD).div_ceil(4);
const _: () = assert!(HISTORY_QUADS == 171, "COMMON's `history` has 171");
const _: () = assert!(GUSTS == 12, "COMMON's `gusts` has 12");

/// What every style's program starts with, after its constants
/// ([`constants`]): the uniforms, how to read them, a band's color, the
/// spectrum's past and a few helpers.
const COMMON: &str = include_str!("common.wgsl");

/// The constants a program shares with the CPU's drawing: what every
/// style reads of the picture, then `design`'s own.
fn constants(design: &Design) -> String {
    let floats = [
        ("BANDS", BANDS as f32),
        ("TAU", TAU),
        ("GUST_SECONDS", GUST_SECONDS),
    ]
    .into_iter()
    .chain(design.floats.iter().copied());
    let integers = [
        ("WAVE", WAVE as i32),
        ("COLUMNS", COLUMNS as i32),
        ("ROWS", ROWS as i32),
        ("GUSTS", GUSTS as i32),
    ]
    .into_iter()
    .chain(design.integers.iter().copied());
    let mut source = String::new();
    for (name, value) in floats {
        source += &format!("const {name}: f32 = {value:?};\n");
    }
    for (name, value) in integers {
        source += &format!("const {name}: i32 = {value};\n");
    }
    source
}

/// The GPU's program for `style`.
fn source(style: Style) -> String {
    let design = design(style);
    format!(
        "{}{COMMON}{}{}",
        constants(design),
        (design.prelude)(),
        design.program
    )
}

/// The GPU's program for `style`, or `None` (said why) when it does not
/// compile.
pub(super) fn program(style: Style) -> Option<Shader> {
    Shader::compile(&source(style))
        .inspect_err(|error| {
            eprintln!(
                "The {} visualizer's shader failed to compile: {error}",
                style.label()
            );
        })
        .ok()
}

/// The picture drawn by the GPU. A style with a backdrop draws through
/// it: its program reads it as what it draws (`sample_content`).
pub(super) fn gpu(
    style: Style,
    program: Shader,
    picture: Signal<Picture>,
    resting: Memo<bool>,
) -> impl IntoElement {
    let view = match (design(style).backdrop)() {
        Some(backdrop) => shader_effect().child(
            image(backdrop)
                .object_fit(ResizeMode::Stretch)
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(0.0)),
        ),
        None => shader(),
    };
    view.source(program)
        .uniform("bands", move || {
            picture.with(|picture| quads(&picture.bands))
        })
        .uniform("peaks", move || {
            picture.with(|picture| quads(&picture.peaks))
        })
        .uniform("wave", move || picture.with(|picture| quads(&picture.wave)))
        .uniform("energy", move || {
            picture.with(|picture| UniformValue::from(picture.energy))
        })
        .uniform("motion", move || {
            picture.with(|picture| {
                let rows = (picture.rows % 8) as f32;
                UniformValue::from([picture.drift, picture.scroll, rows, 0.0])
            })
        })
        .uniform("history", move || {
            picture.with(|picture| quads(&packed(&picture.history)))
        })
        .uniform("gusts", move || {
            picture
                .with(|picture| UniformValue::List(picture.gusts.map(UniformValue::from).to_vec()))
        })
        .uniform("air", move || {
            picture
                .with(|picture| UniformValue::from([picture.clock, picture.air, picture.loud, 0.0]))
        })
        .uniform("accent", move || {
            UniformValue::from(resolved(theme().primary))
        })
        .uniform("ground", move || {
            UniformValue::from(resolved(theme().background))
        })
        // At rest its own clock stops: it is drawn again only as the
        // picture changes, which a style that idles has it do.
        .paused(move || resting.get())
        .flex_1()
        .min_h(px(0.0))
}

/// `values` as a shader's `array<vec4f, N>`.
fn quads(values: &[f32]) -> UniformValue {
    UniformValue::List(
        values
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&quad| UniformValue::from(quad))
            .collect(),
    )
}

/// The spectrum's past as a shader takes it: three values to a number,
/// the first in its highest eight bits, whole numbers below 2^24 that an
/// `f32` holds exactly.
fn packed(history: &[f32; HISTORY]) -> [f32; HISTORY_QUADS * 4] {
    let mut words = [0.0; HISTORY_QUADS * 4];
    for (word, values) in words.iter_mut().zip(history.chunks(PER_WORD)) {
        *word = (0..PER_WORD).fold(0.0, |packed, slot| {
            let value = values.get(slot).copied().unwrap_or_default();
            packed * 256.0 + (value.clamp(0.0, 1.0) * 255.0).round()
        });
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_styles_program_compiles() {
        for style in Style::ALL {
            if let Err(error) = Shader::compile(&source(style)) {
                panic!("{}: {error}", style.label());
            }
        }
    }

    #[test]
    fn the_uniforms_hold_what_the_picture_has() {
        let picture = Picture::default();
        let count = |value: UniformValue| match value {
            UniformValue::List(list) => list.len(),
            _ => 0,
        };
        assert_eq!(count(quads(&picture.bands)), 16);
        assert_eq!(count(quads(&picture.wave)), 32);
        assert_eq!(count(quads(&packed(&picture.history))), HISTORY_QUADS);
    }

    #[test]
    fn the_past_unpacks_as_the_shaders_read_it() {
        let history: [f32; HISTORY] = std::array::from_fn(|i| (i * 37 % 256) as f32 / 255.0);
        let words = packed(&history);
        for (i, &value) in history.iter().enumerate() {
            let three = words[i / 3];
            let high = (three / 65536.0).floor();
            let middle = ((three - high * 65536.0) / 256.0).floor();
            let low = three - high * 65536.0 - middle * 256.0;
            let read = [high, middle, low][i % 3] / 255.0;
            assert!((read - value).abs() < 1e-6, "{i}: {read} for {value}");
        }
    }
}
