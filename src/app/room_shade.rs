//! What a phone shows of a room while nobody looks at the app: that it is
//! open, who is in it, and the button that leaves it, in the notification
//! that keeps the room going ([`crate::platform::room_shade`]). A computer
//! has no use for it.

use super::room::{self, Stage};
use super::{Effect, Model};

/// Before a guest's tracks that are not kept go with the room, the
/// notification asks: the app's own question would show to nobody.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct State {
    /// The room it asks about.
    asks: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Message {
    /// The notification's button was pressed.
    LeavePressed,
    /// The user looks at the app: what the notification asked is forgotten.
    Looked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Shade {
    title: String,
    text: String,
    /// What the button that leaves the room says.
    leave: &'static str,
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::Looked => {
            model.room_shade.asks = None;
            Vec::new()
        }
        Message::LeavePressed => {
            let session = model.room.session();
            if model.room.unkept() > 0 && model.room_shade.asks != Some(session) {
                model.room_shade.asks = Some(session);
                return Vec::new();
            }
            model.room_shade.asks = None;
            model.handle(super::Message::Room(room::Message::LeaveConfirmed(session)))
        }
    }
}

/// What there is to show: nothing outside any room.
fn shade(model: &Model) -> Option<Shade> {
    let room = &model.room;
    let shade = |title: String, text: String, leave| Some(Shade { title, text, leave });
    match room.stage() {
        Stage::Outside => None,
        Stage::Opening => shade("Opening a room".to_owned(), String::new(), "Cancel"),
        Stage::Asking => {
            shade("Joining a room".to_owned(), "Waiting for its host to let you in.".to_owned(), "Cancel")
        }
        Stage::Hosting => {
            let called = |people: &[room::Person]| -> Vec<String> {
                people.iter().map(|person| person.called().to_owned()).collect()
            };
            let (asking, guests) = (called(room.asking()), called(room.guests()));
            let mut text = match guests.len() {
                0 => "Nobody is in it yet.".to_owned(),
                1 => format!("{} is in it.", listed(&guests)),
                _ => format!("{} are in it.", listed(&guests)),
            };
            if !asking.is_empty() {
                let ask = if asking.len() == 1 { "asks" } else { "ask" };
                text = format!("{} {ask} to be let in. {text}", listed(&asking));
            }
            shade("Room open".to_owned(), text, "Close the room")
        }
        Stage::Guest => {
            let title = format!("In {}\u{2019}s room", room.host().unwrap_or_default());
            let unkept = room.unkept();
            if unkept > 0 && model.room_shade.asks == Some(room.session()) {
                let tracks = if unkept == 1 { "track" } else { "tracks" };
                let text = format!("{unkept} {tracks} you did not keep will be removed from this device.");
                return shade(title, text, "Leave anyway");
            }
            let others = room.others();
            let who = match others.len() {
                // Nothing yet of who is in it.
                0 if room.listeners().is_empty() => String::new(),
                0 => "Nobody else is in it.".to_owned(),
                1 => format!("{} is in it too.", listed(&others)),
                _ => format!("{} are in it too.", listed(&others)),
            };
            // Why nothing is heard, but not that a track is on its way,
            // which it is for a moment with each.
            let silent = !room.listening() || !room.host_plays();
            let why = room.note().filter(|_| silent);
            let text: Vec<String> = why.into_iter().chain(Some(who)).filter(|said| !said.is_empty()).collect();
            shade(title, text.join(" "), "Leave")
        }
    }
}

/// "Ada", "Ada and Bo", "Ada, Bo and 3 more".
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [one, two, more @ ..] => format!("{one}, {two} and {} more", more.len()),
    }
}

/// Has the notification follow `store`, and its button leave the room.
#[cfg(target_os = "android")]
pub(super) fn bind(store: super::Store) {
    use nsh_core::platform::Lifecycle;
    use nsh_core::prelude::*;

    use crate::platform::room_shade::{self, Said};

    let (says, mut said) = tokio::sync::mpsc::unbounded_channel();
    room_shade::listen(move |what| {
        let _ = says.send(what);
    });
    spawn(async move {
        while let Some(said) = said.recv().await {
            match said {
                Said::Leave => store.dispatch(super::Message::RoomShade(Message::LeavePressed)),
                // As a closing window does: the others are told.
                Said::Gone => store.closing(),
            }
        }
    });
    effect(move || {
        if lifecycle() == Lifecycle::Active && untracked(|| store.peek(|model| model.room_shade.asks.is_some())) {
            store.dispatch(super::Message::RoomShade(Message::Looked));
        }
    });

    let shown = store.select(shade);
    let shows = std::cell::Cell::new(false);
    effect(move || {
        shown.with(|shade| match shade {
            Some(shade) => {
                room_shade::show(&shade.title, &shade.text, shade.leave);
                shows.set(true);
            }
            None if shows.replace(false) => room_shade::clear(),
            None => {}
        });
    });
}

#[cfg(test)]
mod tests {
    use super::super::{Message as App, update as update_app};
    use super::*;
    use crate::platform::room::{Command, Entered, Event, Heard, Member, Programme, Song, Timing, test_invite};

    fn linked(heard: Heard) -> App {
        App::Room(room::Message::Linked(Event { session: 1, heard }))
    }

    fn press(app: &mut Model) -> Vec<Effect> {
        update_app(app, App::RoomShade(Message::LeavePressed))
    }

