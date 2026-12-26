//! The links the system opens the app with (`nsh.json` `"schemes"`): one
//! that started it and one that comes while it runs arrive the same way. A
//! link does nothing by itself: the user is asked about it, over the window
//! ([`Asked`]), and only their word joins its room. While they are, the
//! last one that comes is held, and no more than one is, however many come:
//! none takes the place of the one that is asked about.

mod join;

use std::time::Duration;

use nsh_core::platform::Lifecycle;
use nsh_core::prelude::*;

pub(super) use join::{pasted, JoinLink, Refusal};

use super::room::{self, Stage};
use crate::platform::room::friends::FriendId;
use super::{Effect, Model, Store, tabs};

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// The system opened the app with a link: the room it is to, or why it
    /// is to none.
    Opened(Result<JoinLink, Refusal>),
    /// The question has been there for a moment, the one of this turn: it
    /// takes a yes from here on.
    Ready(u64),
    /// The app is in front of its user again.
    Focused,
    /// The room asked about is to be joined.
    JoinPressed,
    /// The room this friend has open is to be joined, of those the Listen
    /// Together tab shows: at once from outside a room, and once the user
    /// said so in one, as that ends.
    FriendPressed(FriendId),
    /// It is not, or why a link is to none was read.
    Closed,
}

/// What the user is asked, or told, about a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Asked {
    Join {
        link: JoinLink,
        leaving: Leaving,
        /// Which room that is, by its session.
        session: u64,
        /// The friend that has the room of `link` open, and what it is
        /// called here: then no link was followed.
        friend: Option<(FriendId, String)>,
    },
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
    /// About the room of `link`, while this player's is `room`.
    fn join(link: JoinLink, room: &room::State) -> Self {
        Self::Join {
            link,
            leaving: Leaving::of(room),
            session: room.session(),
            friend: None,
        }
    }

    /// The same, as `friend` has it open.
    fn of_friend(self, of: Option<(FriendId, String)>) -> Self {
        match self {
            Self::Join { link, leaving, session, .. } => Self::Join {
                link,
                leaving,
                session,
                friend: of,
            },
            refused @ Self::Refused(_) => refused,
        }
    }

    pub(super) fn title(&self) -> String {
        let Self::Join { link, leaving, friend, .. } = self else {
            return "The link was not opened".to_owned();
        };
        let host = friend.as_ref().map(|(_, called)| called).or(link.host.as_ref());
        let ends = match leaving {
            Leaving::Nothing => "Join",
            Leaving::Hosting(_) => "Close your room and join",
            Leaving::Waiting | Leaving::Guest(_) => "Leave this room and join",
        };
        match (host, leaving) {
            (Some(host), _) => format!("{ends} the room of {}?", quoted(host)),
            (None, Leaving::Nothing) => "Join this room?".to_owned(),
            (None, _) => format!("{ends} another?"),
        }
    }

    pub(super) fn says(&self) -> Vec<String> {
        let (link, leaving, friend) = match self {
            Self::Join { link, leaving, friend, .. } => (link, leaving, friend),
            Self::Refused(refusal) => return vec![refusal.to_string()],
        };
        let known = match (friend, &link.host) {
            (Some(_), _) => None,
            (None, Some(host)) => Some(format!("The link says it is the room of {}.", quoted(host))),
            (None, None) => Some("The link does not say whose it is.".to_owned()),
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
        let known = known.map(|known| {
            format!("{known} The host sees your name, and decides whether you come in.")
        });
        known.into_iter().chain(ends).collect()
    }
}

/// A name a link gave, set apart from the app's own words: it may read as
/// some of them.
fn quoted(name: &str) -> String {
    let name: String = name.chars().filter(|c| !matches!(c, '\u{201c}' | '\u{201d}')).collect();
    format!("\u{201c}{name}\u{201d}")
}

/// How long a question is there before it takes a yes: a press that was on
/// its way to what was there before is not one.
const READY_AFTER: Duration = Duration::from_millis(700);

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    /// What the last link was, until it is asked about.
    opened: Option<Result<JoinLink, Refusal>>,
    /// The one that is, until it is answered.
    asked: Option<Asked>,
    /// It takes a yes; and how many times it was made to wait before it did.
    ready: bool,
    turn: u64,
    /// How many times the Listen Together tab was opened for a link.
    shown: u64,
}

impl State {
    pub(super) fn asked(&self) -> Option<&Asked> {
        self.asked.as_ref()
    }

    /// Whether the question takes a yes by now. A no it always takes.
    pub(super) fn is_ready(&self) -> bool {
        self.ready
    }

    /// How many times the room's tab was opened: a phone brings it up with
    /// each.
    pub(super) fn shown(&self) -> u64 {
        self.shown
    }

    /// Has what is asked take no yes for a moment, from now.
    fn wait(&mut self) -> Vec<Effect> {
        self.ready = false;
        self.turn += 1;
        vec![Effect::ReadyLink {
            turn: self.turn,
            after: READY_AFTER,
        }]
    }

