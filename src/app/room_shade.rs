//! What a phone shows of a room while nobody looks at the app: that it is
//! open, who is in it, and the button that leaves it, in the notification
//! that keeps the room going ([`crate::platform::room_shade`]); and what waits
//! for the user's answer, in one that pops up and takes it. A computer
//! shows no notification, but asks the same: the Room menu has all of the
//! [`questions`], and the mini player one at a time ([`asked_in_mini`]).

use super::playback::Transport;
use super::room::handing::{asks_in_front, what_hosting_means};
use super::room::trusting::Remark;
use super::room::{self, Stage};
use super::{Effect, Model};
use crate::platform::room::friends::Word;
use crate::platform::room::HOST_PEER;

/// How long a host may be alone in a room where nothing plays, on a phone:
/// it is kept awake for the room (`Room.java`, a little longer than this).
#[cfg(target_os = "android")]
const ALONE_FOR: std::time::Duration = std::time::Duration::from_secs(2 * 60 * 60);
/// What the notification says of a room that was closed for that.
pub(super) const CLOSED: (&str, &str) =
    ("Room closed", "Nobody was in it and nothing played for two hours.");

/// Before a guest's tracks that are not kept go with the room, the
/// notification asks: the app's own question would show to nobody.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct State {
    /// The room it asks about.
    asks: Option<u64>,
    /// Whom the notification that pops up is about, and of which room.
    about: Option<(u64, u64)>,
    /// None is shown since the last one went; and how often that was.
    rests: bool,
    turn: u64,
}

/// How long there is no question after one that was answered or went by
/// itself: a second tap on that one is none on the next.
const REST: std::time::Duration = std::time::Duration::from_secs(1);

