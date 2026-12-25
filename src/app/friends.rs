//! Trusted friends, as the app has them: who they are, which of them has a
//! room open, and what the user chose of them: whether they see when this
//! player has a room open, and whether one who asks to be let in is asked
//! about. Both count only while this player hosts.
//!
//! What was chosen is kept beside the workspace, and in no backup and no
//! share string (`super::backup`): it says whom this player's room is shown
//! to. The friends are kept apart ([`crate::platform::room::friends`]).

use std::fs;
use std::path::{Path, PathBuf};

use nsh_core::platform::Lifecycle;
use nsh_core::prelude::*;

use super::room::Known;
use super::{tabs, Effect, Model, Store};
use crate::platform::room::friends::{Command, Event, Friend, FriendId, Proven, Word};
use crate::platform::room::{self, Heard, Invite};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-friends-choices-v1";

/// What becomes of a trusted friend who asks to be let into this player's
/// room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Joining {
    /// It is let in at once.
    #[default]
    LetIn,
    /// The user is asked, as about anyone.
    Ask,
}

impl Joining {
    /// Every choice, in the order Settings offers them.
    pub(super) const ALL: [Self; 2] = [Self::LetIn, Self::Ask];

    /// The choice in Settings.
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::LetIn => "Let them in",
            Self::Ask => "Ask me first",
        }
    }
}

impl Joining {
    const fn slug(self) -> &'static str {
        match self {
            Self::LetIn => "let-in",
            Self::Ask => "ask",
        }
    }
}

/// What the user chose of trusted friends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Choices {
    /// They see when this player has a room open.
    pub(super) shown: bool,
    pub(super) joining: Joining,
}

/// What holds when the choice that was made cannot be read: nothing is
/// shown, and nobody is let in unasked.
const UNREAD: Choices = Choices {
    shown: false,
    joining: Joining::Ask,
};

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// What the friends' thread tells.
    Told(Event),
    /// The app came in front of its user, or went.
    InFront(bool),
    /// Friends are to see when this player has a room open, or not.
    ShownChosen(bool),
    JoiningChosen(Joining),
    /// The friend is to be trusted no more, which the user is asked about.
    RemovePressed(FriendId),
    /// They are sure.
    RemoveConfirmed(FriendId),
    /// The user calls the friend so from now on; or, when it took another
    /// name, takes note of that one ([`Friend::claims`]).
    Called(FriendId, String),
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    choices: Choices,
    /// The friends, the one trusted first before the others.
    friends: Vec<Friend>,
    /// Who was let go of and is in the list on disk still.
    unwritten: Vec<Friend>,
    /// Those with a room open, the one that was seen first before the
    /// others, each with its invite.
    open: Vec<(FriendId, Invite)>,
    in_front: bool,
    /// Their rooms are on screen, as the friends' thread was last told.
    near: bool,
    /// The invite friends were last given to see.
    showing: Option<Invite>,
}

impl State {
    pub(super) fn choices(&self) -> Choices {
        self.choices
    }

    pub(super) fn friends(&self) -> &[Friend] {
        &self.friends
    }

    /// The friends who have a room open, by whom the user may be told of
    /// it: "Alex has a room open".
    pub(super) fn open(&self) -> impl Iterator<Item = &Friend> {
        self.open
            .iter()
            .filter_map(|(id, _)| self.friends.iter().find(|friend| friend.id == *id))
    }

    /// The invite to the friend's room, while it is open.
    pub(super) fn invite(&self, id: FriendId) -> Option<&Invite> {
        self.open.iter().find(|(open, _)| *open == id).map(|(_, invite)| invite)
    }

    /// Who the user let go of and is not off the list on disk, as that could
    /// not be written: they are no friends now, and it is tried again, but
    /// they would be if the app started anew. The user is told.
    pub(super) fn unwritten(&self) -> &[Friend] {
        &self.unwritten
    }

    /// Whether who asks to be let into this player's room is let in at once:
    /// a friend that proved it is one, when the user chose so.
    pub(super) fn lets_in(&self, friend: Option<Proven>) -> bool {
        self.choices.joining == Joining::LetIn
            && friend.is_some_and(|proven| {
                self.friends.iter().any(|friend| friend.id == proven.id())
            })
    }

    /// Who the person is that proved to be a friend, or did not and calls
    /// itself `name`.
    pub(super) fn known(&self, proven: Option<Proven>, name: &str) -> Known {
        if let Some(called) = proven.and_then(|proven| self.called(proven.id())) {
            return Known::Friend(called);
        }
        let name = alike(name);
        let sounds = |friend: &&Friend| {
            let names = std::iter::once(&friend.name).chain(&friend.claims);
            !name.is_empty() && names.into_iter().any(|known| alike(known) == name)
        };
        let friend = self.friends.iter().find(sounds);
        friend.and_then(|friend| self.called(friend.id)).map_or(Known::Stranger, Known::Alike)
    }

