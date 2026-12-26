//! What a sync tells of how the songs of both sides were listened to: every
//! play that a side does not know of a song that is on both. A play is one of
//! a song, whichever copy of it was heard, and is named by the moment it
//! started, just as it was recorded. A clock that is wrong is not put right
//! here: the same play would be another one at the next sync.
//!
//! Where both know a play and one heard more of it, that is what both know
//! from then on. Nothing is ever taken away.

use super::{Compared, Item};
use crate::library::{ListenEnd, Moment};

/// A listen as one device tells it to another. The song and the moment it
/// started name it, by the clock it was heard by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Play {
    pub(crate) started: Moment,
    pub(crate) heard_ms: u64,
    pub(crate) counted: bool,
    pub(crate) end: Option<ListenEnd>,
}

impl Play {
    /// What is told of a play, the higher the more. The library keeps what
    /// it knows of one unless it is told more by this order.
    fn told(&self) -> (u64, bool, Option<i64>) {
        (self.heard_ms, self.counted, self.end.map(ListenEnd::code))
    }

    /// The one that tells more, with what only the other says beside it: as
    /// the library has it once it is told both.
    fn with(self, other: Self) -> Self {
        let (most, least) = if self.told() < other.told() { (other, self) } else { (self, other) };
        Self {
            counted: most.counted || least.counted,
            end: most.end.or(least.end),
            ..most
        }
    }
}

/// The plays of a side's songs, each by the place of its song in that
/// side's list.
pub(crate) type Heard = Vec<(usize, Play)>;

/// The plays a device is to write down, each of one of its songs or of one
/// it is sent.
pub(crate) type Gained = Vec<(Item, Play)>;

/// The plays of both sides beside each other. All that takes long is done
/// once, before it is known which songs are sent.
///
/// Of each two, the first is this device's and the second the other's.
#[derive(Debug, Clone)]
pub(crate) struct Plays {
    /// The set of copies each song is of, by its first.
    sets: [Vec<usize>; 2],
    /// What each is to write down of the songs that both have.
    gained: [Gained; 2],
    /// The plays of the songs that only it has.
    alone: [Heard; 2],
}

impl Plays {
    /// The places in `ours` and `theirs` are those of the songs that were
    /// `compared`.
    pub(crate) fn of(ours: &[(usize, Play)], theirs: &[(usize, Play)], compared: &Compared) -> Self {
        let (ours_in, theirs_in) = compared.set.split_at(compared.ours.len());
        let sets = [ours_in.to_vec(), theirs_in.to_vec()];
        let first = [0, 1].map(|side| first_of_each(&sets, side, |_| true));
        let mut heard: Vec<(usize, usize, usize, Play)> = [ours, theirs]
            .into_iter()
            .enumerate()
            .flat_map(|(side, heard)| heard.iter().map(move |&(song, play)| (side, song, play)))
            .map(|(side, song, play)| (sets[side][song], side, song, play))
            .collect();
        heard.sort_unstable_by_key(|&(set, side, song, play)| (set, play.started.utc_ms, side, song));

        let (mut gained, mut alone) = ([Vec::new(), Vec::new()], [Vec::new(), Vec::new()]);
        let there = [&compared.ours, &compared.theirs];
        let name = |&(set, _, _, play): &(usize, usize, usize, Play)| (set, play.started.utc_ms);
        for same in heard.chunk_by(|one, other| name(one) == name(other)) {
            // What each side knows of it: two copies there may both have it.
            let mut known: [Option<(usize, Play)>; 2] = [None; 2];
            for &(_, side, song, play) in same {
                if known[side].is_none_or(|(_, most)| most.told() < play.told()) {
                    known[side] = Some((song, play));
                }
            }
            let set = same[0].0;
            match known {
                [Some((_, ours)), Some((_, theirs))] => {
                    let both = ours.with(theirs);
                    for (gained, (song, play)) in gained.iter_mut().zip(known.into_iter().flatten()) {
                        if play.told() != both.told() {
                            gained.push((Item::There(song), both));
                        }
                    }
                }
                _ => {
                    let (_, side, ..) = same[0];
                    for (song, play) in known.into_iter().flatten() {
                        match first[1 - side][set] {
                            Some(first) => {
                                let copy = there[side][song].same().unwrap_or(first);
                                gained[1 - side].push((Item::There(copy), play));
                            }
                            None => alone[side].push((song, play)),
                        }
                    }
                }
            }
        }
        Self { sets, gained, alone }
    }

    /// What this device is to write down, when `goes` tells which of its
    /// songs the other one sends: those take their plays with them.
    pub(crate) fn here(&self, goes: impl Fn(usize) -> bool) -> impl Iterator<Item = (Item, Play)> {
        self.told_by(1, goes)
    }

