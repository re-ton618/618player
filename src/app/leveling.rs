//! Playing songs as loud as each other (ReplayGain, Settings > Playback):
//! the user's choice, off until they turn it on, and what was measured of
//! the songs whose tags do not say how loud they are. The playback has
//! this and gives each track the player loads its level.
//!
//! A song plays at the level that was known as it started, to its end: one
//! that is measured while it plays has its gain the next time. Only the
//! choice itself is heard at once. The song that plays and the one that
//! follows are measured before all others ([`sync`]).
//!
//! The choice is kept beside the workspace as a few lines of text; a line
//! this version does not know is passed over.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::{Effect, Model};
use super::view::count;
use crate::library::{Activity, Gains, Leveling, LibraryCommand, ReplayGain, Scan, Track};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-leveling-v1";

impl Leveling {
    /// Every choice, in the order Settings offers them.
    pub(super) const ALL: [Self; 3] = [Self::Off, Self::Track, Self::Album];

    const fn slug(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Track => "track",
            Self::Album => "album",
        }
    }

    /// The choice in Settings.
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Track => "Track",
            Self::Album => "Album",
        }
    }
}

#[derive(Debug, Clone)]
pub(super) enum Message {
    Chosen(Leveling),
}

/// How far a choice is from being heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Choice {
    #[default]
    Heard,
    /// The library is asked what it knows of the songs.
    Asked,
    /// All that is known is here.
    Answered,
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    leveling: Leveling,
    /// What was measured of the tracks, by their ids.
    measured: HashMap<i64, ReplayGain>,
    choice: Choice,
    /// A choice is heard in what plays already, as of the last message.
    at_once: bool,
    /// How far the library's scan of the songs without loudness tags is.
    scan: Option<Scan>,
    /// The tracks it was last asked to measure first.
    first: Vec<i64>,
}

impl State {
    pub(super) fn chosen(&self) -> Leveling {
        self.leveling
    }

    /// The user chose at the last launch; the library is started with it,
    /// and tells what it knows by itself.
    pub(super) fn restore(&mut self, leveling: Leveling) {
        self.leveling = leveling;
    }

    /// Whether the choice, as it was just made, is to be heard in what
    /// plays already: the user's own tracks, and a room's.
    pub(super) fn is_at_once(&self) -> bool {
        self.at_once
    }

    /// The gains of `track`, by its tags and by what was measured of it.
    /// What a room's host tells its guests of a track, too, whatever it
    /// chose for itself; a guest makes its own level of it
    /// ([`Gains::level`]).
    pub(super) fn gains(&self, track: &Track) -> Gains {
        Gains::of(&track.replay_gain, self.measured.get(&track.id))
    }

    /// The level `track` is to play at, in hundredths of a dB.
    pub(super) fn level(&self, track: &Track) -> i32 {
        self.gains(track).level(self.leveling)
    }

    /// The scan of the songs without loudness tags, while there is one and
    /// it has said how far it is.
    fn scan(&self) -> Option<Scan> {
        self.scan.filter(|_| self.leveling != Leveling::Off)
    }

    pub(super) fn scanned(&mut self, scan: Scan) {
        self.scan = Some(scan);
    }

    /// The share of the songs that are scanned, while some are left.
    pub(super) fn share(&self) -> Option<f32> {
        self.scan()
            .filter(|scan| scan.scanned < scan.total)
            .map(|scan| scan.scanned as f32 / scan.total as f32)
    }

    /// Whether the scan waits for the phone to charge, and may be told to
    /// go on regardless.
    pub(super) fn waits(&self) -> bool {
        self.share().is_some() && self.scan().is_some_and(|scan| scan.activity == Activity::Waiting)
    }

    /// What Settings says of the scan under the choice; nothing while
    /// songs are not evened out.
    pub(super) fn said(&self) -> Option<String> {
        if self.leveling == Leveling::Off {
            return None;
        }
        let Some(Scan { total, scanned, failed, activity }) = self.scan() else {
            return Some("Songs without loudness tags are scanned in the background.".to_owned());
        };
        let songs = |count_of: usize| {
            format!("{} {}", count(count_of), if count_of == 1 { "song" } else { "songs" })
        };
        Some(if total == 0 {
            "No songs without loudness tags to scan.".to_owned()
        } else if scanned >= total {
            let read = format!("{} without loudness tags scanned", songs(total - failed.min(total)));
            match failed {
                0 => format!("{read}."),
                failed => format!("{read}, {} could not be read.", count(failed)),
            }
        } else {
            let far = format!("{} of {}", count(scanned), songs(total));
            match activity {
                Activity::Working | Activity::Done => {
                    format!("Scanning {far} without loudness tags in the background.")
                }
                Activity::Paused => format!(
                    "Scanned {far}. The scan waits: analysis of your music is paused in Mixes."
                ),
                Activity::Waiting => format!("Scanned {far}. The scan waits for the charger."),
            }
        })
    }

