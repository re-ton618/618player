//! The links the system opens the app with (`nsh.json` `"schemes"`): one
//! that started it and one that comes while it runs arrive the same way. A
//! link does nothing by itself: the user is asked about it, over the window
//! ([`Asked`]), and only their word joins its room. While they are, the
//! last one that comes is held, and no more than one is, however many come:
//! none takes the place of the one that is asked about.

mod join;

use nsh_core::prelude::*;

pub(super) use join::{JoinLink, Refusal};

use super::room::{self, Stage};
use super::{Effect, Model, Store, tabs};

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// The system opened the app with a link: the room it is to, or why it
    /// is to none.
    Opened(Result<JoinLink, Refusal>),
    /// The room asked about is to be joined.
    JoinPressed,
    /// It is not, or why a link is to none was read.
    Closed,
}

/// What the user is asked, or told, about a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Asked {
    Join { link: JoinLink, leaving: Leaving },
    Refused(Refusal),
}

/// What joining another room ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Leaving {
    Nothing,
    /// A room that is being opened, or whose host was asked.
    Waiting,
    /// This player's own, with this many guests in it.
    Hosting(usize),
    /// A friend's, of which this many tracks were not kept.
    Guest(usize),
}

impl Leaving {
    fn of(room: &room::State) -> Self {
        match room.stage() {
            Stage::Outside => Self::Nothing,
            Stage::Opening | Stage::Asking => Self::Waiting,
            Stage::Hosting => Self::Hosting(room.guests().len()),
            Stage::Guest => Self::Guest(room.unkept()),
        }
    }
}

/// As the user is asked: the question, the cell that says yes to it, and
/// what they are to know before.
impl Asked {
    pub(super) fn title(&self) -> String {
        let Self::Join { link, leaving } = self else {
            return "The link was not opened".to_owned();
        };
        let room = link.host.as_ref().map(|host| format!("{host}'s room"));
        match (leaving, room) {
            (Leaving::Nothing, Some(room)) => format!("Join {room}?"),
            (Leaving::Nothing, None) => "Join this room?".to_owned(),
            (Leaving::Hosting(_), Some(room)) => format!("Close your room and join {room}?"),
            (Leaving::Hosting(_), None) => "Close your room and join another?".to_owned(),
            (Leaving::Waiting | Leaving::Guest(_), Some(room)) => format!("Leave this room and join {room}?"),
            (Leaving::Waiting | Leaving::Guest(_), None) => "Leave this room and join another?".to_owned(),
        }
    }