    /// What the friend is called on every screen: by the name it had when it
    /// was trusted, or the user gave it. One that calls itself otherwise now
    /// is "Alex (was Eve)" until the user took note, and of two that are
    /// called the same the one trusted later is "Alex (2)".
    pub(super) fn called(&self, id: FriendId) -> Option<String> {
        let mut taken: Vec<String> = Vec::new();
        for friend in &self.friends {
            let name = match friend.name.as_str() {
                "" => "Someone",
                name => name,
            };
            let name = match &friend.claims {
                Some(claims) => format!("{claims} (was {name})"),
                None => name.to_owned(),
            };
            let shown = std::iter::once(name.clone())
                .chain((2..).map(|n| format!("{name} ({n})")))
                .find(|shown| !taken.contains(&alike(shown)))?;
            if friend.id == id {
                return Some(shown);
            }
            taken.push(alike(&shown));
        }
        None
    }
}

/// What two names that look the same to who reads them past have in common:
/// neither case nor spaces nor marks that are not drawn tell them apart.
fn alike(name: &str) -> String {
    let name: String = name.chars().filter(|c| c.is_alphanumeric() || c.is_ascii_punctuation()).collect();
    name.to_lowercase()
}

impl State {
    pub(super) fn restored() -> Self {
        Self {
            choices: saved_at(&choices_path()),
            ..Self::default()
        }
    }

    pub(super) fn update(&mut self, message: Message) -> Vec<Effect> {
        match message {
            Message::Told(Event::Friends { friends, unwritten }) => {
                self.open.retain(|(id, _)| friends.iter().any(|friend| friend.id == *id));
                (self.friends, self.unwritten) = (friends, unwritten);
            }
            Message::Told(Event::Open { friend, invite }) => {
                match self.open.iter_mut().find(|(id, _)| *id == friend) {
                    Some((_, had)) => *had = invite,
                    // Not of one who was removed as it was looked at.
                    None if self.friends.iter().any(|known| known.id == friend) => {
                        self.open.push((friend, invite));
                    }
                    None => {}
                }
            }
            Message::Told(Event::Shut(friend)) => self.open.retain(|(id, _)| *id != friend),
            Message::InFront(in_front) if in_front != self.in_front => {
                self.in_front = in_front;
                // What was seen is not kept up meanwhile, and is looked for
                // anew.
                if !in_front {
                    self.open.clear();
                }
                return vec![Effect::Friends(Command::Look(in_front))];
            }
            Message::InFront(_) => {}
            Message::ShownChosen(shown) => {
                return self.choose(Choices { shown, ..self.choices });
            }
            Message::JoiningChosen(joining) => {
                return self.choose(Choices { joining, ..self.choices });
            }
            Message::RemovePressed(friend) => {
                let asks = |called| Effect::ConfirmFriendRemoval { friend, called };
                return self.called(friend).map(asks).into_iter().collect();
            }
            Message::RemoveConfirmed(friend) => {
                self.friends.retain(|known| known.id != friend);
                self.open.retain(|(id, _)| *id != friend);
                return vec![Effect::Friends(Command::Remove(friend))];
            }
            Message::Called(friend, name) => {
                return vec![Effect::Friends(Command::Call { friend, name })];
            }
        }
        Vec::new()
    }

    fn choose(&mut self, choices: Choices) -> Vec<Effect> {
        if choices == self.choices {
            return Vec::new();
        }
        self.choices = choices;
        vec![Effect::SaveFriendsChoices(choices)]
    }
}

/// Takes `message`. A friend that is in the room as it is removed is told
/// so there.
pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let told = match &message {
        Message::RemoveConfirmed(friend) => model.room.peer_of(*friend),
        _ => None,
    };
    let word = |peer| Effect::Room(room::Command::Trust { peer, word: Word::End });
    let mut effects: Vec<Effect> = told.map(word).into_iter().collect();
    effects.extend(model.friends.update(message));
    recognise(model);
    effects
}

/// Has the room show who of its people is a friend, and who only sounds
/// like one: once the room tells of anybody, or the friends are others.
pub(super) fn recognise(model: &mut Model) {
    let friends = &model.friends;
    model.room.recognise(|proven, name| friends.known(proven, name));
}