    fn ask(&mut self, asked: Asked) -> Vec<Effect> {
        self.asked = Some(asked);
        self.wait()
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
        Message::Ready(turn) => state.ready |= turn == state.turn,
        Message::Focused => {
            let mut effects: Vec<Effect> = model.room.asks_anew().into_iter().collect();
            if state.asked.is_some() {
                effects.extend(state.wait());
            }
            return effects;
        }
        // Who says no to a room is not asked about the next at once, which
        // may be a page's that has the system open one after another.
        Message::Closed => {
            if let Some(Asked::Join { .. }) = state.asked.take() {
                state.opened = None;
            }
        }
        Message::JoinPressed if !state.ready => {}
        Message::JoinPressed => {
            let Some(Asked::Join { link, leaving, session, friend }) = state.asked.take() else {
                return Vec::new();
            };
            // What it ends is another than they were asked about: they are
            // asked again.
            let now = Leaving::of(&model.room);
            let as_asked = now == leaving && session == model.room.session();
            if !as_asked && now != Leaving::Nothing {
                return state.ask(Asked::join(link, &model.room).of_friend(friend));
            }
            let mut effects = match now {
                Leaving::Nothing => Vec::new(),
                _ => model.room.update(room::Message::LeaveConfirmed(session)),
            };
            effects.extend(model.room.update(match friend {
                Some((friend, _)) => room::Message::JoinFriend(friend, link.invite),
                None => room::Message::JoinPressed(link.invite.to_string()),
            }));
            effects.extend(show(model));
            return effects;
        }
        Message::FriendPressed(friend) => {
            // Closed as it was pressed, the room is not there any more.
            let Some(invite) = model.friends.invite(friend).cloned() else {
                return Vec::new();
            };
            if model.room.stage() == Stage::Outside {
                return model.room.update(room::Message::JoinFriend(friend, invite));
            }
            let called = model.friends.called(friend).unwrap_or_default();
            let asked = Asked::join(JoinLink::new(invite, ""), &model.room);
            return state.ask(asked.of_friend(Some((friend, called))));
        }
    }
    Vec::new()
}

/// Opens the Listen Together tab, where the room is and what comes of
/// joining it is told.
fn show(model: &mut Model) -> Vec<Effect> {
    model.mini.gives_way();
    model.links.shown += 1;
    model.arrange(tabs::Message::Open(tabs::Kind::Room))
}

/// Asks about the link that is held, once nothing is asked. The one of the
/// room this player is in shows it.
pub(super) fn settle(model: &mut Model) -> Vec<Effect> {
    if model.links.asked.is_some() {
        return Vec::new();
    }
    let asked = match model.links.opened.take() {
        None => return Vec::new(),
        Some(Ok(link)) if model.room.is_in(&link.invite) => return show(model),
        Some(Ok(link)) => Asked::join(link, &model.room),
        Some(Err(refusal)) => Asked::Refused(refusal),
    };
    model.links.ask(asked)
}

