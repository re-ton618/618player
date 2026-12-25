//! Crossfade (Settings > Playback): songs come in over the end of the one
//! before them, for as many seconds as the user chose; none, until they
//! do.
//!
//! The player is told of each queued song how long it comes in over the
//! one that plays ([`over_end`]), and does the rest. Not the songs of an
//! album one after the other, in its order or shuffled: those run on
//! without a gap, as they were made to. Nor a song over itself. And in a
//! room, whether as its host or as a guest, there is none, as everyone in
//! it is to hear the same: the choice stays, and holds again once the user
//! leaves.
//!
//! The choice is kept beside the workspace as a few lines of text.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{Effect, Model, room};
use crate::library::Track;

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-crossfade-v1";
/// The most seconds songs come in over each other.
pub(super) const MAX_SECONDS: u8 = 12;

pub(super) fn choose(model: &mut Model, seconds: u8) -> Vec<Effect> {
    let seconds = seconds.min(MAX_SECONDS);
    if model.crossfade == seconds {
        return Vec::new();
    }
    model.crossfade = seconds;
    vec![Effect::SaveCrossfade(seconds)]
}

/// Whether a room keeps songs from coming in over each other, and with
/// that the choice from doing anything.
pub(super) fn off_in_a_room(model: &Model) -> bool {
    model.room.stage() != room::Stage::Outside
}

/// What Settings shows of the choice.
pub(super) fn said(model: &Model) -> String {
    match model.crossfade {
        _ if off_in_a_room(model) => "Off in a room".to_owned(),
        0 => "Off".to_owned(),
        seconds => format!("{seconds} s"),
    }
}

/// How long `next` is to come in over the end of the track that plays.
pub(super) fn over_end(model: &Model, next: &Track) -> Duration {
    let overlaps = model.crossfade > 0
        && !off_in_a_room(model)
        && model.current_track().is_some_and(|current| {
            let album = current.album_identity();
            current.id != next.id
                && (album.is_empty() || album != next.album_identity())
                && current.duration_ms.is_some()
                && next.duration_ms.is_some()
        });
    if overlaps {
        Duration::from_secs(model.crossfade.into())
    } else {
        Duration::ZERO
    }
}

/// The seconds the user chose last, or none.
pub(super) fn saved() -> u8 {
    match load_from(&choice_path()) {
        Ok(seconds) => seconds.unwrap_or_default(),
        Err(error) => {
            crate::platform::report_error(&format!("Crossfade restore failed: {error}"));
            0
        }
    }
}

/// Keeps `seconds` for the next launch.
pub(super) fn save(seconds: u8) {
    if let Err(error) = save_to(&choice_path(), seconds) {
        crate::platform::report_error(&format!("Crossfade save failed: {error}"));
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/crossfade-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<u8>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<u8> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown crossfade header".into());
    }
    let seconds = lines
        .find_map(|line| line.strip_prefix("seconds="))
        .ok_or("missing seconds line")?
        .parse::<u8>()?;
    Ok(seconds.min(MAX_SECONDS))
}

