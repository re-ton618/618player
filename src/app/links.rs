//! The links the system opens the app with (`nsh.json` `"schemes"`): one
//! that started it and one that comes while it runs arrive the same way. A
//! link does nothing by itself. The last one is held until the app asks the
//! user about it ([`State::take`]), and no more than one is, however many
//! come.

mod join;

use nsh_core::prelude::*;

pub(super) use join::{JoinLink, Refusal};

use super::Store;

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// The system opened the app with a link: the room it is to, or why it
    /// is to none.
    Opened(Result<JoinLink, Refusal>),
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    /// What the last link was, until it is taken.
    opened: Option<Result<JoinLink, Refusal>>,
}

impl State {
    pub(super) fn update(&mut self, message: Message) {
        match message {
            // One that is to nothing takes no other's place: a link the
            // user followed is not lost to what came after it.
            Message::Opened(Err(_)) if matches!(self.opened, Some(Ok(_))) => {}
            Message::Opened(opened) => self.opened = Some(opened),
        }
    }

    /// The last link the app was opened with, once: whoever takes it asks
    /// the user, or tells them why there is nothing to ask.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "nothing asks the user about a link yet")
    )]
    pub(super) fn take(&mut self) -> Option<Result<JoinLink, Refusal>> {
        self.opened.take()
    }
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
    use super::super::{update, Message as AppMessage, Model};
    use super::*;
    use crate::platform::room::test_invite;

    fn link(host: &str) -> JoinLink {
        JoinLink::new(test_invite(), host)
    }

    fn open(app: &mut Model, opened: Result<JoinLink, Refusal>) {
        let effects = update(app, AppMessage::Links(Message::Opened(opened)));
        assert!(effects.is_empty(), "{effects:?}");
    }

    #[test]
    fn a_link_does_nothing_but_wait_to_be_asked_about_once() {
        let mut app = Model::default();
        let room = app.room.clone();
        assert_eq!(app.links.take(), None);

        open(&mut app, Ok(link("Alex")));
        assert_eq!(app.room, room);
        assert_eq!(app.links.take(), Some(Ok(link("Alex"))));
        assert_eq!(app.links.take(), None);
    }

    #[test]
    fn however_many_links_come_the_last_that_is_to_a_room_is_held() {
        let mut app = Model::default();
        open(&mut app, Err(Refusal::Newer));
        for host in ["Alex", "Alex", "Sam"] {
            open(&mut app, Ok(link(host)));
        }
        open(&mut app, Err(Refusal::Unknown));
        assert_eq!(app.links.take(), Some(Ok(link("Sam"))));
        assert_eq!(app.links.take(), None);

        // With none to a room before it, why there is nothing to ask.
        open(&mut app, Err(Refusal::Newer));
        assert_eq!(app.links.take(), Some(Err(Refusal::Newer)));
    }
}