    pub(super) fn says(&self) -> Vec<String> {
        let (link, leaving) = match self {
            Self::Join { link, leaving } => (link, leaving),
            Self::Refused(refusal) => return vec![refusal.to_string()],
        };
        let known = match &link.host {
            Some(host) => format!("The link says it is {host}'s."),
            None => "The link does not say whose it is.".to_owned(),
        };
        let ends = match leaving {
            Leaving::Hosting(1) => Some("One person is in your room, which ends for them too.".to_owned()),
            Leaving::Hosting(guests @ 2..) => {
                Some(format!("{guests} people are in your room, which ends for them too."))
            }
            Leaving::Guest(1) => Some("1 track you did not keep will be removed from this device.".to_owned()),
            Leaving::Guest(unkept @ 2..) => {
                Some(format!("{unkept} tracks you did not keep will be removed from this device."))
            }
            Leaving::Nothing | Leaving::Waiting | Leaving::Hosting(0) | Leaving::Guest(0) => None,
        };
        let known = format!("{known} The host sees your name, and still has to let you in.");
        [known].into_iter().chain(ends).collect()
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    /// What the last link was, until it is asked about.
    opened: Option<Result<JoinLink, Refusal>>,
    /// The one that is, until it is answered.
    asked: Option<Asked>,
}

impl State {
    pub(super) fn asked(&self) -> Option<&Asked> {
        self.asked.as_ref()
    }
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let state = &mut model.links;
    match message {
        // One that is to nothing takes no other's place: a link the user
        // followed is not lost to what came after it.
        Message::Opened(Err(_)) if matches!(state.opened, Some(Ok(_))) => {}
        Message::Opened(opened) => {
            // Asked about already, it is not asked about once more.
            let again = match (&state.asked, &opened) {
                (Some(Asked::Join { link, .. }), Ok(opened)) => link == opened,
                (Some(Asked::Refused(refusal)), Err(opened)) => refusal == opened,
                _ => false,
            };
            if !again {
                state.opened = Some(opened);
            }
        }
        Message::Closed => state.asked = None,
        Message::JoinPressed => {
            let Some(Asked::Join { link, leaving }) = state.asked.take() else {
                return Vec::new();
            };
            // What it ends is another than they were asked about: they are
            // asked again.
            let now = Leaving::of(&model.room);
            if now != leaving && now != Leaving::Nothing {
                state.asked = Some(Asked::Join { link, leaving: now });
                return Vec::new();
            }
            let mut effects = match now {
                Leaving::Nothing => Vec::new(),
                _ => model.room.update(room::Message::LeaveConfirmed),
            };
            effects.extend(model.room.update(room::Message::JoinPressed(link.invite.to_string())));
            effects.extend(model.arrange(tabs::Message::Open(tabs::Kind::Room)));
            return effects;
        }
    }
    Vec::new()
}

/// Asks about the link that is held, once nothing is asked. The one of the
/// room this player is in shows it.
pub(super) fn settle(model: &mut Model) -> Vec<Effect> {
    if model.links.asked.is_some() {
        return Vec::new();
    }
    let asked = match model.links.opened.take() {
        None => return Vec::new(),
        Some(Ok(link)) if model.room.is_in(&link.invite) => {
            return model.arrange(tabs::Message::Open(tabs::Kind::Room));
        }
        Some(Ok(link)) => Asked::Join {
            link,
            leaving: Leaving::of(&model.room),
        },
        Some(Err(refusal)) => Asked::Refused(refusal),
    };
    model.links.asked = Some(asked);
    Vec::new()
}

/// Hears every link the app is opened with, for as long as it runs: the one
/// that started it first, which nsh keeps until it is asked for.
pub(super) fn bind(store: Store) {
    spawn(async move {
        let mut said = None;
        loop {
            let opened = JoinLink::read(&next_url_scheme_open().await);
            // The reason alone, as a link is its room's secret, and once
            // for those that come again and again.
            let refused = opened.as_ref().err().copied();
            if let Some(refusal) = refused.filter(|_| refused != said) {
                crate::platform::report_error(&format!("A link was not opened: {refusal}"));
            }
            said = refused;
            store.dispatch(super::Message::Links(Message::Opened(opened)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::{update as update_app, Message as AppMessage};
    use super::*;
    use crate::platform::room::{test_invite, Command, Entered, Event, Heard, Invite};

    /// A link to a room of its own, by the last digit of its secret.
    fn link(host: &str, room: char) -> JoinLink {
        let mut invite = test_invite().to_string();
        invite.pop();
        invite.push(room);
        JoinLink::new(Invite::read(&invite).unwrap(), host)
    }

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        update_app(app, AppMessage::Links(message))
    }

    fn open(app: &mut Model, opened: Result<JoinLink, Refusal>) {
        let effects = send(app, Message::Opened(opened));
        assert!(effects.is_empty(), "{effects:?}");
    }

    fn asked(link: JoinLink, leaving: Leaving) -> Option<Asked> {
        Some(Asked::Join { link, leaving })
    }

    fn room(app: &mut Model, message: room::Message) -> Vec<Effect> {
        update_app(app, AppMessage::Room(message))
    }

    fn heard(app: &mut Model, session: u64, heard: Heard) {
        let _ = room(app, room::Message::Linked(Event { session, heard }));
    }

    /// The room's link is told this, and nothing else.
    fn told(effects: &[Effect]) -> Vec<&Command> {
        let told = effects.iter().filter_map(|effect| match effect {
            Effect::Room(command) => Some(command),
            _ => None,
        });
        told.collect()
    }

    #[test]
    fn a_link_only_asks_and_its_room_is_joined_when_the_user_says_so() {
        let mut app = Model::default();
        let before = app.room.clone();
        open(&mut app, Ok(link("Alex", '1')));
        assert_eq!(app.links.asked, asked(link("Alex", '1'), Leaving::Nothing));
        assert_eq!(app.links.asked().unwrap().title(), "Join Alex's room?");
        let _ = send(&mut app, Message::Closed);
        assert_eq!((app.links.asked.clone(), &app.room), (None, &before));
        // Too late, it is a word on nothing.
        assert!(send(&mut app, Message::JoinPressed).is_empty());

        open(&mut app, Ok(link("Alex", '1')));
        let effects = send(&mut app, Message::JoinPressed);
        assert!(
            matches!(told(&effects)[..], [Command::Join { invite, .. }] if *invite == link("", '1').invite),
            "{effects:?}"
        );
        assert_eq!(app.links.asked, None);
        assert_eq!(app.room.stage(), Stage::Asking);
        assert!(app.tabs.shows(tabs::Kind::Room));
        // Followed again while its host is asked, it is that room's.
        open(&mut app, Ok(link("Alex", '1')));
        assert_eq!(app.links.asked, None);
        assert_eq!(app.room.stage(), Stage::Asking);
    }

    #[test]
    fn what_is_asked_about_stays_while_other_links_come_and_the_last_is_next() {
        let mut app = Model::default();
        open(&mut app, Ok(link("Alex", '1')));
        for (host, room) in [("Alex", '1'), ("Bo", '2'), ("Sam", '3'), ("Alex", '1')] {
            open(&mut app, Ok(link(host, room)));
            assert_eq!(app.links.asked, asked(link("Alex", '1'), Leaving::Nothing));
        }
        open(&mut app, Err(Refusal::Unknown));
        let _ = send(&mut app, Message::Closed);
        assert_eq!(app.links.asked, asked(link("Sam", '3'), Leaving::Nothing));
        let _ = send(&mut app, Message::Closed);
        assert_eq!(app.links.asked, None);

        // Why there is nothing to ask is told, and there is nothing to
        // join about it.
        open(&mut app, Err(Refusal::Newer));
        assert_eq!(app.links.asked, Some(Asked::Refused(Refusal::Newer)));
        assert_eq!(app.links.asked().unwrap().says(), [Refusal::Newer.to_string()]);
        assert!(told(&send(&mut app, Message::JoinPressed)).is_empty());
        assert_eq!(app.room.stage(), Stage::Outside);
    }

    #[test]
    fn a_room_is_left_for_a_link_only_as_the_user_was_asked() {
        // Its own room's link shows that room.
        let mut app = Model::default();
        let _ = room(&mut app, room::Message::CreatePressed);
        heard(&mut app, 1, Heard::Opened(Ok(link("", '1').invite)));
        let _ = send(&mut app, Message::Opened(Ok(link("Me", '1'))));
        assert_eq!(app.links.asked, None);
        assert!(app.tabs.shows(tabs::Kind::Room));
        assert_eq!(app.room.stage(), Stage::Hosting);

        // Another's is asked about as what it is; someone was let in
        // meanwhile, and that is asked about again.
        open(&mut app, Ok(link("Alex", '2')));
        assert_eq!(app.links.asked, asked(link("Alex", '2'), Leaving::Hosting(0)));
        assert_eq!(app.links.asked().unwrap().title(), "Close your room and join Alex's room?");
        let ada = Heard::Asked {
            peer: 1,
            name: "Ada".to_owned(),
            sound: true,
            votes: true,
        };
        heard(&mut app, 1, ada);
        let _ = room(&mut app, room::Message::AcceptPressed(1));
        assert!(told(&send(&mut app, Message::JoinPressed)).is_empty());
        assert_eq!(app.links.asked, asked(link("Alex", '2'), Leaving::Hosting(1)));
        assert_eq!(app.links.asked().unwrap().says().len(), 2);
        let effects = send(&mut app, Message::JoinPressed);
        assert!(
            matches!(told(&effects)[..], [Command::Leave, Command::Join { session: 2, .. }]),
            "{effects:?}"
        );

        // In a friend's room, its link is that room's too; and one that
        // ended meanwhile is no reason to ask again.
        heard(&mut app, 2, Heard::Joined(Ok(Entered::test("Alex"))));
        open(&mut app, Ok(link("Alex", '2')));
        assert_eq!(app.links.asked, None);
        open(&mut app, Ok(link("", '3')));
        assert_eq!(app.links.asked, asked(link("", '3'), Leaving::Guest(0)));
        assert_eq!(app.links.asked().unwrap().title(), "Leave this room and join another?");
        heard(&mut app, 2, Heard::Ended("The host closed the room.".to_owned()));
        let effects = send(&mut app, Message::JoinPressed);
        assert!(matches!(told(&effects)[..], [Command::Join { session: 3, .. }]), "{effects:?}");
    }
}