    fn text(app: &Model) -> String {
        shade(app).unwrap().text
    }

    #[test]
    fn a_host_is_told_who_is_in_its_room_from_opening_it_until_it_is_closed() {
        let mut app = Model::default();
        assert_eq!(shade(&app), None);
        // From the press on: the service starts while the app is in front.
        let _ = update_app(&mut app, App::Room(room::Message::CreatePressed));
        assert_eq!(shade(&app).unwrap().leave, "Cancel");
        let _ = update_app(&mut app, linked(Heard::Opened(Ok(test_invite()))));
        assert_eq!(shade(&app).unwrap().title, "Room open");
        assert_eq!(text(&app), "Nobody is in it yet.");

        for (peer, name) in [(1, "Ada"), (2, "Bo"), (3, "Cy"), (4, "Di")] {
            let asked = Heard::Asked {
                peer,
                name: name.to_owned(),
                sound: true,
                votes: true,
                standing: crate::platform::room::friends::Standing::default(),
            };
            let _ = update_app(&mut app, linked(asked));
            if peer == 1 {
                assert_eq!(text(&app), "Ada asks to be let in. Nobody is in it yet.");
            }
            crate::app::settle_rows(&mut app);
            let _ = update_app(&mut app, App::Room(room::Message::AcceptPressed(peer)));
            if peer == 1 {
                assert_eq!(text(&app), "Ada is in it.");
            }
        }
        assert_eq!(text(&app), "Ada, Bo and 2 more are in it.");

        let effects = press(&mut app);
        assert!(effects.contains(&Effect::Room(Command::Leave)), "{effects:?}");
        assert_eq!(shade(&app), None);
        // Pressed once more on a notification that is on its way out.
        assert!(!press(&mut app).contains(&Effect::Room(Command::Leave)));
    }

    #[test]
    fn a_guest_is_told_why_its_room_is_silent_and_leaves_it() {
        let mut app = Model::default();
        let pasted = room::Message::JoinPressed(test_invite().to_string());
        let _ = update_app(&mut app, App::Room(pasted));
        assert_eq!(shade(&app).unwrap().leave, "Cancel");
        let _ = update_app(&mut app, linked(Heard::Joined(Ok(Entered::test("Sam")))));
        let timed = |playing| {
            linked(Heard::Timed(Some(Timing {
                track: 1,
                timeline: crate::audio::Timeline {
                    position: std::time::Duration::from_secs(30),
                    at: std::time::Instant::now(),
                    playing,
                },
            })))
        };
        let _ = update_app(&mut app, timed(true));
        assert_eq!(shade(&app).unwrap().title, "In Sam\u{2019}s room");
        assert!(!text(&app).contains("paused"));
        for (others, says) in [(&[][..], "Nobody else is in it."), (&["Ada"], "Ada is in it too.")] {
            let people = [(1, "Robin")].into_iter().chain((2..).zip(others.iter().copied()));
            let people = people.map(|(id, name)| Member { id: Some(id), name: name.to_owned() });
            let told = Programme { people: people.collect(), ..Programme::default() };
            let _ = update_app(&mut app, linked(Heard::Told(told)));
            assert_eq!(text(&app), says);
        }
        let _ = update_app(&mut app, timed(false));
        assert!(text(&app).starts_with("The host has paused."));
        let _ = update_app(&mut app, timed(true));
        let _ = update_app(&mut app, App::PlayPausePressed);
        assert!(text(&app).starts_with("Paused here"));

        let effects = press(&mut app);
        assert!(effects.contains(&Effect::Room(Command::Leave)), "{effects:?}");
        assert_eq!(shade(&app), None);
    }

    #[test]
    fn a_guest_is_asked_once_before_what_it_did_not_keep_goes_with_the_room() {
        let mut app = Model::default();
        let folder = tempfile::tempdir().unwrap();
        let source = crate::audio::Arriving::create(folder.path().join("1"), 1_000).unwrap();
        let song = Song {
            title: "One".to_owned(),
            artist: "Someone".to_owned(),
            album: String::new(),
            year: None,
        };
        let told = Programme { playing: Some(song), ..Programme::default() };
        let timing = Timing {
            track: 1,
            timeline: crate::audio::Timeline {
                position: std::time::Duration::ZERO,
                at: std::time::Instant::now(),
                playing: true,
            },
        };
        let _ = update_app(&mut app, App::Room(room::Message::JoinPressed(test_invite().to_string())));
        for heard in [
            Heard::Joined(Ok(Entered::test("Sam"))),
            Heard::Told(told),
            Heard::Offered { track: 1, source, next: false },
            Heard::Timed(Some(timing)),
            Heard::Received { track: 1, whole: true },
        ] {
            let _ = update_app(&mut app, linked(heard));
        }
        assert_eq!(app.room.unkept(), 1);
        assert!(press(&mut app).is_empty());
        let shown = shade(&app).unwrap();
        assert_eq!(shown.leave, "Leave anyway");
        assert!(shown.text.starts_with("1 track you did not keep"), "{}", shown.text);
        // Not a yes to a question the user went to the app from.
        let _ = update_app(&mut app, App::RoomShade(Message::Looked));
        assert!(press(&mut app).is_empty());
        assert!(press(&mut app).contains(&Effect::Room(Command::Leave)));
    }
}
