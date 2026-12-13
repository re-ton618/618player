//! The sound's every sudden rise as a gust on a field
//! ([`Picture::gusts`]): a drum, a clap, a horn coming in, heard in the
//! newest frames themselves so that none shows late; with them a steady
//! clock and how loud it is, lately and this moment.

use super::{fraction, Picture, HISTORY_FADE_SECONDS, REST};

/// The gusts kept at once, each this long: by when what it turned has
/// settled.
pub(crate) const GUSTS: usize = 12;
pub(crate) const GUST_SECONDS: f32 = 1.2;
/// The sound's loudness is taken a block of this long at a time, two ways
/// ([`Ear`]): as it is, over this many blocks (a bass note's cycle), and
/// its edge (frame to frame, which the highs carry: a clap, a hat, a horn's
/// attack that the drums would hide), over this many. Below this many dB
/// of full scale either is as good as silent.
const BLOCK_SECONDS: f32 = 0.005;
const SMOOTHED: [usize; 2] = [4, 2];
const QUIETEST_DB: [f32; 2] = [-50.0, -68.0];
/// A gust lands when either rises this many dB over what it was in the
/// blocks before ([`BEFORE`] of them, but for the last), at its strongest
/// for a rise of this many. It is this long landing, as strong as the rise
/// gets to be by then; the next lands no sooner than this after it began.
const GUST_RISE_DB: [f32; 2] = [5.0, 5.0];
const GUST_FULL_RISE_DB: [f32; 2] = [20.0, 18.0];
const BEFORE: usize = 12;
const GUST_LANDING_SECONDS: f32 = 0.04;
const GUST_APART_SECONDS: f32 = 0.09;
/// The least strength a gust has.
const GUST_LEAST: f32 = 0.2;
/// Which way a gust blows, in radians up from the right, and how far
/// either side of it: most from the right, leftward; this share of them
/// from the bottom left.
const GUST_LEFTWARD: (f32, f32) = (std::f32::consts::PI, 0.35);
const GUST_UPWARD: (f32, f32) = (0.7, 0.3);
const GUST_UPWARD_SHARE: f32 = 0.3;
/// The loudness that is nothing and full to [`Picture::loud`], in dB of
/// full scale, and how fast it falls.
const LOUD_FLOOR_DB: f32 = -40.0;
const LOUD_CEILING_DB: f32 = -6.0;
const LOUD_FALL_SECONDS: f32 = 0.1;
/// Sound without a beat for this long lands a faint gust anyway.
const GUST_LULL_SECONDS: f32 = 1.2;
/// How slowly the air follows how loud it is.
const AIR_SECONDS: f32 = 1.5;

/// What listens for gusts: the sound's loudness a block at a time
/// ([`BLOCK_SECONDS`]), as it is and its edge.
#[derive(Debug, Clone, Copy)]
struct Ear {
    /// The block being heard: the sum of its frames' squares, and of their
    /// steps from the frame before; how many frames so far; the last frame.
    sums: [f32; 2],
    frames: usize,
    last: f32,
    /// The last blocks' sums, a frame's worth each, and the levels they
    /// came to, in dB; both rings, the newest at `blocks - 1`.
    energies: [[f32; 2]; SMOOTHED[0]],
    levels: [[f32; 2]; BEFORE + 1],
    blocks: usize,
    /// What the levels are held against while a gust lands: what they were
    /// before it.
    before: [f32; 2],
    /// The gust landing, and how long since the last began to.
    landing: Option<usize>,
    since: f32,
}

impl Default for Ear {
    /// As after a long silence: whatever sounds first is a rise.
    fn default() -> Self {
        Self {
            sums: [0.0; 2],
            frames: 0,
            last: 0.0,
            energies: [[0.0; 2]; SMOOTHED[0]],
            levels: [QUIETEST_DB; BEFORE + 1],
            blocks: 0,
            before: QUIETEST_DB,
            landing: None,
            since: GUST_APART_SECONDS,
        }
    }
}

