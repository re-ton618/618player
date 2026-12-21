//! What the Mixes tab shows: the mixes the library made for the day, the
//! one open over the window, and how far the analysis they wait for is.

use std::sync::Arc;

use chrono::NaiveDate;
use nsh_core::prelude::SharedString;

use super::listing::Listing;
use super::thumbnails::Source;
use super::{playlists, tabs, Effect, Model};
use crate::library::{Activity, Awaited, LibraryCommand, Mix, Mixes, Progress, Rule, Track};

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

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// Opens the mix over the window.
    Pressed(Rule),
    Closed,
    /// Plays the mix from its first track, or shuffled.
    PlayPressed { rule: Rule, shuffled: bool },
    /// Queues the mix right after the current track, or at the end.
    QueuePressed { rule: Rule, next: bool },
    /// Asks for the name of the playlist the mix is kept as.
    SavePressed(Rule),
    /// Pauses the analysis of the tracks, or lets it go on.
    AnalysisPausePressed(bool),
    /// Analyses though the phone is not charging.
    AnalyseNowPressed,
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    tiles: Vec<Tile>,
    /// The mixes that have too little to be made of, the fullest first:
    /// shared, as a tile's covers are.
    awaited: Arc<[Awaited]>,
    /// The day whose mixes were asked for and are not back yet.
    asked: Option<NaiveDate>,
    /// The library failed while they were asked for: they are asked for
    /// again once they are behind anew or the tab is shown again, and
    /// not before.
    failed: bool,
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
    /// are `today`, none are on their way and the library did not just
    /// fail at them.
    pub(super) fn ask(&mut self, today: NaiveDate) -> Option<NaiveDate> {
        let shown = self.day == Some(today) && !self.stale;
        if self.asked.is_some() || shown || (self.failed && !self.stale) {
            return None;
        }
        self.asked = Some(today);
        self.stale = false;
        self.analysed = self.progress.map_or(0, |progress| progress.analysed);
        Some(today)
    }

    /// The library failed at something, for all the tab knows at the
    /// mixes it was asked for: they are waited for no more.
    pub(super) fn failed(&mut self) {
        self.failed |= self.asked.take().is_some();
    }

    /// Neither the tab nor a mix shows: shown again, it asks for what
    /// the library failed at.
    pub(super) fn hidden(&mut self) {
        if std::mem::take(&mut self.failed) {
            self.stale = true;
        }
    }

    /// The library's mixes came back, of the tracks `track` finds. Whether
    /// the open mix is no longer among them, and closed.
    pub(super) fn answered<'a>(
        &mut self,
        mixes: Mixes,
        track: impl Fn(i64) -> Option<&'a Track> + Copy,
    ) -> bool {
        self.asked = None;
        self.failed = false;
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

/// The ids of the tracks of the mix of `rule` that are there, in its
/// order.
fn tracks(model: &Model, rule: &Rule) -> Vec<i64> {
    model
        .mixes
        .tracks(rule)
        .iter()
        .copied()
        .filter(|&id| model.can_play(id))
        .collect()
}

/// Where in the model's tracks those of the open mix are: the mix as it
/// was made, less what has gone since.
pub(super) fn rows(model: &Model) -> Vec<usize> {
    model.mixes.opened().map_or_else(Vec::new, |mix| {
        mix.tracks
            .iter()
            .filter_map(|&id| model.playable(id))
            .collect()
    })
}

/// Asks the library for the day's mixes while the Mixes tab shows, or
/// one of them is open, and they are not up to date.
pub(super) fn sync(model: &mut Model) -> Option<Effect> {
    if !model.tabs.shows(tabs::Kind::Mixes) && model.mixes.opened().is_none() {
        model.mixes.hidden();
        return None;
    }
    let today = (model.clock)().local().date();
    model
        .mixes
        .ask(today)
        .map(|day| Effect::Library(LibraryCommand::Mixes(day)))
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::Pressed(rule) => {
            if model.mixes.open(rule) {
                model.mark_stale(Listing::Mix);
                return vec![Effect::ScrollToTop(Listing::Mix)];
            }
        }
        Message::Closed => {
            if model.mixes.close() {
                model.mark_stale(Listing::Mix);
            }
        }
        Message::PlayPressed { rule, shuffled } => {
            let listed = tracks(model, &rule);
            let Some(&first) = listed.first() else {
                return Vec::new();
            };
            if shuffled {
                // Whichever the queue's shuffle puts first plays: each of
                // them can be played.
                model.playback_failures = 0;
                model.queue.replace_shuffled(listed);
                return model.play_current();
            }
            model.queue.set_shuffle(false);
            return model.play_listed(listed, first);
        }
        Message::QueuePressed { rule, next } => {
            let listed = tracks(model, &rule);
            model.enqueue(listed, next);
        }
        Message::SavePressed(rule) => {
            let tracks = tracks(model, &rule);
            if !tracks.is_empty() {
                model.playlists.prompt = Some(playlists::Prompt {
                    purpose: playlists::Purpose::Create(tracks),
                    name: rule.title(),
                });
            }
        }
        Message::AnalysisPausePressed(paused) => {
            return vec![Effect::Library(LibraryCommand::PauseAnalysis(paused))];
        }
        Message::AnalyseNowPressed => {
            return vec![Effect::Library(LibraryCommand::AnalyseNow)];
        }
    }
    Vec::new()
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
    use std::path::PathBuf;

    use super::*;
    use crate::app::{update as app_update, Message as AppMessage};
    use crate::library::{test_track, LibraryEvent, Moment};

    fn day(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2024, 6, day).unwrap()
    }

    /// Tracks 1 to `count` of one album.
    fn app(count: i64) -> Model {
        let track = |id: i64| {
            let path = PathBuf::from(format!("/music/album/{id}.flac"));
            test_track(id, path, Some("album"))
        };
        let mut app = Model::default();
        let _ = app.set_tracks((1..=count).map(track).collect());
        app
    }

    fn press(app: &mut Model, message: Message) -> Vec<Effect> {
        app_update(app, AppMessage::Mixes(message))
    }

    /// The mixes of 15 June 2024: Calm of tracks 3, 1 and 2 and Unheard
    /// of tracks 2 and 9, in those orders.
    fn two_mixes() -> AppMessage {
        let mix = |rule, tracks: &[i64]| Mix {
            rule,
            tracks: tracks.to_vec(),
            cover: tracks[..1].to_vec(),
        };
        AppMessage::LibraryEvent(LibraryEvent::Mixes(Box::new(Mixes {
            day: day(15),
            mixes: vec![mix(Rule::Calm, &[3, 1, 2]), mix(Rule::Unheard, &[2, 9])],
            awaited: Vec::new(),
        })))
    }

    /// What `effects` ask of the library.
    fn library_commands(effects: &[Effect]) -> Vec<&LibraryCommand> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Library(command) => Some(command),
                _ => None,
            })
            .collect()
    }

    /// The days `effects` ask the library for the mixes of.
    fn mixes_asked(effects: &[Effect]) -> Vec<NaiveDate> {
        library_commands(effects)
            .into_iter()
            .filter_map(|command| match command {
                LibraryCommand::Mixes(day) => Some(*day),
                _ => None,
            })
            .collect()
    }

    fn queued_ids(app: &Model) -> Vec<i64> {
        app.queue
            .entries()
            .iter()
            .map(|entry| entry.track_id)
            .collect()
    }

    #[test]
    fn the_mixes_tab_asks_for_the_days_mixes_while_it_shows_and_again_the_day_after() {
        let mut app = app(3);
        // 15 June 2024, 23:30 where the user is.
        app.clock = || Moment {
            utc_ms: 1_718_487_000_000,
            offset_min: 120,
        };
        // Hidden, it asks for nothing, whatever the analysis says.
        let progress = |analysed, activity| {
            AppMessage::LibraryEvent(LibraryEvent::Analysis(Progress {
                total: 3,
                analysed,
                activity,
            }))
        };
        assert!(mixes_asked(&app_update(&mut app, progress(1, Activity::Working))).is_empty());

        let shown = app_update(
            &mut app,
            AppMessage::Tabs(tabs::Message::Open(tabs::Kind::Mixes)),
        );
        assert_eq!(mixes_asked(&shown), [day(15)]);
        assert!(mixes_asked(&app_update(&mut app, two_mixes())).is_empty());
        assert_eq!(app.mixes.tiles().len(), 2);
        assert_eq!(app.mixes.tiles()[0].detail, "3 songs");

        // The analysis ends: what waited for it may be a mix now.
        assert_eq!(
            mixes_asked(&app_update(&mut app, progress(3, Activity::Done))),
            [day(15)]
        );
        assert!(mixes_asked(&app_update(&mut app, two_mixes())).is_empty());

        // An hour on it is tomorrow there, though not yet in UTC.
        app.clock = || Moment {
            utc_ms: 1_718_490_600_000,
            offset_min: 120,
        };
        assert_eq!(
            mixes_asked(&app_update(&mut app, AppMessage::PromptCancelled)),
            [day(16)]
        );
    }

    #[test]
    fn an_open_mix_lists_its_tracks_in_its_order_and_plays_queues_and_is_kept() {
        let mut app = app(5);
        let _ = app_update(
            &mut app,
            AppMessage::Tabs(tabs::Message::Open(tabs::Kind::Mixes)),
        );
        let _ = app_update(&mut app, two_mixes());

        let opened = press(&mut app, Message::Pressed(Rule::Calm));
        assert!(opened.contains(&Effect::ScrollToTop(Listing::Mix)));
        let listed = |app: &Model| -> Vec<i64> {
            app.rows(Listing::Mix)
                .iter()
                .map(|&position| app.tracks[position].id)
                .collect()
        };
        let current_id = |app: &Model| app.current_track().map(|track| track.id);
        assert_eq!(listed(&app), [3, 1, 2]);

        // A row of it plays the mix from there.
        let _ = app_update(&mut app, AppMessage::TrackPressed(Listing::Mix, 1));
        assert_eq!(current_id(&app), Some(1));
        assert_eq!(queued_ids(&app), [3, 1, 2]);

        // Another mix, whose track 9 the library does not have: it is
        // neither listed nor played.
        let _ = press(&mut app, Message::Pressed(Rule::Unheard));
        assert_eq!(listed(&app), [2]);
        let _ = press(
            &mut app,
            Message::PlayPressed {
                rule: Rule::Calm,
                shuffled: false,
            },
        );
        assert_eq!(current_id(&app), Some(3));
        assert!(!app.queue.shuffled());
        let _ = press(
            &mut app,
            Message::QueuePressed {
                rule: Rule::Unheard,
                next: false,
            },
        );
        assert_eq!(queued_ids(&app), [3, 1, 2, 2]);

        // Shuffled, the whole mix is queued, in some order.
        let _ = press(
            &mut app,
            Message::PlayPressed {
                rule: Rule::Calm,
                shuffled: true,
            },
        );
        assert!(app.queue.shuffled());
        let mut queued = queued_ids(&app);
        queued.sort_unstable();
        assert_eq!(queued, [1, 2, 3]);

        // Kept as a playlist under its name, which the user may change.
        let _ = press(&mut app, Message::SavePressed(Rule::Calm));
        let made = app_update(&mut app, AppMessage::PromptConfirmed);
        assert_eq!(
            library_commands(&made),
            [&LibraryCommand::CreatePlaylist {
                name: "Calm".into(),
                tracks: vec![3, 1, 2],
            }]
        );

        // A track of the open mix goes from the disk, and from its list.
        let _ = press(&mut app, Message::Pressed(Rule::Calm));
        let mut gone = app.tracks[app.track_positions[&1]].clone();
        gone.present = false;
        let _ = app_update(
            &mut app,
            AppMessage::LibraryEvent(LibraryEvent::Changed(vec![gone])),
        );
        assert_eq!(listed(&app), [3, 2]);

        let _ = press(&mut app, Message::Closed);
        assert!(app.mixes.opened().is_none());
        assert!(listed(&app).is_empty());
    }

    #[test]
    fn mixes_the_library_failed_at_are_not_waited_for_nor_asked_for_again_until_it_changes() {
        let mut app = app(3);
        app.clock = || Moment {
            utc_ms: 1_718_487_000_000,
            offset_min: 120,
        };
        let open = || AppMessage::Tabs(tabs::Message::Open(tabs::Kind::Mixes));
        let failed = || AppMessage::LibraryEvent(LibraryEvent::Failed("disk I/O error".to_owned()));
        let complete = || AppMessage::LibraryEvent(LibraryEvent::Complete);
        assert_eq!(mixes_asked(&app_update(&mut app, open())), [day(15)]);

        // Not asked again by itself, whatever is dispatched.
        assert!(mixes_asked(&app_update(&mut app, failed())).is_empty());
        assert!(mixes_asked(&app_update(&mut app, AppMessage::PromptCancelled)).is_empty());
        assert!(mixes_asked(&app_update(&mut app, failed())).is_empty());
        // The library changed: asked again, once.
        assert_eq!(mixes_asked(&app_update(&mut app, complete())), [day(15)]);
        assert!(mixes_asked(&app_update(&mut app, AppMessage::PromptCancelled)).is_empty());

        // It fails again; hidden and shown again, the tab asks again.
        let _ = app_update(&mut app, failed());
        let close = AppMessage::Tabs(tabs::Message::Close(tabs::Kind::Mixes));
        assert!(mixes_asked(&app_update(&mut app, close)).is_empty());
        assert_eq!(mixes_asked(&app_update(&mut app, open())), [day(15)]);

        // What failed was something else: the mixes come, and are taken.
        let _ = app_update(&mut app, failed());
        assert!(mixes_asked(&app_update(&mut app, two_mixes())).is_empty());
        assert_eq!(app.mixes.tiles().len(), 2);
        assert!(mixes_asked(&app_update(&mut app, AppMessage::PromptCancelled)).is_empty());
        assert_eq!(mixes_asked(&app_update(&mut app, complete())), [day(15)]);
    }

    #[test]
    fn the_analysis_is_paused_and_started_through_the_library() {
        let mut app = app(3);
        assert_eq!(
            library_commands(&press(&mut app, Message::AnalysisPausePressed(true))),
            [&LibraryCommand::PauseAnalysis(true)]
        );
        assert_eq!(
            library_commands(&press(&mut app, Message::AnalyseNowPressed)),
            [&LibraryCommand::AnalyseNow]
        );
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
