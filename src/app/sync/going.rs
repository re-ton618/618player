//! A sync that is under way: the files that go each way, how fast, and what
//! there is to be done with those that came once the library has them.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;

use super::choice::songs_of;
use super::letters::{Failed, Gain, Plan};
use crate::app::view::{count, file_size, time_left};
use crate::library::compare::opinions::Tally;
use crate::library::compare::plays::Play;
use crate::library::compare::Item;
use crate::library::Opinion;
use crate::platform::sync::{Failure, Step, Way};

/// How much of the last while the speed is told of, in milliseconds.
const SPEED_OVER_MS: i64 = 5_000;

/// A file on its way.
#[derive(Debug, Clone)]
struct Moving {
    song: u32,
    name: String,
    size: u64,
    moved: u64,
    /// What is told of it from here on was moved by now: what is told first
    /// may be there from before a break.
    counts: bool,
}

/// The songs that go one way.
#[derive(Debug, Clone, Default)]
pub(super) struct Flow {
    /// How many there are, and their bytes.
    songs: usize,
    bytes: u64,
    /// What they are called, as far as this device knows.
    pub(super) names: HashMap<u32, String>,
    moving: HashMap<u32, Moving>,
    /// Those that are across or will not be, each once.
    over: HashSet<u32>,
    done: usize,
    done_bytes: u64,
    /// Of those that are across, how many were there already.
    already: usize,
    failed: Vec<Failed>,
    /// How many failed, those told of among them.
    failures: usize,
    speed: Speed,
}

/// The bytes that moved lately, each time some did.
#[derive(Debug, Clone, Default)]
struct Speed {
    moved: u64,
    at: VecDeque<(i64, u64)>,
}

impl Speed {
    fn add(&mut self, bytes: u64, now_ms: i64) {
        self.moved = self.moved.saturating_add(bytes);
        self.at.push_back((now_ms, self.moved));
        // Two are kept: with a slow line that is all there is.
        while self.at.len() > 2 && self.at.front().is_some_and(|(at, _)| now_ms.saturating_sub(*at) > SPEED_OVER_MS) {
            self.at.pop_front();
        }
    }

    /// The bytes a second, once there is enough to tell by.
    fn a_second(&self) -> Option<u64> {
        let (&(from, before), &(to, now)) = self.at.front().zip(self.at.back())?;
        let took = u64::try_from(to.saturating_sub(from)).ok().filter(|took| *took >= 1_000)?;
        Some(now.saturating_sub(before).saturating_mul(1_000) / took).filter(|speed| *speed > 0)
    }
}

/// How far one way is, as it is shown.
#[derive(Debug, Clone, PartialEq, Default)]
pub(in crate::app) struct Progress {
    /// "12 of 40 songs", and what is on its way.
    pub(in crate::app) what: String,
    /// "340.0 MB of 1.2 GB · 28.0 MB/s · 42 seconds left"
    pub(in crate::app) figures: String,
    pub(in crate::app) share: f32,
}

impl Flow {
    pub(super) fn of(songs: usize, bytes: u64) -> Self {
        Self {
            songs,
            bytes,
            ..Self::default()
        }
    }

    pub(super) fn is_over(&self) -> bool {
        self.over.len() >= self.songs
    }

