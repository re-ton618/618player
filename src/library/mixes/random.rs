//! The chance a day's mixes are made with: the same for the same day and
//! mix, so that a mix is what it was each time it is made that day, and
//! another the day after.

use chrono::{Datelike, NaiveDate};

/// The chance of one mix on one day: a number for each track, which
/// is the track's whatever others are drawn beside it. A track that
/// comes to the library, or leaves it, moves no other in or out.
#[derive(Debug, Clone, Copy)]
pub(super) struct Random(u64);

impl Random {
    /// The chance of the mix `name` on `day`.
    pub(super) fn of(day: NaiveDate, name: &str) -> Self {
        // FNV-1a over the name, then the day: neighbouring days and
        // mixes share nothing once it is stirred.
        let mut seed = 0xcbf2_9ce4_8422_2325u64;
        for byte in name.bytes() {
            seed = (seed ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        Self(stirred(
            seed ^ (i64::from(day.num_days_from_ce()).cast_unsigned()).rotate_left(32),
        ))
    }

    /// The number of track `id`: more than 0, at most 1.
    pub(super) fn unit(self, id: i64) -> f32 {
        let drawn = stirred(self.0 ^ id.cast_unsigned().wrapping_mul(0x9e37_79b9_7f4a_7c15));
        ((drawn >> 40) + 1) as f32 / (1u64 << 24) as f32
    }
}

/// SplitMix64's last step: every bit of `value` in every bit of it.
fn stirred(value: u64) -> u64 {
    let mut mixed = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    mixed ^ (mixed >> 31)
}
