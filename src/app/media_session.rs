//! The system's media controls (Android's notification, lock screen and
//! headset buttons; Windows' flyout, lock screen and media keys; Linux's
//! MPRIS player, [`crate::platform::media`]): they show what the model
//! says plays, and what the user asks of them comes back as the messages
//! the app's own buttons send. A phone tells the same way what becomes of
//! the sound from outside the app ([`super::interruption`]).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use nsh_core::prelude::*;
use tokio::sync::mpsc::unbounded_channel;

use super::playback::Transport;
use super::{Message, Model, Store, interruption};
use crate::audio::{self, Hush};
use crate::platform::media::{self, NowPlaying, Remote};
use crate::status::Credits;

/// How far the position may be from where the system reckons it is (it
/// moves it on by itself while playing) before it is told again: a seek,
/// or a stall.
const DRIFT_MS: u64 = 1_500;

/// Shows what plays in the system's controls, and has them drive `store`.
/// `player` is the engine's ([`audio::Player::sender`]).
pub(super) fn bind(store: Store, player: std::sync::mpsc::Sender<audio::Command>) {
    let (remotes, mut asked) = unbounded_channel();
    media::listen(move |remote| {
        if let Some(command) = at_once(remote) {
            player.send(command).ok();
        }
        remotes.send(remote).ok();
    });
    spawn(async move {
        while let Some(remote) = asked.recv().await {
            if let Some(message) = message(remote) {
                store.dispatch(message);
            }
            if remote == Remote::Stop {
                // Where it stopped goes into the session, as a closing window's.
                store.closing();
            }
        }
    });

    let shown = store.select(shown);
    let position = store.select(|model| {
        if model.room.tuned() {
            model.room.position_ms()
        } else {
            model.playback.position_ms()
        }
    });
    // What the system was told last, where it was then, and when.
    let told: Rc<RefCell<Option<(NowPlaying, u64, Instant)>>> = Rc::default();
    effect(move || {
        let position = position.get();
        shown.with(|shown| {
            let mut told = told.borrow_mut();
            let Some(shown) = shown else {
                if told.take().is_some() {
                    media::show(None);
                }
                return;
            };
            let stale = told.as_ref().is_none_or(|(last, at, when)| {
                let reckoned = if last.playing {
                    at.saturating_add(u64::try_from(when.elapsed().as_millis()).unwrap_or(u64::MAX))
                } else {
                    *at
                };
                last != shown || reckoned.abs_diff(position) > DRIFT_MS
            });
            if stale {
                media::show(Some(&NowPlaying {
                    position_ms: position,
                    ..shown.clone()
                }));
                *told = Some((shown.clone(), position, Instant::now()));
            }
        });
    });
}

/// What the system shows of the model: the loaded track, its position
/// left at zero (it changes too often to compare).
pub(super) fn shown(model: &Model) -> Option<NowPlaying> {
    if model.leaving.is_away() {
        return None;
    }
    let named =
        |name: Option<&str>| name.filter(|name| !name.trim().is_empty()).map(str::to_owned);
    // A guest that listens to its room: the room's track, by what is
    // known of it here. Its file is another player's, and not handed on.
    if model.room.tuned() {
        // Nothing plays there, and it goes on by itself once something does: a
        // phone hears of headphones that go until then only while it holds on.
        if model.room.silent() {
            return cfg!(any(target_os = "android", test)).then(|| NowPlaying {
                title: super::room::NOTHING_PLAYS.to_owned(),
                album: None,
                artist: None,
                path: std::path::PathBuf::new(),
                modified_ns: 0,
                duration_ms: None,
                position_ms: 0,
                playing: false,
                waiting: model.interruption.waiting() || model.room.listening(),
                credits: None,
            });
        }
        let song = model.room.playing()?;
        // Paused by its host the room is silent, and plays on by itself: a
        // phone keeps its hold on the sound until then, and says why.
        let paused = !model.room.host_plays();
        let why = model.room.note().filter(|_| paused && cfg!(target_os = "android"));
        return Some(NowPlaying {
            title: song.title.clone(),
            album: named(Some(&song.album)).filter(|_| why.is_none()),
            artist: why.or_else(|| named(Some(&song.artist))),
            path: std::path::PathBuf::new(),
            modified_ns: 0,
            duration_ms: model.room.duration_ms(),
            position_ms: 0,
            playing: model.room.listening() && !paused,
            waiting: model.interruption.waiting() || (model.room.listening() && paused),
            // A room tells none of its songs.
            credits: model.status.vrchat.shown.then(Box::default),
        });
    }
    let transport = model.playback.transport();
    if transport == Transport::Stopped {
        return None;
    }
    let track = model.current_track()?;
    Some(NowPlaying {
        title: track.title.clone(),
        artist: named(track.artist.as_deref()).or_else(|| named(track.album_artist.as_deref())),
        album: named(track.album.as_deref()),
        path: track.path.clone(),
        modified_ns: track.modified_ns,
        duration_ms: model.playback.duration_ms(),
        position_ms: 0,
        playing: transport == Transport::Playing,
        waiting: model.interruption.waiting(),
        credits: model.status.vrchat.shown.then(|| {
            Box::new(Credits {
                album_artist: named(track.shown_album_artist()),
                genre: named(track.genre.as_deref()),
                track_number: track.track_number,
            })
        }),
    })
}

