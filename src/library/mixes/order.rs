//! The order a mix plays in: each track beside ones it sits well with.
//! Neighbours are near in tempo and in energy, in keys that go together
//! where the keys are known, and not by the same artist or off the same
//! album while the mix can be laid out without that.
//!
//! The tracks are a path, and what it costs is the sum of what each
//! pair of neighbours costs ([`cost`]). It is laid out greedily, the
//! nearest track next, then improved by turning stretches of it round
//! while that makes it cheaper (2-opt). A mix is a few dozen tracks:
//! this is nothing to work out.

use crate::audio::analysis::Features;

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

/// A track to place: who it is by and what it is off (empty when
/// unknown, which is nobody's), and what it sounds like.
#[derive(Debug, Clone, Copy)]
pub(super) struct Placed<'a> {
    pub(super) id: i64,
    pub(super) artist: &'a str,
    pub(super) album: &'a str,
    pub(super) features: Option<&'a Features>,
}

/// What it costs to play `right` after `left`.
pub(super) fn cost(left: &Placed<'_>, right: &Placed<'_>) -> f32 {
    let mut cost = 0.0;
    if !left.artist.is_empty() && left.artist == right.artist {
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

/// `tracks` in the order they play in, from the one at `first`.
pub(super) fn arranged(tracks: &[Placed<'_>], first: usize) -> Vec<i64> {
    if tracks.is_empty() {
        return Vec::new();
    }
    let mut path = Vec::with_capacity(tracks.len());
    let mut left: Vec<usize> = (0..tracks.len()).collect();
    path.push(left.swap_remove(first.min(tracks.len() - 1)));
    left.sort_unstable();
    while !left.is_empty() {
        let last = &tracks[path[path.len() - 1]];
        let (nearest, _) = left
            .iter()
            .enumerate()
            .map(|(at, &track)| (at, cost(last, &tracks[track])))
            .min_by(|(_, one), (_, other)| one.total_cmp(other))
            .expect("tracks are left");
        path.push(left.remove(nearest));
    }

    let between = |path: &[usize], at: usize| -> f32 {
        // The cost of the step into `at`; none before the first.
        if at == 0 || at >= path.len() {
            0.0
        } else {
            cost(&tracks[path[at - 1]], &tracks[path[at]])
        }
    };
    for _ in 0..MOST_PASSES {
        let mut better = false;
        // Turning the stretch from..=to round changes only the steps
        // into it and out of it: the cost is the same both ways.
        for from in 1..path.len() {
            for to in from + 1..path.len() {
                let before = between(&path, from) + between(&path, to + 1);
                path[from..=to].reverse();
                let after = between(&path, from) + between(&path, to + 1);
                if after + 1e-4 < before {
                    better = true;
                } else {
                    path[from..=to].reverse();
                }
            }
        }
        // And moving one track to where it sits better, which turning
        // stretches round does not find.
        for from in 1..path.len() {
            let whole = |path: &[usize]| (1..path.len()).map(|at| between(path, at)).sum::<f32>();
            let before = whole(&path);
            let track = path.remove(from);
            let (best, least) = (1..=path.len())
                .map(|to| {
                    path.insert(to, track);
                    let cost = whole(&path);
                    path.remove(to);
                    (to, cost)
                })
                .min_by(|(_, one), (_, other)| one.total_cmp(other))
                .expect("a place");
            if least + 1e-4 < before {
                path.insert(best, track);
                better = true;
            } else {
                path.insert(from, track);
            }
        }
        if !better {
            break;
        }
    }
    path.into_iter().map(|track| tracks[track].id).collect()
}
