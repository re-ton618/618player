//! What a room does so that it goes on when its host does not, as the app has
//! it: what everybody is told while there is no host, what the one who is to
//! be the next is asked, and how a guest becomes the host and the host a
//! guest. Who hosts is the link's to find out
//! ([`crate::platform::room::Hands`]).
//!
//! **The next host** has a queue already: the last one told its guests of its
//! own as it went along ([`estate`]). The songs of it that are in the new
//! host's library come before what is still to play of its own queue
//! ([`take_over`]), the one that plays going on where it was; the others are
//! left out, as nobody is there to send them. What each guest may do and who asked for what come along
//! too, by the members' numbers, which they keep. One that listens to music of
//! its own goes on with that, which is what the room hears from then on: the
//! room's songs come right behind it, and nothing of its own queue goes.
//!
//! **The last host** is a guest from then on, and its own song plays to its
//! end before it hears the room: nothing of what somebody listens to ends
//! because of who hosts.
//!
//! **While nobody hosts** the songs that are here play on, and what the host
//! last said of where the room is counts for nothing until there is one
//! ([`Hearing::away`]).

use std::time::{Duration, Instant};

use super::{
    called, kept, reacting, voting, Answer, Hearing, Person, Place, Queueing, State, Threshold, Trust,
    ANSWER_SHOWN, MOST_NAME,
};
use crate::app::playback::Transport;
use crate::app::queue::Repeat;
use crate::app::{Effect, Model};
use crate::audio;
use crate::library::LibraryCommand;
use crate::platform::room::{Command, Due, Entered, Estate, Hands, Invite, Member, MOST_DUE};

/// How long a room stands still before its host is offered to go on without
/// those who are out of reach.
const STANDS_LONG: Duration = Duration::from_secs(120);

/// What it means to host, wherever somebody is asked to.
const MEANS: &str = "Your library plays from then on, and songs in the queue that you do not have are skipped.";
/// And to one who listens to music of its own.
const KEEPS_ON: &str = "Your music plays from then on, then the room's queue. Songs in it that you do not have \
                        are skipped.";
/// Said with either while there are any.
const LOST: &str = " Songs from this room you have not kept yet are lost when you host.";
const TAKING_OVER: &str = "The room is coming over to you\u{2026}";
const OTHERS_AWAY: &str = "The room waits for others who lost their connection. What you hear plays on.";
const STANDS: &str = "Most of the others are out of reach, so the room waits for them. Your music plays on.";
const REOPENING: &str = "Opening a new room\u{2026}";
const LEFT_BEHIND: &str = "The others may go on without you. They need your new link.";
const HOSTS_NOW: &str = "You host this room now. The old link no longer works: share this one.";
const HOST_CHANGED: &str = "The room lost its connection to the host. Ask again.";
pub(super) const TUNES_IN: &str = "Your own song plays to its end. Then you hear the room.";

/// What a guest knows of its host, when that is not simply that it is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Host {
    #[default]
    There,
    /// Nothing is heard of it.
    Gone,
    /// It is there, and the room stands still.
    Still,
    /// This member is asked whether to host.
    Asks(u64),
}

/// Why this player's user is asked whether to host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Question {
    /// The host is gone.
    Lost,
    /// The host offers the room.
    Offered,
    /// Asked no more: the user said yes, and the room is coming over; when it
    /// was `offered`, as long as it is.
    Taken { offered: bool },
}

/// Where a host's room is with whom it goes to, and whether it goes on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Standing {
    /// The guest the room was offered to, who was not heard of since; and
    /// whether that one took it.
    pub(super) offered: Option<u64>,
    gave: bool,
    /// The room stands still, since when.
    still: Option<Instant>,
    /// For long enough to go on without the others.
    long: bool,
    reopening: bool,
    /// What there is to say of what came of it last, and the play that it is
    /// old news from.
    news: Option<(String, Option<u64>)>,
    /// What the link was last told the next host takes over.
    told: Option<Estate>,
    /// What each member may have queued who was in the room before this
    /// player hosted it, or before it was opened anew, by its number.
    rights: Vec<(u64, Queueing)>,
}

/// The queue of the room a guest hosts from here on, while its library is
/// looked through for the songs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Taking {
    ticket: u64,
    songs: Vec<Due>,
    /// Which of them the room was in, and where in it; none when nothing
    /// played.
    at: Option<(usize, audio::Timeline)>,
    /// How long that song is, when it is known.
    long: Option<u64>,
    play: u64,
    /// It listened to music of its own, or to none.
    own: bool,
    /// The engine has a track of the room, which is heard until then.
    holds_engine: bool,
}