    /// Takes how a file of this way fares; the song it is, once all of it is
    /// across.
    pub(super) fn step(&mut self, way: Way, file: u32, step: Step, now_ms: i64) -> Option<(u32, Option<PathBuf>)> {
        match step {
            Step::Begun { of, name, size } => {
                let moving = Moving {
                    song: of,
                    name,
                    size,
                    moved: 0,
                    counts: false,
                };
                self.moving.insert(file, moving);
            }
            Step::Moved(bytes) => {
                if let Some(moving) = self.moving.get_mut(&file) {
                    if moving.counts {
                        self.speed.add(bytes.saturating_sub(moving.moved), now_ms);
                    }
                    (moving.moved, moving.counts) = (bytes, true);
                }
            }
            Step::Done { path, already } => {
                let moving = self.moving.remove(&file);
                let song = moving.as_ref().map(|moving| moving.song).or((way == Way::To).then_some(file))?;
                if let Some(moving) = &moving
                    && !already
                {
                    self.speed.add(moving.size.saturating_sub(moving.moved), now_ms);
                }
                if self.over.insert(song) {
                    self.done += 1;
                    self.already += usize::from(already);
                    let size = moving.map_or(0, |moving| moving.size);
                    self.done_bytes = self.done_bytes.saturating_add(size);
                }
                return Some((song, path));
            }
            Step::Waits => drop(self.moving.remove(&file)),
            Step::Failed(why) => {
                let moving = self.moving.remove(&file);
                let song = moving.as_ref().map(|moving| moving.song).or((way == Way::To).then_some(file))?;
                let name = self.names.get(&song).cloned();
                let name = name.or(moving.map(|moving| moving.name)).unwrap_or_default();
                self.fail(Failed { song, name, why });
            }
        }
        None
    }

    /// A song is not to come any more.
    pub(super) fn fail(&mut self, failed: Failed) {
        if self.over.insert(failed.song) {
            self.failures += 1;
            self.failed.push(failed);
        }
    }

    /// Takes what the device that sends this way says did not go, of so many.
    pub(super) fn told(&mut self, failed: Vec<Failed>, count: usize) {
        for failed in failed {
            let name = self.names.get(&failed.song).cloned().unwrap_or(failed.name.clone());
            self.fail(Failed { name, ..failed });
        }
        self.failures = self.failures.max(count);
    }

    pub(super) fn failed(&self) -> (&[Failed], usize) {
        (&self.failed, self.failures)
    }

    /// How many songs were to go this way, and how many of them nothing was
    /// said of.
    pub(super) fn planned(&self) -> (usize, usize) {
        (self.songs, self.songs.saturating_sub(self.done + self.failures))
    }

    /// Whether anything goes this way at all.
    pub(super) fn has_any(&self) -> bool {
        self.songs > 0
    }

    /// The songs that are across and their bytes, and how many of them were
    /// before.
    pub(super) fn done(&self) -> (usize, u64, usize) {
        (self.done, self.done_bytes, self.already)
    }

    /// Nothing moves any more: how fast it did says nothing of what is left,
    /// nor of how it goes on.
    pub(super) fn halt(&mut self) {
        self.speed = Speed::default();
    }

    /// The bytes that are across.
    fn there(&self) -> u64 {
        let moving = self.moving.values().fold(0u64, |sum, moving| sum.saturating_add(moving.moved));
        self.done_bytes.saturating_add(moving).min(self.bytes)
    }

    /// The seconds the rest takes, once there is a speed to tell by.
    fn left(&self) -> Option<u64> {
        let left = (self.bytes - self.there()).div_ceil(self.speed.a_second()?);
        Some(left).filter(|left| *left > 0)
    }

    pub(super) fn progress(&self) -> Progress {
        let there = self.there();
        let mut names: Vec<(&u32, &Moving)> = self.moving.iter().collect();
        names.sort_unstable_by_key(|(file, _)| **file);
        let on_way = names.first().map(|(_, moving)| {
            self.names.get(&moving.song).unwrap_or(&moving.name).as_str()
        });
        let speed = self.speed.a_second();
        let figures = [
            Some(format!("{} of {}", file_size(there), file_size(self.bytes))),
            speed.filter(|_| !self.is_over()).map(|speed| format!("{}/s", file_size(speed))),
            self.left().map(|left| format!("{} left", time_left(left))),
        ];
        let done = format!("{} of {}", count(self.done), songs_of(self.songs));
        Progress {
            what: on_way.map_or(done.clone(), |name| format!("{done} \u{b7} {name}")),
            figures: figures.into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} "),
            share: if self.bytes == 0 { 1.0 } else { there as f32 / self.bytes as f32 },
        }
    }
}

