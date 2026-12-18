//! A room: one player hosts it, and the friends it lets in see who is in it
//! and what plays there, which stays with them as what was played: a
//! history to look back in, kept from launch to launch. The host opens the
//! room and sends its invite; whoever has the invite asks to be let in, and
//! is in once the host accepts. A guest that plays nothing of its own has
//! its playback bar show what plays in the room, under the cover the host
//! shows of it. Hearing what plays comes later.
//!
//! The room's link ([`crate::platform::room`]) carries it between players,
//! off the UI thread: an update asks it ([`Command`]) and what it tells
//! comes back ([`Event`]), each room under a session number of its own, so
//! that what an earlier room still tells is passed over.

mod name;
mod played;

use nsh_core::prelude::SharedString;

use super::playback::Transport;
use super::{Effect, Model};
use crate::library::Track;
use crate::platform::room::{Command, Event, Heard, Invite, Programme, Song};

/// The tracks kept of what was played in the rooms this player was in, and
/// the people a room's guests are told of.
const MOST_PLAYED: usize = 200;
const MOST_PEOPLE: usize = 16;
/// The characters kept of what a player calls itself, of a track's name or
/// one of its tags, and of why a room ended.
const MOST_NAME: usize = 40;
const MOST_TITLE: usize = 200;
const MOST_SAID: usize = 200;

const NOT_AN_INVITE: &str = "That is not a join code.";
/// What a player that gave no name is called.
const NAMELESS: &str = "Someone";

/// A player in a room that is not this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Person {
    /// What the link calls its connection, while it lasts.
    pub(super) id: u64,
    pub(super) name: String,
}

impl Song {
    fn of(track: &Track) -> Self {
        let tag = |tag: &Option<String>| kept(tag.as_deref().unwrap_or_default(), MOST_TITLE);
        Self {
            title: kept(&track.title, MOST_TITLE),
            artist: tag(&track.artist),
            album: tag(&track.album),
            year: track.year,
        }
    }
}

impl Programme {
    /// What another player told, no longer than this one tells.
    fn kept(self) -> Self {
        let song = |song: Song| Song {
            title: kept(&song.title, MOST_TITLE),
            artist: kept(&song.artist, MOST_TITLE),
            album: kept(&song.album, MOST_TITLE),
            year: song.year,
        };
        let people = self.people.iter().take(MOST_PEOPLE);
        Self {
            playing: self.playing.map(song),
            people: people.map(|name| called(&kept(name, MOST_NAME))).collect(),
        }
    }
}

/// What the Room tab does, and what the room's link tells.
#[derive(Debug, Clone)]
pub(super) enum Message {
    /// What this player calls itself in a room, as typed.
    Named(String),
    /// A room of this player's is to be opened.
    CreatePressed,
    /// What was pasted is to be read as an invite, and its room joined.
    JoinPressed(String),
    /// The person asking is to be let in.
    AcceptPressed(u64),
    /// The person asking is to be turned away.
    DeclinePressed(u64),
    /// The guest is to be put out of the room.
    RemovePressed(u64),
    /// This player's room is to be closed, the room it is in left, or the
    /// room it waits for given up.
    LeavePressed,
    /// What was played in the rooms this player was in is to be forgotten.
    ClearPlayedPressed,
    /// The cover of the track of this id was read for the guests of this
    /// player's room: a JPEG as a room shows one, or none.
    CoverRead { track: i64, cover: Option<Vec<u8>> },
    Linked(Event),
}

