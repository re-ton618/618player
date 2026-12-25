//! The end of one song under the start of the next (crossfade): one goes
//! as the other comes, together as strong as either alone.
//!
//! The two are other sounds, whose powers add up: the one is scaled by a
//! cosine and the other by a sine, and nothing dips in the middle. Where
//! both are at their loudest at once that goes over what either reaches,
//! by up to 3 dB, and is held down here: each block's peak is known a
//! block before it is given out, and the gain goes in a line from the
//! lower of two neighbours' to the next, so that it is never over what a
//! block takes and has no step. A song that is over full scale by itself
//! is left as it is.
//!
//! A block of the ending song before the overlap and one of the next song
//! after it go through here too, for the gain to come and go in.

use std::f32::consts::FRAC_PI_2;

/// The blocks there are in a second.
const BLOCKS_PER_SECOND: u32 = 100;

/// The frames of a block at `rate`: an overlap is a whole number of them.
pub(super) fn block_frames(rate: u32) -> usize {
    (rate / BLOCKS_PER_SECOND).max(1) as usize
}

pub(super) struct Mix {
    /// The ending song: the block before the overlap, then all of that.
    ending: Vec<f32>,
    channels: usize,
    block: usize,
    /// The frames of the overlap, and the next of all those that go
    /// through here.
    overlap: usize,
    at: usize,
    /// The block under way, its highest sample, and the highest it may be.
    current: Vec<f32>,
    highest: f32,
    ceiling: f32,
    /// The block before it, that waits for what this one takes, with what
    /// it takes itself and the gain it starts at.
    waiting: Vec<f32>,
    takes: f32,
    gain: f32,
}

impl Mix {
    /// Mixes `ending`, a block and then whole ones of the song that ends,
    /// with what is pushed.
    pub(super) fn new(ending: Vec<f32>, channels: usize, block: usize) -> Self {
        let overlap = (ending.len() / channels).saturating_sub(block);
        let mut mix = Self {
            ending,
            channels,
            block,
            overlap,
            at: 0,
            current: Vec::with_capacity(block * channels),
            highest: 0.0,
            ceiling: 1.0,
            waiting: Vec::with_capacity(block * channels),
            takes: 1.0,
            gain: 1.0,
        };
        // Before the overlap the ending song is alone, and nothing is
        // given out yet.
        let mut none = Vec::new();
        for _ in 0..block {
            mix.frame(None, &mut none);
        }
        mix
    }

    /// Everything that goes through here did.
    pub(super) fn is_over(&self) -> bool {
        self.at >= self.overlap + 2 * self.block
    }