/// Why a sync ended before all of it was done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ended {
    Here,
    There,
    /// The other device did not come back.
    Away,
    /// Its app was closed in between, and knows nothing of it any more.
    Closed,
}

#[derive(Debug, Clone)]
pub(super) struct Going {
    /// The songs this device sends, by their places in its list.
    pub(super) sends: Vec<usize>,
    pub(super) to: Flow,
    pub(super) from: Flow,
    pub(super) gains: Vec<Gain>,
    /// What is thought of the songs that come, for when they are here.
    pub(super) words: Vec<(u32, Opinion)>,
    /// And how they were listened to.
    pub(super) plays: Vec<(u32, Play)>,
    /// The files that came, by the numbers the plan knows their songs by.
    pub(super) landed: BTreeMap<u32, PathBuf>,
    /// What is thought of the songs here in another way since.
    pub(super) changed: Tally,
    /// How many plays of theirs were written down.
    pub(super) heard: usize,
    /// The other device has the plan, and files may go.
    pub(super) is_begun: bool,
    /// This device said that it has sent all there was, and the other did.
    pub(super) has_told: bool,
    pub(super) was_told: bool,
    /// The other device takes nothing more, as its part of the sync is over:
    /// it was asked how that ended.
    pub(super) asks: bool,
    pub(super) ended: Option<Ended>,
    /// Nothing goes any more: the library reads what came.
    pub(super) settles: bool,
}

impl Going {
    /// The plan of this device; what it says of songs that are here already
    /// is the caller's to see to.
    pub(super) fn of(plan: Plan, bytes: u64) -> Self {
        // Each once, and by a number the link has for it.
        let mut sends = plan.sends;
        let mut told = HashSet::new();
        sends.retain(|song| u32::try_from(*song).is_ok() && told.insert(*song));
        Self {
            to: Flow::of(sends.len(), bytes),
            from: Flow::of(plan.gets.0, plan.gets.1),
            sends,
            gains: plan.gains,
            words: of_coming(plan.words),
            plays: of_coming(plan.plays),
            landed: BTreeMap::new(),
            changed: Tally::default(),
            heard: 0,
            is_begun: false,
            has_told: false,
            was_told: false,
            asks: false,
            ended: None,
            settles: false,
        }
    }

    pub(super) fn flow(&mut self, way: Way) -> &mut Flow {
        match way {
            Way::To => &mut self.to,
            Way::From => &mut self.from,
        }
    }

    /// How far all of it is, both ways as one: in a line, and its share.
    pub(super) fn whole(&self) -> (String, f32) {
        let flows = [&self.to, &self.from];
        let done: usize = flows.iter().map(|flow| flow.done).sum();
        let songs: usize = flows.iter().map(|flow| flow.songs).sum();
        let bytes = flows.iter().fold(0u64, |sum, flow| sum.saturating_add(flow.bytes));
        let there = flows.iter().fold(0u64, |sum, flow| sum.saturating_add(flow.there()));
        let left = flows.iter().filter_map(|flow| flow.left()).max();
        let left = left.map(|left| format!(" \u{b7} {} left", time_left(left))).unwrap_or_default();
        let share = if bytes == 0 { 1.0 } else { there as f32 / bytes as f32 };
        (format!("{} of {}{left}", count(done), songs_of(songs)), share)
    }

    /// Every file is across either way, or will not be.
    pub(super) fn is_across(&self) -> bool {
        self.ended.is_some() || self.has_told && (self.was_told || self.from.is_over())
    }
}

/// What of `said` is of songs that come, by the numbers the link has for them.
fn of_coming<Said>(said: Vec<(Item, Said)>) -> Vec<(u32, Said)> {
    let coming = said.into_iter().filter_map(|(item, said)| match item {
        Item::Comes(song) => Some((u32::try_from(song).ok()?, said)),
        Item::There(_) => None,
    });
    coming.collect()
}