impl Standing {
    /// The guest is out, or out of reach for good: nothing is offered to it.
    pub(super) fn forgets(&mut self, peer: u64) {
        if !self.gave {
            self.offered.take_if(|offered| *offered == peer);
        }
    }

    /// The play of this number is on, and heard.
    pub(super) fn plays(&mut self, play: u64) {
        self.news.take_if(|(_, until)| until.is_some_and(|until| play >= until));
    }
}

/// Said of a room until the song after the next one plays, `play` being the
/// one that is on.
fn for_a_while(said: String, play: u64) -> (String, Option<u64>) {
    (said, Some(play + 2))
}

const fn right_of(queueing: Queueing) -> u8 {
    match queueing {
        Queueing::No => 0,
        Queueing::Asks => 1,
        Queueing::Singles => 2,
        Queueing::All => 3,
    }
}

/// One of a later version is one that asks.
fn queueing_of(right: u8) -> Queueing {
    Queueing::ALL.into_iter().find(|queueing| right_of(*queueing) == right).unwrap_or(Queueing::Asks)
}

fn number_of(threshold: Threshold) -> u8 {
    Threshold::ALL.iter().position(|known| *known == threshold).unwrap_or_default() as u8
}

fn threshold_of(number: u8) -> Option<Threshold> {
    Threshold::ALL.get(usize::from(number)).copied()
}

/// What another player says of a member, no longer than this one says it.
fn member(told: Member) -> Member {
    Member {
        id: told.id,
        name: called(&kept(&told.name, MOST_NAME)),
    }
}