/// The room of `event`, when it says that this is not there any more, or
/// could not be joined, is offered as nobody's until it is seen again.
pub(super) fn sees_gone(model: &mut Model, event: &room::Event) -> Vec<Effect> {
    if event.session != model.room.session() || !event.heard.is_gone() {
        return Vec::new();
    }
    let Some(invite) = model.room.joined() else {
        return Vec::new();
    };
    let gone = model.friends.open.extract_if(.., |(_, open)| open == invite);
    gone.map(|(friend, _)| Effect::Friends(Command::Gone(friend))).collect()
}

/// Whether what the room's link tells is that a friend asks to be let in
/// whom the user wants let in at once: who that is. Not one the user turned
/// away from this very room.
pub(super) fn lets_in(model: &Model, event: &room::Event) -> Option<u64> {
    // What an earlier room tells late is of nobody in this one, whatever
    // number they have.
    if event.session != model.room.session() {
        return None;
    }
    let (Heard::Asked { peer, standing, .. } | Heard::Trust { peer, standing, .. }) = &event.heard else {
        return None;
    };
    let turned_out = standing.friend.is_some_and(|proven| model.room.turned_out(proven.id()));
    (model.friends.lets_in(standing.friend) && !turned_out).then_some(*peer)
}

/// Has friends see the room this player hosts for as long as it does and the
/// user wants them to, and their rooms asked after closely while they are on
/// screen.
pub(super) fn sync(model: &mut Model) -> Vec<Effect> {
    let near = model.friends.in_front && model.tabs.shows(tabs::Kind::Room);
    let was = std::mem::replace(&mut model.friends.near, near);
    let nears = (near != was).then_some(Effect::Friends(Command::Near(near)));
    nears.into_iter().chain(shows(model)).collect()
}

fn shows(model: &mut Model) -> Option<Effect> {
    let shown = model.friends.choices.shown;
    let room = model.room.invite().filter(|_| shown);
    if room == model.friends.showing.as_ref() {
        return None;
    }
    let room = room.cloned();
    model.friends.showing.clone_from(&room);
    Some(Effect::Friends(Command::Show(room)))
}

/// Has friends looked for while the app is open: on a computer as long as it
/// runs, on a phone while it is in front.
pub(super) fn bind(store: Store) {
    let looks = move |in_front| store.dispatch(super::Message::Friends(Message::InFront(in_front)));
    if cfg!(target_os = "android") {
        effect(move || looks(lifecycle() == Lifecycle::Active));
    } else {
        looks(true);
    }
}

/// Keeps `choices` for the next launch.
pub(super) fn save(choices: Choices) {
    if let Err(error) = save_to(&choices_path(), choices) {
        eprintln!("Friends' choices save failed: {error}");
    }
}

fn choices_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/friends-v1.txt")
}

fn saved_at(path: &Path) -> Choices {
    match load_from(path) {
        Ok(choices) => choices.unwrap_or_default(),
        Err(error) => {
            eprintln!("Friends' choices restore failed: {error}");
            UNREAD
        }
    }
}

fn load_from(path: &Path) -> StoreResult<Option<Choices>> {
    match fs::read_to_string(path) {
        Ok(contents) => parse(&contents).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn parse(contents: &str) -> StoreResult<Choices> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown friends' choices header".into());
    }
    let (mut shown, mut joining) = (None, None);
    for line in lines {
        match line.split_once('=') {
            Some(("rooms", "shown")) => shown = Some(true),
            Some(("rooms", "hidden")) => shown = Some(false),
            Some(("rooms", _)) => return Err("unknown choice for friends' view of rooms".into()),
            Some(("joining", slug)) => {
                let known = [Joining::LetIn, Joining::Ask];
                let choice = known.into_iter().find(|joining| joining.slug() == slug);
                joining = Some(choice.ok_or("unknown choice for a friend who joins")?);
            }
            _ => {}
        }
    }
    // One that was cut short says neither.
    match (shown, joining) {
        (Some(shown), Some(joining)) => Ok(Choices { shown, joining }),
        _ => Err("missing choices of friends".into()),
    }
}

