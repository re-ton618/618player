//! What becomes of playback when the sound is taken from outside the app: a
//! phone's headphones that go, a call, another app that plays
//! ([`super::media_session`] hears of them).
//!
//! Gone for good, playback pauses and stays paused until the user plays
//! it, and a room this player hosts pauses with it. Taken for a while, the
//! sound comes back by itself, but only if the interruption is what paused
//! it. A host with guests is not paused for a while at all: its engine is
//! silent ([`crate::audio::Hush`]), and what it plays goes on for them. With
//! nobody else in its room, it is paused as anyone is.
//!
//! What waits for an interruption to end has a pause button in the app, not
//! a play button: it will play, and pressing it is how the user says that
//! it is not to.

use super::playback::Transport;
use super::room;
use super::{Effect, Model};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Message {
    /// What sounds is to pause, and nothing but the user starts it again:
    /// the headphones went, another app took the sound for good, or the
    /// system's controls asked for a pause.
    StayPaused,
    /// The system's controls asked to play, now rather than once the
    /// interruption is over.
    Play,
    /// A call or another app has the sound for a while.
    Interrupted,
    /// The sound is the app's again.
    Restored,
}

/// What an interruption paused, to be played on after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// The user's own track.
    Own,
    /// The room this player, a guest, listens to.
    Room,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct State {
    /// The sound is another's for a while.
    away: bool,
    held: Option<Held>,
    /// Sound was last ended by something other than the app's own button, and
    /// none was started since.
    quiet: bool,
}

impl State {
    /// Whether playback is paused only until an interruption is over.
    pub(super) const fn waiting(&self) -> bool {
        self.held.is_some()
    }

    /// Whether the app may begin to sound without another word of its user:
    /// not after their headphones went, a sleep timer ran out or the system's
    /// controls paused it, nor while a call has the sound.
    pub(super) const fn lets_sound(&self) -> bool {
        !self.quiet && !self.away && self.held.is_none()
    }

    /// The pause button was pressed: what waits, if anything does, waits
    /// no more, and stays paused. False when nothing did.
    pub(super) fn let_go(&mut self) -> bool {
        self.held.take().is_some()
    }
}

/// Whether the bar's button pauses: what sounds, or what would again once
/// the interruption is over.
pub(super) fn pausable(model: &Model) -> bool {
    (room::sounding(model) && !model.room.silent()) || model.interruption.waiting()
}

/// The update of the interruption's part of the model.
pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::StayPaused => {
            model.interruption.held = None;
            model.interruption.quiet = true;
            pause(model)
        }
        Message::Play => {
            model.interruption.held = None;
            if room::sounding(model) {
                Vec::new()
            } else {
                model.handle(super::Message::PlayPausePressed)
            }
        }
        Message::Interrupted => {
            model.interruption.away = true;
            if has_guests(model) {
                Vec::new()
            } else {
                hold(model)
            }
        }
        Message::Restored => {
            model.interruption.away = false;
            match model.interruption.held.take() {
                Some(_) => model.handle(super::Message::PlayPausePressed),
                None => Vec::new(),
            }
        }
    }
}

/// Whether this player hosts a room that somebody else is in: only asking
/// to be let in is not yet hearing it.
pub(super) fn has_guests(model: &Model) -> bool {
    !model.room.guests().is_empty()
}

/// After any message: what an interruption paused is played on after it
/// only while it is as it was left, not when the user played it, or
/// something else, since, and not when the room it was is over. And a host
/// whose last guest is gone (it `had_guests` before the message), or whose
/// room is, does not play on in silence for nobody.
pub(super) fn settle(model: &mut Model, had_guests: bool) -> Vec<Effect> {
    let as_left = match model.interruption.held {
        None => true,
        Some(Held::Own) => {
            !model.room.tuned() && model.playback.transport() == Transport::Paused
        }
        Some(Held::Room) => model.room.tuned() && !model.room.listening(),
    };
    if !as_left {
        model.interruption.held = None;
    }
    model.interruption.quiet &= !room::sounding(model);
    if model.interruption.away && had_guests && !has_guests(model) {
        return hold(model);
    }
    Vec::new()
}