/// What goes straight to the engine, before the store hears of it: the
/// store may have gone with the UI, and an output that breaks as the
/// headphones go must not be opened again on the speaker first. A pause is
/// one of them, as a Linux desktop asks for one when the output goes; the
/// store then pauses what is paused, and is right about it by itself.
pub(super) fn at_once(remote: Remote) -> Option<audio::Command> {
    match remote {
        Remote::Pause | Remote::Stop | Remote::Lost => Some(audio::Command::Pause),
        Remote::Interrupted => Some(audio::Command::Hush(Hush::Silent)),
        Remote::Lowered => Some(audio::Command::Hush(Hush::Lowered)),
        Remote::Restored => Some(audio::Command::Hush(Hush::Off)),
        Remote::Play
        | Remote::Toggle
        | Remote::Next
        | Remote::Previous
        | Remote::Seek(_) => None,
    }
}

/// The app's message for what the user asked or what became of the sound.
pub(super) fn message(remote: Remote) -> Option<Message> {
    let sound = |message| Some(Message::Interruption(message));
    match remote {
        Remote::Toggle => Some(Message::PlayPausePressed),
        Remote::Play => sound(interruption::Message::Play),
        // A pause during a call is one its end does not undo.
        Remote::Pause | Remote::Stop | Remote::Lost => sound(interruption::Message::StayPaused),
        Remote::Interrupted => sound(interruption::Message::Interrupted),
        Remote::Restored => sound(interruption::Message::Restored),
        // It plays on, and the engine alone knows.
        Remote::Lowered => None,
        Remote::Next => Some(Message::NextPressed),
        Remote::Previous => Some(Message::PreviousPressed),
        Remote::Seek(position_ms) => Some(Message::PositionChanged(position_ms)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_goes_straight_to_the_engine_and_a_play_waits_for_the_store() {
        for remote in [Remote::Pause, Remote::Stop, Remote::Lost] {
            assert_eq!(at_once(remote), Some(audio::Command::Pause));
            // The store hears of it all the same.
            assert!(message(remote).is_some());
        }
        for remote in [Remote::Play, Remote::Toggle, Remote::Next] {
            assert_eq!(at_once(remote), None);
        }
    }

    #[test]
    fn a_songs_credits_are_gathered_only_while_vrchat_shows_it() {
        let mut app = Model::default();
        let mut song = crate::library::test_track(1, "/music/1.flac".into(), Some("Blue"));
        song.album_artist = Some("Ann".to_owned());
        song.genre = Some(" ".to_owned());
        song.track_number = Some(4);
        let _ = app.set_tracks(vec![song]);
        app.sync_listings();
        let _ = super::super::update(&mut app, Message::TrackPressed(super::super::Listing::Library, 1));
        assert_eq!(shown(&app).unwrap().credits, None);

        app.status.vrchat.shown = true;
        let credits = Credits {
            album_artist: Some("Ann".to_owned()),
            genre: None,
            track_number: Some(4),
        };
        assert_eq!(shown(&app).unwrap().credits, Some(Box::new(credits)));
    }

    #[test]
    fn a_guest_whose_host_paused_is_shown_silent_and_holds_on_to_the_sound() {
        use super::super::{room, update};
        use crate::platform::room::{Entered, Event, Heard, Member, Programme, Song, Timing, test_invite};

        let mut app = Model::default();
        let tell = |app: &mut Model, heard| {
            let _ = update(app, Message::Room(room::Message::Linked(Event { session: 1, heard })));
        };
        let timed = |playing| {
            Heard::Timed(Some(Timing {
                track: 1,
                timeline: audio::Timeline {
                    position: std::time::Duration::from_secs(9),
                    at: Instant::now(),
                    playing,
                },
            }))
        };
        let song = Song {
            title: "One".to_owned(),
            artist: "Someone".to_owned(),
            album: "Songs".to_owned(),
            year: None,
        };
        let _ = update(&mut app, Message::Room(room::Message::JoinPressed(test_invite().to_string())));
        tell(&mut app, Heard::Joined(Ok(Entered::test("Sam"))));
        tell(&mut app, Heard::Told(Programme { playing: Some(song), ..Programme::default() }));
        let state = |app: &Model| {
            let shown = shown(app).unwrap();
            (shown.playing, shown.waiting)
        };
        tell(&mut app, timed(true));
        assert_eq!(state(&app), (true, false));
        tell(&mut app, timed(false));
        assert_eq!(state(&app), (false, true));
        // Paused here as well, the sound is let go of.
        let _ = update(&mut app, Message::PlayPausePressed);
        assert_eq!(state(&app), (false, false));
        let _ = update(&mut app, Message::PlayPausePressed);
        tell(&mut app, timed(true));
        assert_eq!(state(&app), (true, false));
        // So it does while nothing plays there, which may begin any moment.
        let people = vec![Member { id: Some(1), name: "Me".to_owned() }];
        tell(&mut app, Heard::Told(Programme { people, ..Programme::default() }));
        tell(&mut app, Heard::Timed(None));
        assert_eq!(shown(&app).unwrap().title, "Nothing is playing.");
        assert_eq!(state(&app), (false, true));
        let _ = update(&mut app, message(Remote::Lost).unwrap());
        assert_eq!((app.room.listening(), state(&app)), (false, (false, false)));
    }
}
