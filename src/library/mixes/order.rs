//! The order a mix plays in: each track beside ones it sits well with.
//! Neighbours are near in tempo and in energy, in keys that go together
//! where the keys are known, and not by the same artist or off the same
//! album while the mix can be laid out without that.
//!
//! The tracks are a path, and what it costs is the sum of what each
//! pair of neighbours costs ([`cost`]). It is laid out greedily, the
//! nearest track next, then improved by turning stretches of it round
//! while that makes it cheaper (2-opt). A mix is a few dozen tracks:
//! what each pair costs is worked out once, and the rest is sums of it.

use crate::audio::analysis::Features;
use crate::library::values;

/// What neighbours by one artist cost: more than any difference in how
/// two tracks sound, so that sound never puts them together.
const SAME_ARTIST: f32 = 20.0;
/// What neighbours off one album cost.
const SAME_ALBUM: f32 = 8.0;
/// The tempos this far apart, as a share of the slower, are as far as
/// any (twice and half as fast are the same pace).
const FAR_TEMPO: f32 = 0.20;
/// The energies this far apart are as far as any.
const FAR_ENERGY: f32 = 0.35;
/// What the tempo, the energy and the key count for between two tracks.
const WEIGHTS: (f32, f32, f32) = (1.0, 1.0, 0.5);
/// What is taken for a part that one of the two does not tell: neither
/// near nor far.
const UNKNOWN: f32 = 0.5;
/// How many times the whole path is gone over at most.
const MOST_PASSES: usize = 12;

/// A track to place: who it is by, everyone of them ([`values`]), and what
/// it is off (empty when unknown, which is nobody's), and what it sounds
/// like.
#[derive(Debug, Clone, Copy)]
pub(super) struct Placed<'a> {
    pub(super) id: i64,
    pub(super) artists: &'a str,
    pub(super) album: &'a str,
    pub(super) features: Option<&'a Features>,
}

/// What it costs to play `right` after `left`.
pub(super) fn cost(left: &Placed<'_>, right: &Placed<'_>) -> f32 {
    let mut cost = 0.0;
    if values::split(left.artists).any(|one| values::split(right.artists).any(|other| one == other))
    {
        cost += SAME_ARTIST;
    }
    if !left.album.is_empty() && left.album == right.album {
        cost += SAME_ALBUM;
    }
    cost + sound(left.features, right.features)
}

/// How unlike two tracks sound as neighbours, from 0.
fn sound(left: Option<&Features>, right: Option<&Features>) -> f32 {
    let (tempo, energy, key) = WEIGHTS;
    let (Some(left), Some(right)) = (left, right) else {
        return (tempo + energy + key) * UNKNOWN;
    };
    let tempo_gap = left
        .tempo_gap(right)
        .map_or(UNKNOWN, |gap| (gap / FAR_TEMPO).min(1.0));
    let energy_gap = ((left.energy - right.energy).abs() / FAR_ENERGY).min(1.0);
    let key_gap = match (left.key(), right.key()) {
        (Some(left), Some(right)) => f32::from(left.distance(right)) / 7.0,
        _ => UNKNOWN,
    };
    tempo * tempo_gap + energy * energy_gap + key * key_gap
}

/// `tracks` in the order they play in, from the first of them.
pub(super) fn arranged(tracks: &[Placed<'_>]) -> Vec<i64> {
    let count = tracks.len();
    if count == 0 {
        return Vec::new();
    }
    // What each costs after each other, worked out once.
    let costs: Vec<f32> = tracks
        .iter()
        .flat_map(|left| tracks.iter().map(move |right| cost(left, right)))
        .collect();
    let step = |left: usize, right: usize| costs[left * count + right];

    let mut last = 0;
    let mut path = vec![last];
    let mut left: Vec<usize> = (1..count).collect();
    while let Some(nearest) = (0..left.len())
        .min_by(|&one, &other| step(last, left[one]).total_cmp(&step(last, left[other])))
    {
        last = left.remove(nearest);
        path.push(last);
    }

    let whole = |path: &[usize]| path.windows(2).map(|pair| step(pair[0], pair[1])).sum::<f32>();
    let mut moved = Vec::with_capacity(count);
    for _ in 0..MOST_PASSES {
        let mut better = false;
        // Turning the stretch from..=to round changes only the steps
        // into it and out of it: the cost is the same both ways.
        for from in 1..count {
            for to in from + 1..count {
                // The step out of the stretch; none after the last track.
                let out = |last: usize| path.get(to + 1).map_or(0.0, |&next| step(last, next));
                let before = step(path[from - 1], path[from]) + out(path[to]);
                let after = step(path[from - 1], path[to]) + out(path[from]);
                if after + 1e-4 < before {
                    path[from..=to].reverse();
                    better = true;
                }
            }
        }
        // And moving one track to where it sits better, which turning
        // stretches round does not find. A place is weighed by the whole
        // path it makes, summed as the path it is weighed against is: a
        // sum of only the steps that differ rounds otherwise, and now
        // and then chooses another place.
        for from in 1..count {
            let before = whole(&path);
            let best = (1..count)
                .map(|to| {
                    moved.clear();
                    moved.extend_from_slice(&path[..from]);
                    moved.extend_from_slice(&path[from + 1..]);
                    moved.insert(to, path[from]);
                    (to, whole(&moved))
                })
                .min_by(|(_, one), (_, other)| one.total_cmp(other));
            if let Some((best, least)) = best
                && least + 1e-4 < before
            {
                let track = path.remove(from);
                path.insert(best, track);
                better = true;
            }
        }
        if !better {
            break;
        }
    }
    path.into_iter().map(|track| tracks[track].id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::analysis::Key;

    /// What track `id` might sound like: spread over every tempo, energy
    /// and key, some of them too unsure to go by.
    fn sound(id: i64) -> Features {
        let spread = |step: i64, of: i64| ((id * step) % of) as f32 / of as f32;
        Features {
            bpm: 70.0 + 110.0 * spread(37, 101),
            bpm_confidence: 0.1 + 0.8 * spread(11, 17),
            loudness_db: -22.0 + 16.0 * spread(53, 97),
            loudness_range_db: 1.0 + 9.0 * spread(29, 31),
            brightness_hz: 900.0 + 2600.0 * spread(41, 89),
            energy: 0.15 + 0.75 * spread(53, 97),
            key: Key::from_code((id % 24) as u8),
            key_clarity: 0.6 * spread(7, 13),
        }
    }

    #[test]
    fn thirty_tracks_play_in_the_order_they_always_did() {
        // Seven artists and one unknown, albums of three, and every
        // seventh track not analysed.
        let artists = ["a", "b", "c", "d", "e", "f", "g", ""];
        let albums = ["k", "l", "m", "n", "o", "p", "q", "r", "s", ""];
        let sounds: Vec<Features> = (1..=30).map(sound).collect();
        let tracks: Vec<Placed<'_>> = (0..30)
            .map(|at| Placed {
                id: at as i64 + 1,
                artists: artists[at * 5 % 8],
                album: albums[at / 3],
                features: (at % 7 != 3).then(|| &sounds[at]),
            })
            .collect();
        assert_eq!(
            arranged(&tracks),
            [
                1, 12, 23, 14, 3, 16, 27, 5, 7, 29, 10, 21, 8, 19, 30, 28, 17, 6, 11, 26, 15, 22,
                2, 13, 24, 4, 9, 20, 18, 25
            ]
        );
    }
}
