//! At what gain a song plays when the user has songs played as loud as
//! each other (ReplayGain): what its tags say, or what was measured of it
//! where they say nothing, held to where it does not clip.
//!
//! Everything here is in whole hundredths of a dB, so that a gain is the
//! same number wherever it goes: to the engine, and to a room's guests,
//! whose players work the level out of a host's [`Gains`] as this one does
//! out of its own ([`Gains::level`]). Whatever numbers a room sends, the
//! level is within [`MOST_CUT`] and [`MOST_BOOST`].

use super::track::ReplayGain;

/// The most a song is made quieter and louder: a gain further than that is
/// of a file that is hardly a sound, or a tag that is wrong. A song boosted
/// this much is at -48 LUFS, where most of what is made louder is noise.
const MOST_CUT: i32 = 6_000;
const MOST_BOOST: i32 = 3_000;
/// No song is boosted nearer to full scale than this: a tag's peak is that
/// of the samples, which a resampler goes over, and so is a measured one by
/// a little. It is how far EBU R 128 has a programme stay under it.
const HEADROOM: i32 = 100;
/// A tag with a gain or a peak over these, in dB and as a share of full
/// scale, does not say what it is meant to, nor does a peak of nothing,
/// which was never filled in. Such a tag is as none everywhere: a song that
/// has it is measured, and plays at what that tells.
const MOST_TAGGED_DB: f64 = 100.0;
const MOST_TAGGED_PEAK: f64 = 10.0;

/// What songs are played as loud as: the user's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Leveling {
    /// Every song as its file has it.
    #[default]
    Off,
    /// Every song as loud as any other.
    Track,
    /// Every album as loud as any other, its songs as far apart as they
    /// were made.
    Album,
}

/// A gain to play at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gain {
    /// In hundredths of a dB.
    pub(crate) gain: i32,
    /// How far the sound goes over full scale, in hundredths of a dB: less
    /// than none for one that stays under it. None when nobody knows.
    pub(crate) peak: Option<i32>,
}

/// The gains of a song: what a room's host tells its guests of it, too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Gains {
    pub(crate) track: Option<Gain>,
    pub(crate) album: Option<Gain>,
}

impl Gains {
    /// The gains of a song whose tags say `tags` and of which `measured`
    /// was measured: each number is the tags' where they have it. A peak
    /// that was measured stands in for one the tags do not tell (Opus
    /// files have gains and never a peak).
    pub(crate) fn of(tags: &ReplayGain, measured: Option<&ReplayGain>) -> Self {
        let measured = measured.copied().unwrap_or_default();
        let gain = |tagged, measured| hundredths(tagged).or(hundredths(measured));
        let peak = |tagged, measured| over_full_scale(tagged).or(over_full_scale(measured));
        let track_peak = peak(tags.track_peak, measured.track_peak);
        // An album whose peak nobody knows clips where this song does.
        let album_peak = peak(tags.album_peak, measured.album_peak).or(track_peak);
        Self {
            track: gain(tags.track_gain_db, measured.track_gain_db).map(|gain| Gain {
                gain,
                peak: track_peak,
            }),
            album: gain(tags.album_gain_db, measured.album_gain_db).map(|gain| Gain {
                gain,
                peak: album_peak,
            }),
        }
    }

    /// The level the song plays at, in hundredths of a dB over what its
    /// file has: never so high that it clips. One whose peak nobody knows
    /// is only ever made quieter; one with no gain is left as it is.
    pub(crate) fn level(&self, leveling: Leveling) -> i32 {
        let gain = match leveling {
            Leveling::Off => None,
            Leveling::Track => self.track,
            Leveling::Album => self.album.or(self.track),
        };
        let Some(Gain { gain, peak }) = gain else {
            return 0;
        };
        let most = match peak.map_or(0, i32::saturating_neg) {
            // One that is nearer already stays where it is.
            room @ 0.. => (room - HEADROOM).max(0),
            over => over,
        };
        gain.min(most).clamp(-MOST_CUT, MOST_BOOST)
    }
}

/// Whether `db` is a gain a file may have.
pub(super) fn is_gain(db: &f64) -> bool {
    db.abs() <= MOST_TAGGED_DB
}

/// Whether `peak` is one a file may have.
pub(super) fn is_peak(peak: &f64) -> bool {
    *peak > 0.0 && *peak <= MOST_TAGGED_PEAK
}

/// That `gain` and `peak`, columns of the database, do not both hold what
/// [`is_gain`] and [`is_peak`] say a file may have.
pub(super) fn sql_lacks(gain: &str, peak: &str) -> String {
    format!(
        "({gain} IS NULL OR ABS({gain}) > {MOST_TAGGED_DB:?}
          OR {peak} IS NULL OR {peak} <= 0 OR {peak} > {MOST_TAGGED_PEAK:?})"
    )
}

/// `db` in hundredths, when it is a gain.
fn hundredths(db: Option<f64>) -> Option<i32> {
    db.filter(is_gain).map(|db| (db * 100.0).round() as i32)
}