/// Where this player is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    Outside,
    /// A room of its own is being opened.
    Opening,
    Hosting,
    /// The host of a room is being asked.
    Asking,
    Guest,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Place {
    #[default]
    Outside,
    Opening,
    Hosting {
        invite: Invite,
        /// Who showed the invite and waits for the host's word, the first
        /// to ask first.
        asking: Vec<Person>,
        /// Who the host let in, in that order.
        guests: Vec<Person>,
        /// What the link was last given to tell the guests.
        told: Option<Programme>,
        /// The track whose cover the guests are shown, or will be once
        /// it is read; none while nothing plays.
        covered: Option<i64>,
    },
    Asking,
    Guest {
        /// What the host is called.
        host: String,
        told: Programme,
        /// The cover the host shows of what plays, as a `data:` URI.
        cover: Option<SharedString>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct State {
    place: Place,
    /// Why this player is outside: what kept the last room from being
    /// opened or joined, or ended it.
    said: Option<String>,
    /// What names the room last opened or joined to the link.
    session: u64,
    /// What this player calls itself in a room, as typed.
    name: String,
    /// The name the next launch starts with.
    saved_name: String,
    /// What played in the rooms this player was a guest of, the last
    /// first: what its hosts told, a track once however long it played.
    played: Vec<Song>,
    /// Whether what played changed since it was given out to be kept.
    played_changed: bool,
}

impl State {
    /// Outside, under the name the last run had and with what had played
    /// in the rooms it was in.
    pub(super) fn restored() -> Self {
        let name = name::saved();
        Self {
            saved_name: name.clone(),
            name,
            played: played::saved(),
            ..Self::default()
        }
    }

    pub(super) fn stage(&self) -> Stage {
        match self.place {
            Place::Outside => Stage::Outside,
            Place::Opening => Stage::Opening,
            Place::Hosting { .. } => Stage::Hosting,
            Place::Asking => Stage::Asking,
            Place::Guest { .. } => Stage::Guest,
        }
    }

    pub(super) fn said(&self) -> Option<&str> {
        self.said.as_deref()
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// The invite to the room this player hosts.
    pub(super) fn invite(&self) -> Option<&Invite> {
        match &self.place {
            Place::Hosting { invite, .. } => Some(invite),
            _ => None,
        }
    }

    /// Who asks to be let into the room this player hosts.
    pub(super) fn asking(&self) -> &[Person] {
        match &self.place {
            Place::Hosting { asking, .. } => asking,
            _ => &[],
        }
    }

    /// Who is in the room this player hosts.
    pub(super) fn guests(&self) -> &[Person] {
        match &self.place {
            Place::Hosting { guests, .. } => guests,
            _ => &[],
        }
    }

    /// What the host of the room this player is a guest of is called.
    pub(super) fn host(&self) -> Option<&str> {
        match &self.place {
            Place::Guest { host, .. } => Some(host),
            _ => None,
        }
    }

    /// What the guests of the room this player is a guest of are called,
    /// itself among them.
    pub(super) fn listeners(&self) -> &[String] {
        match &self.place {
            Place::Guest { told, .. } => &told.people,
            _ => &[],
        }
    }

    /// What plays in the room this player is a guest of.
    pub(super) fn playing(&self) -> Option<&Song> {
        match &self.place {
            Place::Guest { told, .. } => told.playing.as_ref(),
            _ => None,
        }
    }

    /// The cover of what plays in the room this player is a guest of, as a
    /// `data:` URI: none until the host shows it, and for a track without.
    pub(super) fn cover(&self) -> Option<&SharedString> {
        match &self.place {
            Place::Guest { cover, .. } => cover.as_ref(),
            _ => None,
        }
    }

    /// What played in the rooms this player was a guest of, the last first.
    pub(super) fn played(&self) -> &[Song] {
        &self.played
    }

    /// Takes `message`. What is pressed counts where the tab shows it;
    /// anything else is too late and changes nothing. What played is given
    /// out to be kept for the next launch whenever it changed.
    pub(super) fn update(&mut self, message: Message) -> Vec<Effect> {
        let mut effects = self.handle(message);
        if std::mem::take(&mut self.played_changed) {
            effects.push(Effect::SaveRoomPlayed(self.played.clone()));
        }
        effects
    }

    fn handle(&mut self, message: Message) -> Vec<Effect> {
        let answer = |peer, accepted| vec![Effect::Room(Command::Answer { peer, accepted })];
        match (message, &mut self.place) {
            (Message::Named(typed), _) => self.name = kept(&typed, MOST_NAME),
            (Message::CreatePressed, Place::Outside) => {
                self.place = Place::Opening;
                return self.enter(|session, name| Command::Open { session, name });
            }
            (Message::JoinPressed(pasted), Place::Outside) => match Invite::read(&pasted) {
                Some(invite) => {
                    self.place = Place::Asking;
                    return self.enter(|session, name| Command::Join {
                        session,
                        invite,
                        name,
                    });
                }
                None => self.said = Some(NOT_AN_INVITE.to_owned()),
            },
            (
                Message::LeavePressed,
                Place::Opening | Place::Hosting { .. } | Place::Asking | Place::Guest { .. },
            ) => {
                self.leave(None);
                return vec![Effect::Room(Command::Leave)];
            }
            (Message::AcceptPressed(peer), Place::Hosting { asking, guests, .. }) => {
                if let Some(index) = asking.iter().position(|person| person.id == peer) {
                    guests.push(asking.remove(index));
                    return answer(peer, true);
                }
            }
            (Message::DeclinePressed(peer), Place::Hosting { asking, .. }) => {
                if let Some(index) = asking.iter().position(|person| person.id == peer) {
                    asking.remove(index);
                    return answer(peer, false);
                }
            }
            (Message::RemovePressed(peer), Place::Hosting { guests, .. }) => {
                if let Some(index) = guests.iter().position(|person| person.id == peer) {
                    guests.remove(index);
                    return vec![Effect::Room(Command::Remove(peer))];
                }
            }
            (Message::ClearPlayedPressed, place) => {
                // What plays now has not played out: it stays.
                let playing = match place {
                    Place::Guest { told, .. } => told.playing.clone(),
                    _ => None,
                };
                let left: Vec<Song> = playing.into_iter().collect();
                self.played_changed = self.played != left;
                self.played = left;
            }
            (Message::CoverRead { track, cover }, Place::Hosting { covered, .. }) => {
                // Read for a track that plays no more, it is nobody's; and
                // a track without one has had its last one taken down.
                if *covered == Some(track) && cover.is_some() {
                    return vec![Effect::Room(Command::Show(cover))];
                }
            }
            (Message::Linked(Event { session, heard }), _) if session == self.session => {
                self.hear(heard);
            }
            _ => {}
        }
        Vec::new()
    }

    /// Starts the next session, with what was said of the last one gone
    /// and this player's name kept for the next launch when it changed:
    /// what `command` asks of the link under the session's number and the
    /// name.
    fn enter(&mut self, command: impl FnOnce(u64, String) -> Command) -> Vec<Effect> {
        self.said = None;
        self.session += 1;
        let mut effects = Vec::new();
        if self.name != self.saved_name {
            self.saved_name.clone_from(&self.name);
            effects.push(Effect::SaveRoomName(self.name.clone()));
        }
        effects.push(Effect::Room(command(self.session, called(&self.name))));
        effects
    }

    /// What the link tells of this session's room. An answer counts only
    /// while it is waited for, and what a room tells only in it.
    fn hear(&mut self, heard: Heard) {
        match (heard, &mut self.place) {
            (Heard::Opened(Ok(invite)), Place::Opening) => {
                self.place = Place::Hosting {
                    invite,
                    asking: Vec::new(),
                    guests: Vec::new(),
                    told: None,
                    covered: None,
                };
            }
            (Heard::Joined(Ok(host)), Place::Asking) => {
                self.place = Place::Guest {
                    host: called(&kept(&host, MOST_NAME)),
                    told: Programme::default(),
                    cover: None,
                };
            }
            (Heard::Opened(Err(why)), Place::Opening)
            | (Heard::Joined(Err(why)), Place::Asking)
            | (Heard::Ended(why), Place::Guest { .. }) => {
                self.leave(Some(kept(&why, MOST_SAID)));
            }
            (Heard::Asked { peer, name }, Place::Hosting { asking, guests, .. }) => {
                let known = |known: &Person| known.id == peer;
                if !asking.iter().any(known) && !guests.iter().any(known) {
                    asking.push(Person {
                        id: peer,
                        name: called(&kept(&name, MOST_NAME)),
                    });
                }
            }
            (Heard::Left(peer), Place::Hosting { asking, guests, .. }) => {
                asking.retain(|person| person.id != peer);
                guests.retain(|person| person.id != peer);
            }
            (Heard::Shown(shown), Place::Guest { cover, .. }) => {
                let uri = |jpeg: Vec<u8>| crate::library::jpeg_data_uri(&jpeg).into();
                *cover = shown.map(uri);
            }
            (Heard::Told(programme), Place::Guest { told, cover, .. }) => {
                let programme = programme.kept();
                // The cover was the last track's: the next one's is shown
                // once this one is told.
                if programme.playing != told.playing {
                    *cover = None;
                }
                *told = programme;
                // What plays joins what was played as it starts.
                if let Some(song) = &told.playing
                    && self.played.first() != Some(song)
                {
                    self.played.insert(0, song.clone());
                    self.played.truncate(MOST_PLAYED);
                    self.played_changed = true;
                }
            }
            _ => {}
        }
    }

    fn leave(&mut self, said: Option<String>) {
        self.place = Place::Outside;
        self.said = said;
    }

    /// The app is about to go: the room this player opens, hosts, asks to
    /// be let into or is in is left, so that the link tells the others now.
    pub(super) fn close(&mut self) -> Vec<Effect> {
        self.update(Message::LeavePressed)
    }

    /// Has the link tell the guests `now`, when this player hosts and it
    /// is not what the link was last given.
    fn tell(&mut self, now: Programme) -> Option<Effect> {
        let Place::Hosting { told, .. } = &mut self.place else {
            return None;
        };
        if told.as_ref() == Some(&now) {
            return None;
        }
        *told = Some(now.clone());
        Some(Effect::Room(Command::Tell(now)))
    }

    /// Takes `track` to be the one whose cover the guests are shown, when
    /// this player hosts: whether it was another, or none, until now.
    fn show(&mut self, track: Option<i64>) -> bool {
        match &mut self.place {
            Place::Hosting { covered, .. } if *covered != track => {
                *covered = track;
                true
            }
            _ => false,
        }
    }
}

/// Has the room this player hosts told what plays now and who is in it,
/// when either changed: the link tells who is in, and who is let in later.
/// When what plays is another track, the cover of the last one is taken
/// down at once and its own read for the guests ([`Message::CoverRead`]).
pub(super) fn sync(model: &mut Model) -> Vec<Effect> {
    if model.room.stage() != Stage::Hosting {
        return Vec::new();
    }
    let guests = model.room.guests().iter();
    let now = Programme {
        playing: model.current_track().map(Song::of),
        people: guests.map(|guest| guest.name.clone()).collect(),
    };
    // What plays is told before its cover is shown.
    let mut effects: Vec<Effect> = model.room.tell(now).into_iter().collect();
    let track = model.current_track().map(|track| track.id);
    if model.room.show(track) {
        effects.push(Effect::Room(Command::Show(None)));
        effects.extend(model.current_track().map(|track| Effect::LoadRoomCover {
            track: track.id,
            path: track.path.clone(),
        }));
    }
    effects
}

/// What plays in the room this player is a guest of, when its playback bar
/// is to show it in place of a track of its own: while this player plays
/// nothing itself. Its cover is [`State::cover`].
pub(super) fn showing(model: &Model) -> Option<&Song> {
    if model.playback.transport() == Transport::Playing {
        return None;
    }
    model.room.playing()
}

/// Keeps what this player calls itself for the next launch.
pub(super) fn save_name(name: &str) {
    name::save(name);
}

/// Keeps what played in the rooms this player was in for the next launch.
pub(super) fn save_played(played: &[Song]) {
    played::save(played);
}

/// What a player wrote, as this one shows it: on one line, and no longer
/// than `most` characters.
fn kept(written: &str, most: usize) -> String {
    written
        .chars()
        .filter(|c| !c.is_control())
        .take(most)
        .collect()
}

/// What a player that calls itself `name` is called: [`NAMELESS`] when
/// that is nothing.
fn called(name: &str) -> String {
    match name.trim() {
        "" => NAMELESS.to_owned(),
        name => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::room::test_invite as invite;

    fn open(session: u64, name: &str) -> Effect {
        Effect::Room(Command::Open {
            session,
            name: name.to_owned(),
        })
    }

    fn join(session: u64, name: &str) -> Effect {
        Effect::Room(Command::Join {
            session,
            invite: invite(),
            name: name.to_owned(),
        })
    }

    /// What the link tells of the room `session` names.
    fn linked(session: u64, heard: Heard) -> Message {
        Message::Linked(Event { session, heard })
    }

    /// Tells `room` what the link heard of its session, which asks nothing
    /// of the link: at most, what played is kept.
    fn hear(room: &mut State, heard: Heard) {
        let session = room.session;
        let effects = room.update(linked(session, heard));
        let kept = |effect: &Effect| matches!(effect, Effect::SaveRoomPlayed(_));
        assert!(effects.iter().all(kept), "{effects:?}");
    }

    /// What `effects` keep of what played, by name.
    fn kept_titles(effects: &[Effect]) -> Option<Vec<&str>> {
        effects.iter().find_map(|effect| match effect {
            Effect::SaveRoomPlayed(played) => Some(titles(played)),
            _ => None,
        })
    }

    fn asked(peer: u64, name: &str) -> Heard {
        Heard::Asked {
            peer,
            name: name.to_owned(),
        }
    }

    fn hosting() -> State {
        let mut room = State::default();
        assert_eq!(room.update(Message::CreatePressed), [open(1, NAMELESS)]);
        hear(&mut room, Heard::Opened(Ok(invite())));
        room
    }

    fn guest() -> State {
        let mut room = State::default();
        let _ = room.update(Message::JoinPressed(invite().to_string()));
        hear(&mut room, Heard::Joined(Ok("Studio".to_owned())));
        room
    }

    fn names(people: &[Person]) -> Vec<&str> {
        people.iter().map(|person| person.name.as_str()).collect()
    }

    fn song(title: &str) -> Song {
        Song {
            title: title.to_owned(),
            artist: "Someone".to_owned(),
            album: "Songs".to_owned(),
            year: Some(1997),
        }
    }

    fn programme(playing: &str, people: &[&str]) -> Programme {
        Programme {
            playing: Some(song(playing)),
            people: people.iter().map(|&name| name.to_owned()).collect(),
        }
    }

    fn titles(songs: &[Song]) -> Vec<&str> {
        songs.iter().map(|song| song.title.as_str()).collect()
    }

    fn told(room: &State) -> Programme {
        match &room.place {
            Place::Guest { told, .. } => told.clone(),
            _ => panic!("not a guest"),
        }
    }

    #[test]
    fn a_room_is_opened_once_and_closed_by_its_host() {
        let mut room = State::default();
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.update(Message::CreatePressed), [open(1, NAMELESS)]);
        assert_eq!(room.stage(), Stage::Opening);
        // Pressed again, or an invite pasted, while it opens.
        assert_eq!(room.update(Message::CreatePressed), []);
        assert_eq!(room.update(Message::JoinPressed(invite().to_string())), []);
        assert_eq!(room.stage(), Stage::Opening);

        hear(&mut room, Heard::Opened(Ok(invite())));
        assert_eq!(room.stage(), Stage::Hosting);
        assert_eq!(room.invite(), Some(&invite()));

        let left = [Effect::Room(Command::Leave)];
        assert_eq!(room.update(Message::LeavePressed), left);
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.invite(), None);
        assert_eq!(room.said(), None);
        // Nothing is left to leave.
        assert_eq!(room.update(Message::LeavePressed), []);
    }

    #[test]
    fn a_room_that_did_not_open_says_why_until_the_next_is_asked_for() {
        let mut room = State::default();
        let _ = room.update(Message::CreatePressed);
        hear(&mut room, Heard::Opened(Err("No network.".to_owned())));
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.said(), Some("No network."));

        assert_eq!(room.update(Message::CreatePressed), [open(2, NAMELESS)]);
        assert_eq!(room.said(), None);
        // The wait for it is given up: the link is told, and its answer
        // then is no longer waited for.
        let left = [Effect::Room(Command::Leave)];
        assert_eq!(room.update(Message::LeavePressed), left);
        hear(&mut room, Heard::Opened(Ok(invite())));
        assert_eq!(room.stage(), Stage::Outside);
    }

    #[test]
    fn what_an_earlier_room_still_tells_is_passed_over() {
        let mut room = hosting();
        let _ = room.update(Message::LeavePressed);
        assert_eq!(room.update(Message::CreatePressed), [open(2, NAMELESS)]);

        // The first room's, late: its answer, and someone at its door.
        assert_eq!(room.update(linked(1, Heard::Opened(Ok(invite())))), []);
        assert_eq!(room.stage(), Stage::Opening);
        hear(&mut room, Heard::Opened(Ok(invite())));
        assert_eq!(room.update(linked(1, asked(1, "Ada"))), []);
        assert!(room.asking().is_empty());
        hear(&mut room, asked(1, "Bo"));
        assert_eq!(names(room.asking()), ["Bo"]);
    }

    #[test]
    fn whoever_shows_the_invite_waits_for_the_host_to_accept_or_decline() {
        let answer = |peer, accepted| [Effect::Room(Command::Answer { peer, accepted })];

        let mut room = hosting();
        hear(&mut room, asked(1, "Ada"));
        hear(&mut room, asked(2, "Bo"));
        // Asked twice over one connection.
        hear(&mut room, asked(1, "Ada"));
        assert_eq!(names(room.asking()), ["Ada", "Bo"]);
        assert!(room.guests().is_empty());

        assert_eq!(room.update(Message::AcceptPressed(2)), answer(2, true));
        assert_eq!(names(room.asking()), ["Ada"]);
        assert_eq!(names(room.guests()), ["Bo"]);
        // Who is in does not ask again, and nobody is let in unasked or
        // twice.
        hear(&mut room, asked(2, "Bo"));
        assert_eq!(room.update(Message::AcceptPressed(7)), []);
        assert_eq!(room.update(Message::AcceptPressed(2)), []);
        assert_eq!(names(room.asking()), ["Ada"]);
        assert_eq!(names(room.guests()), ["Bo"]);

        assert_eq!(room.update(Message::DeclinePressed(1)), answer(1, false));
        assert_eq!(room.update(Message::DeclinePressed(1)), []);
        assert!(room.asking().is_empty());
        assert_eq!(names(room.guests()), ["Bo"]);
    }

    #[test]
    fn a_guest_goes_when_removed_or_gone_and_everyone_with_the_room() {
        let mut room = hosting();
        for (peer, name) in [(1, "Ada"), (2, "Bo"), (3, "Cy")] {
            hear(&mut room, asked(peer, name));
        }
        let _ = room.update(Message::AcceptPressed(1));
        let _ = room.update(Message::AcceptPressed(2));

        let removed = [Effect::Room(Command::Remove(1))];
        assert_eq!(room.update(Message::RemovePressed(1)), removed);
        // Only a guest is removed: who asks is declined.
        assert_eq!(room.update(Message::RemovePressed(3)), []);
        assert_eq!(names(room.guests()), ["Bo"]);
        hear(&mut room, Heard::Left(2));
        hear(&mut room, Heard::Left(3));
        assert!(room.guests().is_empty());
        assert!(room.asking().is_empty());

        hear(&mut room, asked(4, "Di"));
        let _ = room.update(Message::LeavePressed);
        assert!(room.asking().is_empty());
        // Too late: the room is closed.
        hear(&mut room, asked(5, "Ed"));
        assert_eq!(room.stage(), Stage::Outside);
        assert!(room.asking().is_empty());
    }

    #[test]
    fn what_another_player_calls_itself_is_shown_short_and_on_one_line() {
        let mut room = hosting();
        hear(&mut room, asked(1, &"a\n".repeat(100)));
        hear(&mut room, asked(2, " \n"));
        assert_eq!(room.asking()[0].name, "a".repeat(MOST_NAME));
        assert_eq!(room.asking()[1].name, NAMELESS);
    }

    #[test]
    fn a_player_goes_by_the_name_it_typed_which_is_kept_when_it_changed() {
        let mut room = State::default();
        assert_eq!(room.update(Message::Named(" Ada\n ".to_owned())), []);
        assert_eq!(room.name(), " Ada ");
        let kept = Effect::SaveRoomName(" Ada ".to_owned());
        assert_eq!(room.update(Message::CreatePressed), [kept, open(1, "Ada")]);

        // The same name is not kept again.
        let _ = room.update(Message::LeavePressed);
        let pasted = Message::JoinPressed(invite().to_string());
        assert_eq!(room.update(pasted), [join(2, "Ada")]);
    }

    #[test]
    fn only_an_invite_asks_a_host_and_its_answer_decides() {
        let mut room = State::default();
        assert_eq!(room.update(Message::JoinPressed("hello".to_owned())), []);
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.said(), Some(NOT_AN_INVITE));

        let pasted = format!(" {}\n", invite());
        assert_eq!(
            room.update(Message::JoinPressed(pasted.clone())),
            [join(1, NAMELESS)]
        );
        assert_eq!(room.stage(), Stage::Asking);
        assert_eq!(room.said(), None);
        assert_eq!(room.update(Message::CreatePressed), []);

        hear(&mut room, Heard::Joined(Err("The host declined.".to_owned())));
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.said(), Some("The host declined."));

        assert_eq!(room.update(Message::JoinPressed(pasted)), [join(2, NAMELESS)]);
        hear(&mut room, Heard::Joined(Ok("Studio".to_owned())));
        assert_eq!(room.stage(), Stage::Guest);
        assert_eq!(room.host(), Some("Studio"));
        // An answer nobody waits for.
        hear(&mut room, Heard::Joined(Err("Late.".to_owned())));
        assert_eq!(room.stage(), Stage::Guest);
    }

    #[test]
    fn a_guest_is_told_who_is_in_and_what_plays_until_it_leaves_or_the_room_ends() {
        let mut room = guest();
        assert_eq!(told(&room), Programme::default());
        assert_eq!(room.playing(), None);
        assert!(room.listeners().is_empty());

        hear(&mut room, Heard::Told(programme("One", &["Ada", " \n"])));
        assert_eq!(room.playing(), Some(&song("One")));
        assert_eq!(room.listeners(), ["Ada", NAMELESS]);

        // No more of it is kept than this player would tell.
        let long = Programme {
            playing: Some(Song {
                album: "y".repeat(MOST_TITLE + 1),
                ..song(&"x".repeat(MOST_TITLE + 1))
            }),
            people: vec!["Ada".to_owned(); MOST_PEOPLE + 1],
        };
        hear(&mut room, Heard::Told(long));
        let playing = room.playing().unwrap();
        assert_eq!(playing.title, "x".repeat(MOST_TITLE));
        assert_eq!(playing.album, "y".repeat(MOST_TITLE));
        assert_eq!(room.listeners().len(), MOST_PEOPLE);

        hear(&mut room, Heard::Ended("The host closed the room.".to_owned()));
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.said(), Some("The host closed the room."));
        assert!(room.listeners().is_empty());
        // Nothing is told to who is outside.
        hear(&mut room, Heard::Told(programme("Late", &[])));
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.played().len(), 2);

        let mut room = guest();
        let left = [Effect::Room(Command::Leave)];
        assert_eq!(room.update(Message::LeavePressed), left);
        assert_eq!(room.stage(), Stage::Outside);
        assert_eq!(room.said(), None);
    }

    #[test]
    fn what_played_in_a_room_stays_to_look_back_in_until_it_is_cleared() {
        let mut room = guest();
        assert!(room.played().is_empty());
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        // Someone came in while it played: the same track, once.
        hear(&mut room, Heard::Told(programme("One", &["Ada", "Bo"])));
        hear(&mut room, Heard::Told(programme("Two", &["Ada", "Bo"])));
        // Nothing plays for a while, then what played before plays again.
        let nothing = Programme {
            playing: None,
            people: vec!["Ada".to_owned()],
        };
        hear(&mut room, Heard::Told(nothing));
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        assert_eq!(titles(room.played()), ["One", "Two", "One"]);
        assert_eq!(room.played()[0], song("One"));

        // It stays through the room's end, and into the next room.
        hear(&mut room, Heard::Ended("The host closed the room.".to_owned()));
        assert_eq!(titles(room.played()), ["One", "Two", "One"]);
        let _ = room.update(Message::JoinPressed(invite().to_string()));
        hear(&mut room, Heard::Joined(Ok("Den".to_owned())));
        hear(&mut room, Heard::Told(programme("Three", &["Ada"])));
        assert_eq!(titles(room.played()), ["Three", "One", "Two", "One"]);

        // No more of it than is kept. Cleared, only what plays now stays,
        // once however often the host tells it again; and outside a room,
        // nothing.
        for number in 0..MOST_PLAYED + 5 {
            hear(&mut room, Heard::Told(programme(&number.to_string(), &[])));
        }
        assert_eq!(room.played().len(), MOST_PLAYED);
        let last = (MOST_PLAYED + 4).to_string();
        let effects = room.update(Message::ClearPlayedPressed);
        assert_eq!(kept_titles(&effects), Some(vec![last.as_str()]));
        assert_eq!(titles(room.played()), [last.as_str()]);
        assert_eq!(room.stage(), Stage::Guest);
        hear(&mut room, Heard::Told(programme(&last, &["Ada"])));
        assert_eq!(titles(room.played()), [last.as_str()]);

        hear(&mut room, Heard::Ended("The host closed the room.".to_owned()));
        let effects = room.update(Message::ClearPlayedPressed);
        assert_eq!(kept_titles(&effects), Some(Vec::new()));
        assert!(room.played().is_empty());
    }

    #[test]
    fn what_played_is_kept_for_the_next_launch_whenever_it_changed() {
        let told = |room: &mut State, programme| {
            let session = room.session;
            room.update(linked(session, Heard::Told(programme)))
        };
        let mut room = guest();
        let effects = told(&mut room, programme("One", &["Ada"]));
        assert_eq!(effects, [Effect::SaveRoomPlayed(vec![song("One")])]);
        // Who is in changed, not what played.
        assert_eq!(told(&mut room, programme("One", &["Ada", "Bo"])), []);
        let effects = told(&mut room, programme("Two", &["Ada", "Bo"]));
        assert_eq!(kept_titles(&effects), Some(vec!["Two", "One"]));

        // Leaving changes nothing of it, and clearing nothing clears nothing.
        assert_eq!(room.update(Message::LeavePressed), [Effect::Room(Command::Leave)]);
        let effects = room.update(Message::ClearPlayedPressed);
        assert_eq!(kept_titles(&effects), Some(Vec::new()));
        assert_eq!(room.update(Message::ClearPlayedPressed), []);
    }

    #[test]
    fn an_app_that_goes_leaves_the_room_it_is_in() {
        let left = [Effect::Room(Command::Leave)];
        assert_eq!(State::default().close(), []);

        let mut room = hosting();
        assert_eq!(room.close(), left);
        assert_eq!(room.stage(), Stage::Outside);
        let mut room = guest();
        assert_eq!(room.close(), left);
        assert_eq!(room.stage(), Stage::Outside);
        // One that is still being opened, or asked for.
        let mut room = State::default();
        let _ = room.update(Message::CreatePressed);
        assert_eq!(room.close(), left);
        let mut room = State::default();
        let _ = room.update(Message::JoinPressed(invite().to_string()));
        assert_eq!(room.close(), left);
        assert_eq!(room.close(), []);
    }

    #[test]
    fn a_host_shows_the_cover_of_what_plays_and_of_nothing_else() {
        let read = |track, cover| Message::CoverRead { track, cover };
        let shown = |cover: &[u8]| [Effect::Room(Command::Show(Some(cover.to_vec())))];

        let mut room = hosting();
        assert!(!room.show(None));
        assert!(room.show(Some(7)));
        assert!(!room.show(Some(7)));
        assert_eq!(room.update(read(7, Some(vec![1, 2]))), shown(&[1, 2]));
        // A track without a cover; and a cover read for a track that plays
        // no more.
        assert_eq!(room.update(read(7, None)), []);
        assert!(room.show(Some(8)));
        assert_eq!(room.update(read(7, Some(vec![1, 2]))), []);
        assert!(room.show(None));
        assert_eq!(room.update(read(8, Some(vec![3]))), []);

        // Nobody hosts: nobody is shown anything.
        assert!(!State::default().show(Some(7)));
        assert!(!guest().show(Some(7)));
        assert_eq!(guest().update(read(7, Some(vec![1]))), []);
    }

    #[test]
    fn a_guest_sees_the_cover_the_host_shows_until_another_track_plays() {
        let jpeg = || Some(vec![0xff, 0xd8]);
        let mut room = guest();
        assert_eq!(room.cover(), None);
        hear(&mut room, Heard::Told(programme("One", &["Ada"])));
        hear(&mut room, Heard::Shown(jpeg()));
        let cover = room.cover().cloned().expect("a cover is shown");
        assert!(cover.starts_with("data:image/jpeg;base64,"));

        // Someone came in: the same track, under the same cover.
        hear(&mut room, Heard::Told(programme("One", &["Ada", "Bo"])));
        assert_eq!(room.cover(), Some(&cover));
        // Another track has none until the host shows it; nor one that
        // the host says is without.
        hear(&mut room, Heard::Told(programme("Two", &["Ada", "Bo"])));
        assert_eq!(room.cover(), None);
        hear(&mut room, Heard::Shown(jpeg()));
        assert_eq!(room.cover(), Some(&cover));
        hear(&mut room, Heard::Shown(None));
        assert_eq!(room.cover(), None);

        // Outside, nothing is shown.
        hear(&mut room, Heard::Shown(jpeg()));
        hear(&mut room, Heard::Ended("The host closed the room.".to_owned()));
        assert_eq!(room.cover(), None);
        hear(&mut room, Heard::Shown(jpeg()));
        assert_eq!(room.cover(), None);
    }

    #[test]
    fn a_hosted_room_is_told_what_plays_only_when_it_changed() {
        let programme = programme("One", &["Ada"]);
        let tell = |programme: &Programme| Some(Effect::Room(Command::Tell(programme.clone())));

        // Nobody hosts: nobody is told.
        assert_eq!(State::default().tell(programme.clone()), None);
        assert_eq!(guest().tell(programme.clone()), None);

        let mut room = hosting();
        assert_eq!(room.tell(programme.clone()), tell(&programme));
        assert_eq!(room.tell(programme.clone()), None);
        let nothing = Programme::default();
        assert_eq!(room.tell(nothing.clone()), tell(&nothing));
    }
}