    /// Takes the next song's next `samples`, and appends to `out` what is
    /// ready. What comes after the overlap is given out as it is.
    pub(super) fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        let mut frames = samples.chunks_exact(self.channels);
        while !self.is_over() {
            let Some(frame) = frames.next() else {
                return;
            };
            self.frame(Some(frame), out);
            if self.is_over() {
                self.flush(out);
            }
        }
        for frame in frames {
            out.extend_from_slice(frame);
        }
    }

    /// Nothing more comes of the next song: the ending one goes on fading
    /// out by itself.
    pub(super) fn finish(&mut self, out: &mut Vec<f32>) {
        if self.is_over() {
            return;
        }
        while self.at < self.block + self.overlap {
            self.frame(None, out);
        }
        self.flush(out);
        self.at = self.overlap + 2 * self.block;
    }

    /// Mixes the next frame of all, `next` being the next song's.
    fn frame(&mut self, next: Option<&[f32]>, out: &mut Vec<f32>) {
        let start = self.at * self.channels;
        let ending = self.ending.get(start..start + self.channels);
        let (goes, comes) = if self.at < self.block {
            (1.0, 0.0)
        } else if self.at < self.block + self.overlap {
            let into = (self.at - self.block) as f32 + 0.5;
            let turn = into / self.overlap as f32 * FRAC_PI_2;
            (turn.cos(), turn.sin())
        } else {
            (0.0, 1.0)
        };
        for channel in 0..self.channels {
            let ending = ending.map_or(0.0, |frame| frame[channel]);
            let next = next.map_or(0.0, |frame| frame[channel]);
            let mixed = ending * goes + next * comes;
            self.highest = self.highest.max(mixed.abs());
            // Neither is made quieter for what it is alone.
            self.ceiling = self.ceiling.max((ending * goes).abs()).max((next * comes).abs());
            self.current.push(mixed);
        }
        self.at += 1;
        if self.current.len() == self.block * self.channels {
            self.close(out);
        }
    }

    /// The block under way is whole: the one before it is given out.
    fn close(&mut self, out: &mut Vec<f32>) {
        let takes = if self.highest > self.ceiling {
            self.ceiling / self.highest
        } else {
            1.0
        };
        let gain = self.takes.min(takes);
        self.give(gain, out);
        std::mem::swap(&mut self.waiting, &mut self.current);
        self.current.clear();
        self.takes = takes;
        self.highest = 0.0;
        self.ceiling = 1.0;
    }

    /// Gives the waiting block out, its gain going to `to`.
    fn give(&mut self, to: f32, out: &mut Vec<f32>) {
        let from = std::mem::replace(&mut self.gain, to);
        if from == 1.0 && to == 1.0 {
            out.append(&mut self.waiting);
            return;
        }
        let frames = (self.waiting.len() / self.channels).max(1) as f32;
        for (place, frame) in self.waiting.chunks_exact(self.channels).enumerate() {
            let gain = from + (to - from) * (place as f32 / frames);
            out.extend(frame.iter().map(|sample| sample * gain));
        }
        self.waiting.clear();
    }

    /// Gives out all that is left.
    fn flush(&mut self, out: &mut Vec<f32>) {
        if !self.current.is_empty() {
            self.close(out);
        }
        let last = self.takes;
        self.give(last, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const BLOCK: usize = 480;

    fn sine(pitch: f32, level: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|frame| {
                (frame as f32 * pitch * std::f32::consts::TAU / RATE as f32).sin() * level
            })
            .collect()
    }

    /// The two mixed over `overlap` frames, the next pushed in uneven
    /// pieces, from a block before the overlap to the next one's end.
    fn mixed(ending: &[f32], next: &[f32], overlap: usize) -> Vec<f32> {
        let mut mix = Mix::new(ending[..BLOCK + overlap].to_vec(), 1, BLOCK);
        let mut out = Vec::new();
        for piece in next.chunks(1_153) {
            mix.push(piece, &mut out);
        }
        mix.finish(&mut out);
        assert!(mix.is_over());
        out
    }

    fn power(samples: &[f32]) -> f32 {
        samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32
    }

    #[test]
    fn two_sounds_are_as_strong_together_as_either_alone_all_the_way() {
        let overlap = BLOCK * 200;
        let (ending, next) = (sine(311.0, 0.4, overlap * 2), sine(740.0, 0.4, overlap * 2));
        let out = mixed(&ending, &next, overlap);
        assert_eq!(out.len(), BLOCK + overlap * 2);
        for tenth in out.as_chunks::<{ RATE as usize / 10 }>().0 {
            let db = 10.0 * (power(tenth) / 0.08).log10();
            assert!(db.abs() < 0.5, "{db} dB");
        }
        // Neither was held down: before and behind the overlap it is the
        // one song alone, to the bit.
        assert_eq!(out[..BLOCK], ending[..BLOCK]);
        assert_eq!(out[BLOCK + overlap..], next[overlap..]);
    }

    #[test]
    fn two_songs_at_full_scale_stay_within_it_and_without_a_step() {
        let overlap = BLOCK * 100;
        // The same sound: they add up all the way, by 3 dB in the middle.
        let sound = sine(200.0, 1.0, overlap * 2);
        // It starts anew with the overlap: the ending one has a block more.
        let ending = [&sound[RATE as usize / 200 * 240 - BLOCK..][..BLOCK], &sound[..]].concat();
        let out = mixed(&ending, &sound, overlap);
        let highest = out.iter().fold(0.0_f32, |highest, sample| highest.max(sample.abs()));
        assert!(highest <= 1.0 + 1e-6, "{highest}");
        // Held down, not cut off: it is still as strong as one is.
        let middle = &out[BLOCK + overlap / 2 - RATE as usize / 20..][..RATE as usize / 10];
        assert!(power(middle) > 0.45, "{}", power(middle));
        let own = 200.0 * std::f32::consts::TAU / RATE as f32;
        for pair in out.windows(2) {
            assert!((pair[1] - pair[0]).abs() < own * 1.1, "{pair:?}");
        }
        assert_eq!(out[2 * BLOCK + overlap..], sound[overlap + BLOCK..]);
    }

    #[test]
    fn a_song_over_full_scale_by_itself_is_left_as_it_is() {
        let overlap = BLOCK * 100;
        let (loud, silent) = (sine(300.0, 1.3, overlap * 2), vec![0.0; overlap * 2]);
        let out = mixed(&loud, &silent, overlap);
        assert_eq!(out[..BLOCK], loud[..BLOCK]);
        let into = BLOCK + overlap / 3;
        let goes = ((overlap / 3) as f32 + 0.5) / overlap as f32 * FRAC_PI_2;
        assert!((out[into] - loud[into] * goes.cos()).abs() < 1e-5);
    }

    #[test]
    fn a_next_song_that_breaks_off_leaves_the_ending_one_to_fade_out() {
        let overlap = BLOCK * 100;
        let ending = sine(311.0, 0.4, BLOCK + overlap);
        let out = mixed(&ending, &sine(740.0, 0.4, overlap / 4), overlap);
        assert_eq!(out.len(), BLOCK + overlap);
        assert!(power(&out[BLOCK + overlap / 2..][..BLOCK]) > 0.02);
        assert!(out[out.len() - 48..].iter().all(|sample| sample.abs() < 0.001));
    }
}
