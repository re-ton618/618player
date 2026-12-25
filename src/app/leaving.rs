//! The app's end while tags are being written. An album whose files have its
//! new tags in part is two, so a save or an undo that was asked for comes to
//! its end first, for [`PATIENCE`] at most. Meanwhile the app has no window
//! and is silent: nothing plays, and the system's media controls and Discord
//! show nothing of it. It runs as ever otherwise, so that it hears of what it
//! waits for, and a launch of the app that comes meanwhile, which the system
//! hands to this process as it runs once, has the window back.
//!
//! With no tags to write it ends as its window closes, at once.

use std::time::Duration;

use super::playback::Transport;
use super::{Effect, Model, musicbrainz, tag_saves};

/// Whether the app ends with its window: a Mac's stays in the Dock, and goes
/// on writing there.
const ENDS_WITH_ITS_WINDOW: bool = cfg!(any(target_os = "linux", target_os = "windows"));

/// How long it goes on for tags, at most: an album takes half a minute on a
/// slow drive, and twice that when a file of it fails. What is not written by
/// then is left; every file is whole at any time.
pub(super) const PATIENCE: Duration = Duration::from_secs(120);

#[derive(Debug, Clone)]
pub(crate) enum Message {
    /// The window closes, or the user quits the app.
    WindowClosed,
    /// The app was launched again.
    Launched,
    /// [`PATIENCE`] is over, for the closing of this turn.
    WaitedLong(u64),
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    /// It has no window, and ends once the tags are written.
    away: bool,
    /// How many times it was: which one a timer is of.
    turn: u64,
    /// Nothing is waited for any more.
    over: bool,
    /// It was told to end.
    ended: bool,
    /// A room was left as the window closed, whose link tells the others.
    left_room: bool,
}

impl State {
    pub(super) fn is_away(&self) -> bool {
        self.away
    }

    /// The room is waited for once the tags are.
    pub(super) fn leaves_room(&mut self) {
        self.left_room = true;
    }
}

/// Whether tags are waited for: those of a save or an undo that was asked
/// for and is not done.
pub(super) fn waits(model: &Model) -> bool {
    !model.leaving.over && (tag_saves::pending(model) || musicbrainz::saves(model))
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::WindowClosed => {
            if !ENDS_WITH_ITS_WINDOW || model.leaving.away || !waits(model) {
                return Vec::new();
            }
            model.leaving = State {
                away: true,
                turn: model.leaving.turn + 1,
                ..State::default()
            };
            vec![Effect::StayForTags(model.leaving.turn)]
        }
        Message::Launched => {
            let away = std::mem::take(&mut model.leaving.away);
            if away { vec![Effect::OpenAgain] } else { Vec::new() }
        }
        Message::WaitedLong(turn) => {
            model.leaving.over |= model.leaving.away && turn == model.leaving.turn;
            Vec::new()
        }
    }
}