/// What came of a sync, as it is shown on either device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct Over {
    pub(in crate::app) device: String,
    /// Why it ended before it was done.
    pub(in crate::app) ended: Option<String>,
    /// What came from whom and went where, a line each.
    pub(in crate::app) lines: Vec<String>,
    /// The songs that did not make it, each with why, and how many more
    /// there are of which no more is known; of a sync that ended early only
    /// those that failed.
    pub(in crate::app) failed: Vec<(String, Failure)>,
    pub(in crate::app) more: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn begun(of: u32, size: u64) -> Step {
        Step::Begun { of, name: format!("{of}.mp3"), size }
    }

    const DONE: Step = Step::Done { path: None, already: false };

    #[test]
    fn how_far_it_is_counts_what_is_across_and_what_is_on_its_way() {
        let mut flow = Flow::of(2, 4_096);
        assert_eq!(flow.progress().figures, "0 bytes of 4.0 KB");
        flow.step(Way::From, 9, begun(5, 2_048), 0);
        // What is there from before a break is no speed.
        flow.step(Way::From, 9, Step::Moved(1_024), 0);
        flow.step(Way::From, 9, Step::Moved(1_536), 1_000);
        flow.step(Way::From, 9, Step::Moved(2_048), 3_000);
        let progress = flow.progress();
        assert_eq!(progress.what, "0 of 2 songs \u{b7} 5.mp3");
        assert_eq!(progress.figures, "2.0 KB of 4.0 KB \u{b7} 256 bytes/s \u{b7} 8 seconds left");
        assert_eq!(progress.share, 0.5);
        let path = Some(PathBuf::from("/music/5.mp3"));
        let done = Step::Done { path: path.clone(), already: false };
        assert_eq!(flow.step(Way::From, 9, done, 4_000), Some((5, path)));
        assert_eq!(flow.done(), (1, 2_048, 0));
        assert!(!flow.is_over());
        // One that is across before anything was told of it is some speed too.
        flow.step(Way::From, 10, begun(6, 2_048), 4_000);
        flow.step(Way::From, 10, DONE, 4_000);
        assert_eq!(flow.speed.a_second(), Some(853));
    }

    #[test]
    fn a_file_that_goes_on_after_a_break_counts_once() {
        let mut flow = Flow::of(1, 100);
        flow.step(Way::From, 1, begun(5, 100), 0);
        flow.step(Way::From, 1, Step::Moved(60), 0);
        flow.step(Way::From, 1, Step::Waits, 0);
        assert_eq!(flow.progress().share, 0.0);
        flow.step(Way::From, 2, begun(5, 100), 0);
        flow.step(Way::From, 2, DONE, 0);
        flow.step(Way::From, 3, begun(5, 100), 0);
        flow.step(Way::From, 3, DONE, 0);
        assert_eq!((flow.done(), flow.is_over()), ((1, 100, 0), true));
        assert_eq!(flow.progress().share, 1.0);
    }

    #[test]
    fn a_song_that_fails_is_told_by_its_name_once_whoever_says_it() {
        let mut flow = Flow::of(3, 100);
        flow.names.insert(5, "Song".to_owned());
        flow.step(Way::From, 1, begun(5, 100), 0);
        flow.step(Way::From, 1, Step::Failed(Failure::Full), 0);
        let failed = |song, name: &str| Failed { song, name: name.to_owned(), why: Failure::Unread };
        flow.told(vec![failed(5, "5"), failed(6, "Six")], 2);
        let (told, count) = flow.failed();
        assert_eq!(count, 2);
        assert_eq!((told[0].name.as_str(), told[0].why), ("Song", Failure::Full));
        assert_eq!(told[1], failed(6, "Six"));
        // One this device sends is known by its number before it is begun.
        let mut flow = Flow::of(1, 0);
        flow.step(Way::To, 7, Step::Failed(Failure::Unpaired), 0);
        assert!(flow.is_over());
    }
}