    /// What the other device is to, when `goes` tells which songs this one
    /// sends.
    pub(crate) fn there(&self, goes: impl Fn(usize) -> bool) -> impl Iterator<Item = (Item, Play)> {
        self.told_by(0, goes)
    }

    fn told_by(&self, side: usize, goes: impl Fn(usize) -> bool) -> impl Iterator<Item = (Item, Play)> {
        let sent = first_of_each(&self.sets, side, &goes);
        let come = self.alone[side].iter().filter_map(move |&(song, play)| {
            // Of one that stays behind, another copy may go.
            let copy = if goes(song) { song } else { sent[self.sets[side][song]]? };
            Some((Item::Comes(copy), play))
        });
        self.gained[1 - side].iter().copied().chain(come)
    }
}

/// Of each set the first song that the side has of it and that `counts`.
fn first_of_each(sets: &[Vec<usize>; 2], side: usize, counts: impl Fn(usize) -> bool) -> Vec<Option<usize>> {
    let mut first = vec![None; sets[0].len() + sets[1].len()];
    for (song, &set) in sets[side].iter().enumerate() {
        if first[set].is_none() && counts(song) {
            first[set] = Some(song);
        }
    }
    first
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::tests::{entry, flac, mp3};
    use super::super::{songs, Entry, There};
    use super::*;

    const NONE: fn(usize) -> bool = |_| false;

    fn play(at: i64, heard_ms: u64) -> Play {
        Play {
            started: Moment { utc_ms: at, offset_min: 60 },
            heard_ms,
            counted: heard_ms >= 30,
            end: Some(ListenEnd::Finished),
        }
    }

    /// What this device and the other are to write down.
    fn told(
        (ours, our_plays): (&[Entry], &[(usize, Play)]),
        (theirs, their_plays): (&[Entry], &[(usize, Play)]),
        goes: (impl Fn(usize) -> bool, impl Fn(usize) -> bool),
    ) -> (Gained, Gained) {
        let plays = Plays::of(our_plays, their_plays, &songs(ours, theirs));
        (plays.here(goes.1).collect(), plays.there(goes.0).collect())
    }

    #[test]
    fn a_play_is_told_to_the_side_that_lacks_it_or_heard_less_of_it() {
        let ours = [entry(1, "One", flac()), entry(2, "Two", flac())];
        let theirs = [entry(7, "Two", mp3(320)), entry(8, "One", mp3(320)), entry(9, "One", flac())];
        let (first, second, third) = (Item::There(0), Item::There(1), Item::There(2));
        // It is written on the copy that stands for the one it was heard of.
        let one = [(0, play(5, 90)), (1, play(5, 40))];
        assert_eq!(told((&ours, &one), (&theirs, &[]), (NONE, NONE)), (vec![], vec![(third, play(5, 90)), (first, play(5, 40))]));
        // At one moment on two songs, they are two; on two copies, one.
        let two = [(1, play(5, 90)), (2, play(5, 20)), (0, play(5, 40))];
        assert_eq!(told((&ours, &one), (&theirs, &two), (NONE, NONE)), (vec![], vec![]));
        // The longer one stays, on the copy that has it.
        let two = [(1, play(5, 20)), (0, play(5, 41))];
        let expected = (vec![(second, play(5, 41))], vec![(second, play(5, 90))]);
        assert_eq!(told((&ours, &one), (&theirs, &two), (NONE, NONE)), expected);
        // Another time zone makes no other play of it.
        let mut moved = play(5, 90);
        moved.started.offset_min = 0;
        assert_eq!(told((&ours, &one[..1]), (&theirs, &[(2, moved)]), (NONE, NONE)), (vec![], vec![]));
    }

    #[test]
    fn a_song_that_is_sent_takes_the_plays_of_every_copy_with_it() {
        let ours = [entry(1, "One", mp3(320)), entry(2, "One", flac()), entry(3, "Two", flac())];
        let heard = [(0, play(1, 90)), (1, play(2, 90)), (1, play(1, 60)), (2, play(3, 90))];
        let there = |goes: fn(usize) -> bool| told((&ours, &heard), (&[], &[]), (goes, NONE)).1;
        assert_eq!(there(NONE), []);
        assert_eq!(there(|song| song == 1), [(Item::Comes(1), play(1, 90)), (Item::Comes(1), play(2, 90))]);
        assert_eq!(there(|song| song == 0), [(Item::Comes(0), play(1, 90)), (Item::Comes(0), play(2, 90))]);
        let all = [(Item::Comes(0), play(1, 90)), (Item::Comes(1), play(2, 90)), (Item::Comes(2), play(3, 90))];
        assert_eq!(there(|_| true), all);
        // And the other way.
        assert_eq!(told((&[], &[]), (&ours, &heard), (NONE, |_| true)), (all.to_vec(), vec![]));
    }

    /// Writes down what a side was told, with the songs of `from` that came.
    fn write_down(gained: Gained, (songs, heard): &mut (Vec<Entry>, Heard), came: &BTreeMap<usize, usize>) {
        for (item, play) in gained {
            let song = match item {
                Item::There(song) => song,
                Item::Comes(song) => came[&song],
            };
            assert!(song < songs.len());
            let known = |(of, known): &&mut (usize, Play)| *of == song && known.started.utc_ms == play.started.utc_ms;
            match heard.iter_mut().find(known) {
                Some((_, known)) => {
                    // The library passes over what tells it no more.
                    assert!(known.told() < play.told());
                    *known = known.with(play);
                }
                None => heard.push((song, play)),
            }
        }
    }

    /// The most that a side knows of every play of the songs that `count`,
    /// by the set its song is of.
    fn known(heard: &Heard, set: &[usize], counts: impl Fn(usize) -> bool) -> BTreeMap<(usize, i64), (u64, bool, Option<i64>)> {
        let mut known = BTreeMap::new();
        for (song, play) in heard.iter().filter(|(song, _)| counts(set[*song])) {
            let most = known.entry((set[*song], play.started.utc_ms)).or_default();
            *most = play.told().max(*most);
        }
        known
    }

    #[test]
    fn whatever_was_heard_on_either_both_know_it_after_one_sync() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };
        for _ in 0..1_000 {
            let mut side = || {
                let mut songs = Vec::new();
                for title in ["One", "Two"] {
                    for _ in 0..random(5) {
                        let format = [flac(), mp3(320), mp3(128)][random(3) as usize].clone();
                        let mut song = entry(songs.len() as i64, title, format);
                        // Two may be too far apart to be one but by a third.
                        song.song.duration_ms = Some(240_000 + 2_500 * random(4));
                        if random(3) == 0 {
                            song.song.album = Some("Hits".to_owned());
                        }
                        songs.push(song);
                    }
                }
                let mut heard = BTreeMap::new();
                for _ in 0..if songs.is_empty() { 0 } else { random(16) } {
                    let play = Play {
                        started: Moment { utc_ms: random(6) as i64, offset_min: 60 },
                        heard_ms: random(3),
                        counted: random(2) == 0,
                        end: ListenEnd::from_code(random(4) as i64),
                    };
                    heard.insert((random(songs.len() as u64) as usize, play.started.utc_ms), play);
                }
                (songs, heard.into_iter().map(|((song, _), play)| (song, play)).collect::<Heard>())
            };
            let (mut ours, mut theirs) = (side(), side());
            let compared = songs(&ours.0, &theirs.0);
            let mut ticked = |there: &[There]| -> Vec<bool> {
                there.iter().map(|there| there.may_go() && random(2) == 0).collect()
            };
            let (to, from) = (ticked(&compared.ours), ticked(&compared.theirs));
            let (here, there) = told((&ours.0, &ours.1), (&theirs.0, &theirs.1), (|song| to[song], |song| from[song]));

            let send = |songs: &[Entry], ticked: &[bool], onto: &mut Vec<Entry>| -> BTreeMap<usize, usize> {
                let mut came = BTreeMap::new();
                for (song, _) in ticked.iter().enumerate().filter(|(_, ticked)| **ticked) {
                    came.insert(song, onto.len());
                    onto.push(songs[song].clone());
                }
                came
            };
            let own = ours.0.clone();
            let came_here = send(&theirs.0, &from, &mut ours.0);
            let came_there = send(&own, &to, &mut theirs.0);
            write_down(here, &mut ours, &came_here);
            write_down(there, &mut theirs, &came_there);

            let again = told((&ours.0, &ours.1), (&theirs.0, &theirs.1), (NONE, NONE));
            assert_eq!(again, (vec![], vec![]));
            let compared = songs(&ours.0, &theirs.0);
            let (ours_in, theirs_in) = compared.set.split_at(ours.0.len());
            let here = known(&ours.1, ours_in, |set| theirs_in.contains(&set));
            assert_eq!(here, known(&theirs.1, theirs_in, |set| ours_in.contains(&set)));

            // Other versions of songs that both have are sent, and are
            // listed there before the others or behind them: nothing is new.
            let own = ours.0.clone();
            for (from, there, onto) in [(&theirs.0.clone(), &compared.theirs, &mut ours), (&own, &compared.ours, &mut theirs)] {
                for (song, _) in from.iter().zip(there).filter(|(_, there)| there.same().is_some()) {
                    match random(3) {
                        0 => onto.0.push(song.clone()),
                        1 => {
                            onto.0.insert(0, song.clone());
                            onto.1.iter_mut().for_each(|(place, _)| *place += 1);
                        }
                        _ => {}
                    }
                }
            }
            let again = told((&ours.0, &ours.1), (&theirs.0, &theirs.1), (NONE, NONE));
            assert_eq!(again, (vec![], vec![]));
        }
    }
}
