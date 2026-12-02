//! What the output plays, for what draws it (the visualizer): the last
//! [`CAPACITY`] frames, mixed down to one channel. The output's callback
//! writes them without waiting or allocating, and only while someone
//! listens ([`Listener`]); a reader copies the newest at any time. A copy
//! taken while the callback writes may mix two blocks, which a picture of
//! the sound does not mind.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// The frames kept: a power of two, so that a frame's slot is a mask away.
pub(crate) const CAPACITY: usize = 4096;

/// The rate assumed before an output opens.
const DEFAULT_RATE: u32 = 48_000;

struct Tap {
    /// The frames, as the bits of `f32`s, the newest at `written - 1`.
    samples: [AtomicU32; CAPACITY],
    /// The frames written since the app started.
    written: AtomicU64,
    /// The output's frames a second.
    rate: AtomicU32,
    listeners: AtomicUsize,
}

static TAP: Tap = Tap {
    samples: [const { AtomicU32::new(0) }; CAPACITY],
    written: AtomicU64::new(0),
    rate: AtomicU32::new(DEFAULT_RATE),
    listeners: AtomicUsize::new(0),
};

/// Has the output write what it plays while this lives.
pub(crate) struct Listener(());

impl Listener {
    pub(crate) fn new() -> Self {
        TAP.listeners.fetch_add(1, Ordering::Relaxed);
        Self(())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        TAP.listeners.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The newest frames, and what they were played at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Taken {
    /// The frames written in all, the last of them the newest copied: the
    /// same as the time before when nothing played since.
    pub(crate) written: u64,
    pub(crate) rate: u32,
}

/// The output plays at `rate` from now on.
pub(super) fn set_rate(rate: u32) {
    TAP.rate.store(rate, Ordering::Relaxed);
}

/// Someone listens: what plays is worth writing.
pub(super) fn listening() -> bool {
    TAP.listeners.load(Ordering::Relaxed) > 0
}

/// Writes the whole frames of `samples`, interleaved in `channels`, mixed
/// to one channel.
pub(super) fn write(samples: &[f32], channels: usize) {
    if channels == 0 {
        return;
    }
    let mut written = TAP.written.load(Ordering::Relaxed);
    let share = 1.0 / channels as f32;
    for frame in samples.chunks_exact(channels) {
        let mixed = frame.iter().sum::<f32>() * share;
        TAP.samples[written as usize & (CAPACITY - 1)].store(mixed.to_bits(), Ordering::Relaxed);
        written += 1;
    }
    TAP.written.store(written, Ordering::Release);
}

/// Copies the newest `out.len()` frames (at most [`CAPACITY`]) into `out`,
/// oldest first; silence before the first ever written.
pub(crate) fn take(out: &mut [f32]) -> Taken {
    let written = TAP.written.load(Ordering::Acquire);
    let rate = TAP.rate.load(Ordering::Relaxed);
    let wanted = out.len().min(CAPACITY);
    let out = &mut out[..wanted];
    let start = written.saturating_sub(wanted as u64);
    let missing = wanted - (written - start) as usize;
    out[..missing].fill(0.0);
    for (slot, frame) in out[missing..].iter_mut().zip(start..written) {
        *slot =
            f32::from_bits(TAP.samples[frame as usize & (CAPACITY - 1)].load(Ordering::Relaxed));
    }
    Taken { written, rate }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_taken_back_mixed_and_newest_last() {
        let _listener = Listener::new();
        assert!(listening());
        let before = take(&mut []).written;
        // Two channels, the second silent: each frame is half the first.
        let frames: Vec<f32> = (0..10).flat_map(|i| [i as f32, 0.0]).collect();
        write(&frames, 2);

        let mut out = [0.0; 4];
        let taken = take(&mut out);
        assert_eq!(taken.written, before + 10);
        assert_eq!(out, [3.0, 3.5, 4.0, 4.5]);
    }
}