/// How far `peak`, a share of full scale, is over it, in hundredths of a
/// dB, when it is a peak: rounded up, so that no level that is held to it
/// clips.
fn over_full_scale(peak: Option<f64>) -> Option<i32> {
    peak.filter(is_peak).map(|peak| (peak.log10() * 2_000.0).ceil() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(track: Option<(f64, Option<f64>)>, album: Option<(f64, Option<f64>)>) -> ReplayGain {
        ReplayGain {
            track_gain_db: track.map(|(gain, _)| gain),
            track_peak: track.and_then(|(_, peak)| peak),
            album_gain_db: album.map(|(gain, _)| gain),
            album_peak: album.and_then(|(_, peak)| peak),
        }
    }

    fn level(tags: &ReplayGain, measured: Option<&ReplayGain>, leveling: Leveling) -> i32 {
        Gains::of(tags, measured).level(leveling)
    }

    #[test]
    fn a_song_plays_at_its_tags_gain_and_at_the_measured_one_only_without_them() {
        let tags = told(Some((-7.5, Some(0.5))), Some((-6.0, Some(1.0))));
        let measured = told(Some((3.0, Some(0.25))), Some((2.0, Some(0.25))));
        assert_eq!(level(&tags, Some(&measured), Leveling::Off), 0);
        assert_eq!(level(&tags, Some(&measured), Leveling::Track), -750);
        assert_eq!(level(&tags, Some(&measured), Leveling::Album), -600);

        let none = ReplayGain::default();
        assert_eq!(level(&none, Some(&measured), Leveling::Track), 300);
        assert_eq!(level(&none, Some(&measured), Leveling::Album), 200);
        assert_eq!(level(&none, None, Leveling::Track), 0);
        assert_eq!(level(&none, None, Leveling::Album), 0);
    }

    #[test]
    fn a_song_of_no_album_gain_plays_at_its_own_in_album_mode() {
        let tags = told(Some((-7.5, Some(0.5))), None);
        assert_eq!(level(&tags, None, Leveling::Album), -750);
        // The album's own is taken before it, measured or not.
        let measured = told(None, Some((-3.0, Some(0.5))));
        assert_eq!(level(&tags, Some(&measured), Leveling::Album), -300);
        // Track mode has nothing to do with the album.
        let album = told(None, Some((-3.0, Some(0.5))));
        assert_eq!(level(&album, None, Leveling::Track), 0);
    }

    #[test]
    fn nothing_is_made_so_loud_that_it_clips() {
        // Half of full scale leaves 6.02 dB, one of which is not used.
        let near = told(Some((9.0, Some(0.5))), None);
        assert_eq!(level(&near, None, Leveling::Track), 502);
        // Within that one it is not boosted, and not made quieter either.
        let nearer = told(Some((9.0, Some(0.95))), None);
        assert_eq!(level(&nearer, None, Leveling::Track), 0);
        let far = told(Some((9.0, Some(0.1))), None);
        assert_eq!(level(&far, None, Leveling::Track), 900);
        // A lossy file's peaks go over full scale by themselves: it is held
        // under it even where its gain would leave it as it is.
        let over = told(Some((0.0, Some(1.2))), None);
        assert_eq!(level(&over, None, Leveling::Track), -159);
        // Whatever the peak, the level times it is within full scale.
        for step in 1..=2_000 {
            let peak = f64::from(step) / 1_000.0;
            let level = level(&told(Some((30.0, Some(peak))), None), None, Leveling::Track);
            let highest = peak * 10.0_f64.powf(f64::from(level) / 2_000.0);
            let most = if level > 0 { 10.0_f64.powf(-0.05) } else { 1.0 };
            assert!(highest <= most + 1e-9, "{peak} at {level}: {highest}");
        }
    }

    #[test]
    fn a_gain_without_a_peak_makes_quieter_and_never_louder() {
        // As an Opus file's tags are.
        let up = told(Some((4.0, None)), Some((3.0, None)));
        let down = told(Some((-4.0, None)), Some((-3.0, None)));
        for (leveling, quieter) in [(Leveling::Track, -400), (Leveling::Album, -300)] {
            assert_eq!(level(&up, None, leveling), 0);
            assert_eq!(level(&down, None, leveling), quieter);
        }
        // Once its peak was measured, its own gain is taken in full.
        let measured = told(Some((9.0, Some(0.25))), None);
        assert_eq!(level(&up, Some(&measured), Leveling::Track), 400);
        assert_eq!(level(&up, Some(&measured), Leveling::Album), 300);
    }

    #[test]
    fn a_tag_that_says_nonsense_is_no_tag() {
        let measured = told(Some((3.0, Some(0.25))), None);
        for (gain, peak) in [(500.0, 0.25), (f64::INFINITY, 0.25), (3.0, 0.0), (3.0, 32_767.0)] {
            let tags = told(Some((gain, Some(peak))), None);
            assert_eq!(level(&tags, Some(&measured), Leveling::Track), 300);
        }
    }

    #[test]
    fn whatever_a_room_sends_the_level_stays_within_bounds() {
        let extremes = [i32::MIN, -6_001, -1, 0, 1, 3_001, i32::MAX];
        for gain in extremes {
            for peak in extremes.map(Some).into_iter().chain([None]) {
                let gains = Gains {
                    track: Some(Gain { gain, peak }),
                    album: None,
                };
                let level = gains.level(Leveling::Album);
                assert!((-MOST_CUT..=MOST_BOOST).contains(&level), "{gains:?}: {level}");
            }
        }
    }
}