fn save_to(path: &Path, seconds: u8) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{HEADER}\nseconds={seconds}\n"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::super::{Message, update};
    use super::*;
    use crate::audio::{Command, Event};
    use crate::library::{LibraryEvent, test_track};

    /// Two songs of one album, one of another and two of none, each three
    /// minutes long, with a crossfade of six seconds.
    fn app() -> Model {
        let mut app = Model::default();
        let albums = [Some("One"), Some("One"), Some("Two"), None, None];
        let tracks = (1..).zip(albums).map(|(id, album)| {
            let mut track = test_track(id, format!("/music/{id}.flac").into(), album);
            track.duration_ms = Some(180_000);
            track
        });
        let loaded = LibraryEvent::Loaded(tracks.collect());
        let _ = update(&mut app, Message::LibraryEvent(loaded));
        let effects = update(&mut app, Message::CrossfadeChosen(6));
        assert_eq!(effects, [Effect::SaveCrossfade(6)]);
        app
    }

    /// What the player was told to queue: the file, and the seconds.
    fn queued(effects: &[Effect]) -> Option<(String, u64)> {
        effects.iter().rev().find_map(|effect| match effect {
            Effect::Player(Command::Queue { path, fade, .. }) => {
                Some((path.file_stem()?.to_str()?.to_owned(), fade.as_secs()))
            }
            _ => None,
        })
    }

    /// `first` plays with `next` behind it: how long that comes in over it.
    fn fades(app: &mut Model, first: i64, next: i64) -> u64 {
        app.queue.replace(vec![first, next], 0);
        let _ = app.playback.stop();
        let effects = update(app, Message::PlayPausePressed);
        let (file, seconds) = queued(&effects).expect("the next song is queued");
        assert_eq!(file, next.to_string());
        seconds
    }

    #[test]
    fn songs_come_in_over_each_other_but_not_within_an_album() {
        let mut app = app();
        assert_eq!(fades(&mut app, 1, 3), 6);
        assert_eq!(fades(&mut app, 3, 4), 6);
        // Of no album, neither is of the other's.
        assert_eq!(fades(&mut app, 4, 5), 6);
        assert_eq!(fades(&mut app, 1, 2), 0);
        // Nor out of the album's order.
        assert_eq!(fades(&mut app, 2, 1), 0);
        // The same song twice in a row.
        assert_eq!(fades(&mut app, 4, 4), 0);

        app.tracks[2].duration_ms = None;
        assert_eq!(fades(&mut app, 1, 3), 0);
        assert_eq!(fades(&mut app, 3, 4), 0);
        app.crossfade = 0;
        assert_eq!(fades(&mut app, 4, 5), 0);
    }

    #[test]
    fn a_choice_made_while_a_song_plays_holds_for_its_end() {
        let mut app = app();
        assert_eq!(fades(&mut app, 1, 3), 6);
        let effects = update(&mut app, Message::CrossfadeChosen(12));
        assert_eq!(queued(&effects), Some(("3".to_owned(), 12)));
        // No further than there is a choice.
        assert!(update(&mut app, Message::CrossfadeChosen(200)).is_empty());
        let effects = update(&mut app, Message::CrossfadeChosen(0));
        assert_eq!(queued(&effects), Some(("3".to_owned(), 0)));
        assert_eq!(said(&app), "Off");
    }

    #[test]
    fn there_is_none_in_a_room_and_the_choice_is_back_after_it() {
        let mut app = app();
        assert_eq!(fades(&mut app, 1, 3), 6);
        assert_eq!(said(&app), "6 s");
        assert!(!off_in_a_room(&app));
        // From when it is being opened.
        let effects = update(&mut app, Message::Room(room::Message::CreatePressed));
        assert_ne!(app.room.stage(), room::Stage::Outside);
        assert_eq!(queued(&effects), Some(("3".to_owned(), 0)));
        assert_eq!(said(&app), "Off in a room");
        assert_eq!(app.crossfade, 6);
        // Its buttons do nothing there, whatever was chosen.
        assert!(off_in_a_room(&app));
        app.crossfade = 0;
        assert_eq!(said(&app), "Off in a room");
        app.crossfade = 6;

        let effects = update(&mut app, Message::Room(room::Message::LeavePressed));
        assert_eq!(app.room.stage(), room::Stage::Outside);
        assert_eq!(queued(&effects), Some(("3".to_owned(), 6)));
        assert_eq!(said(&app), "6 s");
    }

    #[test]
    fn a_song_that_ends_under_the_next_was_heard_to_its_end() {
        let mut app = app();
        app.crossfade = 12;
        assert_eq!(fades(&mut app, 1, 3), 12);
        app.playback.set_listen_percent(100);
        let ticket = app.playback.held_tickets().0;
        // In reports as far apart as they may be, to where the next begins.
        for seconds in (4..=168).step_by(4) {
            let position = Duration::from_secs(seconds);
            let _ = app.playback.report(Event::Position { ticket, position });
        }
        let ticket = app.playback.held_tickets().1.expect("a song is queued");
        let duration = Some(Duration::from_secs(180));
        let _ = app.playback.report(Event::Started { ticket, duration });
        let heard = app.playback.take_heard();
        let last = heard.last().expect("it was heard");
        assert_eq!((last.track_id, last.heard_ms, last.counted), (1, 180_000, true));
    }

    #[test]
    fn a_song_about_to_come_in_keeps_the_level_the_player_has_it_ready_at() {
        use crate::library::{Leveling, ReplayGain};
        for (seconds, told) in [(160, true), (166, false)] {
            let mut app = app();
            app.crossfade = 12;
            app.playback.leveling.restore(Leveling::Track);
            assert_eq!(fades(&mut app, 1, 3), 12);
            let ticket = app.playback.held_tickets().0;
            let position = Duration::from_secs(seconds);
            let _ = update(&mut app, Message::Player(Event::Position { ticket, position }));
            let gain = ReplayGain { track_gain_db: Some(-4.0), ..ReplayGain::default() };
            app.playback.leveling.take(false, vec![(3, gain)]);
            let effects = update(&mut app, Message::SearchChanged("a".to_owned()));
            let leveled = effects
                .iter()
                .any(|effect| matches!(effect, Effect::Player(Command::Level { .. })));
            assert_eq!(leveled, told, "{seconds} s in");
        }
    }

    #[test]
    fn the_choice_round_trips_and_is_kept_to_what_there_is() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/crossfade.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        for seconds in [0, 1, MAX_SECONDS] {
            save_to(&path, seconds).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(seconds));
        }
        assert_eq!(parse(&format!("{HEADER}\nlater=1\nseconds=99\n")).unwrap(), MAX_SECONDS);
        assert!(parse("618player-crossfade-v9\nseconds=3\n").is_err());
        assert!(parse(&format!("{HEADER}\nseconds=lots\n")).is_err());
    }
}