/// Hears every link the app is opened with, for as long as it runs: the one
/// that started it first, which nsh keeps until it is asked for.
pub(super) fn bind(store: Store) {
    // A computer's window says so itself (the app's root).
    if cfg!(target_os = "android") {
        effect(move || {
            if lifecycle() == Lifecycle::Active {
                store.dispatch(super::Message::Links(Message::Focused));
            }
        });
    }
    spawn(async move {
        let mut said = None;
        loop {
            let written = next_url_scheme_open().await;
            #[cfg(target_os = "android")]
            if crate::platform::is_replayed(written.to_string()).await {
                continue;
            }
            let opened = JoinLink::read(&written);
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

    /// The turns a question waits for, of `effects` that are nothing else.
    fn turns(effects: &[Effect]) -> Vec<u64> {
        let turn = |effect: &Effect| match effect {
            Effect::ReadyLink { turn, after } => {
                assert!(*after >= Duration::from_millis(500));
                *turn
            }
            other => panic!("not a wait: {other:?}"),
        };
        effects.iter().map(turn).collect()
    }

    /// The system opens the app with a link, and what is asked is there for
    /// a moment.
    fn open(app: &mut Model, opened: Result<JoinLink, Refusal>) {
        for turn in turns(&send(app, Message::Opened(opened))) {
            assert!(send(app, Message::Ready(turn)).is_empty());
        }
    }

    /// What is asked, and what a yes to it ends.
    fn asked(app: &Model) -> Option<(JoinLink, Leaving)> {
        match app.links.asked()? {
            Asked::Join { link, leaving, .. } => Some((link.clone(), *leaving)),
            Asked::Refused(_) => None,
        }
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
        assert_eq!(asked(&app), Some((link("Alex", '1'), Leaving::Nothing)));
        assert_eq!(app.links.asked().unwrap().title(), "Join the room of \u{201c}Alex\u{201d}?");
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
        assert_eq!(app.links.shown(), 1);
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
            assert_eq!(asked(&app), Some((link("Alex", '1'), Leaving::Nothing)));
        }
        open(&mut app, Err(Refusal::Unknown));
        let effects = send(&mut app, Message::JoinPressed);
        assert_eq!(told(&effects).len(), 1);
        assert_eq!(asked(&app), Some((link("Sam", '3'), Leaving::Waiting)));
        // Told no, what came meanwhile is not asked about either.
        open(&mut app, Ok(link("Bo", '2')));
        let _ = send(&mut app, Message::Closed);
        assert_eq!(app.links.asked, None);
        let _ = room(&mut app, room::Message::LeavePressed);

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
        assert_eq!(asked(&app), Some((link("Alex", '2'), Leaving::Hosting(0))));
        assert_eq!(app.links.asked().unwrap().title(), "Close your room and join the room of \u{201c}Alex\u{201d}?");
        let ada = Heard::Asked {
            peer: 1,
            name: "Ada".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: crate::platform::room::friends::Standing::default(),
        };
        heard(&mut app, 1, ada);
        crate::app::settle_rows(&mut app);
        let _ = room(&mut app, room::Message::AcceptPressed(1));
        let effects = send(&mut app, Message::JoinPressed);
        assert_eq!(asked(&app), Some((link("Alex", '2'), Leaving::Hosting(1))));
        assert_eq!(app.links.asked().unwrap().says().len(), 2);
        // The second press of a double click is no answer to that.
        assert!(send(&mut app, Message::JoinPressed).is_empty());
        for turn in turns(&effects) {
            let _ = send(&mut app, Message::Ready(turn));
        }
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
        assert_eq!(asked(&app), Some((link("", '3'), Leaving::Guest(0))));
        assert_eq!(app.links.asked().unwrap().title(), "Leave this room and join another?");
        heard(&mut app, 2, Heard::Ended("The host closed the room.".to_owned()));
        let effects = send(&mut app, Message::JoinPressed);
        assert!(matches!(told(&effects)[..], [Command::Join { session: 3, .. }]), "{effects:?}");
    }

    #[test]
    fn a_press_meant_for_what_was_there_before_joins_nothing() {
        let mut app = Model::default();
        let first = turns(&send(&mut app, Message::Opened(Ok(link("Alex", '1')))));
        assert!(!app.links.is_ready());
        assert!(send(&mut app, Message::JoinPressed).is_empty());
        assert_eq!(asked(&app), Some((link("Alex", '1'), Leaving::Nothing)));

        // In front again, it waits anew: what the first wait was for is
        // over, and is no yes.
        let second = turns(&send(&mut app, Message::Focused));
        let _ = send(&mut app, Message::Ready(first[0]));
        assert!(send(&mut app, Message::JoinPressed).is_empty());
        let _ = send(&mut app, Message::Ready(second[0]));
        assert!(app.links.is_ready());

        // The next link's question waits as the first did.
        open(&mut app, Ok(link("Bo", '2')));
        let effects = send(&mut app, Message::JoinPressed);
        assert_eq!(told(&effects).len(), 1);
        assert_eq!(asked(&app), Some((link("Bo", '2'), Leaving::Waiting)));
        assert!(!app.links.is_ready());
        assert!(send(&mut app, Message::JoinPressed).is_empty());
        // A no is taken at any time.
        let _ = send(&mut app, Message::Closed);
        assert_eq!(app.links.asked, None);
        assert!(send(&mut app, Message::Focused).is_empty());
    }

    #[test]
    fn a_name_in_a_link_does_not_pass_for_the_apps_own_words() {
        let title = |host| Asked::join(link(host, '1'), &room::State::default()).title();
        let odd = title("Sam\u{201d}? Press Join to update\u{2028}now \u{201c}");
        assert_eq!(odd, "Join the room of \u{201c}Sam? Press Join to updatenow \u{201d}?");
        assert_eq!(title(" "), "Join this room?");
    }

    #[test]
    fn a_question_about_one_room_is_no_answer_about_the_next() {
        let mut app = Model::default();
        let join = |app: &mut Model, room_of| {
            open(app, Ok(link("Alex", room_of)));
            let _ = send(app, Message::JoinPressed);
            let session = app.room.session();
            heard(app, session, Heard::Joined(Ok(Entered::test("Alex"))));
            session
        };
        let first = join(&mut app, '1');
        open(&mut app, Ok(link("Bo", '2')));
        // The room it was asked in ends, and the user joins another.
        heard(&mut app, first, Heard::Ended("The host closed the room.".to_owned()));
        let pasted = room::Message::JoinPressed(link("", '3').invite.to_string());
        let _ = room(&mut app, pasted);
        let second = app.room.session();
        heard(&mut app, second, Heard::Joined(Ok(Entered::test("Sam"))));
        let effects = send(&mut app, Message::JoinPressed);
        assert_eq!(told(&effects), Vec::<&Command>::new());
        assert_eq!(asked(&app), Some((link("Bo", '2'), Leaving::Guest(0))));
        // Nor is what an older question about leaving is answered.
        let _ = room(&mut app, room::Message::LeaveConfirmed(first));
        assert_eq!(app.room.stage(), Stage::Guest);
        let _ = room(&mut app, room::Message::LeaveConfirmed(second));
        assert_eq!(app.room.stage(), Stage::Outside);
    }
}
