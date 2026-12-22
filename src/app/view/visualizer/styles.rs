//! The styles, each a module of its own with all that is its alone: its
//! program for the GPU (the WGSL file beside it), its simpler picture on
//! the CPU, and the numbers the two share. What they have in common is one
//! level up: what every program starts with (`common.wgsl`, put together
//! in `super::shader`) and what the CPU's pictures read alike
//! (`super::canvas`).
//!
//! A new style is a module here with its `DESIGN`, a line in [`design`],
//! and a [`Style`] to choose it by.

use std::time::Duration;

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use super::canvas::Scene;
use crate::app::visualizer::Style;

mod bars;
mod bloom;
mod halo;
mod meadow;
mod mesh;
mod nebula;
mod scope;
mod studio;
mod topo;

/// What a style is drawn by.
pub(super) struct Design {
    /// Its program for the GPU: a `shade` after the common part.
    pub(super) program: &'static str,
    /// The numbers its program shares with its picture on the CPU: its
    /// program's constants, by name.
    pub(super) floats: &'static [(&'static str, f32)],
    pub(super) integers: &'static [(&'static str, i32)],
    /// More of its program, worked out rather than written: tables, what
    /// it knows of its backdrop. Nothing where that fails, so that the
    /// program does not compile and the CPU draws instead.
    pub(super) prelude: fn() -> String,
    /// The picture its program draws through, reading it as what it draws
    /// (`sample_content`); none for a style that draws on nothing.
    pub(super) backdrop: fn() -> Option<ImageSrc>,
    /// Its picture on the CPU: a simpler one of the same.
    pub(super) sketch: fn(Painter, &Scene<'_>) -> Painter,
    /// With nothing playing it still moves, barely: a cloud that drifts, a
    /// field that stirs, by the picture's clocks. Drawn again this often,
    /// which is less than every display frame: as seldom as its motion
    /// allows without showing steps. Another stands as silence draws it
    /// until something plays.
    pub(super) idles: Option<Duration>,
}

impl Design {
    /// A style of a program and a picture on the CPU, and nothing more:
    /// still with nothing playing.
    const fn new(program: &'static str, sketch: fn(Painter, &Scene<'_>) -> Painter) -> Self {
        Self {
            program,
            floats: &[],
            integers: &[],
            prelude: String::new,
            backdrop: || None,
            sketch,
            idles: None,
        }
    }
}

/// What `style` is drawn by.
pub(super) fn design(style: Style) -> &'static Design {
    match style {
        Style::Nebula => &nebula::DESIGN,
        Style::Halo => &halo::DESIGN,
        Style::Scope => &scope::DESIGN,
        Style::Bars => &bars::DESIGN,
        Style::Mesh => &mesh::DESIGN,
        Style::Studio => &studio::DESIGN,
        Style::Meadow => &meadow::DESIGN,
        Style::Bloom => &bloom::DESIGN,
        Style::Topo => &topo::DESIGN,
    }
}
