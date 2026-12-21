//! What the Mixes tab shows: the mixes the library made for the day, the
//! one open over the window, and how far the analysis they wait for is.

use std::sync::Arc;

use chrono::NaiveDate;
use nsh_core::prelude::SharedString;

use super::thumbnails::Source;
use crate::library::{Activity, Awaited, Mix, Mixes, Progress, Rule, Track};

/// The analysis has to come this much further, in tracks and as a share
/// of them all, before the mixes are asked for again: the ones that wait
/// for it show as it goes, and the library is not asked at every track.
const ASKED_EVERY: usize = 25;
const ASKED_EVERY_SHARE: usize = 20;

/// A mix of the grid: what its tile shows. Its rule and its covers are
/// shared, as its lines are: a view that follows them copies none of them
/// each time the model changes.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Tile {
    pub(super) rule: Arc<Rule>,
    pub(super) title: SharedString,
    /// What the mix is made of, in a line.
    pub(super) about: SharedString,
    /// "30 songs · 1 h 52 min"; the songs alone while no tag tells how
    /// long they play.
    pub(super) detail: SharedString,
    /// The covers of up to four of its tracks, off different albums.
    pub(super) covers: Arc<[Source]>,
    /// Its tracks, in its order.
    tracks: Vec<i64>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    tiles: Vec<Tile>,
    /// The mixes that have too little to be made of, the fullest first:
    /// shared, as a tile's covers are.
    awaited: Arc<[Awaited]>,
    /// The day whose mixes were asked for and are not back yet.
    asked: Option<NaiveDate>,
    /// The day the mixes shown are of; none until they are first back.
    day: Option<NaiveDate>,
    /// The library changed, or more of it is analysed, since the mixes
    /// shown were made.
    stale: bool,
    /// The mix open over the window.
    opened: Option<Rule>,
    /// How far the analysis is; none until it first says.
    progress: Option<Progress>,
    /// How many tracks were analysed when the mixes were last asked for.
    analysed: usize,
}

impl State {
    pub(super) fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    pub(super) fn awaited(&self) -> &Arc<[Awaited]> {
        &self.awaited
    }

    /// Whether the mixes of a day are back: until then the tab says
    /// nothing of what is missing.
    pub(super) fn made(&self) -> bool {
        self.day.is_some()
    }

    pub(super) fn progress(&self) -> Option<Progress> {
        self.progress
    }

    /// The open mix's tile.
    pub(super) fn opened(&self) -> Option<&Tile> {
        let opened = self.opened.as_ref()?;
        self.tile(opened)
    }

    fn tile(&self, rule: &Rule) -> Option<&Tile> {
        self.tiles.iter().find(|tile| *tile.rule == *rule)
    }

    /// The tracks of the mix of `rule`, in its order.
    pub(super) fn tracks(&self, rule: &Rule) -> &[i64] {
        self.tile(rule).map_or(&[], |tile| &tile.tracks)
    }

    /// Opens the mix of `rule`; whether another is open than before.
    pub(super) fn open(&mut self, rule: Rule) -> bool {
        if self.tile(&rule).is_none() || self.opened.as_ref() == Some(&rule) {
            return false;
        }
        self.opened = Some(rule);
        true
    }

    /// Closes the open mix; whether one was open.
    pub(super) fn close(&mut self) -> bool {
        self.opened.take().is_some()
    }

    /// The library's tracks changed.
    pub(super) fn stale(&mut self) {
        self.stale = true;
    }

    /// The analysis says how far it is. The mixes are behind once it came
    /// far enough since they were asked for, or ended.
    pub(super) fn progressed(&mut self, progress: Progress) {
        let before = self.progress.replace(progress);
        let step = ASKED_EVERY.max(progress.total / ASKED_EVERY_SHARE);
        let ended = progress.activity == Activity::Done
            && before.is_none_or(|before| before.activity != Activity::Done);
        if progress.analysed >= self.analysed + step || (ended && progress.analysed != self.analysed)
        {
            self.stale = true;
        }
    }

    /// The day to make the mixes of now, if they are not shown as they
    /// are `today` and none are on their way.
    pub(super) fn ask(&mut self, today: NaiveDate) -> Option<NaiveDate> {
        let shown = self.day == Some(today) && !self.stale;
        if self.asked.is_some() || shown {
            return None;
        }
        self.asked = Some(today);
        self.stale = false;
        self.analysed = self.progress.map_or(0, |progress| progress.analysed);
        Some(today)
    }

