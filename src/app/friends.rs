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

use super::{Effect, Model, Store};
use crate::platform::room::friends::{Command, Event, Friend, FriendId};
use crate::platform::room::Invite;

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

#[allow(dead_code, reason = "Settings offers neither choice yet")]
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
    #[allow(dead_code, reason = "Settings offers neither choice yet")]
    ShownChosen(bool),
    #[allow(dead_code, reason = "Settings offers neither choice yet")]
    JoiningChosen(Joining),
    /// The friend is to be trusted no more.
    #[allow(dead_code, reason = "no screen lists friends yet")]
    RemovePressed(FriendId),
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    choices: Choices,
    /// The friends, the one trusted first before the others.
    friends: Vec<Friend>,
    /// Those with a room open, the one that was seen first before the
    /// others, each with its invite.
    open: Vec<(FriendId, Invite)>,
    in_front: bool,
    /// The invite friends were last given to see.
    showing: Option<Invite>,
}

#[allow(dead_code, reason = "no screen and no room knows friends yet")]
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

    /// Whether who asks to be let into this player's room is let in at once:
    /// a friend that proved it is one (`friend`), when the user chose so.
    pub(super) fn lets_in(&self, friend: Option<FriendId>) -> bool {
        self.choices.joining == Joining::LetIn
            && friend.is_some_and(|id| self.friends.iter().any(|friend| friend.id == id))
    }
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
            Message::Told(Event::Friends(friends)) => {
                self.open.retain(|(id, _)| friends.iter().any(|friend| friend.id == *id));
                self.friends = friends;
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
                self.friends.retain(|known| known.id != friend);
                self.open.retain(|(id, _)| *id != friend);
                return vec![Effect::Friends(Command::Remove(friend))];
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

/// Has friends see the room this player hosts for as long as it does and the
/// user wants them to.
pub(super) fn sync(model: &mut Model) -> Option<Effect> {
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
    let mut choices = Choices::default();
    for line in lines {
        match line.split_once('=') {
            Some(("rooms", "shown")) => choices.shown = true,
            Some(("rooms", "hidden")) => choices.shown = false,
            Some(("joining", slug)) => {
                choices.joining = [Joining::LetIn, Joining::Ask]
                    .into_iter()
                    .find(|joining| joining.slug() == slug)
                    .ok_or("unknown choice for a friend who joins")?;
            }
            Some(("rooms", _)) => return Err("unknown choice for friends' view of rooms".into()),
            _ => {}
        }
    }
    Ok(choices)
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
        let _ = send(&mut app, Message::Told(Event::Friends(both)));
        for friend in [&ada, &sam, &ada] {
            assert_eq!(send(&mut app, open(friend)), []);
        }
        assert_eq!(app.friends.open().collect::<Vec<_>>(), [&ada, &sam]);
        assert_eq!(app.friends.invite(sam.id), Some(&test_invite()));

        let _ = send(&mut app, Message::Told(Event::Shut(ada.id)));
        assert_eq!(app.friends.open().collect::<Vec<_>>(), [&sam]);
        let effects = send(&mut app, Message::RemovePressed(sam.id));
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
        let _ = send(&mut app, Message::Told(Event::Friends(vec![ada.clone()])));
        let _ = send(&mut app, open(&ada));
        assert_eq!(send(&mut app, Message::InFront(false)), looks(false));
        assert_eq!(app.friends.open().count(), 0);
    }

    #[test]
    fn only_a_friend_is_let_in_unasked_and_only_when_the_user_chose_so() {
        let mut app = Model::default();
        let ada = test_friend(1, "Ada");
        let _ = send(&mut app, Message::Told(Event::Friends(vec![ada.clone()])));
        assert!(app.friends.lets_in(Some(ada.id)));
        assert!(!app.friends.lets_in(None));
        assert!(!app.friends.lets_in(Some(test_friend(2, "Ada").id)));
        let _ = send(&mut app, Message::JoiningChosen(Joining::Ask));
        assert!(!app.friends.lets_in(Some(ada.id)));
        let _ = send(&mut app, Message::JoiningChosen(Joining::LetIn));
        let _ = send(&mut app, Message::RemovePressed(ada.id));
        assert!(!app.friends.lets_in(Some(ada.id)));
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
        ] {
            fs::write(&path, broken).unwrap();
            assert_eq!(saved_at(&path), UNREAD, "{broken:?}");
        }
        assert_eq!(parse(&format!("{HEADER}\nlater=thing\n")).unwrap(), Choices::default());
    }
}