fn save_to(path: &Path, choices: Choices) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let rooms = if choices.shown { "shown" } else { "hidden" };
    let joining = choices.joining.slug();
    fs::write(path, format!("{HEADER}\nrooms={rooms}\njoining={joining}\n"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::room::tests::hosting;
    use super::super::{update, Message as AppMessage};
    use super::*;
    use crate::app::room::Remark;
    use crate::platform::room::friends::test_friend;
    use crate::platform::room::test_invite;

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        update(app, AppMessage::Friends(message))
    }

    fn open(friend: &Friend) -> Message {
        Message::Told(Event::Open {
            friend: friend.id,
            invite: test_invite(),
        })
    }

    fn known(friends: Vec<Friend>) -> Message {
        Message::Told(Event::Friends {
            friends,
            unwritten: Vec::new(),
        })
    }

    fn show(room: Option<Invite>) -> Effect {
        Effect::Friends(Command::Show(room))
    }

    #[test]
    fn a_room_is_shown_only_while_it_is_hosted_and_the_user_wants_it() {
        let mut app = Model {
            room: hosting(),
            ..Model::default()
        };
        // What a room just opened tells its link, which is not of friends.
        let _ = send(&mut app, Message::InFront(false));
        assert_eq!(app.friends.showing, None, "off until it is turned on");

        let effects = send(&mut app, Message::ShownChosen(true));
        let chosen = Choices {
            shown: true,
            joining: Joining::LetIn,
        };
        assert_eq!(effects, [Effect::SaveFriendsChoices(chosen), show(Some(test_invite()))]);
        assert_eq!(send(&mut app, Message::ShownChosen(true)), []);
        let effects = send(&mut app, Message::ShownChosen(false));
        assert_eq!(effects.last(), Some(&show(None)));

        // As the app goes the room does, and friends are told before that
        // is waited for.
        let _ = send(&mut app, Message::ShownChosen(true));
        let effects = update(&mut app, AppMessage::Closing);
        let at = |wanted: &Effect| effects.iter().position(|effect| effect == wanted).unwrap();
        assert!(at(&show(None)) < at(&Effect::AwaitRoomLeft));
    }

    #[test]
    fn friends_rooms_are_told_until_they_close_or_the_friend_goes() {
        let mut app = Model::default();
        let (ada, sam) = (test_friend(1, "Ada"), test_friend(2, "Sam"));
        let _ = send(&mut app, open(&ada));
        assert_eq!(app.friends.open().count(), 0, "of nobody who is known");
        let both = vec![ada.clone(), sam.clone()];
        let _ = send(&mut app, known(both));
        for friend in [&ada, &sam, &ada] {
            assert_eq!(send(&mut app, open(friend)), []);
        }
        assert_eq!(app.friends.open().collect::<Vec<_>>(), [&ada, &sam]);
        assert_eq!(app.friends.invite(sam.id), Some(&test_invite()));

        let _ = send(&mut app, Message::Told(Event::Shut(ada.id)));
        assert_eq!(app.friends.open().collect::<Vec<_>>(), [&sam]);
        // Asked first, and then for good.
        let effects = send(&mut app, Message::RemovePressed(sam.id));
        let asks = Effect::ConfirmFriendRemoval {
            friend: sam.id,
            called: "Sam".to_owned(),
        };
        assert_eq!(effects, [asks]);
        let effects = send(&mut app, Message::RemoveConfirmed(sam.id));
        assert_eq!(effects, [Effect::Friends(Command::Remove(sam.id))]);
        assert_eq!(app.friends.open().count(), 0);
        assert_eq!(app.friends.friends(), [ada]);
    }

    #[test]
    fn nobody_is_looked_for_while_the_app_is_not_in_front() {
        let mut app = Model::default();
        let ada = test_friend(1, "Ada");
        let looks = |looks| [Effect::Friends(Command::Look(looks))];
        assert_eq!(send(&mut app, Message::InFront(true)), looks(true));
        assert_eq!(send(&mut app, Message::InFront(true)), []);
        let _ = send(&mut app, known(vec![ada.clone()]));
        let _ = send(&mut app, open(&ada));
        assert_eq!(send(&mut app, Message::InFront(false)), looks(false));
        assert_eq!(app.friends.open().count(), 0);
    }

    #[test]
    fn friends_rooms_are_asked_after_closely_only_while_they_are_on_screen() {
        let mut app = Model::default();
        let near = |near| Effect::Friends(Command::Near(near));
        let show = |kind| AppMessage::Tabs(tabs::Message::Open(kind));
        // The tab alone is not enough: the app may be behind another.
        assert!(!update(&mut app, show(tabs::Kind::Room)).contains(&near(true)));
        let effects = send(&mut app, Message::InFront(true));
        assert_eq!(effects, [Effect::Friends(Command::Look(true)), near(true)]);
        assert!(!send(&mut app, Message::InFront(true)).contains(&near(true)));
        assert!(update(&mut app, show(tabs::Kind::Settings)).contains(&near(false)));
        assert!(update(&mut app, show(tabs::Kind::Room)).contains(&near(true)));
        assert!(send(&mut app, Message::InFront(false)).contains(&near(false)));
    }

    #[test]
    fn only_a_friend_is_let_in_unasked_and_only_when_the_user_chose_so() {
        let mut app = Model::default();
        let ada = test_friend(1, "Ada");
        let _ = send(&mut app, known(vec![ada.clone()]));
        assert!(app.friends.lets_in(Some(Proven::test(ada.id))));
        assert!(!app.friends.lets_in(None));
        assert!(!app.friends.lets_in(Some(Proven::test(test_friend(2, "Ada").id))));
        let _ = send(&mut app, Message::JoiningChosen(Joining::Ask));
        assert!(!app.friends.lets_in(Some(Proven::test(ada.id))));
        let _ = send(&mut app, Message::JoiningChosen(Joining::LetIn));
        let _ = send(&mut app, Message::RemoveConfirmed(ada.id));
        assert!(!app.friends.lets_in(Some(Proven::test(ada.id))));
    }

    #[test]
    fn a_friend_is_called_what_it_was_and_no_two_are_called_the_same() {
        let mut app = Model::default();
        let mut eve = test_friend(2, "Eve");
        let friends = |eve: &Friend| {
            known(vec![
                test_friend(1, "Alex"),
                eve.clone(),
                test_friend(3, " a\u{200b}LEX"),
                test_friend(4, "Alex (2)"),
                test_friend(5, ""),
            ])
        };
        let called = |app: &Model| {
            let all = app.friends.friends().iter();
            all.map(|friend| app.friends.called(friend.id).unwrap()).collect::<Vec<_>>()
        };
        let _ = send(&mut app, friends(&eve));
        let third = " a\u{200b}LEX (2)";
        assert_eq!(called(&app), ["Alex", "Eve", third, "Alex (2) (2)", "Someone"]);
        // It took a friend's name: it is told apart until the user knows.
        eve.claims = Some("Alex".to_owned());
        let _ = send(&mut app, friends(&eve));
        assert_eq!(called(&app)[1], "Alex (was Eve)");
        let effects = send(&mut app, Message::Called(eve.id, "Alex".to_owned()));
        let call = Command::Call {
            friend: eve.id,
            name: "Alex".to_owned(),
        };
        assert_eq!(effects, [Effect::Friends(call)]);
        (eve.name, eve.claims) = ("Alex".to_owned(), None);
        let _ = send(&mut app, friends(&eve));
        assert_eq!(called(&app)[..2], ["Alex", "Alex (2)"]);
        assert_eq!(app.friends.called(test_friend(9, "").id), None);
    }

    #[test]
    fn a_removal_that_is_not_written_is_told_and_lets_nobody_in() {
        let mut app = Model::default();
        let ada = test_friend(1, "Ada");
        let _ = send(&mut app, known(vec![ada.clone()]));
        let told = Event::Friends {
            friends: Vec::new(),
            unwritten: vec![ada.clone()],
        };
        let _ = send(&mut app, Message::Told(told));
        assert_eq!(app.friends.unwritten(), std::slice::from_ref(&ada));
        assert!(!app.friends.lets_in(Some(Proven::test(ada.id))));
    }

    #[test]
    fn the_choices_round_trip_and_one_that_does_not_read_gives_nothing_away() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nested/friends.txt");
        let first = saved_at(&path);
        assert_eq!((first.shown, first.joining), (false, Joining::LetIn));
        for shown in [true, false] {
            for joining in Joining::ALL {
                let choices = Choices { shown, joining };
                save_to(&path, choices).unwrap();
                assert_eq!(saved_at(&path), choices);
            }
        }
        for broken in [
            "",
            "618player-friends-choices-v9\nrooms=shown\n",
            &format!("{HEADER}\nrooms=everyone\n"),
            &format!("{HEADER}\nrooms=shown\njoining=all\n"),
            &format!("{HEADER}\n"),
            &format!("{HEADER}\nrooms=shown\n"),
            &format!("{HEADER}\nrooms=shown\njoin"),
            &format!("{HEADER}\njoining=let-in\n"),
        ] {
            fs::write(&path, broken).unwrap();
            assert_eq!(saved_at(&path), UNREAD, "{broken:?}");
        }
        let later = format!("{HEADER}\nlater=thing\nrooms=hidden\njoining=let-in\n");
        assert_eq!(parse(&later).unwrap(), Choices::default());
    }

    /// Says `heard` to the room of this session.
    fn tell(app: &mut Model, session: u64, heard: Heard) -> Vec<Effect> {
        let event = room::Event { session, heard };
        update(app, AppMessage::Room(super::super::room::Message::Linked(event)))
    }

    fn asks(peer: u64, name: &str, friend: Option<&Friend>) -> Heard {
        Heard::Asked {
            peer,
            name: name.to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: standing(friend),
        }
    }

    fn standing(friend: Option<&Friend>) -> room::friends::Standing {
        room::friends::Standing {
            knows: true,
            friend: friend.map(|friend| Proven::test(friend.id)),
            ..room::friends::Standing::default()
        }
    }

    fn app_hosting(friends: Vec<Friend>) -> Model {
        let mut app = Model {
            room: hosting(),
            ..Model::default()
        };
        let _ = send(&mut app, known(friends));
        app
    }

    fn answers(effects: &[Effect]) -> Vec<(u64, bool)> {
        let answer = |effect: &Effect| match effect {
            Effect::Room(room::Command::Answer { peer, accepted }) => Some((*peer, *accepted)),
            _ => None,
        };
        effects.iter().filter_map(answer).collect()
    }

    const CALLED: Effect = Effect::Chime(crate::audio::Chime::JoinRequest);

    #[test]
    fn a_friend_comes_in_unasked_and_a_stranger_of_the_same_name_waits() {
        let ada = test_friend(1, "Ada");
        let mut app = app_hosting(vec![ada.clone()]);
        let effects = tell(&mut app, 1, asks(1, "Ada", None));
        assert!(effects.contains(&CALLED) && answers(&effects).is_empty());
        let [stranger] = app.room.asking() else { panic!("nobody waits") };
        let beware = Remark::Beware("Not recognized as your trusted friend Ada.".to_owned());
        assert_eq!(stranger.trust.remarks("Ada"), [beware]);

        // The friend is another, whatever it calls itself now, and rings
        // for no answer.
        let effects = tell(&mut app, 1, asks(2, "Zoe", Some(&ada)));
        assert!(!effects.contains(&CALLED));
        assert_eq!(answers(&effects), [(2, true)]);
        assert_eq!(app.room.guests()[0].called(), "Ada");
        assert_eq!(app.room.asking().len(), 1);

        // What an earlier room says late of its first guest is not of the
        // one who waits in this.
        let _ = tell(&mut app, 0, Heard::Trust { peer: 1, standing: standing(Some(&ada)), news: None });
        assert_eq!(app.room.asking().len(), 1);
        // Proved late, it is let in as it does.
        let proved = Heard::Trust { peer: 1, standing: standing(Some(&ada)), news: None };
        assert_eq!(answers(&tell(&mut app, 1, proved)), [(1, true)]);
    }

    #[test]
    fn a_friend_waits_where_the_user_chose_so_or_put_it_out_of_this_room() {
        let ada = test_friend(1, "Ada");
        let mut app = app_hosting(vec![ada.clone()]);
        let _ = tell(&mut app, 1, asks(1, "Ada", Some(&ada)));
        let _ = update(&mut app, AppMessage::Room(super::super::room::Message::RemovePressed(1)));
        let effects = tell(&mut app, 1, asks(2, "Ada", Some(&ada)));
        assert!(effects.contains(&CALLED) && answers(&effects).is_empty());

        let mut app = app_hosting(vec![ada.clone()]);
        let _ = send(&mut app, Message::JoiningChosen(Joining::Ask));
        let effects = tell(&mut app, 1, asks(1, "Ada", Some(&ada)));
        assert!(effects.contains(&CALLED) && answers(&effects).is_empty());
        // Someone who was a friend and is no more waits too.
        let mut app = app_hosting(Vec::new());
        assert!(answers(&tell(&mut app, 1, asks(1, "Ada", Some(&ada)))).is_empty());
        assert!(!app.room.asking()[0].trust.is_friend());
    }

    #[test]
    fn a_friend_removed_while_in_the_room_is_told_there_and_guests_hear_no_nickname() {
        let mut ada = test_friend(1, "Ada from work");
        ada.claims = Some("Bo".to_owned());
        let mut app = app_hosting(vec![ada.clone()]);
        let effects = tell(&mut app, 1, asks(4, "Bo", Some(&ada)));
        assert_eq!(app.room.guests()[0].called(), "Bo (was Ada from work)");
        let told = effects.iter().find_map(|effect| match effect {
            Effect::Room(room::Command::Tell(programme)) => Some(programme.people[0].name.clone()),
            _ => None,
        });
        assert_eq!(told.as_deref(), Some("Bo"));

        let effects = send(&mut app, Message::RemoveConfirmed(ada.id));
        let end = Effect::Room(room::Command::Trust { peer: 4, word: Word::End });
        assert_eq!(effects[..2], [end, Effect::Friends(Command::Remove(ada.id))]);
        assert_eq!(app.room.guests()[0].called(), "Bo");
    }

    #[test]
    fn a_room_joined_as_a_friends_is_told_to_be_another_hosts() {
        let (ada, sam) = (test_friend(1, "Ada"), test_friend(2, "Sam"));
        let joined = |host: Option<&Friend>| {
            let mut app = Model::default();
            let _ = send(&mut app, known(vec![ada.clone(), sam.clone()]));
            let _ = send(&mut app, open(&ada));
            let pressed = super::super::links::Message::FriendPressed(ada.id);
            let effects = update(&mut app, AppMessage::Links(pressed));
            let join = |effect: &Effect| matches!(effect, Effect::Room(room::Command::Join { .. }));
            assert!(effects.iter().any(join));
            let mut entered = room::Entered::test("Ada");
            entered.standing = standing(host);
            let effects = tell(&mut app, 1, Heard::Joined(Ok(entered)));
            assert!(effects.contains(&CALLED), "the user is told they are in");
            app
        };
        assert_eq!(joined(Some(&ada)).room.not_of(), None);
        assert_eq!(joined(Some(&sam)).room.not_of(), Some(ada.id));
        let app = joined(None);
        assert_eq!(app.room.not_of(), Some(ada.id));
        assert!(!app.room.host_trust().unwrap().is_friend());
    }

    #[test]
    fn a_friends_room_is_joined_from_another_room_only_once_the_user_says_so() {
        let ada = test_friend(1, "Ada");
        let mut app = app_hosting(vec![ada.clone()]);
        let other = Invite::read(&format!("618room1-{}{}", &test_invite().to_string()[9..73], "7".repeat(64)));
        let _ = send(&mut app, Message::Told(Event::Open { friend: ada.id, invite: other.unwrap() }));
        let pressed = super::super::links::Message::FriendPressed(ada.id);
        let _ = update(&mut app, AppMessage::Links(pressed));
        assert!(app.room.invite().is_some(), "still open");
        let asked = app.links.asked().unwrap();
        assert_eq!(asked.title(), "Close your room and join the room of \u{201c}Ada\u{201d}?");
        assert!(asked.says().is_empty(), "no link said it");
    }

    fn press(app: &mut Model, message: super::super::room::Message) -> Vec<Effect> {
        update(app, AppMessage::Room(message))
    }

    #[test]
    fn who_is_put_out_is_out_on_every_connection_and_a_friend_takes_two_places_at_most() {
        use super::super::room::Message as Room;

        let ada = test_friend(1, "Ada");
        let mut app = app_hosting(vec![ada.clone()]);
        for peer in [1, 2] {
            assert_eq!(answers(&tell(&mut app, 1, asks(peer, "Ada", Some(&ada)))), [(peer, true)]);
        }
        let out = |peer| Effect::Room(room::Command::Remove(peer));
        let inside = |app: &Model| app.room.guests().iter().map(|guest| guest.id).collect::<Vec<_>>();
        // A third takes the place of the first, which it lost, and so does one
        // that proves later who it is.
        let effects = tell(&mut app, 1, asks(3, "Ada", Some(&ada)));
        assert_eq!((answers(&effects), effects.contains(&out(1))), (vec![(3, true)], true));
        assert!(!effects.contains(&CALLED));
        assert_eq!(inside(&app), [2, 3]);
        let _ = tell(&mut app, 1, asks(4, "Zoe", None));
        let proved = Heard::Trust { peer: 4, standing: standing(Some(&ada)), news: None };
        let effects = tell(&mut app, 1, proved);
        assert_eq!((answers(&effects), effects.contains(&out(2))), (vec![(4, true)], true));
        assert_eq!(inside(&app), [3, 4]);

        let _ = tell(&mut app, 1, asks(5, "Bo", None));
        let effects = press(&mut app, Room::RemovePressed(4));
        assert!(effects.contains(&out(3)) && effects.contains(&out(4)));
        assert!(app.room.guests().is_empty());
        assert_eq!(app.room.asking().len(), 1, "who waits is somebody else");
        assert!(answers(&tell(&mut app, 1, asks(6, "Ada", Some(&ada)))).is_empty());

        // Turned away before the list had them as a friend, it counts too.
        let mut app = app_hosting(Vec::new());
        let _ = tell(&mut app, 1, asks(1, "Ada", Some(&ada)));
        let _ = press(&mut app, Room::DeclinePressed(1));
        let _ = send(&mut app, known(vec![ada.clone()]));
        assert!(answers(&tell(&mut app, 1, asks(2, "Ada", Some(&ada)))).is_empty());
    }

    #[test]
    fn a_host_that_comes_to_be_trusted_is_who_the_room_was_joined_for() {
        let ada = test_friend(1, "Ada");
        let mut app = Model::default();
        let _ = send(&mut app, known(vec![ada.clone()]));
        let _ = send(&mut app, open(&ada));
        let pressed = super::super::links::Message::FriendPressed(ada.id);
        let _ = update(&mut app, AppMessage::Links(pressed));
        let _ = tell(&mut app, 1, Heard::Joined(Ok(room::Entered::test("Ada"))));
        assert_eq!(app.room.not_of(), Some(ada.id));
        let trusted = Heard::Trust {
            peer: room::HOST_PEER,
            standing: standing(Some(&ada)),
            news: None,
        };
        let _ = tell(&mut app, 1, trusted);
        assert_eq!(app.room.not_of(), None);
    }

    #[test]
    fn a_press_on_its_way_to_another_row_lets_nobody_in_and_trusts_nobody() {
        use super::super::room::Message as Room;

        let mut app = app_hosting(Vec::new());
        let _ = tell(&mut app, 1, asks(1, "Ada", None));
        let _ = tell(&mut app, 1, asks(2, "Bo", None));
        assert!(!app.room.is_settled(1));
        assert!(answers(&press(&mut app, Room::AcceptPressed(1))).is_empty());
        super::super::settle_rows(&mut app);
        // Who comes after moves nobody before.
        let _ = tell(&mut app, 1, asks(3, "Cy", None));
        assert!(app.room.is_settled(1) && !app.room.is_settled(3));
        assert_eq!(answers(&press(&mut app, Room::AcceptPressed(1))), [(1, true)]);
        // The second press of a double click is where Bo is now.
        assert!(answers(&press(&mut app, Room::AcceptPressed(2))).is_empty());
        // A no is taken at any time.
        assert_eq!(answers(&press(&mut app, Room::DeclinePressed(2))), [(2, false)]);

        // Trust in the menu of a row that moved slides under no finger.
        let says = |word| Effect::Room(room::Command::Trust { peer: 1, word });
        assert!(!app.room.is_settled(1));
        assert!(press(&mut app, Room::TrustPressed(1, Word::Trust)).contains(&says(Word::Trust)));

        super::super::settle_rows(&mut app);
        let mut wishes = standing(None);
        wishes.wished = true;
        let _ = tell(&mut app, 1, Heard::Trust { peer: 1, standing: wishes, news: None });
        assert!(!press(&mut app, Room::TrustPressed(1, Word::Trust)).contains(&says(Word::Trust)));
        super::super::settle_rows(&mut app);
        assert!(press(&mut app, Room::TrustPressed(1, Word::Trust)).contains(&says(Word::Trust)));
    }

    #[test]
    fn a_friend_that_asks_while_it_is_in_the_room_is_said_to_be() {
        use super::super::room::Message as Room;

        let ada = test_friend(1, "Ada");
        let mut app = app_hosting(vec![ada.clone()]);
        let _ = send(&mut app, Message::JoiningChosen(Joining::Ask));
        let _ = tell(&mut app, 1, asks(1, "Ada", Some(&ada)));
        assert!(!app.room.asks_again(&app.room.asking()[0]));
        super::super::settle_rows(&mut app);
        let _ = press(&mut app, Room::AcceptPressed(1));
        let _ = tell(&mut app, 1, asks(2, "Ada", Some(&ada)));
        let _ = tell(&mut app, 1, asks(3, "Ada", None));
        let again = |app: &Model| app.room.asking().iter().map(|person| app.room.asks_again(person)).collect::<Vec<_>>();
        assert_eq!(again(&app), [true, false]);
    }

    #[test]
    fn a_friends_room_that_is_gone_or_was_not_come_into_is_not_offered() {
        let ada = test_friend(1, "Ada");
        let joins = |last: Heard| {
            let mut app = Model::default();
            let _ = send(&mut app, known(vec![ada.clone()]));
            let _ = send(&mut app, open(&ada));
            let pressed = super::super::links::Message::FriendPressed(ada.id);
            let _ = update(&mut app, AppMessage::Links(pressed));
            if matches!(last, Heard::Ended(_)) {
                let _ = tell(&mut app, 1, Heard::Joined(Ok(room::Entered::test("Ada"))));
            }
            assert_eq!(app.friends.open().count(), 1);
            // What another room tells late is not of this one.
            let _ = tell(&mut app, 0, last.clone());
            assert_eq!(app.friends.open().count(), 1);
            let effects = tell(&mut app, 1, last);
            let gone = effects.contains(&Effect::Friends(Command::Gone(ada.id)));
            assert_eq!(gone, app.friends.open().count() == 0);
            // Seen again, it is offered again.
            let _ = send(&mut app, open(&ada));
            assert_eq!(app.friends.open().count(), 1);
            gone
        };
        assert!(joins(Heard::Ended("The host closed the room.".to_owned())));
        assert!(joins(Heard::Joined(Err("The room could not be reached.".to_owned()))));
        // Out of a room that goes on, they may come back.
        assert!(!joins(Heard::Ended("The connection to the room was lost.".to_owned())));
    }
}