impl State {
    /// What is known of who hosts the room changed.
    pub(super) fn hands(&mut self, news: Hands) -> Vec<Effect> {
        let name = |peer: u64| {
            let person = self.guests().iter().find(|guest| guest.id == peer);
            person.map_or_else(String::new, |person| person.called().to_owned())
        };
        let not_taken = match news {
            Hands::NotTaken(peer) => Some(format!("{} does not take the room. You are still the host.", name(peer))),
            Hands::Vanished(peer) => Some(format!("{} is not there any more. You are still the host.", name(peer))),
            Hands::NotGiven(peer) => Some(format!(
                "The room could not go to {}: too many of the others are out of reach or use an older version.",
                name(peer)
            )),
            _ => None,
        };
        self.put_away &= !matches!(news, Hands::AskMe | Hands::OfferedMe);
        match &mut self.place {
            Place::Guest { hearing, asked, .. } => {
                let chimes = match news {
                    Hands::Waiting => {
                        hearing.host = Host::Gone;
                        false
                    }
                    Hands::StandsStill => {
                        hearing.host = Host::Still;
                        false
                    }
                    Hands::Back => {
                        hearing.is_back();
                        *asked = None;
                        false
                    }
                    Hands::Asking(member) => {
                        hearing.host = Host::Asks(member);
                        false
                    }
                    Hands::AskMe => {
                        *asked = Some(Question::Lost);
                        true
                    }
                    Hands::OfferedMe => {
                        *asked = Some(Question::Offered);
                        true
                    }
                    // It is asked no more as it said yes, too.
                    Hands::AskedNoMore => {
                        asked.take_if(|asked| *asked != Question::Taken { offered: false });
                        false
                    }
                    Hands::OfferedNoMore => {
                        asked.take_if(|asked| *asked != Question::Lost);
                        false
                    }
                    Hands::NotTaken(_)
                    | Hands::Vanished(_)
                    | Hands::NotGiven(_)
                    | Hands::Gave(_)
                    | Hands::Paused
                    | Hands::GoesOn => false,
                };
                // As who asks to join is heard: the user may be looking
                // elsewhere, and has a minute.
                chimes.then_some(Effect::Chime(audio::Chime::JoinRequest)).into_iter().collect()
            }
            Place::Hosting { standing, play, .. } => {
                match news {
                    Hands::NotTaken(_) | Hands::Vanished(_) | Hands::NotGiven(_) => {
                        let play = play.map_or(0, |(_, play)| play);
                        standing.offered = None;
                        standing.news = not_taken.map(|said| for_a_while(said, play));
                    }
                    Hands::Gave(peer) => (standing.offered, standing.gave) = (Some(peer), true),
                    Hands::Paused if standing.still.is_none() => {
                        standing.still = Some(Instant::now());
                        (standing.offered, standing.news) = (None, None);
                        return vec![Effect::WatchRoomStill {
                            session: self.session,
                            after: STANDS_LONG,
                        }];
                    }
                    Hands::GoesOn => {
                        // Why no other room was opened meanwhile is no matter
                        // any more.
                        standing.news.take_if(|_| standing.still.is_some());
                        (standing.still, standing.long) = (None, false);
                        (standing.offered, standing.gave) = (None, false);
                        // The link opens no other then.
                        standing.reopening = false;
                    }
                    _ => {}
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// The room may have stood still for long: it is so when it did all
    /// the while.
    pub(super) fn stands_long(&mut self) {
        if let Place::Hosting { standing, .. } = &mut self.place {
            // The clock that is waited by may be a little ahead of this one.
            let since = |since: Instant| since.elapsed() + Duration::from_secs(1) >= STANDS_LONG;
            standing.long = standing.still.is_some_and(since);
        }
    }

    /// It stood still for long.
    #[cfg(test)]
    pub(in crate::app) fn stood_long(&mut self) {
        if let Place::Hosting { standing, .. } = &mut self.place {
            standing.still = Instant::now().checked_sub(STANDS_LONG);
        }
        self.stands_long();
    }

    /// The engine went on to the next song a good while ago.
    #[cfg(test)]
    pub(in crate::app) fn went_on_long_ago(&mut self) {
        if let Some(hearing) = self.hearing_mut() {
            hearing.advanced = Instant::now().checked_sub(STANDS_LONG);
        }
    }

    /// The host offers the room to this guest, or to nobody any more.
    pub(super) fn offer(&mut self, to: Option<u64>) -> Vec<Effect> {
        let Place::Hosting { guests, standing, .. } = &mut self.place else {
            return Vec::new();
        };
        let fits = |peer: &u64| guests.iter().any(|guest| guest.id == *peer && guest.hands);
        let to = to.filter(fits);
        if standing.gave || standing.still.is_some() || standing.offered == to {
            return Vec::new();
        }
        (standing.offered, standing.news) = (to, None);
        vec![Effect::Room(Command::Offer(to))]
    }

    /// The user says whether they host, being asked.
    pub(super) fn answer_host(&mut self, yes: bool) -> Vec<Effect> {
        let Place::Guest { asked, .. } = &mut self.place else {
            return Vec::new();
        };
        let offered = match asked {
            Some(Question::Lost) => false,
            Some(Question::Offered) => true,
            Some(Question::Taken { .. }) | None => return Vec::new(),
        };
        *asked = yes.then_some(Question::Taken { offered });
        vec![Effect::Room(Command::Host(yes))]
    }

    /// The host goes on without those who are out of reach.
    pub(super) fn go_on_without(&mut self) -> Vec<Effect> {
        match &mut self.place {
            Place::Hosting { standing, .. } if standing.long && !standing.gave && !standing.reopening => {
                standing.reopening = true;
                vec![Effect::Room(Command::Reopen)]
            }
            _ => Vec::new(),
        }
    }

    /// The room is another, which was opened in place of the one that stood
    /// still, or that came to nothing.
    pub(super) fn reopened(&mut self, opened: Result<Invite, String>) -> Vec<Effect> {
        let Place::Hosting { standing, .. } = &mut self.place else {
            return Vec::new();
        };
        let new = match opened {
            Ok(new) => new,
            Err(why) => {
                (standing.reopening, standing.news) = (false, Some((why, None)));
                return Vec::new();
            }
        };
        // Whoever is there still comes in by itself: until then nobody is.
        let had: Vec<u64> = self.guests().iter().map(|guest| guest.id).collect();
        let effects: Vec<Effect> = had.into_iter().flat_map(|peer| self.gone(peer)).collect();
        let Place::Hosting {
            invite,
            asking,
            guests,
            standing,
            ..
        } = &mut self.place
        else {
            return effects;
        };
        let rights = guests.drain(..).filter_map(|guest| Some((guest.member?, guest.queueing)));
        *standing = Standing {
            rights: rights.collect(),
            news: Some((LEFT_BEHIND.to_owned(), None)),
            ..Standing::default()
        };
        *invite = new;
        asking.clear();
        self.tell_anew();
        let mut effects = effects;
        effects.extend(self.tell_reacted());
        effects.push(Effect::Room(Command::Keeping(self.keeping())));
        effects
    }

    /// The link carries another room than before: it is told everything
    /// again ([`super::sync`]).
    fn tell_anew(&mut self) {
        if let Place::Hosting {
            told,
            covered,
            carried,
            unsent,
            gains,
            named,
            ..
        } = &mut self.place
        {
            (*told, *covered, *carried, *unsent) = (None, None, (None, None), None);
            gains.clear();
            named.clear();
        }
    }

    /// What everybody made of the last plays, for a link that knows of none.
    fn tell_reacted(&self) -> Vec<Effect> {
        let Place::Hosting { plays, .. } = &self.place else {
            return Vec::new();
        };
        let told = plays.reacted().map(|(play, by)| Command::Reacted { play, by: by.clone() });
        told.map(Effect::Room).collect()
    }

    /// The guest is a member of the room, of this number.
    pub(super) fn is_member(&mut self, peer: u64, number: u64) {
        if let Place::Hosting { guests, .. } = &mut self.place
            && let Some(guest) = guests.iter_mut().find(|guest| guest.id == peer)
        {
            guest.member = Some(number);
        }
    }

    /// A member of the room is there on a new connection: with what it may
    /// do, and under the number it has now.
    pub(super) fn returned(&mut self, person: Person, was: u64) -> Vec<Effect> {
        let peer = person.id;
        // What it asked for over the connection before is fetched over none.
        let mut effects = self.gone(peer);
        let Place::Hosting {
            guests,
            plays,
            added,
            standing,
            ..
        } = &mut self.place
        else {
            return Vec::new();
        };
        let Some(now) = person.member else {
            return effects;
        };
        if now != was {
            plays.renumbered(was, now);
            for by in added.values_mut().filter(|by| by.id == Some(was)) {
                by.id = Some(now);
            }
        }
        let queueing = match guests.iter_mut().find(|guest| guest.id == peer) {
            Some(guest) => {
                let (queueing, trust) = (guest.queueing, guest.trust.known.clone());
                *guest = Person { queueing, ..person };
                guest.trust.known = trust;
                queueing
            }
            None => {
                let had = standing.rights.iter().position(|(member, _)| *member == was);
                let queueing = had.map(|had| standing.rights.remove(had).1).unwrap_or_default();
                let queueing = if person.sound { queueing } else { Queueing::No };
                guests.push(Person { queueing, ..person });
                queueing
            }
        };
        if queueing != Queueing::No {
            effects.push(Effect::Room(Command::Let { peer, requests: true }));
        }
        if now != was {
            effects.extend(self.tell_reacted());
        }
        effects
    }

    /// This player follows the host of its room over a new connection: the
    /// same, or another from here on; or its own room is another's now.
    pub(super) fn followed(&mut self, entered: Entered) -> Vec<Effect> {
        let host = called(&kept(&entered.host, MOST_NAME));
        let play = match &self.place {
            Place::Hosting { play, .. } => play.map(|(_, play)| play),
            _ => None,
        };
        match &mut self.place {
            // Its own song plays on: it hears the room after that, or when
            // it says so.
            Place::Hosting { fetched, .. } => {
                let offered = *fetched;
                self.place = Place::Guest {
                    host,
                    trust: Trust::new(entered.standing),
                    not_of: None,
                    told: Default::default(),
                    cover: None,
                    asked: None,
                    estate: None,
                    key: entered.key,
                    member: entered.member,
                    hearing: Hearing {
                        sound: entered.sound,
                        keeping: entered.keeping,
                        me: entered.me,
                        reacts: entered.reacts,
                        last_play: play,
                        offered,
                        ..Hearing::default()
                    },
                };
                self.joined = None;
                Vec::new()
            }
            Place::Guest {
                host: was,
                trust,
                not_of,
                asked,
                key,
                member,
                hearing,
                ..
            } => {
                // Another host may have nothing to play, and says so in its
                // own time: what is heard plays to its end, and nothing the
                // one before had queued comes after it.
                let mut effects = Vec::new();
                if *member != entered.member && hearing.tuned {
                    let sounds = hearing.away() || hearing.plays_out.is_some()
                        || hearing.timing.is_some_and(|timing| timing.timeline.playing);
                    let heard = hearing.loaded.filter(|_| sounds && !hearing.paused);
                    hearing.plays_out = heard.map(|loaded| loaded.track);
                    hearing.unsaid = hearing.plays_out.is_some();
                    if hearing.queued.take().is_some() {
                        effects.push(Effect::Player(audio::Command::Unqueue));
                    }
                }
                let known = std::mem::take(&mut trust.known);
                (*was, *trust) = (host, Trust::new(entered.standing));
                if *member == entered.member {
                    trust.known = known;
                } else {
                    *not_of = None;
                }
                (*member, *key, *asked) = (entered.member, entered.key, None);
                hearing.is_back();
                (hearing.sound, hearing.keeping) = (entered.sound, entered.keeping);
                (hearing.me, hearing.reacts, hearing.lets) = (entered.me, entered.reacts, false);
                hearing.following = None;
                // What it asked for went to a host that is not there any
                // more, or over a connection that is not.
                let session = self.session;
                for own in hearing.asked.iter_mut().filter(|own| !own.is_done()) {
                    own.answer = Answer::Failed(HOST_CHANGED.to_owned());
                    effects.push(Effect::ForgetRoomAnswer {
                        session,
                        request: own.request,
                        after: ANSWER_SHOWN,
                    });
                }
                // So may what its user made of the last plays, and voted: that
                // is said once the host tells of the play.
                hearing.votes_again = hearing.voted.is_some();
                let mine = self.played.iter().filter_map(|row| Some((row.play?, row.mine?)));
                let taken = mine.filter(|(play, _)| hearing.takes_reactions_to(*play));
                effects.extend(taken.map(|(play, reactions)| Effect::Room(Command::React { play, reactions })));
                self.picking = None;
                effects
            }
            _ => Vec::new(),
        }
    }

    /// This player hosts the room it was a guest of from here on. Its library
    /// is looked through for the queue; what is heard of the room is until
    /// that is done.
    pub(super) fn hosts(&mut self, invite: Invite) -> Vec<Effect> {
        let Place::Guest { hearing, estate, told, .. } = &mut self.place else {
            return Vec::new();
        };
        let estate = estate.take();
        let now = Instant::now();
        // Where the room is as this player hears it, or else by the host's
        // last word: it may have gone on to the next song by itself.
        let playing = hearing.timing.is_some_and(|timing| timing.timeline.playing);
        let behind = hearing.loaded.filter(|loaded| hearing.timing.is_none_or(|timing| timing.track != loaded.track));
        let is_playing = estate.as_ref().is_some_and(|estate| estate.playing) && told.playing.is_some();
        // Paused here, it stands still where the room does not.
        let heard = hearing.loaded.filter(|_| hearing.tuned && !hearing.paused);
        let at = match (heard, hearing.timing) {
            _ if hearing.ended.is_some() => {
                let behind = hearing.ended != hearing.timing.map(|timing| timing.track);
                let next = audio::Timeline { position: Duration::ZERO, at: now, playing };
                Some((1 + usize::from(behind), next))
            }
            (Some(_), _) => Some((usize::from(behind.is_some()), audio::Timeline {
                position: Duration::from_millis(hearing.position_ms),
                at: now,
                playing,
            })),
            (None, Some(timing)) => Some((0, timing.timeline)),
            (None, None) => None,
        };
        let (own, holds_engine) = (!hearing.tuned, hearing.loaded.is_some());
        let long = match behind.filter(|_| heard.is_some()) {
            Some(loaded) => hearing.copy(loaded.track).and_then(|copy| copy.long),
            None if hearing.ended.is_some() => None,
            None => hearing.timing.and_then(|timing| hearing.copy(timing.track)).and_then(|copy| copy.long),
        };
        let last_play = hearing.last_play.unwrap_or_default();
        let (me, offered) = (hearing.me.unwrap_or(Member::FIRST), hearing.offered);
        let estate = estate.unwrap_or_default();
        let last_play = last_play.max(estate.play);
        let plays = self.played.iter().rev().filter_map(|row| {
            let mine = row.mine.unwrap_or_else(|| reacting::of(&row.reacted, Some(me)));
            Some((row.play?, row.reacted.clone(), mine))
        });
        let myself = Member {
            id: Some(me),
            name: called(&self.name),
        };
        let plays = reacting::Plays::taken_over(plays, &myself);
        self.remember_lengths();
        self.last_sought += 1;
        let ticket = self.last_sought;
        let songs: Vec<Due> = estate.songs;
        let sought = songs.iter().map(|due| due.song.clone()).collect();
        let mut place = Place::hosting(invite);
        if let Place::Hosting {
            me: number,
            play,
            plays: made,
            fetched,
            standing,
            threshold,
            keeping,
            taking,
            turned_out,
            ..
        } = &mut place
        {
            (*number, *made, *fetched) = (me, plays, offered);
            // No listen of this player's is that play, until its queue is
            // the room's.
            *play = Some((u64::MAX, last_play));
            *threshold = threshold_of(estate.threshold);
            // The files are this player's from here on: it is asked too.
            *keeping = Some(estate.keeping && self.keeping);
            standing.rights = estate.rights.iter().map(|&(member, right)| (member, queueing_of(right))).collect();
            *turned_out = estate.out;
            standing.news = Some(for_a_while(HOSTS_NOW.to_owned(), last_play));
            *taking = Some(Taking {
                ticket,
                songs,
                at: at.filter(|_| is_playing),
                long,
                play: last_play,
                own,
                holds_engine,
            });
        }
        self.place = place;
        self.picking = None;
        for row in &mut self.played {
            (row.play, row.mine) = (None, None);
        }
        let mut effects = self.tell_reacted();
        effects.push(Effect::Room(Command::Keeping(self.keeping())));
        effects.push(Effect::Library(LibraryCommand::FindHeld { ticket, songs: sought }));
        effects
    }

    /// Whether this player hosts from here on and its queue is not the
    /// room's yet.
    pub(super) fn takes_over(&self) -> bool {
        matches!(self.place, Place::Hosting { taking: Some(_), .. })
    }

    /// Whether the engine has what the room played, meanwhile.
    pub(super) fn takes_over_sounding(&self) -> bool {
        matches!(&self.place, Place::Hosting { taking: Some(taking), .. } if taking.holds_engine)
    }

    /// The host may make this guest the host.
    pub(in crate::app) fn may_host(&self, person: &Person) -> bool {
        match &self.place {
            Place::Hosting { standing, .. } => {
                person.hands && standing.offered.is_none() && standing.still.is_none()
            }
            _ => false,
        }
    }

    /// Whether the room is offered to this guest, who has not answered.
    pub(in crate::app) fn is_offered(&self, person: &Person) -> bool {
        matches!(&self.place, Place::Hosting { standing, .. }
            if standing.offered == Some(person.id) && !standing.gave)
    }

    /// What a host is to know of who hosts its room, and whether it goes on.
    pub(in crate::app) fn standing_note(&self) -> Option<String> {
        let Place::Hosting { standing, .. } = &self.place else {
            return None;
        };
        let offered = standing.offered.and_then(|peer| self.guests().iter().find(|guest| guest.id == peer));
        match offered.map(Person::called) {
            Some(name) if standing.gave => return Some(format!("The room is going over to {name}\u{2026}")),
            Some(name) => return Some(format!("You asked {name} to host this room. No answer yet.")),
            None => {}
        }
        if standing.reopening {
            return Some(REOPENING.to_owned());
        }
        // What there is to say meanwhile is why no other room was opened.
        let news = standing.news.as_ref().map(|(said, _)| said.clone());
        news.or_else(|| standing.still.map(|_| STANDS.to_owned()))
    }

    /// Whether the room this player hosts waits for those who are out of
    /// reach: who is in it is not known then.
    pub(in crate::app) fn stands_still(&self) -> bool {
        matches!(&self.place, Place::Hosting { standing, .. } if standing.still.is_some())
    }

    /// Whether the host may go on without those who are out of reach.
    pub(in crate::app) fn may_go_on(&self) -> bool {
        matches!(&self.place, Place::Hosting { standing, .. }
            if standing.long && !standing.gave && !standing.reopening)
    }

    /// What this player's user is asked, alone: whether to host the room.
    pub(in crate::app) fn host_question(&self) -> Option<String> {
        let Place::Guest { asked, .. } = &self.place else {
            return None;
        };
        let host = self.host().unwrap_or_default();
        match asked.as_ref()? {
            Question::Lost => Some(format!("{host} is gone. Do you want to host this room?")),
            Question::Offered => Some(format!("{host} asks you to host this room.")),
            Question::Taken { .. } => None,
        }
    }

    /// What a guest is to know of its host, when that is not simply there.
    pub(in crate::app) fn host_away(&self) -> Option<String> {
        let Place::Guest { asked, hearing, told, .. } = &self.place else {
            return None;
        };
        if matches!(asked, Some(Question::Taken { .. })) {
            return Some(TAKING_OVER.to_owned());
        }
        match hearing.host {
            Host::There => None,
            Host::Still => Some(OTHERS_AWAY.to_owned()),
            // The question says so.
            Host::Gone | Host::Asks(_) if asked.is_some() => None,
            Host::Gone => Some(format!("Waiting for {}\u{2026}", self.host().unwrap_or_default())),
            Host::Asks(member) => {
                let named = |person: &&Member| person.id == Some(member) && hearing.me != Some(member);
                let name = told.people.iter().find(named).map(|person| person.name.as_str());
                Some(format!("Asking {} to host\u{2026}", name.unwrap_or("someone else")))
            }
        }
    }

    /// Whether this player's user gave the room it hosts to another.
    pub(in crate::app) fn is_given_away(&self) -> bool {
        matches!(&self.place, Place::Hosting { standing, .. } if standing.gave)
    }

    /// The user's own song is to play to its end before the room is heard, when
    /// it was `playing` as the room, which was theirs, became another's. When
    /// it was not, they hear the room at once if that is what they asked for,
    /// `at_once`, and else once they say so.
    pub(in crate::app) fn tune_in_after(&mut self, playing: bool, at_once: bool) {
        if let Place::Guest { hearing, .. } = &mut self.place {
            hearing.tunes_in = playing && hearing.sound && !hearing.tuned;
            hearing.tuned |= at_once && !playing && hearing.sound;
        }
    }

    /// Whether it is.
    pub(in crate::app) fn tunes_in(&self) -> bool {
        self.hearing().is_some_and(|hearing| hearing.tunes_in)
    }
}

impl Hearing {
    /// The host is there again, whose word of where the room is may take a
    /// moment.
    fn is_back(&mut self) {
        if self.away() {
            let ahead = self.loaded.filter(|loaded| self.timing.is_none_or(|timing| timing.track != loaded.track));
            self.advanced = ahead.map(|_| Instant::now());
        }
        self.host = Host::There;
    }

    /// There is no host that says where the room is.
    pub(super) fn away(&self) -> bool {
        self.host != Host::There
    }
}

/// What this player's user is asked: whether to host the room, and what comes
/// of that.
pub(in crate::app) fn asked_to_host(model: &Model) -> Option<String> {
    let question = model.room.host_question()?;
    Some(format!("{question} {}", what_hosting_means(model)))
}

/// The same, in front of whatever the user is at, until they answer it or put
/// it away: the question, and what comes of a yes.
pub(in crate::app) fn asks_in_front(model: &Model) -> Option<(String, String)> {
    let question = model.room.host_question().filter(|_| !model.room.put_away)?;
    Some((question, what_hosting_means(model)))
}

/// What comes of a yes to that.
pub(in crate::app) fn what_hosting_means(model: &Model) -> String {
    let means = if model.room.tuned() || !has_own(model) { MEANS } else { KEEPS_ON };
    let lost = if model.room.unkept() > 0 { LOST } else { "" };
    format!("{means}{lost}")
}

/// Whether the player has a song of its own on, be it paused.
fn has_own(model: &Model) -> bool {
    model.playback.transport() != Transport::Stopped && model.current_track().is_some()
}

/// Tells the link what the next host takes over, when a guest could be that
/// one and it is not what was told last.
pub(super) fn estate(model: &mut Model) -> Option<Effect> {
    let Place::Hosting {
        guests,
        standing,
        play,
        turned_out,
        ..
    } = &model.room.place
    else {
        return None;
    };
    if !guests.iter().any(|guest| guest.hands) || standing.gave {
        return None;
    }
    let playing = model.current_track().is_some() && model.playback.listen().is_some();
    let current = model.queue.current_index();
    let first = match (current, playing) {
        (Some(current), true) => current,
        (Some(current), false) => current + 1,
        (None, _) => 0,
    };
    let entries = model.queue.entries().iter().skip(first).take(MOST_DUE);
    let songs = entries.filter_map(|entry| {
        let position = model.track_positions.get(&entry.track_id)?;
        Some(Due {
            song: crate::library::TrackIdentity::of(&model.tracks[*position]),
            by: model.room.adder(entry.key).cloned(),
        })
    });
    let right = |guest: &Person| Some((guest.member?, right_of(guest.queueing)));
    let now = Estate {
        songs: songs.collect(),
        playing,
        play: play.map_or(0, |(_, play)| play),
        rights: guests.iter().filter_map(right).collect(),
        threshold: number_of(model.room.threshold()),
        keeping: model.room.keeping(),
        out: turned_out.clone(),
        given: 0,
    };
    if standing.told.as_ref() == Some(&now) {
        return None;
    }
    if let Place::Hosting { standing, .. } = &mut model.room.place {
        standing.told = Some(now.clone());
    }
    Some(Effect::Room(Command::Estate(now)))
}

/// The library said which of the songs it has of the room this player hosts
/// from here on (`holds`, one for each): they are what its queue goes on with,
/// and the one the room was in plays on. Nothing for another `ticket`.
pub(in crate::app) fn take_over(model: &mut Model, ticket: u64, holds: &[Option<i64>]) -> Vec<Effect> {
    let Place::Hosting { taking, .. } = &mut model.room.place else {
        return Vec::new();
    };
    let Some(taken) = taking.take_if(|taking| taking.ticket == ticket) else {
        return Vec::new();
    };
    let all = taken.songs.len();
    let holds = holds.iter().map(|held| held.filter(|&id| model.playable(id).is_some()));
    let held: Vec<(usize, i64, Option<Member>)> = holds
        .zip(taken.songs)
        .enumerate()
        .filter_map(|(index, (id, due))| Some((index, id?, due.by.map(member))))
        .collect();
    if taken.own && has_own(model) {
        let first = taken.at.map_or(0, |(index, _)| index + 1);
        come_behind(model, first, &held);
        let here = held.iter().filter(|(index, ..)| *index >= first).count();
        tell_lacking(model, all.saturating_sub(first), here, taken.play);
        return Vec::new();
    }
    // The room is past a song that ended meanwhile.
    let now = Instant::now();
    let at = taken.at.map(|(index, timeline)| {
        let position = super::millis(timeline.position_at(now));
        match taken.long {
            Some(long) if position >= long => (index + 1, 0, timeline.playing),
            _ => (index, position, timeline.playing),
        }
    });
    let first = at.map_or(0, |(index, ..)| index);
    // What was before that played already.
    let held: Vec<_> = held.into_iter().filter(|(index, ..)| *index >= first).collect();
    tell_lacking(model, all.saturating_sub(first), held.len(), taken.play);
    if held.is_empty() {
        return Vec::new();
    }
    // Its own queue comes behind, with the song it left as the room began to be
    // heard; one song over and over is nothing for a room.
    if model.queue.repeat() == Repeat::One {
        model.queue.set_repeat(Repeat::Off);
    }
    let left = model.playback.transport() != Transport::Stopped;
    let entries = model.queue.go_on_with(held.iter().map(|(_, id, _)| *id), left);
    let keys: Vec<u64> = entries.iter().map(|entry| entry.key).collect();
    let goes_on = at.filter(|(index, ..)| held[0].0 == *index);
    let mut effects = match at {
        Some((_, _, true)) => model.play_current(),
        // Nothing sounds, as nothing did.
        _ => {
            let position = goes_on.map_or(0, |(_, position, _)| position);
            model.cue_current(position)
        }
    };
    if let Some((_, position, true)) = goes_on {
        effects.extend(model.playback.seek(position).map(Effect::Player));
    }
    let listen = model.playback.listen();
    let revision = model.queue.revision();
    if let Place::Hosting {
        play,
        added,
        added_at,
        upcoming,
        votes,
        ..
    } = &mut model.room.place
    {
        let by = keys.iter().zip(&held).filter_map(|(key, (_, _, by))| Some((*key, by.clone()?)));
        *added = by.collect();
        *added_at = revision;
        *upcoming = keys.iter().skip(1).copied().filter(|key| added.contains_key(key)).collect();
        // It is the play it was where the room was in it as the host was last
        // heard of; anything after is another.
        match (listen, goes_on) {
            (Some(listen), Some((0, ..))) => *play = Some((listen, taken.play)),
            _ => *votes = voting::Votes::default(),
        }
    }
    effects
}

/// Says to the user, who hosts from here on, that of the `all` songs the room
/// still had queued only `here` are in this library.
fn tell_lacking(model: &mut Model, all: usize, here: usize, play: u64) {
    let sounds = model.playback.transport() == Transport::Playing;
    let Place::Hosting { standing, .. } = &mut model.room.place else {
        return;
    };
    let (lacking, songs) = match (all - here.min(all), here) {
        (0, _) => return,
        (_, 0) => ("None of the queued songs are in your library.".to_owned(), ""),
        (1, _) => (format!("1 of {all} queued songs is not in your library"), " and is left out."),
        (lacking, _) => (format!("{lacking} of {all} queued songs are not in your library"), " and are left out."),
    };
    let asks = if here == 0 && !sounds { " Play something for the room." } else { "" };
    let said = format!("{HOSTS_NOW} {lacking}{songs}{asks}");
    // What it is asked to do is old news once it did.
    standing.news = Some(if asks.is_empty() { for_a_while(said, play) } else { (said, Some(play + 1)) });
}

/// Has the songs of the room, `held` from its `first` on that did not begin
/// yet, play right behind the new host's own, which goes on.
fn come_behind(model: &mut Model, first: usize, held: &[(usize, i64, Option<Member>)]) {
    let held: Vec<_> = held.iter().filter(|(index, ..)| *index >= first).collect();
    let entries = model.queue.follow_with(held.iter().map(|(_, id, _)| *id));
    let revision = model.queue.revision();
    if let Place::Hosting {
        added,
        added_at,
        upcoming,
        ..
    } = &mut model.room.place
    {
        let by = entries.iter().zip(&held).filter_map(|(entry, (_, _, by))| Some((entry.key, by.clone()?)));
        *added = by.collect();
        *added_at = revision;
        *upcoming = entries.iter().map(|entry| entry.key).filter(|key| added.contains_key(key)).collect();
    }
}