impl Ear {
    /// Hears `frame`. At the end of a block: how far the sound has risen,
    /// 0 (just far enough for a gust) to 1 (its strongest) and beyond, less
    /// than 0 when not far enough; and how loud the block was, 0 to 1.
    fn hear(&mut self, frame: f32, block: usize) -> Option<(f32, f32)> {
        let step = frame - self.last;
        self.last = frame;
        self.sums[0] += frame * frame;
        self.sums[1] += step * step;
        self.frames += 1;
        if self.frames < block {
            return None;
        }
        let sums = std::mem::take(&mut self.sums).map(|sum| sum / self.frames as f32);
        self.frames = 0;
        self.energies[self.blocks % SMOOTHED[0]] = sums;
        let level: [f32; 2] = std::array::from_fn(|way| {
            let mean = (0..SMOOTHED[way])
                .map(|back| self.energies[(self.blocks + SMOOTHED[0] - back) % SMOOTHED[0]][way])
                .sum::<f32>()
                / SMOOTHED[way] as f32;
            (10.0 * mean.max(1e-12).log10()).max(QUIETEST_DB[way])
        });
        self.since += BLOCK_SECONDS;
        if self.since > GUST_LANDING_SECONDS {
            self.landing = None;
        }
        if self.landing.is_none() {
            // The blocks before, but for the last: a rise takes a block
            // or two, and is not held against its own start.
            let newest = (self.blocks + BEFORE) % (BEFORE + 1);
            self.before = std::array::from_fn(|way| {
                let sum: f32 = self.levels.iter().map(|level| level[way]).sum();
                (sum - self.levels[newest][way]) / BEFORE as f32
            });
        }
        self.levels[self.blocks % (BEFORE + 1)] = level;
        self.blocks = self.blocks.wrapping_add(1);
        let risen = (0..2)
            .map(|way| {
                (level[way] - self.before[way] - GUST_RISE_DB[way])
                    / (GUST_FULL_RISE_DB[way] - GUST_RISE_DB[way])
            })
            .fold(f32::NEG_INFINITY, f32::max);
        let loud = fraction(level[0], LOUD_FLOOR_DB, LOUD_CEILING_DB);
        Some((risen, loud))
    }
}
/// What blows on the field: an ear for the sound's sudden rises, and the
/// gusts it lands for them.
pub(super) struct Wind {
    ear: Ear,
    /// How long since a gust landed.
    lull: f32,
    /// The gusts landed so far, wrapping: each one's own number.
    landed: u16,
    /// What the gusts' ways are drawn from.
    seed: u32,
}

impl Wind {
    pub(super) fn new() -> Self {
        Self {
            ear: Ear::default(),
            lull: 0.0,
            landed: 0,
            seed: 0x9e37_79b9,
        }
    }

    /// `picture`'s gusts `dt` seconds on, a new one landed for each sudden
    /// rise in `news` (the frames since the last step, their rate and how
    /// loud the whole is; `None` in silence); its clock, its air and how
    /// loud it is with them.
    pub(super) fn blow(
        &mut self,
        picture: &mut Picture,
        news: Option<(&[f32], u32, f32)>,
        dt: f32,
    ) {
        for gust in &mut picture.gusts {
            gust[3] += dt;
            if gust[1] == 0.0 || gust[3] >= GUST_SECONDS {
                *gust = [0.0; 4];
            }
        }
        let Some((news, rate, whole)) = news else {
            picture.air *= (-dt / HISTORY_FADE_SECONDS).exp();
            picture.loud *= (-dt / LOUD_FALL_SECONDS).exp();
            for value in [&mut picture.air, &mut picture.loud] {
                if *value < REST {
                    *value = 0.0;
                }
            }
            self.ear = Ear::default();
            self.lull = 0.0;
            return;
        };
        picture.clock += dt;
        picture.air += (whole - picture.air) * (1.0 - (-dt / AIR_SECONDS).exp());
        picture.loud *= (-dt / LOUD_FALL_SECONDS).exp();
        self.lull += dt;

        let block = ((rate as f32 * BLOCK_SECONDS) as usize).max(1);
        for (at, &frame) in news.iter().enumerate() {
            let Some((risen, loud)) = self.ear.hear(frame, block) else {
                continue;
            };
            picture.loud = picture.loud.max(loud);
            let strength = GUST_LEAST + (1.0 - GUST_LEAST) * risen.min(1.0);
            if let Some(slot) = self.ear.landing {
                // Still landing: as strong as the sound gets to be.
                let gust = &mut picture.gusts[slot];
                gust[1] = gust[1].max(strength);
            } else if risen >= 0.0 && self.ear.since >= GUST_APART_SECONDS {
                let ago = (news.len() - 1 - at) as f32 / rate as f32;
                self.ear.landing = Some(self.land(&mut picture.gusts, strength, ago));
                self.ear.since = 0.0;
                self.lull = 0.0;
            }
        }
        if self.lull >= GUST_LULL_SECONDS && whole > 0.0 {
            self.lull = 0.0;
            self.land(&mut picture.gusts, GUST_LEAST, 0.0);
        }
    }