    /// Takes what the library measured: with `whole`, all it knows.
    pub(super) fn take(&mut self, whole: bool, gains: Vec<(i64, ReplayGain)>) {
        if whole {
            self.measured.clear();
            if self.choice == Choice::Asked {
                self.choice = Choice::Answered;
            }
        }
        self.measured.extend(gains);
    }

    /// Whether a choice is still to be heard in what plays already: until
    /// all that is known of the songs is here, and once more then.
    fn heard_at_once(&mut self) -> bool {
        match self.choice {
            Choice::Heard => false,
            Choice::Asked => true,
            Choice::Answered => {
                self.choice = Choice::Heard;
                true
            }
        }
    }

}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let Message::Chosen(leveling) = message;
    if model.playback.leveling.leveling == leveling {
        return Vec::new();
    }
    let scan = choose(model, leveling);
    scan.into_iter().chain([Effect::SaveLeveling(leveling)]).collect()
}

/// Has songs evened out as `leveling` says from now on. The library scans
/// them from when they first are until they are no more: what it finds is
/// as good for either way.
pub(super) fn choose(model: &mut Model, leveling: Leveling) -> Option<Effect> {
    let state = &mut model.playback.leveling;
    let was = std::mem::replace(&mut state.leveling, leveling);
    let scans = leveling != Leveling::Off;
    if (was != Leveling::Off) == scans {
        if was != leveling {
            // All that is known of the songs is here.
            state.choice = Choice::Answered;
        }
        return None;
    }
    state.choice = if scans { Choice::Asked } else { Choice::Answered };
    // What it said of the scan stays: turned on again before the library
    // looked, it has nothing new to say.
    state.first.clear();
    if !scans {
        // The library keeps it for the next time.
        state.measured = HashMap::new();
    }
    Some(Effect::Library(LibraryCommand::ScanLoudness(scans)))
}

/// Has the player play what it holds at the levels its tracks have by now
/// and, while songs are evened out, the library measure those tracks
/// first.
pub(super) fn sync(model: &mut Model) -> Vec<Effect> {
    let at_once = model.playback.leveling.heard_at_once();
    model.playback.leveling.at_once = at_once;
    let (tracks, positions) = (&model.tracks, &model.track_positions);
    let track = |id: i64| positions.get(&id).map(|&position| &tracks[position]);
    let levels = model.playback.relevel(track, at_once);
    let mut effects: Vec<Effect> = levels.into_iter().map(Effect::Player).collect();
    if model.playback.leveling.leveling != Leveling::Off {
        effects.extend(measure_first(model));
    }
    effects
}

/// Has the library measure the track that plays and the one that follows
/// before all others, when either is another than it was last asked for. A
/// room's host asks for its guests, whatever it chose for itself; what
/// comes of it is in [`State::gains`] as soon as it is known.
pub(super) fn measure_first(model: &mut Model) -> Option<Effect> {
    let first = model.playback.held_tracks();
    let asked = &mut model.playback.leveling.first;
    if *asked == first {
        return None;
    }
    asked.clone_from(&first);
    if first.is_empty() {
        return None;
    }
    Some(Effect::Library(LibraryCommand::MeasureFirst(first)))
}

/// What the user chose last, or the default.
pub(super) fn saved() -> Leveling {
    match load_from(&choice_path()) {
        Ok(leveling) => leveling.unwrap_or_default(),
        Err(error) => {
            crate::platform::report_error(&format!("ReplayGain restore failed: {error}"));
            Leveling::default()
        }
    }
}

/// Keeps `leveling` for the next launch.
pub(super) fn save(leveling: Leveling) {
    if let Err(error) = save_to(&choice_path(), leveling) {
        crate::platform::report_error(&format!("ReplayGain save failed: {error}"));
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/leveling-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<Leveling>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<Leveling> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown ReplayGain header".into());
    }
    let mut leveling = Leveling::default();
    for line in lines {
        if let Some(("replaygain", slug)) = line.split_once('=') {
            leveling = Leveling::ALL
                .into_iter()
                .find(|leveling| leveling.slug() == slug)
                .ok_or("unknown ReplayGain choice")?;
        }
    }
    Ok(leveling)
}

