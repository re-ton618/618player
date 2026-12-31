//! The app's end while tags are being written. An album whose files have its
//! new tags in part is two, so a save or an undo that was asked for comes to
//! its end first, for [`PATIENCE`] at most. Meanwhile the app has no window
//! and is silent: nothing plays, and the system's media controls, Discord and
//! VRChat show nothing of it. It runs as ever otherwise, so that it hears of
//! what it waits for, and a launch of the app that comes meanwhile, which the
//! system hands to this process as it runs once, has the window back.
//!
//! With no tags to write it ends as its window closes, at once.
//!
//! Every way out does what closing does ([`super::Message::Closing`]), and
//! once: the window's own, the quit key, the sleep timer, and the system's,
//! as it signs the user out or an update starts the app again.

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
    /// The window closes; or, as `quits` says, the user quits the app.
    WindowClosed { quits: bool },
    /// The app ends now, whatever is waited for.
    Ending,
    /// The app was launched again.
    Launched,
    /// The library's thread is no more: nothing it was asked for comes.
    LibraryEnded,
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
    /// What closing does is done for this way out.
    closed: bool,
    /// A lookup was to be saved as the window closed.
    saves_look: bool,
    library_ended: bool,
}

impl State {
    pub(super) fn is_away(&self) -> bool {
        self.away
    }

    /// Whether what closing does is done, and is not to be done again.
    pub(super) fn is_closed(&self) -> bool {
        self.closed
    }

    /// The room is waited for once the tags are.
    pub(super) fn leaves_room(&mut self) {
        self.left_room = true;
    }
}

/// Whether tags are waited for: those of a save or an undo that was asked
/// for and is not done.
pub(super) fn waits(model: &Model) -> bool {
    !model.leaving.over
        && !model.leaving.library_ended
        && (tag_saves::pending(model) || musicbrainz::saves(model))
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::WindowClosed { quits } => {
            model.leaving.closed |= quits || ENDS_WITH_ITS_WINDOW;
            if !ENDS_WITH_ITS_WINDOW || model.leaving.away || !waits(model) {
                return Vec::new();
            }
            model.leaving = State {
                away: true,
                turn: model.leaving.turn + 1,
                closed: true,
                saves_look: musicbrainz::saves(model),
                ..State::default()
            };
            vec![Effect::StayForTags(model.leaving.turn)]
        }
        Message::Ending => {
            model.leaving.closed = true;
            Vec::new()
        }
        Message::Launched => open_again(model),
        Message::LibraryEnded => {
            model.leaving.library_ended = true;
            Vec::new()
        }
        Message::WaitedLong(turn) => {
            model.leaving.over |= model.leaving.away && turn == model.leaving.turn;
            Vec::new()
        }
    }
}

fn open_again(model: &mut Model) -> Vec<Effect> {
    let away = model.leaving.away;
    // A timer that ran out by then is of the last time.
    model.leaving = State {
        turn: model.leaving.turn,
        library_ended: model.leaving.library_ended,
        ..State::default()
    };
    if away { vec![Effect::OpenAgain] } else { Vec::new() }
}

/// While the app has no window nothing plays, whatever was asked for; and
/// once nothing is waited for it ends; or has its window again, where a
/// lookup that was to be saved was not, and says why.
pub(super) fn settle(model: &mut Model) -> Vec<Effect> {
    if !model.leaving.away {
        return Vec::new();
    }
    let mut effects = Vec::new();
    if model.playback.transport() == Transport::Playing {
        effects.extend(model.playback.toggle().map(Effect::Player));
    }
    let settled = !waits(model) && !model.leaving.ended;
    if settled && model.leaving.saves_look && musicbrainz::saved_nothing(model) {
        effects.extend(open_again(model));
        return effects;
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
        assert!(send(&mut app, Message::WindowClosed { quits: false }).is_empty());
        assert!(!waits(&app));
        let effects = update_app(&mut app, AppMessage::Closing);
        assert!(effects.contains(&Effect::SyncLibrary));
        assert!(!effects.contains(&Effect::End));

        // Nor is what was written waited for, or can yet be undone.
        let ticket = save(&mut app);
        assert!(waits(&app));
        let _ = written(&mut app, ticket);
        assert!(!waits(&app) && tag_saves::undoable(&app));
        assert!(send(&mut app, Message::WindowClosed { quits: false }).is_empty());
    }

    #[test]
    fn a_save_that_is_not_done_is_waited_for_in_silence_and_without_a_wait_for_the_window() {
        let mut app = playing();
        let ticket = save(&mut app);
        let effects = send(&mut app, Message::WindowClosed { quits: false });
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
    fn closing_is_done_once_for_a_way_out_and_again_after_a_launch() {
        let mut app = playing();
        for way in [Message::WindowClosed { quits: false }, Message::WindowClosed { quits: true }, Message::Ending] {
            assert!(!app.leaving.is_closed());
            let _ = send(&mut app, way);
            assert!(app.leaving.is_closed());
            // The window is open again: the next way out is another.
            assert!(send(&mut app, Message::Launched).is_empty());
        }
        let _ = save(&mut app);
        let _ = send(&mut app, Message::WindowClosed { quits: false });
        assert!(app.leaving.is_closed() && app.leaving.is_away());
        let _ = send(&mut app, Message::Launched);
        assert!(!app.leaving.is_closed());
    }

    #[test]
    fn nothing_is_waited_for_once_the_library_is_no_more() {
        let mut app = playing();
        let _ = save(&mut app);
        let _ = send(&mut app, Message::WindowClosed { quits: false });
        assert!(send(&mut app, Message::LibraryEnded).contains(&Effect::End));
        // Nor the next time.
        let _ = send(&mut app, Message::Launched);
        assert!(!waits(&app));
        assert!(send(&mut app, Message::WindowClosed { quits: false }).is_empty());
    }

    #[test]
    fn a_launch_meanwhile_has_the_window_back_and_nothing_ends() {
        let mut app = playing();
        let ticket = save(&mut app);
        let _ = send(&mut app, Message::WindowClosed { quits: false });
        assert_eq!(send(&mut app, Message::Launched), [Effect::OpenAgain]);
        assert!(crate::app::media_session::shown(&app).is_some());
        assert!(!written(&mut app, ticket).contains(&Effect::End));
        // The timer of that time is of no other.
        let _ = save(&mut app);
        let _ = send(&mut app, Message::WindowClosed { quits: false });
        assert!(!send(&mut app, Message::WaitedLong(1)).contains(&Effect::End));
        assert!(send(&mut app, Message::WaitedLong(2)).contains(&Effect::End));
        assert!(!waits(&app));
        // Nor does what ran out then count the next time.
        let _ = send(&mut app, Message::Launched);
        assert!(waits(&app));
    }
}