    /// Lands a gust of `strength`, `ago` seconds ago, blowing one of the
    /// ways gusts do, in a free place among `gusts` or the oldest's: which.
    fn land(&mut self, gusts: &mut [[f32; 4]; GUSTS], strength: f32, ago: f32) -> usize {
        let (toward, either) = if self.random() < GUST_UPWARD_SHARE {
            GUST_UPWARD
        } else {
            GUST_LEFTWARD
        };
        let toward = toward + either * (2.0 * self.random() - 1.0);
        self.landed = self.landed.wrapping_add(1) % 4096;
        let slot = gusts
            .iter()
            .position(|gust| gust[1] == 0.0)
            .or_else(|| (0..GUSTS).max_by(|&a, &b| gusts[a][3].total_cmp(&gusts[b][3])))
            .unwrap_or(0);
        gusts[slot] = [toward, strength, f32::from(self.landed), ago];
        slot
    }

    /// A number from 0 to 1, the next of a fixed run of them.
    fn random(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed >> 8) as f32 / 16_777_216.0
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Analyzer, WINDOW};

    const RATE: u32 = 48_000;
    const FRAME: f32 = 1.0 / 60.0;
    /// The frames a step hears for the first time.
    const NEWS: usize = RATE as usize / 60;

    /// A kick twice a second, a clap between the kicks and a horn's note
    /// held from 2.1 s, over a steady hiss: the `WINDOW` frames up to `end`.
    fn beat(end: f32) -> Vec<f32> {
        let tau = std::f32::consts::TAU;
        (0..WINDOW)
            .map(|i| {
                let at = end - (WINDOW - 1 - i) as f32 / RATE as f32;
                let kick = 0.6 * (-at.rem_euclid(0.5) / 0.08).exp() * (60.0 * tau * at).sin();
                let since = (at - 0.25).rem_euclid(0.5);
                let clap = 0.08 * (-since / 0.03).exp() * (2_300.0 * tau * at).sin();
                let horn = if at >= 2.1 {
                    0.25 * (880.0 * tau * at).sin()
                } else {
                    0.0
                };
                kick + clap + horn + 0.03 * (3_000.0 * tau * at).sin()
            })
            .collect()
    }

    #[test]
    fn every_hit_lands_a_gust_the_frame_it_is_heard() {
        // Each gust as it lands (when), and once it has landed (when, how
        // strong, which way).
        let mut analyzer = Analyzer::new();
        let mut landed = Vec::new();
        let mut gusts = Vec::new();
        for frame in 36..1236 {
            let now = frame as f32 * FRAME;
            let picture = analyzer.step(&beat(now), RATE, Some(NEWS), FRAME);
            for gust in picture.gusts.iter().filter(|gust| gust[1] != 0.0) {
                assert!((0.0..=1.0).contains(&gust[1]), "{gust:?}");
                if gust[3] < FRAME {
                    landed.push(now - gust[3]);
                } else if (3.0 * FRAME..4.0 * FRAME).contains(&gust[3]) {
                    gusts.push((now - gust[3], gust[1], gust[0]));
                }
            }
        }
        // The kicks, the claps between them and the horn coming in, each
        // within a hundredth of a second or so of when it sounded; the
        // claps under the horn are not heard. (Before them, the sound
        // starting and a clap.)
        let near = |when: f32, hit: f32| (-0.001..0.015).contains(&(when - hit));
        for hit in [1.0, 1.25, 1.5, 1.75, 2.0, 2.1, 2.5, 3.0, 3.5] {
            assert!(
                landed.iter().any(|&when| near(when, hit)),
                "{hit}: {landed:?}"
            );
        }
        let early = landed.iter().filter(|&&when| when < 3.99).count();
        assert!((10..=12).contains(&early), "{landed:?}");

        // A kick is stronger than a clap; most blow leftward, some up.
        let strength = |hit: f32| {
            let found = gusts.iter().find(|gust| near(gust.0, hit));
            found.map_or(0.0, |gust| gust.1)
        };
        assert!(strength(1.0) > 0.8 && strength(1.5) > 0.8, "{gusts:?}");
        assert!((0.2..0.6).contains(&strength(1.25)), "{gusts:?}");
        let leftward = gusts.iter().filter(|gust| gust.2.cos() < -0.5).count();
        assert!(gusts.len() >= 40, "{}", gusts.len());
        assert!(
            leftward * 2 > gusts.len() && leftward < gusts.len(),
            "{leftward}"
        );
        let picture = analyzer.picture;
        assert!(picture.air > 0.2 && picture.loud > 0.2, "{picture:?}");
        assert!((picture.clock - 20.0).abs() < 0.01, "{}", picture.clock);

        // The sound over, it comes to rest.
        for _ in 0..126 {
            analyzer.step(&beat(0.0), RATE, None, FRAME);
        }
        assert!(analyzer.picture.at_rest(), "{:?}", analyzer.picture.gusts);
    }
}
