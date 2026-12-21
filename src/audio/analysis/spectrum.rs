//! What the analysis reads its sound through: fewer samples a second
//! than the file has, and the spectrum of a frame of them.

use std::borrow::Cow;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

/// The rate the analysis works near: what a file has more of is averaged
/// away. Half of it is the highest pitch the brightness can tell.
const WORKING_RATE: u32 = 22_050;

/// The whole factor that sound at `rate` is thinned by to be near the
/// working rate: 1 or more.
pub(super) fn thinning(rate: u32) -> usize {
    ((rate as f32 / WORKING_RATE as f32).round() as usize).max(1)
}

/// `samples` thinned by `factor` ([`thinning`]): each sample the mean of
/// that many, at a rate that many times lower.
pub(super) fn thinned(samples: &[f32], factor: usize) -> Cow<'_, [f32]> {
    if factor == 1 {
        return Cow::Borrowed(samples);
    }
    samples
        .chunks_exact(factor)
        .map(|chunk| chunk.iter().sum::<f32>() / factor as f32)
        .collect()
}

/// The spectra of frames of one size, under a Hann window.
pub(super) struct Spectra {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// What a full-scale sine reads as, to tell magnitudes as shares of it.
    scale: f32,
    input: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    magnitudes: Vec<f32>,
}

impl Spectra {
    pub(super) fn new(size: usize) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(size);
        let window: Vec<f32> = (0..size)
            .map(|i| {
                let phase = std::f32::consts::TAU * i as f32 / (size - 1) as f32;
                0.5 - 0.5 * phase.cos()
            })
            .collect();
        Self {
            scale: 2.0 / window.iter().sum::<f32>(),
            window,
            input: fft.make_input_vec(),
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            magnitudes: vec![0.0; size / 2 + 1],
            fft,
        }
    }

    /// The magnitudes of `frame` (as many samples as it was made for), bin by bin
    /// from 0 Hz to half the rate: 1 where a full-scale sine is.
    pub(super) fn of(&mut self, frame: &[f32]) -> &[f32] {
        for ((input, sample), window) in self.input.iter_mut().zip(frame).zip(&self.window) {
            *input = sample * window;
        }
        // The buffers are the plan's own: it cannot refuse them.
        let _ = self
            .fft
            .process_with_scratch(&mut self.input, &mut self.spectrum, &mut self.scratch);
        for (magnitude, bin) in self.magnitudes.iter_mut().zip(&self.spectrum) {
            *magnitude = bin.norm() * self.scale;
        }
        &self.magnitudes
    }
}