/// Pauses what sounds until the interruption is over.
fn hold(model: &mut Model) -> Vec<Effect> {
    if !room::sounding(model) {
        return Vec::new();
    }
    let held = if model.room.tuned() {
        Held::Room
    } else {
        Held::Own
    };
    // Held once it is paused: the pause button lets go of what is held.
    let effects = pause(model);
    model.interruption.held = Some(held);
    effects
}

/// The bar's own pause, and only of what sounds: pressed on a silent
/// player it would start it. A room that is listened to is paused also while
/// nothing plays there, which takes no press: something may, any moment.
fn pause(model: &mut Model) -> Vec<Effect> {
    if let Some(effects) = model.room.listening().then(|| model.room.toggle()).flatten() {
        return effects;
    }
    if room::sounding(model) {
        model.handle(super::Message::PlayPausePressed)
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::super::{Listing, Message as App, update as update_app};
    use super::*;
    use crate::audio::{Command, Timeline};
    use crate::platform::room::{Entered, Event, Heard, Timing, test_invite};

    /// A player whose first track plays.
    fn playing() -> Model {
        let track = |id: i64| {
            let path = std::path::PathBuf::from(format!("/music/album/{id}.flac"));
            crate::library::test_track(id, path, Some("album"))
        };
        let mut app = Model::default();
        let _ = app.set_tracks((1..=3).map(track).collect());
        let _ = update_app(&mut app, App::TrackPressed(Listing::Library, 1));
        assert!(room::sounding(&app));
        app
    }

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        update_app(app, App::Interruption(message))
    }

    fn linked(heard: Heard) -> App {
        App::Room(room::Message::Linked(Event { session: 1, heard }))
    }

    /// Whether `effects` ask the player for `command`.
    fn asks(effects: &[Effect], command: Command) -> bool {
        effects.contains(&Effect::Player(command))
    }

    /// The first guest of a room this player hosts, who is let in.
    fn let_in(app: &mut Model) -> Vec<Effect> {
        let asked = Heard::Asked {
            peer: 1,
            name: "Ada".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: crate::platform::room::friends::Standing::default(),
        };
        let _ = update_app(app, linked(asked));
        assert!(!has_guests(app));
        crate::app::settle_rows(app);
        let effects = update_app(app, App::Room(room::Message::AcceptPressed(1)));
        assert!(has_guests(app));
        effects
    }

    /// A player whose first track plays in a room of its own, for a guest.
    fn playing_for_a_guest() -> Model {
        let mut app = playing();
        app.room = room::tests::hosting();
        let _ = let_in(&mut app);
        app
    }

    /// The numbers the room's guests were told of what plays.
    fn play_numbers(effects: &[Effect]) -> Vec<Option<u64>> {
        let told = effects.iter().filter_map(|effect| match effect {
            Effect::Room(crate::platform::room::Command::Tell(told)) => Some(told.play),
            _ => None,
        });
        told.collect()
    }

    /// A guest let into a room whose host plays, which it listens to.
    fn listening() -> Model {
        let mut app = playing();
        let _ = update_app(&mut app, App::PlayPausePressed);
        let pasted = room::Message::JoinPressed(test_invite().to_string());
        let _ = update_app(&mut app, App::Room(pasted));
        let _ = update_app(&mut app, linked(Heard::Joined(Ok(Entered::test("Studio")))));
        let timing = Timing {
            track: 1,
            timeline: Timeline {
                position: Duration::from_secs(30),
                at: Instant::now(),
                playing: true,
            },
        };
        let _ = update_app(&mut app, linked(Heard::Timed(Some(timing))));
        assert!(app.room.tuned() && app.room.listening());
        app
    }

    #[test]
    fn an_interruption_pauses_what_plays_and_its_end_plays_it_on() {
        let mut app = playing();

        let effects = send(&mut app, Message::Interrupted);
        assert!(asks(&effects, Command::Pause), "{effects:?}");
        assert!(!room::sounding(&app));
        assert!(app.interruption.waiting());
        // Told twice (played during the call, and told again): still held.
        assert!(!asks(&send(&mut app, Message::Interrupted), Command::Play));
        assert!(app.interruption.waiting());

        let effects = send(&mut app, Message::Restored);
        assert!(asks(&effects, Command::Play), "{effects:?}");
        assert!(room::sounding(&app));
        assert!(!app.interruption.waiting());
        // Its end told again does not pause it.
        let _ = send(&mut app, Message::Restored);
        assert!(room::sounding(&app));
    }

    #[test]
    fn the_end_of_an_interruption_starts_nothing_that_it_did_not_pause() {
        // Paused by the user before the call.
        let mut app = playing();
        let _ = update_app(&mut app, App::PlayPausePressed);
        let _ = send(&mut app, Message::Interrupted);
        assert!(!app.interruption.waiting());
        let _ = send(&mut app, Message::Restored);
        assert!(!room::sounding(&app));

        // Nothing was ever played.
        let mut app = Model::default();
        let _ = send(&mut app, Message::Interrupted);
        assert!(send(&mut app, Message::Restored).is_empty());
        assert_eq!(app.playback.transport(), Transport::Stopped);
    }

    #[test]
    fn a_pause_asked_for_during_the_interruption_is_not_undone_by_its_end() {
        // The app's own button, which pauses while it waits.
        let mut app = playing();
        let _ = send(&mut app, Message::Interrupted);
        assert!(pausable(&app));
        assert!(!asks(&update_app(&mut app, App::PlayPausePressed), Command::Play));
        assert!(!pausable(&app) && !app.interruption.waiting());
        let _ = send(&mut app, Message::Restored);
        assert!(!room::sounding(&app));

        // The headset's or the notification's pause, while it is paused.
        let mut app = playing();
        let _ = send(&mut app, Message::Interrupted);
        assert!(!asks(&send(&mut app, Message::StayPaused), Command::Play));
        assert!(!app.interruption.waiting());
        let _ = send(&mut app, Message::Restored);
        assert!(!room::sounding(&app));

        // Played during the call by the user, then paused.
        let mut app = playing();
        let _ = send(&mut app, Message::Interrupted);
        assert!(asks(&send(&mut app, Message::Play), Command::Play));
        assert!(room::sounding(&app) && !app.interruption.waiting());
        let _ = update_app(&mut app, App::PlayPausePressed);
        let _ = send(&mut app, Message::Restored);
        assert!(!room::sounding(&app));
    }

    #[test]
    fn sound_lost_for_good_pauses_and_stays_paused_also_during_an_interruption() {
        let mut app = playing();
        let effects = send(&mut app, Message::StayPaused);
        assert!(asks(&effects, Command::Pause), "{effects:?}");
        let _ = send(&mut app, Message::Restored);
        assert!(!room::sounding(&app));
        // Told again of a player that is silent, it starts nothing.
        let _ = send(&mut app, Message::StayPaused);
        assert!(!room::sounding(&app));

        // Headphones pulled out during a call: nothing plays on the speaker
        // as it ends.
        let mut app = playing();
        let _ = send(&mut app, Message::Interrupted);
        let _ = send(&mut app, Message::StayPaused);
        let _ = send(&mut app, Message::Restored);
        assert!(!room::sounding(&app));
    }

    #[test]
    fn a_hosts_room_plays_on_through_an_interruption_and_pauses_when_the_sound_is_lost() {
        let mut app = playing_for_a_guest();

        let effects = send(&mut app, Message::Interrupted);
        assert!(!asks(&effects, Command::Pause), "{effects:?}");
        assert!(room::sounding(&app));
        assert!(!asks(&send(&mut app, Message::Restored), Command::Pause));
        assert!(room::sounding(&app));

        // The host's own pause during the call is the room's, and stays.
        let _ = send(&mut app, Message::Interrupted);
        let _ = update_app(&mut app, App::PlayPausePressed);
        let _ = send(&mut app, Message::Restored);
        assert!(!room::sounding(&app));

        // Unplugged: the room pauses with its host.
        let _ = update_app(&mut app, App::PlayPausePressed);
        assert!(room::sounding(&app));
        assert!(asks(&send(&mut app, Message::StayPaused), Command::Pause));
        assert!(!room::sounding(&app));
    }

    #[test]
    fn a_room_closed_during_an_interruption_leaves_its_host_paused_until_the_end() {
        let mut app = playing_for_a_guest();
        let _ = send(&mut app, Message::Interrupted);

        let effects = update_app(&mut app, App::Room(room::Message::LeavePressed));
        assert!(!has_guests(&app));
        assert!(asks(&effects, Command::Pause), "{effects:?}");
        assert!(app.interruption.waiting());
        assert!(asks(&send(&mut app, Message::Restored), Command::Play));

        // Closed with nothing the matter, it plays on.
        let mut app = playing_for_a_guest();
        let _ = update_app(&mut app, App::Room(room::Message::LeavePressed));
        assert!(!has_guests(&app) && room::sounding(&app));
    }

    #[test]
    fn a_host_with_nobody_in_its_room_is_paused_by_an_interruption_and_played_on_after_it() {
        let mut app = playing();
        app.room = room::tests::hosting();
        let effects = send(&mut app, Message::Interrupted);
        assert!(asks(&effects, Command::Pause), "{effects:?}");
        assert!(app.interruption.waiting());
        assert!(asks(&send(&mut app, Message::Restored), Command::Play));
        assert!(room::sounding(&app));
    }

    #[test]
    fn the_last_guest_leaving_during_an_interruption_pauses_its_host_until_the_end() {
        let mut app = playing_for_a_guest();
        let _ = send(&mut app, Message::Interrupted);
        assert!(room::sounding(&app));

        let effects = update_app(&mut app, linked(Heard::Left(1)));
        assert!(asks(&effects, Command::Pause), "{effects:?}");
        assert!(app.interruption.waiting());
        assert!(asks(&send(&mut app, Message::Restored), Command::Play));

        // Leaving with nothing the matter, it pauses nobody.
        let mut app = playing_for_a_guest();
        let _ = update_app(&mut app, linked(Heard::Left(1)));
        assert!(room::sounding(&app));
    }

    #[test]
    fn a_guest_let_in_while_a_call_has_its_host_paused_starts_nothing() {
        let mut app = playing();
        app.room = room::tests::hosting();
        let _ = send(&mut app, Message::Interrupted);

        let effects = let_in(&mut app);
        assert!(!asks(&effects, Command::Play), "{effects:?}");
        assert!(!room::sounding(&app) && app.interruption.waiting());
        // Told again of the same call, it is paused still.
        let _ = send(&mut app, Message::Interrupted);
        assert!(!room::sounding(&app));
        // The call's end plays it on, for both.
        assert!(asks(&send(&mut app, Message::Restored), Command::Play));
    }

    #[test]
    fn an_interruption_is_the_same_play_of_the_song_to_a_rooms_guests() {
        // Silent for its guest, and paused with nobody there: neither is
        // the song playing another time.
        let mut app = playing_for_a_guest();
        for message in [Message::Interrupted, Message::Restored] {
            assert_eq!(play_numbers(&send(&mut app, message)), []);
        }

        let mut app = playing();
        app.room = room::tests::hosting();
        let before = play_numbers(&let_in(&mut app));
        assert!(matches!(before[..], [Some(_)]), "{before:?}");
        let _ = update_app(&mut app, linked(Heard::Left(1)));
        for message in [Message::Interrupted, Message::Restored] {
            assert_eq!(play_numbers(&send(&mut app, message)), []);
        }
        assert_eq!(play_numbers(&let_in(&mut app)), before);
    }

    #[test]
    fn a_guest_stops_listening_for_an_interruption_and_listens_again_after_it() {
        let mut app = listening();
        let _ = send(&mut app, Message::Interrupted);
        assert!(app.room.tuned() && !app.room.listening());
        assert!(app.interruption.waiting());
        let _ = send(&mut app, Message::Restored);
        assert!(app.room.listening());

        // The room ended meanwhile: the guest's own track, which it had
        // paused itself, is not what plays on.
        let _ = send(&mut app, Message::Interrupted);
        let _ = update_app(&mut app, linked(Heard::Ended("closed".to_owned())));
        assert!(!app.interruption.waiting());
        let _ = send(&mut app, Message::Restored);
        assert!(!room::sounding(&app));
    }
}