fn save_to(path: &Path, leveling: Leveling) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{HEADER}\nreplaygain={}\n", leveling.slug()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tempfile::tempdir;

    use super::super::{Message as AppMessage, playback, update as update_app};
    use super::*;
    use crate::audio::{Command, Event};
    use crate::library::{LibraryEvent, test_track};

    /// Tracks 1 to 4, each three minutes long; the second's tags say it is
    /// 7.5 dB too loud, and its album 6.
    fn app() -> Model {
        let mut app = Model::default();
        let tracks = (1..=4).map(|id| {
            let mut track = test_track(id, format!("/music/{id}.flac").into(), Some("Album"));
            track.duration_ms = Some(180_000);
            if id == 2 {
                track.replay_gain = ReplayGain {
                    track_gain_db: Some(-7.5),
                    track_peak: Some(0.988),
                    album_gain_db: Some(-6.0),
                    album_peak: Some(1.0),
                };
            }
            track
        });
        let _ = update_app(&mut app, AppMessage::LibraryEvent(LibraryEvent::Loaded(tracks.collect())));
        app
    }

    /// A gain of this many dB for a song with room for twice as much.
    fn gain(db: f64) -> ReplayGain {
        ReplayGain {
            track_gain_db: Some(db),
            track_peak: Some(0.01),
            ..ReplayGain::default()
        }
    }

    fn pick(app: &mut Model, leveling: Leveling) -> Vec<Effect> {
        update_app(app, AppMessage::Leveling(Message::Chosen(leveling)))
    }

    fn measured(app: &mut Model, whole: bool, gains: Vec<(i64, ReplayGain)>) -> Vec<Effect> {
        update_app(app, AppMessage::LibraryEvent(LibraryEvent::Loudness { whole, gains }))
    }

    /// Plays the list from track `id`.
    fn play(app: &mut Model, id: i64) -> Vec<Effect> {
        app.queue.replace(1..=4, id as usize - 1);
        let mut effects = app.play_current();
        effects.extend(app.sync_queued());
        effects.extend(sync(app));
        effects
    }

    fn reported(app: &mut Model, event: Event) -> Vec<Effect> {
        update_app(app, AppMessage::Player(event))
    }

    /// What the player was asked to load, queue or play otherwise, each by
    /// its ticket and the level it is to play at.
    fn levels(effects: &[Effect]) -> Vec<(&'static str, u64, i32)> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Player(Command::Load { ticket, level, .. }) => Some(("load", *ticket, *level)),
                Effect::Player(Command::Cue { ticket, level, .. }) => Some(("cue", *ticket, *level)),
                Effect::Player(Command::Queue { ticket, level, .. }) => Some(("queue", *ticket, *level)),
                Effect::Player(Command::Level { ticket, level }) => Some(("level", *ticket, *level)),
                _ => None,
            })
            .collect()
    }

    fn asked_first(effects: &[Effect]) -> Vec<&[i64]> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Library(LibraryCommand::MeasureFirst(tracks)) => Some(tracks.as_slice()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_choice_round_trips_and_is_off_until_it_is_made() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/leveling.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        assert_eq!(Leveling::default(), Leveling::Off);
        for leveling in Leveling::ALL {
            save_to(&path, leveling).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(leveling));
        }
        assert_eq!(parse(&format!("{HEADER}\n")).unwrap(), Leveling::Off);
        assert_eq!(
            parse(&format!("{HEADER}\nlater=thing\nreplaygain=album\n")).unwrap(),
            Leveling::Album
        );
        assert!(parse(&format!("{HEADER}\nreplaygain=loudest\n")).is_err());
        assert!(parse("618player-leveling-v9\nreplaygain=album\n").is_err());
    }

    #[test]
    fn the_library_scans_from_when_songs_are_evened_out_until_they_are_no_more() {
        let mut app = app();
        let scan = |scans| Effect::Library(LibraryCommand::ScanLoudness(scans));
        assert_eq!(
            pick(&mut app, Leveling::Album),
            [scan(true), Effect::SaveLeveling(Leveling::Album)]
        );
        assert_eq!(pick(&mut app, Leveling::Album), []);
        // From one way to the other, nothing is scanned again.
        assert_eq!(pick(&mut app, Leveling::Track), [Effect::SaveLeveling(Leveling::Track)]);
        assert_eq!(
            pick(&mut app, Leveling::Off),
            [scan(false), Effect::SaveLeveling(Leveling::Off)]
        );
    }

    #[test]
    fn turned_off_and_on_again_settings_still_says_how_far_the_scan_is() {
        let mut app = app();
        pick(&mut app, Leveling::Track);
        let scan = Scan { total: 4, scanned: 4, failed: 1, activity: Activity::Done };
        update_app(&mut app, AppMessage::LibraryEvent(LibraryEvent::Scan(scan)));
        let said = Some("3 songs without loudness tags scanned, 1 could not be read.".to_owned());
        assert_eq!(app.playback.leveling.said(), said);
        pick(&mut app, Leveling::Off);
        assert_eq!(app.playback.leveling.said(), None);
        // The library says it only once: it may not have seen it was off.
        pick(&mut app, Leveling::Album);
        assert_eq!(app.playback.leveling.said(), said);
    }

    #[test]
    fn a_track_is_loaded_and_queued_at_its_level_and_left_alone_while_that_is_off() {
        let mut app = app();
        let off = play(&mut app, 2);
        assert!(matches!(levels(&off)[..], [("load", _, 0), ("queue", _, 0)]), "{off:?}");
        assert_eq!(asked_first(&off), Vec::<&[i64]>::new());

        pick(&mut app, Leveling::Track);
        measured(&mut app, true, vec![(3, gain(4.0))]);
        let on = play(&mut app, 2);
        assert!(matches!(levels(&on)[..], [("load", _, -750), ("queue", _, 400)]), "{on:?}");
        // The two are measured before the rest of the library, once.
        assert_eq!(asked_first(&on), Vec::<&[i64]>::new());
        let next = play(&mut app, 3);
        assert_eq!(asked_first(&next), [&[3, 4][..]]);
    }

    #[test]
    fn a_choice_is_heard_at_once_in_the_track_that_plays_and_the_one_behind_it() {
        let mut app = app();
        let playing = play(&mut app, 2);
        let [("load", loaded, 0), ("queue", queued, 0)] = levels(&playing)[..] else {
            panic!("a track plays: {playing:?}");
        };
        // By what is known here: the tags.
        let effects = pick(&mut app, Leveling::Track);
        assert_eq!(levels(&effects), [("level", loaded, -750)]);
        assert_eq!(asked_first(&effects), [&[2, 3][..]]);
        // And by what the library answers it knows.
        let effects = measured(&mut app, true, vec![(3, gain(4.0))]);
        assert_eq!(levels(&effects), [("level", queued, 400)]);
        // Told once.
        assert_eq!(levels(&measured(&mut app, false, vec![(3, gain(4.0))])), []);

        assert_eq!(levels(&pick(&mut app, Leveling::Album)), [("level", loaded, -600)]);
        let off = pick(&mut app, Leveling::Off);
        assert_eq!(levels(&off), [("level", loaded, 0), ("level", queued, 0)]);

        // A seek gives the track another ticket, by which it goes then.
        let sought = update_app(&mut app, AppMessage::PositionChanged(60_000));
        let Some(Effect::Player(Command::Seek { ticket, .. })) = sought.first() else {
            panic!("a loaded track seeks: {sought:?}");
        };
        assert_eq!(levels(&pick(&mut app, Leveling::Track)), [("level", *ticket, -750)]);
    }

    #[test]
    fn a_track_measured_while_it_plays_keeps_its_level_to_its_end() {
        let mut app = app();
        pick(&mut app, Leveling::Track);
        measured(&mut app, true, Vec::new());
        let playing = play(&mut app, 3);
        let [("load", loaded, 0), ("queue", queued, 0)] = levels(&playing)[..] else {
            panic!("neither is measured: {playing:?}");
        };
        // The one behind it has not begun.
        let effects = measured(&mut app, false, vec![(3, gain(4.0)), (4, gain(-3.0))]);
        assert_eq!(levels(&effects), [("level", queued, -300)]);
        // Nor does a pause change what plays on after it.
        let effects = update_app(&mut app, AppMessage::PlayPausePressed);
        assert_eq!(levels(&effects), []);
        let effects = update_app(&mut app, AppMessage::PlayPausePressed);
        assert_eq!(levels(&effects), []);

        // In its last seconds the one behind it is ready to follow without
        // a gap, and is left as it is too.
        let position = Duration::from_millis(178_000);
        reported(&mut app, Event::Position { ticket: loaded, position });
        assert_eq!(levels(&measured(&mut app, false, vec![(4, gain(-5.0))])), []);
        // It takes over, and keeps to its level in turn.
        let duration = Some(Duration::from_secs(180));
        let effects = reported(&mut app, Event::Started { ticket: queued, duration });
        assert!(!levels(&effects).iter().any(|(what, ..)| *what == "level"), "{effects:?}");
        assert_eq!(levels(&measured(&mut app, false, vec![(4, gain(-6.0))])), []);
        // Played again, it is at what is known by then.
        assert!(matches!(levels(&play(&mut app, 4))[..], [("load", _, -600), ..]));
    }

    #[test]
    fn the_track_of_the_last_run_waits_for_what_is_known_of_it() {
        let mut app = Model::default();
        app.playback.leveling.restore(Leveling::Track);
        app.queue.replace(vec![1, 3], 0);
        app.resume_at = Some(42_000);
        let tracks = [1, 3].map(|id| test_track(id, format!("/music/{id}.flac").into(), None));
        let loaded = LibraryEvent::Loaded(tracks.into());
        let effects = update_app(&mut app, AppMessage::LibraryEvent(loaded));
        let [("cue", ticket, 0), ("queue", _, 0)] = levels(&effects)[..] else {
            panic!("it is cued: {effects:?}");
        };
        assert_eq!(app.playback.transport(), playback::Transport::Paused);
        // It has not begun: what the library knows of it is in time.
        let effects = measured(&mut app, true, vec![(1, gain(4.0))]);
        assert_eq!(levels(&effects), [("level", ticket, 400)]);
        update_app(&mut app, AppMessage::PlayPausePressed);
        assert_eq!(levels(&measured(&mut app, false, vec![(1, gain(2.0))])), []);
    }

    #[test]
    fn a_host_has_what_plays_measured_whatever_it_chose_and_the_gains_to_tell() {
        let mut app = app();
        play(&mut app, 3);
        assert_eq!(
            measure_first(&mut app),
            Some(Effect::Library(LibraryCommand::MeasureFirst(vec![3, 4])))
        );
        // Asked once for the same two.
        assert_eq!(measure_first(&mut app), None);
        let effects = measured(&mut app, false, vec![(3, gain(4.0))]);
        // The host itself hears nothing of it.
        assert_eq!(levels(&effects), []);
        let gains = app.playback.leveling.gains(app.current_track().unwrap());
        assert_eq!(gains.level(Leveling::Track), 400);
        assert_eq!(gains.level(Leveling::Album), 400);
        // Tags are told as well: a guest has no file to read them of yet.
        play(&mut app, 2);
        let gains = app.playback.leveling.gains(app.current_track().unwrap());
        assert_eq!(gains.level(Leveling::Album), -600);
    }

    #[test]
    fn settings_says_what_the_scan_does_what_it_waits_for_and_what_came_of_it() {
        let mut state = State::default();
        let at = |scanned, failed, activity| Scan { total: 2_041, scanned, failed, activity };
        state.scanned(at(312, 0, Activity::Working));
        assert_eq!((state.said(), state.share()), (None, None));

        state = State::default();
        state.restore(Leveling::Track);
        let mut told = |scan: Option<Scan>| {
            state.scan = scan;
            (state.said().unwrap(), state.share().is_some(), state.waits())
        };
        let said = |said: &str, some_left, waits| (said.to_owned(), some_left, waits);
        assert_eq!(
            told(None),
            said("Songs without loudness tags are scanned in the background.", false, false)
        );
        assert_eq!(
            told(Some(at(312, 1, Activity::Working))),
            said(
                "Scanning 312 of 2,041 songs without loudness tags in the background.",
                true,
                false
            )
        );
        assert_eq!(
            told(Some(at(312, 1, Activity::Paused))),
            said(
                "Scanned 312 of 2,041 songs. The scan waits: analysis of your music is paused in \
                 Mixes.",
                true,
                false
            )
        );
        assert_eq!(
            told(Some(at(312, 1, Activity::Waiting))),
            said("Scanned 312 of 2,041 songs. The scan waits for the charger.", true, true)
        );
        for activity in [Activity::Done, Activity::Paused, Activity::Waiting] {
            assert_eq!(
                told(Some(at(2_041, 0, activity))),
                said("2,041 songs without loudness tags scanned.", false, false)
            );
        }
        assert_eq!(
            told(Some(at(2_041, 2_040, Activity::Done))),
            said("1 song without loudness tags scanned, 2,040 could not be read.", false, false)
        );
        assert_eq!(
            told(Some(Scan { activity: Activity::Done, ..Scan::default() })),
            said("No songs without loudness tags to scan.", false, false)
        );
    }
}