/// While the app has no window nothing plays, whatever was asked for; and
/// once nothing is waited for it ends.
pub(super) fn settle(model: &mut Model) -> Vec<Effect> {
    if !model.leaving.away {
        return Vec::new();
    }
    let mut effects = Vec::new();
    if model.playback.transport() == Transport::Playing {
        effects.extend(model.playback.toggle().map(Effect::Player));
    }
    if !waits(model) && !std::mem::replace(&mut model.leaving.ended, true) {
        effects.push(Effect::SyncLibrary);
        if model.leaving.left_room {
            effects.push(Effect::AwaitRoomLeft);
        }
        effects.push(Effect::End);
    }
    effects
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::app::{Listing, Message as AppMessage, update as update_app};
    use crate::audio;
    use crate::library::tag_writer::{Change, Edit, Outcome};
    use crate::library::{AlbumTags, LibraryEvent, TagEdit, TagsWritten, test_track};

    /// An app that plays its first track.
    fn playing() -> Model {
        let mut app = Model::default();
        let tracks = (1..=3).map(|id| {
            test_track(id, PathBuf::from(format!("/music/album/{id}.flac")), Some("album"))
        });
        let _ = app.set_tracks(tracks.collect());
        app.sync_listings();
        let _ = update_app(&mut app, AppMessage::TrackPressed(Listing::Library, 1));
        assert_eq!(app.playback.transport(), Transport::Playing);
        app
    }

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        update_app(app, AppMessage::Leaving(message))
    }

    /// Has the title of track 1 be written; the ticket of that.
    fn save(app: &mut Model) -> u64 {
        let edit = TagEdit {
            track: 1,
            edit: Edit {
                title: Change::Set("Title".to_owned()),
                ..Edit::default()
            },
            expected: None,
        };
        tag_saves::save(app, vec![edit], false).ticket.unwrap()
    }

    fn written(app: &mut Model, ticket: u64) -> Vec<Effect> {
        let written = TagsWritten {
            track: 1,
            album: String::new(),
            result: Ok(Outcome::Written),
            cover_changed: false,
        };
        let event = LibraryEvent::TagsWritten {
            ticket,
            written: vec![written],
            undoable: true,
            album: AlbumTags::AsAsked,
        };
        update_app(app, AppMessage::LibraryEvent(event))
    }

    #[test]
    fn with_no_tags_to_write_the_app_ends_as_it_did() {
        let mut app = playing();
        assert!(send(&mut app, Message::WindowClosed).is_empty());
        assert!(!waits(&app));
        let effects = update_app(&mut app, AppMessage::Closing);
        assert!(effects.contains(&Effect::SyncLibrary));
        assert!(!effects.contains(&Effect::End));

        // Nor is what was written waited for, or can yet be undone.
        let ticket = save(&mut app);
        assert!(waits(&app));
        let _ = written(&mut app, ticket);
        assert!(!waits(&app) && tag_saves::undoable(&app));
        assert!(send(&mut app, Message::WindowClosed).is_empty());
    }

    #[test]
    fn a_save_that_is_not_done_is_waited_for_in_silence_and_without_a_wait_for_the_window() {
        let mut app = playing();
        let ticket = save(&mut app);
        let effects = send(&mut app, Message::WindowClosed);
        assert_eq!(effects.first(), Some(&Effect::StayForTags(1)));
        assert!(effects.contains(&Effect::Player(audio::Command::Pause)));
        assert!(crate::app::media_session::shown(&app).is_none());
        // Nothing that blocks is asked for while the window closes.
        let effects = update_app(&mut app, AppMessage::Closing);
        assert!(!effects.contains(&Effect::SyncLibrary) && !effects.contains(&Effect::End));
        // Whatever has it play.
        let effects = update_app(&mut app, AppMessage::PlayPausePressed);
        assert_eq!(app.playback.transport(), Transport::Paused);
        assert!(effects.contains(&Effect::Player(audio::Command::Pause)));

        // An undo that is asked for by then is waited for too.
        let effects = written(&mut app, ticket);
        assert_eq!(effects[effects.len() - 2..], [Effect::SyncLibrary, Effect::End]);
        // It ends once.
        assert!(!send(&mut app, Message::WaitedLong(1)).contains(&Effect::End));
    }

    #[test]
    fn a_launch_meanwhile_has_the_window_back_and_nothing_ends() {
        let mut app = playing();
        let ticket = save(&mut app);
        let _ = send(&mut app, Message::WindowClosed);
        assert_eq!(send(&mut app, Message::Launched), [Effect::OpenAgain]);
        assert!(crate::app::media_session::shown(&app).is_some());
        assert!(!written(&mut app, ticket).contains(&Effect::End));
        // The timer of that time is of no other.
        let _ = save(&mut app);
        let _ = send(&mut app, Message::WindowClosed);
        assert!(!send(&mut app, Message::WaitedLong(1)).contains(&Effect::End));
        assert!(send(&mut app, Message::WaitedLong(2)).contains(&Effect::End));
        assert!(!waits(&app));
    }
}