    /// The library's mixes came back, of the tracks `track` finds. Whether
    /// the open mix is no longer among them, and closed.
    pub(super) fn answered<'a>(
        &mut self,
        mixes: Mixes,
        track: impl Fn(i64) -> Option<&'a Track> + Copy,
    ) -> bool {
        self.asked = None;
        self.day = Some(mixes.day);
        self.tiles = mixes.mixes.iter().map(|mix| tile(mix, track)).collect();
        self.awaited = mixes.awaited.into();
        let gone = self
            .opened
            .as_ref()
            .is_some_and(|opened| self.tile(opened).is_none());
        if gone {
            self.opened = None;
        }
        gone
    }
}

fn tile<'a>(mix: &Mix, track: impl Fn(i64) -> Option<&'a Track>) -> Tile {
    let duration_ms: u64 = mix
        .tracks
        .iter()
        .filter_map(|&id| track(id)?.duration_ms)
        .sum();
    let songs = mix.tracks.len();
    let mut detail = format!("{songs} {}", if songs == 1 { "song" } else { "songs" });
    // How long it plays, once the tags tell.
    if duration_ms > 0 {
        detail.push_str(&format!(
            " \u{b7} {}",
            super::view::total_duration(duration_ms)
        ));
    }
    Tile {
        rule: Arc::new(mix.rule.clone()),
        title: mix.rule.title().into(),
        about: mix.rule.about().into(),
        detail: detail.into(),
        covers: mix
            .cover
            .iter()
            .filter_map(|&id| track(id))
            .map(Source::of)
            .collect(),
        tracks: mix.tracks.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2024, 6, day).unwrap()
    }

    fn mixes(day: NaiveDate, rules: &[Rule]) -> Mixes {
        Mixes {
            day,
            mixes: rules
                .iter()
                .map(|rule| Mix {
                    rule: rule.clone(),
                    tracks: vec![1, 2],
                    cover: vec![1],
                })
                .collect(),
            awaited: Vec::new(),
        }
    }

    fn progress(analysed: usize, activity: Activity) -> Progress {
        Progress {
            total: 1_000,
            analysed,
            activity,
        }
    }

    #[test]
    fn mixes_are_asked_once_a_day_and_again_the_day_after() {
        let mut state = State::default();
        assert_eq!(state.ask(day(15)), Some(day(15)));
        assert_eq!(state.ask(day(15)), None);
        assert!(!state.made());
        state.answered(mixes(day(15), &[Rule::Unheard]), |_| None);
        assert!(state.made());
        assert_eq!(state.ask(day(15)), None);
        assert_eq!(state.ask(day(16)), Some(day(16)));
    }

    #[test]
    fn mixes_are_asked_again_as_the_analysis_comes_further_not_at_every_track() {
        let mut state = State::default();
        state.progressed(progress(100, Activity::Working));
        let _ = state.ask(day(15));
        state.answered(mixes(day(15), &[]), |_| None);

        state.progressed(progress(120, Activity::Working));
        assert_eq!(state.ask(day(15)), None);
        state.progressed(progress(150, Activity::Working));
        assert_eq!(state.ask(day(15)), Some(day(15)));
        state.answered(mixes(day(15), &[]), |_| None);

        // The end of it, however little was left.
        state.progressed(progress(151, Activity::Done));
        assert_eq!(state.ask(day(15)), Some(day(15)));
        state.answered(mixes(day(15), &[]), |_| None);
        state.progressed(progress(151, Activity::Done));
        assert_eq!(state.ask(day(15)), None);
    }

    #[test]
    fn the_open_mix_closes_when_the_day_has_none_of_its_rule() {
        let mut state = State::default();
        assert!(!state.open(Rule::Calm));
        state.answered(mixes(day(15), &[Rule::Calm, Rule::Unheard]), |_| None);
        assert!(state.open(Rule::Calm));
        assert!(!state.open(Rule::Calm));
        assert_eq!(state.tracks(&Rule::Calm), [1, 2]);

        assert!(!state.answered(mixes(day(15), &[Rule::Calm]), |_| None));
        assert!(state.opened().is_some());
        assert!(state.answered(mixes(day(16), &[Rule::Unheard]), |_| None));
        assert!(state.opened().is_none());
        assert!(!state.close());
    }
}