impl State {
    /// What it asked before the room is left is not asked any more.
    pub(super) fn forgets(&mut self) {
        self.asks = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Message {
    /// The notification's button was pressed.
    LeavePressed,
    /// The user looks at the app: what the notification asked is forgotten.
    Looked,
    /// The host was [`alone`] in this room for as long as it may be.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    AloneLong(u64),
    /// What a notification asked of this room was answered there: whether who
    /// asks as `who` is let in, or this player hosts ([`HOST_PEER`]).
    Answered { session: u64, who: u64, yes: bool },
    /// No question was shown for long enough, since the one of this turn.
    Rested(u64),
}

/// What waits for the user's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Question {
    session: u64,
    /// Whom it is about: who asks, or [`HOST_PEER`].
    pub(super) who: u64,
    pub(super) title: String,
    /// What the user is to know before.
    pub(super) text: String,
    /// That is a warning.
    pub(super) warns: bool,
    pub(super) yes: &'static str,
    pub(super) no: &'static str,
    /// Who it is about wants to be trusted.
    trust: bool,
}

impl Question {
    /// The answer to it, given where it is told apart from any other.
    pub(super) fn answered(&self, yes: bool) -> room::Message {
        match (self.who, yes) {
            (peer, yes) if self.trust => {
                room::Message::TrustPressed(peer, if yes { Word::Trust } else { Word::No })
            }
            (HOST_PEER, yes) => room::Message::HostAnswered(yes),
            (peer, true) => room::Message::AcceptPressed(peer),
            (peer, false) => room::Message::DeclinePressed(peer),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Shade {
    title: String,
    text: String,
    /// What the button that leaves the room says.
    leave: &'static str,
    /// Somebody else is there or asked for, or something plays.
    busy: bool,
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
        // It was of a room, or of somebody, that is no more.
        Message::Answered { session, who, .. }
            if asked_now(model).is_none_or(|asked| (asked.session, asked.who) != (session, who)) =>
        {
            Vec::new()
        }
        Message::Answered { who, yes, .. } => {
            // Its button is of this one alone, wherever the app's rows are.
            model.room.settled(who);
            match asked_now(model) {
                Some(asked) => model.handle(super::Message::Room(asked.answered(yes))),
                None => Vec::new(),
            }
        }
        Message::Rested(turn) => {
            model.room_shade.rests &= model.room_shade.turn != turn;
            Vec::new()
        }
        // Somebody came, or it is another room, since.
        Message::AloneLong(session) if alone(model) != Some(session) => Vec::new(),
        Message::AloneLong(session) => {
            let mut effects = model.handle(super::Message::Room(room::Message::LeaveConfirmed(session)));
            model.room.say(&format!("{}. {}", CLOSED.0, CLOSED.1));
            effects.push(Effect::RoomClosedAlone);
            effects
        }
    }
}

/// The room this player hosts, while nobody is in it or waits to be, or it
/// waits for those who are out of reach; and nothing plays.
fn alone(model: &Model) -> Option<u64> {
    let room = &model.room;
    let is_alone = room.stage() == Stage::Hosting
        && (room.guests().is_empty() || room.stands_still())
        && room.asking().is_empty()
        && model.playback.transport() != Transport::Playing;
    is_alone.then(|| room.session())
}

/// What the user is asked, the first first: whether to host, or to let
/// each of those in who ask.
pub(super) fn questions(model: &Model) -> Vec<Question> {
    let room = &model.room;
    let session = room.session();
    let hosts = room.host_question().map(|title| {
        let text = what_hosting_means(model);
        Question { session, who: HOST_PEER, title, text, warns: false, yes: "Host", no: "No", trust: false }
    });
    let asks = room.asking().iter().map(|person| {
        let name = person.called();
        let title = match room.asks_again(person) {
            true => format!("{name} is already in the room and asks again"),
            false => format!("{name} asks to be let in"),
        };
        let text = said(person.trust.remarks(name));
        Question { session, who: person.id, title, text, warns: true, yes: "Let in", no: "Decline", trust: false }
    });
    hosts.into_iter().chain(asks).collect()
}

fn said(remarks: Vec<Remark>) -> String {
    let remarks = remarks.into_iter().map(|remark| match remark {
        Remark::Beware(said) | Remark::Says(said) => said,
    });
    remarks.collect::<Vec<_>>().join(" ")
}

/// What the mini player asks, one thing at a time: the first of the
/// [`questions`], unless it was put away, and then whether to trust somebody
/// of the room who wants it, which nobody waits outside for.
pub(super) fn asked_in_mini(model: &Model) -> Option<Question> {
    let in_front = |asked: &Question| asked.who != HOST_PEER || asks_in_front(model).is_some();
    question(model).filter(in_front).or_else(|| wish(model))
}

/// Whether to trust the first of the room's people who wants that.
fn wish(model: &Model) -> Option<Question> {
    let room = &model.room;
    let host = room.host().zip(room.host_trust()).map(|(name, trust)| (HOST_PEER, name, trust));
    let guests = room.guests().iter().map(|guest| (guest.id, guest.called(), &guest.trust));
    host.into_iter().chain(guests).find_map(|(who, name, trust)| {
        let wants = trust.asks(name)?;
        let mut remarks = trust.remarks(name);
        let warns = remarks.iter().any(|remark| matches!(remark, Remark::Beware(_)));
        remarks.push(Remark::Says(wants));
        Some(Question {
            session: room.session(),
            who,
            title: format!("Trust {name}?"),
            text: said(remarks),
            warns,
            yes: "Trust",
            no: "No",
            trust: true,
        })
    })
}

fn question(model: &Model) -> Option<Question> {
    questions(model).into_iter().next()
}

/// After any message: the question that pops up went, or is another's now, and
/// the next waits for a moment.
pub(super) fn watch(model: &mut Model) -> Option<Effect> {
    let about = question(model).map(|asked| (asked.session, asked.who));
    let state = &mut model.room_shade;
    if state.about.is_some() && state.about != about {
        (state.about, state.rests) = (None, true);
        state.turn += 1;
        return Some(Effect::RestQuestions { turn: state.turn, after: REST });
    }
    if !state.rests {
        state.about = about;
    }
    None
}

/// The question that pops up now, or waits there for its answer.
fn asked_now(model: &Model) -> Option<Question> {
    question(model).filter(|asked| model.room_shade.about == Some((asked.session, asked.who)))
}

/// What there is to show: nothing outside any room.
fn shade(model: &Model) -> Option<Shade> {
    let room = &model.room;
    let busy = alone(model).is_none();
    let shade = |title: String, text: String, leave| Some(Shade { title, text, leave, busy });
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
            // Who is in it is not known while it waits for them.
            let text = match room.standing_note() {
                Some(note) if room.stands_still() => note,
                Some(note) => format!("{note} {text}"),
                None => text,
            };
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
            // That there is no host comes before anything else.
            let host = room.host_question().map(|question| format!("{question} Open the app to answer."));
            let host = host.or_else(|| room.host_away());
            // Why nothing is heard, but not that a track is on its way,
            // which it is for a moment with each.
            let silent = !room.listening() || !room.host_plays();
            let nothing = |said: &String| said == room::NOTHING_PLAYS;
            let why = room.note().filter(|said| silent || nothing(said));
            let text: Vec<String> = host.into_iter().chain(why).chain(Some(who)).filter(|said| !said.is_empty()).collect();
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
                Said::Answered { session, who, yes } => {
                    store.dispatch(super::Message::RoomShade(Message::Answered { session, who, yes }));
                }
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
                room_shade::show(&shade.title, &shade.text, shade.leave, shade.busy);
                shows.set(true);
            }
            None if shows.replace(false) => room_shade::clear(),
            None => {}
        });
    });

    let asked = store.select(asked_now);
    let asks = std::cell::Cell::new(false);
    effect(move || {
        asked.with(|asked| match asked {
            Some(Question { session, who, title, text, yes, no, .. }) => {
                room_shade::ask((*session, *who), title, text, yes, no);
                asks.set(true);
            }
            None if asks.replace(false) => room_shade::unask(),
            None => {}
        });
    });

    // Begun anew with each time the host is alone.
    let alone = store.select(alone);
    effect(move || {
        if let Some(session) = alone.get() {
            set_timeout(ALONE_FOR, move || {
                store.dispatch(super::Message::RoomShade(Message::AloneLong(session)));
            });
        }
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
                hands: true,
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
    fn a_host_left_alone_in_a_silent_room_has_it_closed_and_is_told_so() {
        let mut app = Model::default();
        let opened = |app: &mut Model| {
            let _ = update_app(app, App::Room(room::Message::CreatePressed));
            assert!(shade(app).unwrap().busy);
            let session = app.room.session();
            let heard = Heard::Opened(Ok(test_invite()));
            let _ = update_app(app, App::Room(room::Message::Linked(Event { session, heard })));
            assert_eq!(alone(app), Some(session));
            assert!(!shade(app).unwrap().busy);
            session
        };
        let long = |app: &mut Model, session| update_app(app, App::RoomShade(Message::AloneLong(session)));

        let session = opened(&mut app);
        let asked = Heard::Asked {
            peer: 1,
            name: "Ada".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: crate::platform::room::friends::Standing::default(),
        };
        let _ = update_app(&mut app, linked(asked));
        // She waits to be let in: nobody is alone, whenever the word came.
        assert!(shade(&app).unwrap().busy);
        assert!(long(&mut app, session).is_empty());
        let _ = update_app(&mut app, App::Room(room::Message::AcceptPressed(1)));
        assert_eq!(alone(&app), None);
        let _ = update_app(&mut app, linked(Heard::Left(1)));
        assert_eq!(alone(&app), Some(session));

        let effects = long(&mut app, session);
        assert!(effects.contains(&Effect::Room(Command::Leave)), "{effects:?}");
        assert!(effects.contains(&Effect::RoomClosedAlone), "{effects:?}");
        assert_eq!(shade(&app), None);
        assert!(app.room.said().unwrap().starts_with("Room closed"));

        // The word of the last room does nothing to the next.
        let next = opened(&mut app);
        assert!(next != session && long(&mut app, session).is_empty());
        assert_eq!(alone(&app), Some(next));
    }

    #[test]
    fn a_silent_room_that_waits_for_those_out_of_reach_keeps_no_phone_awake() {
        use crate::platform::room::Hands;

        let mut app = Model::default();
        let _ = update_app(&mut app, App::Room(room::Message::CreatePressed));
        let _ = update_app(&mut app, linked(Heard::Opened(Ok(test_invite()))));
        let ada = Heard::Asked {
            peer: 1,
            name: "Ada".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: crate::platform::room::friends::Standing::default(),
        };
        let _ = update_app(&mut app, linked(ada));
        crate::app::settle_rows(&mut app);
        let _ = update_app(&mut app, App::Room(room::Message::AcceptPressed(1)));
        assert_eq!((alone(&app), text(&app).as_str()), (None, "Ada is in it."));

        let _ = update_app(&mut app, linked(Heard::Hands(Hands::Paused)));
        let session = app.room.session();
        assert_eq!(alone(&app), Some(session));
        assert!(!shade(&app).unwrap().busy);
        assert_eq!(Some(text(&app)), app.room.standing_note());
        let _ = update_app(&mut app, linked(Heard::Hands(Hands::GoesOn)));
        assert!(shade(&app).unwrap().busy);
        assert!(update_app(&mut app, App::RoomShade(Message::AloneLong(session))).is_empty());
        assert_eq!(text(&app), "Ada is in it.");

        let _ = update_app(&mut app, linked(Heard::Hands(Hands::Paused)));
        let effects = update_app(&mut app, App::RoomShade(Message::AloneLong(session)));
        assert!(effects.contains(&Effect::Room(Command::Leave)), "{effects:?}");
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
    fn what_waits_for_an_answer_is_asked_in_a_notification_until_it_is_answered() {
        use crate::platform::room::Hands;

        let answered = |who, yes| App::RoomShade(Message::Answered { session: 1, who, yes });
        let asks = |app: &Model| asked_now(app).map(|asked| (asked.title, asked.yes, asked.no));

        let mut app = Model::default();
        let _ = update_app(&mut app, App::Room(room::Message::CreatePressed));
        let _ = update_app(&mut app, linked(Heard::Opened(Ok(test_invite()))));
        assert_eq!(asks(&app), None);
        for (peer, name) in [(4, "Ada"), (5, "Bo")] {
            let _ = update_app(&mut app, linked(Heard::Asked {
                peer,
                name: name.to_owned(),
                sound: true,
                votes: true,
                hands: true,
                standing: crate::platform::room::friends::Standing::default(),
            }));
        }
        assert_eq!(asks(&app), Some(("Ada asks to be let in".to_owned(), "Let in", "Decline")));
        // Only who was asked about is let in, though the rows just moved.
        let _ = update_app(&mut app, answered(5, true));
        let _ = update_app(&mut app, App::RoomShade(Message::Answered { session: 2, who: 4, yes: true }));
        assert!(app.room.guests().is_empty());
        let effects = update_app(&mut app, answered(4, true));
        assert!(effects.contains(&Effect::Room(Command::Answer { peer: 4, accepted: true })));
        // Then the next, but not where a second tap on the first would land.
        let rest = |effects: &[Effect]| {
            effects.iter().find_map(|effect| match effect {
                Effect::RestQuestions { turn, .. } => Some(App::RoomShade(Message::Rested(*turn))),
                _ => None,
            })
        };
        assert_eq!(asks(&app), None);
        assert_eq!(questions(&app)[0].title, "Bo asks to be let in");
        for who in [4, 5] {
            let _ = update_app(&mut app, answered(who, true));
        }
        assert_eq!(app.room.guests().len(), 1);
        let _ = update_app(&mut app, rest(&effects).unwrap());
        assert_eq!(asks(&app).unwrap().0, "Bo asks to be let in");
        let effects = update_app(&mut app, answered(5, false));
        assert!(effects.contains(&Effect::Room(Command::Answer { peer: 5, accepted: false })));
        assert_eq!(asks(&app), None);

        for yes in [true, false] {
            let mut app = Model::default();
            let _ = update_app(&mut app, App::Room(room::Message::JoinPressed(test_invite().to_string())));
            let _ = update_app(&mut app, linked(Heard::Joined(Ok(Entered::test("Sam")))));
            let _ = update_app(&mut app, linked(Heard::Hands(Hands::OfferedMe)));
            assert_eq!(asks(&app), Some(("Sam asks you to host this room.".to_owned(), "Host", "No")));
            let gone = update_app(&mut app, linked(Heard::Hands(Hands::OfferedNoMore)));
            assert_eq!(asks(&app), None);
            assert!(update_app(&mut app, answered(HOST_PEER, yes)).is_empty());
            let _ = update_app(&mut app, linked(Heard::Hands(Hands::OfferedMe)));
            assert_eq!(asks(&app), None);
            let _ = update_app(&mut app, rest(&gone).unwrap());
            let effects = update_app(&mut app, answered(HOST_PEER, yes));
            assert!(effects.contains(&Effect::Room(Command::Host(yes))));
            assert_eq!(asks(&app), None);
        }
    }

    #[test]
    fn a_room_is_shown_all_the_while_as_another_comes_to_host_it() {
        use crate::platform::room::{Estate, Hands};

        let mut app = Model::default();
        let _ = update_app(&mut app, App::Room(room::Message::JoinPressed(test_invite().to_string())));
        let entered = |host: &str, member| Entered { member, ..Entered::test(host) };
        let _ = update_app(&mut app, linked(Heard::Joined(Ok(entered("Sam", 0)))));
        for (heard, title, says, leave) in [
            (Heard::Hands(Hands::Waiting), "In Sam\u{2019}s room", "Waiting for Sam", "Leave"),
            (Heard::Hands(Hands::AskMe), "In Sam\u{2019}s room", "Open the app to answer.", "Leave"),
            (Heard::Estate(Estate::default()), "In Sam\u{2019}s room", "Do you want to host", "Leave"),
            (Heard::Hosts(test_invite()), "Room open", "Nobody is in it yet.", "Close the room"),
            (Heard::Followed(entered("Bo", 2)), "In Bo\u{2019}s room", "", "Leave"),
        ] {
            let _ = update_app(&mut app, linked(heard));
            let shown = shade(&app).expect("the service has something to show, or it ends");
            assert_eq!((shown.title.as_str(), shown.leave), (title, leave));
            assert!(shown.text.contains(says), "{}", shown.text);
        }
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
