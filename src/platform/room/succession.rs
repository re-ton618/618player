//! Who hosts a room next: decided by the players in it, each for itself, so
//! that there is never more than one host, whatever is lost on the way. It
//! has no network, no clock and no chance of its own: it is told what came
//! and what time it is, and tells what to say and whom to reach
//! ([`Room::step`]). One and the same thing runs in the host's player and in
//! every guest's.
//!
//! # Why there are never two
//!
//! **The roster.** The host tells everyone who is in the room, as a numbered
//! [`Roster`]. To host, a guest needs more than half of the last roster on
//! its side, the host it lost counted ([`Roster::elects`]).
//!
//! **One voice.** Every try to host has a [`Term`] of its own, higher than
//! any the one who tries has heard of. A player follows one other at a time,
//! never in a term before the last it followed, and says so by answering its
//! pulses; there is no other vote.
//!
//! **A promise with an end.** Who answers a pulse promises to follow nobody
//! else for [`WAIT`] from when it came. The host counts from when it *sent*
//! the pulse, which is earlier, and only for [`LEASE`], which is shorter.
//! Once so many promises are over that those players could be electing
//! another, it no longer hosts ([`Room::hosts`]). It is always the first to
//! stop.
//!
//! **Two rounds.** One that more than half follow puts its own roster in
//! place of the last, and hosts only once more than half of the last have it:
//! from then on nobody finds enough who go by any roster before. One that
//! fails before that leaves nothing behind that anyone goes by.
//!
//! **One change at a time.** The roster changes by one player, and again only
//! once enough of those in the one before know of it ([`Lead::settle`]).
//!
//! A computer that slept does not know by its steady clock for how long: a
//! host counts whatever another clock went on meanwhile ([`Moment`]).
//!
//! # How it goes
//!
//! Without a word from the host its guests wait for it [`WAIT`] long. Then
//! each looks for all the others, and says how it stands with it
//! ([`Word::With`]). The first in line ([`Roster::line`]) that has more than
//! half with it is asked: friends the host trusted before others, and those
//! before who came after. It leads once it said yes and they follow. One that
//! says no or says nothing for [`ANSWER`] is passed over, and so is one that
//! is there and is not asked for [`REACH`], as too few reach it. When nobody
//! of them wants to, and the host is not back in another [`WAIT`], the room is
//! over. As long as it is only that too few reach each other, they go on
//! trying, for [`TRIES`].
//!
//! A host that lost so many of its guests that they could have another by
//! now stands still ([`News::Paused`]), and looks for them as they do. It
//! goes before anyone in line and is not asked: as soon as more than half
//! are with it and nobody else hosts, it does. Only when another hosts by
//! then does it follow that one. What the host listens to itself is no matter
//! of the room's and goes on through all of it.
//!
//! A host that gives the room away lets everyone go at once ([`Word::Free`]),
//! and they follow the one it named without waiting or asking. Should that
//! one be gone, the host takes the room back.
//!
//! Players from before all this are in the roster and count, as they are in
//! the room, but follow nobody and are followed by nobody ([`Member::able`]).
//!
//! Everything is said again and again until it had its effect, and may come
//! late, twice or not at all.

#![allow(dead_code, reason = "a room passes itself on to nobody yet")]

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

/// How often a host is heard of, and all else is said again.
pub(crate) const PULSE: Duration = Duration::from_secs(2);
/// How long a host that is silent is waited for, at least. And for how long
/// a host goes by the last answer it had: less, by more than two clocks of
/// today differ in that time.
pub(crate) const WAIT: Duration = Duration::from_secs(60);
const LEASE: Duration = Duration::from_secs(45);
/// How long the next in line has to answer whether it hosts, and how long the
/// host's offer stands.
pub(crate) const ANSWER: Duration = Duration::from_secs(60);
/// How long a host is silent before its guests are told, and a guest before
/// it counts as out of reach.
const SILENT: Duration = Duration::from_secs(6);
/// How long everyone who has more than half with it waits for each of those
/// before it in line to be asked.
const REACH: Duration = Duration::from_secs(20);
/// How long one that said yes waits to be followed before it lets go of
/// those who do, and tries again.
const CLAIM: Duration = Duration::from_secs(15);
/// How long after a try that failed another begins, once for this player and
/// once for each who came before it: two who said yes at the same time would
/// take each other's followers for ever.
const APART: Duration = Duration::from_secs(4);
/// For how long guests that do not find together go on trying.
const TRIES: Duration = Duration::from_secs(600);
/// How long a player whom no roster has any more, or yet, stays: it may be
/// that the host knows it still, and lets it in again.
const OUT: Duration = Duration::from_secs(120);
/// How long a room is kept for a host whose player was cut short.
const KEEP: Duration = Duration::from_secs(300);
/// How often a host goes on to a later term, at most.
const AGAIN: Duration = Duration::from_secs(10);
/// The players who are gone that a host knows again, at most.
const KNOWN: usize = 32;
/// The players in a room, at most: more than its link lets in.
const MOST: usize = 32;
/// How many rounds further than the last one known another may be: there is
/// one more for each try, and no player makes up so many that none is left.
const ROUNDS: u64 = 1000;

/// A player in the room: the number its host gave it, higher than any before.
/// Whoever comes back as itself keeps it.
pub(crate) type MemberId = u64;

/// The public half of the key a player can be reached under once there is no
/// host: made as it came into this room, and good for nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Standby(pub(crate) [u8; 32]);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Member {
    pub(crate) id: MemberId,
    pub(crate) standby: Standby,
    /// The host trusts it as a friend: it goes before others in line.
    pub(crate) trusted: bool,
    /// Its player knows of all this. One that does not cannot host, nor
    /// find who does.
    pub(crate) able: bool,
}

/// One player's try to host, and its time as the host when that came of it:
/// no two are the same, and the later one is the greater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Term {
    pub(crate) round: u64,
    pub(crate) host: MemberId,
}

/// Which roster: the later one is the greater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Stamp {
    /// Of the host that told it.
    pub(crate) term: Term,
    pub(crate) number: u64,
}

/// Who is in the room, those who joined first before the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Roster {
    pub(crate) stamp: Stamp,
    pub(crate) members: Vec<Member>,
}

impl Roster {
    pub(crate) fn host(&self) -> MemberId {
        self.stamp.term.host
    }

    pub(crate) fn get(&self, id: MemberId) -> Option<&Member> {
        self.members.iter().find(|member| member.id == id)
    }

    /// Whether it can be one: as many as there may be at most, each of them
    /// once and in its place.
    fn is_sound(&self) -> bool {
        let keys: BTreeSet<Standby> = self.members.iter().map(|member| member.standby).collect();
        self.members.len() <= MOST
            && keys.len() == self.members.len()
            && self.members.is_sorted_by(|one, next| one.id < next.id)
    }

    /// Whether those of whom `with` holds are more than half of the room, and
    /// so may have a host of their own.
    fn elects(&self, with: impl Fn(MemberId) -> bool) -> bool {
        let with = self.members.iter().filter(|member| member.able && with(member.id));
        2 * with.count() > self.members.len()
    }

    /// Whether all but those of whom `with` holds are too few to have a host
    /// of their own.
    fn is_held(&self, with: impl Fn(MemberId) -> bool) -> bool {
        !self.elects(|id| !with(id))
    }

    /// Who may host after this roster's host, the next one first.
    pub(crate) fn line(&self) -> Vec<MemberId> {
        let able = |trusted| {
            let able = self.members.iter().filter(move |member| {
                member.able && member.trusted == trusted && member.id != self.host()
            });
            able.map(|member| member.id)
        };
        able(true).chain(able(false)).collect()
    }
}

/// What players say to each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Word {
    /// The host is there; or one who is to be, once enough follow it.
    Pulse {
        /// Which start of the host's player it is of, as numbers begin anew
        /// with each.
        run: u64,
        number: u64,
        term: Term,
        hosts: bool,
        /// The roster that one who does not host yet goes by: whoever knows
        /// a later one does not follow it.
        base: Stamp,
        /// The roster, for whoever has not said that it has it.
        roster: Option<Roster>,
        /// The room is offered to whom this is said: which offer it is.
        offer: Option<u64>,
    },
    /// The answer to a pulse: the last one that came.
    Heard {
        run: u64,
        number: u64,
        term: Term,
        has: Stamp,
        /// The answer to that offer of the room.
        takes: Option<(u64, bool)>,
    },
    /// There is no host of this term any more: whoever followed it is free to
    /// follow another at once; first of all `next`, when the host gave the
    /// room to that one.
    Free { term: Term, next: Option<MemberId> },
    /// The host is lost here: how it stands with this player, who does not
    /// want to host, as far as it knows, and the roster it goes by.
    With {
        /// The last one heard of.
        term: Term,
        how: Stand,
        refused: Vec<MemberId>,
        roster: Roster,
    },
    /// The term or the roster gone by is not the last one here.
    Later { term: Term, roster: Roster },
}

/// How it stands with one who looks for a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stand {
    /// It looks for one.
    Looks,
    /// Its user is asked, or said yes, and more than half are with it.
    Asked,
    /// Its user does not want to host.
    Refuses,
    /// The room is over for it: it follows nobody any more.
    Over,
}

/// What a player is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Input {
    /// Time went by: about once a second, whatever else comes.
    Tick,
    /// The player, which proved to be this one, says something.
    Said(MemberId, Word),
    /// A host's: the player is about to be let in.
    Joined(Member),
    /// A host's: the player said that it leaves, or was put out. One whose
    /// line is only gone is not told of here: it may be back.
    Left { id: MemberId, put_out: bool },
    /// A host's: the player became a trusted friend, or is none any more.
    Trusts(MemberId, bool),
    /// A host's: its user offers the room to a guest, or no longer.
    Offers(Option<MemberId>),
    /// This user's answer: to whether it hosts, or to being offered the room.
    Answers(bool),
}

/// What its user is to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum News {
    /// Nothing is heard of the host: it is waited for.
    Waiting(MemberId),
    /// It is there again.
    Back,
    /// The player is being asked whether it hosts.
    Asking(MemberId),
    /// This user is asked whether to host, or no more.
    AskMe,
    AskNoMore,
    /// This user is offered the room, or no more.
    OfferedMe,
    OfferedNoMore,
    /// The guest does not take the room, or did not answer.
    NotTaken(MemberId),
    /// The guest would take the room, and it is not given away: too many
    /// others are out of reach, or from before this, to follow it.
    NotGiven(MemberId),
    /// This player gave the room to that one, and hosts no longer.
    Gave(MemberId),
    /// This player is the new host.
    Hosts,
    /// The room stands still: so many are out of reach that they could have
    /// another host. This player is to do nothing as one until it is told
    /// that it goes on, or whom it follows. What it plays goes on.
    Paused,
    /// This player is the host as it was before: the room goes on.
    GoesOn,
    /// The host is this one from here on.
    Follows(MemberId),
    /// Nobody hosts the room any more, or nobody in it knows this player.
    Over,
}

/// What time it is, by two clocks that are read together: one that only goes
/// on, and one that goes on while the computer sleeps. The system has one that
/// does (`CLOCK_BOOTTIME`); the wall's is second best, as it hides a sleep
/// that it is set back in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Moment {
    pub(crate) steady: Duration,
    pub(crate) through: Duration,
}

/// What comes of an input: what to say, each to whom, and what to tell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) says: Vec<(MemberId, Word)>,
    pub(crate) news: Vec<News>,
    /// The input was not taken: it is a host's and this is none, or there is
    /// nothing that it could be about; or the player that joined has a key or
    /// a number that another has.
    pub(crate) refused: bool,
}

/// The one a player follows, or followed last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Followed {
    host: MemberId,
    /// The last pulse that came of it, and when, by the steady clock.
    run: u64,
    number: u64,
    at: Duration,
    /// It let go of this player: nothing is promised any more.
    free: bool,
}

/// One change of the roster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// With when it joined: what it promised it promised no earlier.
    Add(Member, Duration),
    Remove(MemberId),
    Trust(MemberId, bool),
}

/// An offer of the room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Offer {
    to: MemberId,
    number: u64,
    since: Duration,
}

/// How far one who said yes, or was the host, is.
#[derive(Debug)]
enum Stage {
    /// More than half are to follow it. What it was about before goes on when
    /// that comes to nothing.
    Claims(Search),
    /// They do, and more than half are to have its roster.
    Spreads(Search),
    Hosts,
}

/// What a host has, and one who is to be.
#[derive(Debug)]
struct Lead {
    stage: Stage,
    since: Duration,
    /// The pulses sent, and when, by the clock that counts sleep.
    sent: VecDeque<(u64, Duration)>,
    pulsed: Option<Duration>,
    /// The pulse last answered by each, as the time that was sent.
    answered: BTreeMap<MemberId, Duration>,
    /// The roster each has.
    has: BTreeMap<MemberId, Stamp>,
    /// Those who said that they leave: they are in no room any more, and
    /// elect nobody.
    left: BTreeSet<MemberId>,
    /// The roster before, while some may elect a host by it.
    before: Option<Roster>,
    changes: VecDeque<Change>,
    offer: Option<Offer>,
    offers: u64,
    /// When it went on to this term.
    termed: Duration,
}

impl Lead {
    fn new(stage: Stage, before: Option<Roster>, now: Duration) -> Self {
        Self {
            stage,
            since: now,
            sent: VecDeque::new(),
            pulsed: None,
            answered: BTreeMap::new(),
            has: BTreeMap::new(),
            left: BTreeSet::new(),
            before,
            changes: VecDeque::new(),
            offer: None,
            offers: 0,
            termed: now,
        }
    }

    /// Whether what the player `id` promised within `time` holds still, or it
    /// can do nothing against it any more.
    fn is_kept(&self, id: MemberId, me: MemberId, now: Duration, time: Duration) -> bool {
        id == me
            || self.left.contains(&id)
            || self.answered.get(&id).is_some_and(|sent| now < *sent + time)
    }

    /// Whether no other can have become the host by any roster that some go
    /// by still.
    fn holds(&self, roster: &Roster, me: MemberId, now: Duration) -> bool {
        let kept = |id| self.is_kept(id, me, now, LEASE);
        roster.is_held(kept) && self.before.as_ref().is_none_or(|before| before.is_held(kept))
    }

    /// Those who joined and are in no roster yet.
    fn coming(&self) -> impl Iterator<Item = &Member> {
        self.changes.iter().filter_map(|change| match change {
            Change::Add(member, _) => Some(member),
            _ => None,
        })
    }

    fn has(&self, id: MemberId, me: MemberId, stamp: Stamp) -> bool {
        id == me || self.left.contains(&id) || self.has.get(&id) == Some(&stamp)
    }

    /// Lets go of the roster before once enough of those in it have the one
    /// there is: whoever has not are too few to elect anyone.
    fn settle(&mut self, roster: &Roster, me: MemberId) {
        let has = |id| self.has(id, me, roster.stamp);
        if self.before.as_ref().is_some_and(|before| before.is_held(has)) {
            self.before = None;
        }
    }

    fn pulse(&self, to: MemberId, run: u64, term: Term, roster: &Roster) -> Option<Word> {
        let (number, _) = self.sent.back()?;
        let claims = matches!(self.stage, Stage::Claims(_));
        Some(Word::Pulse {
            run,
            number: *number,
            term,
            hosts: matches!(self.stage, Stage::Hosts),
            base: roster.stamp,
            roster: (!claims && self.has.get(&to) != Some(&roster.stamp)).then(|| roster.clone()),
            offer: self.offer.filter(|offer| offer.to == to).map(|offer| offer.number),
        })
    }
}

/// What one who lost the host is about.
#[derive(Debug, Default)]
struct Search {
    since: Duration,
    /// Who goes before the line: whom the host gave the room to, then the
    /// host itself; or the host that is lost, should it be back.
    first: Vec<MemberId>,
    /// The host that is lost.
    lost: Option<MemberId>,
    /// This player was the host: it lost the others, or gave the room to one
    /// who may not come to host it. It is there for as long as it takes, and
    /// not asked when it is next.
    own: bool,
    /// Who was heard, when it was last, and how it stood with it.
    heard: BTreeMap<MemberId, (Duration, Stand)>,
    refused: BTreeSet<MemberId>,
    /// Since when more than half are with this player, and nobody is asked.
    enough: Option<Duration>,
    /// Since when its user is asked, and that it said yes.
    asked: Option<Duration>,
    agreed: bool,
    /// Until when it does not try again to host.
    waits: Duration,
    /// Who the user was told is being asked.
    told: Option<MemberId>,
}

impl Search {
    /// How it stood with the player when it was last heard, if it is there.
    fn stands(&self, id: MemberId, now: Duration) -> Option<Stand> {
        let (at, how) = self.heard.get(&id)?;
        (now < *at + SILENT && *how != Stand::Over).then_some(*how)
    }

    /// Whether the user is asked, and did not answer.
    fn is_asking(&self) -> bool {
        self.asked.is_some() && !self.agreed
    }

    fn refuses(&mut self, id: MemberId) {
        self.refused.insert(id);
        (self.asked, self.agreed) = (None, false);
    }
}

#[derive(Debug, Default)]
struct Follow {
    /// The user was told that nothing is heard of the host.
    waiting: bool,
    /// The room is offered to this user, and what it answered to which offer.
    offer: Option<u64>,
    takes: Option<(u64, bool)>,
}

#[derive(Debug)]
enum State {
    Leads(Box<Lead>),
    Follows(Follow),
    Searches(Search),
    Over,
}

/// The room as one player in it sees it.
#[derive(Debug)]
pub(crate) struct Room {
    me: MemberId,
    /// The pulses it sent since it started, whatever they were for, are
    /// numbered on.
    run: u64,
    number: u64,
    /// The last term this player followed or led: it does neither in any
    /// before it.
    term: Term,
    /// The last term anyone was heard to speak of.
    seen: Term,
    roster: Roster,
    followed: Option<Followed>,
    /// The term it gave the room away in, and to whom.
    gave: Option<(Term, MemberId)>,
    state: State,
    /// Since when the roster is one without this player.
    out: Option<Duration>,
    /// Those who were in the room, are gone and said nothing.
    known: VecDeque<Member>,
    /// When it last said again what it says while there is no host.
    spoke: Option<Duration>,
    last: Moment,
    /// How long the computer slept in all.
    slept: Duration,
}

/// What a host keeps on disk of a room it has open, to go on with after its
/// player was cut short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Kept {
    /// When that was, by the calendar: since 1970.
    pub(crate) at: Duration,
    pub(crate) roster: Roster,
    /// The one before, when it still counted.
    pub(crate) before: Option<Roster>,
    /// The room stood still.
    pub(crate) paused: bool,
}

impl Room {
    /// A room just opened, by `me`. `run` is a number made up now, which no
    /// other start of a player has.
    pub(crate) fn opened(me: Member, run: u64, now: Moment) -> Self {
        let term = Term {
            round: 1,
            host: me.id,
        };
        let roster = Roster {
            stamp: Stamp { term, number: 1 },
            members: vec![me],
        };
        let lead = Lead::new(Stage::Hosts, None, now.steady);
        Self::made(me.id, run, roster, State::Leads(Box::new(lead)), now)
    }

    /// The room a host had open when its player was cut short, `today` being
    /// since 1970; none when that is too long ago. It hosts at once when the
    /// others are too few to have another, and else once they are back.
    pub(crate) fn reopened(kept: Kept, run: u64, today: Duration, now: Moment) -> Option<Self> {
        if today.abs_diff(kept.at) > KEEP {
            return None;
        }
        let me = kept.roster.host();
        let lead = Lead::new(Stage::Hosts, kept.before, now.steady);
        let mut room = Self::made(me, run, kept.roster, State::Over, now);
        room.state = if !kept.paused && lead.holds(&room.roster, me, now.steady) {
            State::Leads(Box::new(lead))
        } else {
            room.looks_for_guests()
        };
        Some(room)
    }

    /// The room `me` was let into, whose host told `roster`.
    pub(crate) fn entered(me: MemberId, run: u64, roster: Roster, now: Moment) -> Self {
        let host = roster.host();
        let mut room = Self::made(me, run, roster, State::Follows(Follow::default()), now);
        room.followed = Some(Followed {
            host,
            run: 0,
            number: 0,
            at: now.steady,
            free: false,
        });
        room
    }

    fn made(me: MemberId, run: u64, roster: Roster, state: State, now: Moment) -> Self {
        Self {
            me,
            run,
            number: 0,
            term: roster.stamp.term,
            seen: roster.stamp.term,
            roster,
            followed: None,
            gave: None,
            state,
            out: None,
            known: VecDeque::new(),
            spoke: None,
            last: now,
            slept: Duration::ZERO,
        }
    }

    pub(crate) fn roster(&self) -> &Roster {
        &self.roster
    }

    /// Whether this player is the room's host at `now`: asked before
    /// anything is done as one, and not remembered.
    pub(crate) fn hosts(&self, now: Moment) -> bool {
        match &self.state {
            State::Leads(lead) => {
                matches!(lead.stage, Stage::Hosts)
                    && lead.holds(&self.roster, self.me, now.steady + self.slept_by(now))
            }
            _ => false,
        }
    }

    pub(crate) fn is_over(&self) -> bool {
        matches!(self.state, State::Over)
    }

    /// What a host keeps on disk, `today` being since 1970: written before
    /// anything of a step is said whenever the rosters are others, and once a
    /// minute; and taken away when there is none.
    pub(crate) fn kept(&self, today: Duration) -> Option<Kept> {
        let (before, paused) = match &self.state {
            State::Leads(lead) => match &lead.stage {
                Stage::Hosts => (lead.before.clone(), false),
                Stage::Claims(search) | Stage::Spreads(search) if search.own => (None, true),
                _ => return None,
            },
            State::Searches(search) if search.own => (None, true),
            _ => return None,
        };
        Some(Kept {
            at: today,
            roster: self.roster.clone(),
            before,
            paused,
        })
    }

    /// Whether others may look for this player under its standby key. The
    /// room's first host is looked for under the room's own as well, always.
    pub(crate) fn is_looked_for(&self) -> bool {
        match &self.state {
            State::Follows(follow) => follow.waiting,
            State::Leads(_) => self.term.round > 1 || !self.known.is_empty(),
            State::Searches(_) => true,
            State::Over => false,
        }
    }

    /// The players there is to be a line to, which is opened from here: under
    /// their standby keys, and for the first host under the room's own.
    pub(crate) fn reaches(&self) -> Vec<MemberId> {
        match &self.state {
            State::Follows(_) => self.followed.iter().map(|followed| followed.host).collect(),
            State::Leads(lead) if matches!(lead.stage, Stage::Hosts) => Vec::new(),
            State::Leads(_) | State::Searches(_) => {
                let able = self.roster.members.iter().filter(|member| member.able);
                able.map(|member| member.id).filter(|id| *id != self.me).collect()
            }
            State::Over => Vec::new(),
        }
    }

    /// Whose standby key it is: one in the room or about to be, or one who
    /// was in it and is known again.
    pub(crate) fn who(&self, standby: Standby) -> Option<MemberId> {
        let coming = match &self.state {
            State::Leads(lead) => Some(lead.coming()),
            _ => None,
        };
        let coming = coming.into_iter().flatten();
        let mut all = self.roster.members.iter().chain(&self.known).chain(coming);
        all.find(|member| member.able && member.standby == standby).map(|member| member.id)
    }

    /// How long the computer slept in all, at `now`: whatever the clock that
    /// goes on meanwhile went further than the steady one, little by little
    /// as well as at once. One that is set back tells nothing, and takes
    /// nothing back.
    fn slept_by(&self, now: Moment) -> Duration {
        let steady = now.steady.saturating_sub(self.last.steady);
        self.slept + now.through.saturating_sub(self.last.through).saturating_sub(steady)
    }

    fn now(&self) -> Duration {
        self.last.steady
    }

    /// The time as a host reckons its guests' promises: what the computer
    /// slept through counts.
    fn awake(&self) -> Duration {
        self.last.steady + self.slept
    }

    /// Takes in what came, at `now`.
    pub(crate) fn step(&mut self, now: Moment, input: Input) -> Step {
        self.slept = self.slept_by(now);
        self.last = now;
        let mut step = Step::default();
        // First of all, what time alone brought: a host that no longer is one
        // does nothing more, and a promise that is over binds nobody.
        self.passes_time(&mut step);
        match input {
            Input::Tick => {}
            Input::Said(from, word) => self.said(from, word, &mut step),
            Input::Joined(member) => step.refused = !self.joined(member),
            Input::Left { id, put_out } => step.refused = !self.left(id, put_out, &mut step),
            Input::Trusts(id, trusted) => {
                let known = self.roster.get(id).is_some() || self.is_joining(id);
                step.refused = !(known && self.changes(Change::Trust(id, trusted)));
            }
            Input::Offers(to) => step.refused = !self.offers(to),
            Input::Answers(yes) => step.refused = !self.answers(yes, &mut step),
        }
        self.goes_on(&mut step);
        step
    }

    // What this player's own user and its link do.

    fn changes(&mut self, change: Change) -> bool {
        match &mut self.state {
            State::Leads(lead) if matches!(lead.stage, Stage::Hosts) => {
                lead.changes.push_back(change);
                true
            }
            _ => false,
        }
    }

    /// Whether the player joined and is in no roster yet.
    fn is_joining(&self, id: MemberId) -> bool {
        let State::Leads(lead) = &self.state else { return false };
        lead.coming().any(|member| member.id == id)
    }

    /// One with the key of another, or a number that was given already, would
    /// have everyone refuse the roster it is in.
    fn joined(&mut self, member: Member) -> bool {
        let State::Leads(lead) = &self.state else { return false };
        let is_other = |other: &Member| other.id < member.id && other.standby != member.standby;
        let fits = {
            let mut others = self.roster.members.iter().chain(lead.coming()).chain(&self.known);
            self.roster.members.len() + lead.changes.len() < MOST && others.all(is_other)
        };
        fits && self.changes(Change::Add(member, self.awake()))
    }

    fn left(&mut self, id: MemberId, put_out: bool, step: &mut Step) -> bool {
        if id == self.me || !(self.roster.get(id).is_some() || self.is_joining(id)) {
            return false;
        }
        if !self.changes(Change::Remove(id)) {
            return false;
        }
        self.known.retain(|member| member.id != id);
        let State::Leads(lead) = &mut self.state else { return false };
        // Who was put out may not have heard of it, and counts for as long
        // as a roster that it is in does.
        if !put_out {
            lead.left.insert(id);
        }
        if lead.offer.take_if(|offer| offer.to == id).is_some() {
            step.news.push(News::NotTaken(id));
        }
        true
    }

    fn knows(&mut self, member: Member) {
        self.known.push_back(member);
        if self.known.len() > KNOWN {
            self.known.pop_front();
        }
    }

    fn offers(&mut self, to: Option<MemberId>) -> bool {
        let (me, now) = (self.me, self.now());
        let State::Leads(lead) = &mut self.state else { return false };
        let is_able = |id| id != me && self.roster.get(id).is_some_and(|member| member.able);
        if !matches!(lead.stage, Stage::Hosts) || !to.is_none_or(is_able) {
            return false;
        }
        lead.offers += 1;
        lead.offer = to.map(|to| Offer {
            to,
            number: lead.offers,
            since: now,
        });
        lead.pulsed = None;
        true
    }

    fn answers(&mut self, yes: bool, step: &mut Step) -> bool {
        match &mut self.state {
            State::Follows(Follow {
                offer: Some(offer),
                takes: takes @ None,
                ..
            }) => {
                *takes = Some((*offer, yes));
                self.answers_pulse(step);
                true
            }
            State::Searches(search) if search.is_asking() => {
                if yes {
                    search.agreed = true;
                } else {
                    search.refuses(self.me);
                }
                self.spoke = None;
                step.news.push(News::AskNoMore);
                true
            }
            _ => false,
        }
    }

    // What others say.

    fn said(&mut self, from: MemberId, word: Word, step: &mut Step) {
        let (Word::Pulse { term, .. }
        | Word::Heard { term, .. }
        | Word::Free { term, .. }
        | Word::With { term, .. }
        | Word::Later { term, .. }) = &word;
        if from == self.me || term.round > self.seen.round.saturating_add(ROUNDS) {
            return;
        }
        self.seen = self.seen.max(*term);
        if self.is_over() {
            // Whoever still looks for a host is told that there is none here.
            if matches!(word, Word::With { how, .. } if how != Stand::Over) {
                step.says.push((from, self.says_with(Stand::Over, Vec::new())));
            }
            return;
        }
        match word {
            Word::Pulse {
                run,
                number,
                term,
                hosts,
                base,
                roster,
                offer,
            } => {
                // Nobody says for another that it is there.
                if term.host == from {
                    self.pulse((run, number, term), hosts, base, roster, offer, step);
                }
            }
            Word::Heard {
                run,
                number,
                term,
                has,
                takes,
            } => self.heard(from, (run, number, term), has, takes, step),
            Word::Free { term, next } => self.freed(from, term, next, step),
            Word::With {
                how,
                refused,
                roster,
                ..
            } => self.with(from, how, refused, roster, step),
            Word::Later { term, roster } => {
                // One that goes by what is not the last begins anew with that,
                // unless it did already; a host goes on to a later term by
                // itself.
                let is_later = term > self.term || roster.stamp > self.roster.stamp;
                if is_later && self.is_to_host() {
                    self.withdraws(step);
                }
                self.takes_anothers(roster);
            }
        }
    }

    /// Takes a later roster of another's than the host's: only while there is
    /// no host, which tells its own.
    fn takes_anothers(&mut self, roster: Roster) {
        if matches!(self.state, State::Searches(_))
            && roster.stamp > self.roster.stamp
            && roster.is_sound()
        {
            self.roster = roster;
        }
    }

    /// Whether this player is free to follow another than it did: that one
    /// let go of it, or was not heard of for as long as was promised.
    fn is_free(&self) -> bool {
        self.followed
            .is_none_or(|followed| followed.free || self.now() >= followed.at + WAIT)
    }

    fn pulse(
        &mut self,
        (run, number, term): (u64, u64, Term),
        hosts: bool,
        base: Stamp,
        roster: Option<Roster>,
        offer: Option<u64>,
        step: &mut Step,
    ) {
        let (from, now) = (term.host, self.now());
        if let State::Searches(search) = &mut self.state
            && !hosts
        {
            search.heard.insert(from, (now, Stand::Asked));
        }
        // What was promised was promised to the player, whatever its term.
        // Nobody who only says that it hosts takes the room from a host that
        // is there.
        let kept = self.followed.filter(|followed| followed.host == from && !followed.free);
        let free = match &self.state {
            State::Leads(_) => hosts && self.is_to_host(),
            _ => self.is_free(),
        };
        let is_last = hosts || base >= self.roster.stamp;
        let same = kept.is_some() && term == self.term;
        if !(same || (term > self.term && (kept.is_some() || free) && is_last)) {
            if term < self.term || !is_last {
                let word = Word::Later {
                    term: self.seen,
                    roster: self.roster.clone(),
                };
                step.says.push((from, word));
            }
            return;
        }
        if let State::Leads(_) = self.state {
            self.withdraws(step);
        }
        self.term = term;
        // Numbers begin anew with each start of the host's player. One that
        // a later one overtook tells nothing but that the host was there.
        let last = kept.filter(|kept| kept.run == run).map_or(0, |kept| kept.number);
        self.followed = Some(Followed {
            host: from,
            run,
            number: number.max(last),
            at: now,
            free: false,
        });
        if number >= last {
            // Its own roster is the last there is, whatever else was told.
            if let Some(roster) = roster.filter(|roster| {
                let (its, had) = (roster.stamp, self.roster.stamp);
                its.term == term && (had.term != term || its > had) && roster.is_sound()
            }) {
                self.roster = roster;
            }
            if hosts {
                self.is_hosted(from, offer, step);
            }
        }
        self.answers_pulse(step);
    }

    /// The player `host`, which this one follows, hosts, and makes this offer.
    fn is_hosted(&mut self, host: MemberId, offer: Option<u64>, step: &mut Step) {
        let mut follow = match &mut self.state {
            State::Follows(follow) => {
                if follow.waiting {
                    step.news.push(News::Back);
                }
                std::mem::take(follow)
            }
            State::Searches(search) => {
                if search.is_asking() {
                    step.news.push(News::AskNoMore);
                }
                let back = search.lost == Some(host);
                step.news.push(if back { News::Back } else { News::Follows(host) });
                Follow::default()
            }
            State::Leads(_) | State::Over => return,
        };
        follow.waiting = false;
        if follow.offer != offer {
            if follow.offer.is_some() && follow.takes.is_none() {
                step.news.push(News::OfferedNoMore);
            }
            if offer.is_some() {
                step.news.push(News::OfferedMe);
            }
            (follow.offer, follow.takes) = (offer, None);
        }
        self.state = State::Follows(follow);
    }

    fn answers_pulse(&self, step: &mut Step) {
        if let Some(followed) = self.followed {
            let takes = match &self.state {
                State::Follows(follow) => follow.takes,
                _ => None,
            };
            let word = Word::Heard {
                run: followed.run,
                number: followed.number,
                term: self.term,
                has: self.roster.stamp,
                takes,
            };
            step.says.push((followed.host, word));
        }
    }

    fn heard(
        &mut self,
        from: MemberId,
        (run, number, term): (u64, u64, Term),
        has: Stamp,
        takes: Option<(u64, bool)>,
        step: &mut Step,
    ) {
        if term.host != self.me {
            return;
        }
        let lead = match &mut self.state {
            State::Leads(lead) if term == self.term => lead,
            // Whoever follows this player in a term it leads no more is let
            // go; not one that is behind and hears of the later one.
            state => {
                if !matches!(state, State::Leads(_)) {
                    let next = self.gave.filter(|(gave, _)| *gave == term).map(|(_, to)| to);
                    step.says.push((from, Word::Free { term, next }));
                }
                return;
            }
        };
        if run != self.run {
            return;
        }
        let Some((_, sent)) = lead.sent.iter().find(|(sent, _)| *sent == number).copied() else {
            return;
        };
        let answered = lead.answered.entry(from).or_insert(sent);
        *answered = (*answered).max(sent);
        lead.has.insert(from, has);
        // One who was out of reach for long follows again: it is in the room.
        if matches!(lead.stage, Stage::Hosts)
            && let Some(at) = self.known.iter().position(|known| known.id == from)
            && let Some(back) = self.known.remove(at)
        {
            lead.changes.push_back(Change::Add(back, sent));
        }
        if let (Some(offer), Some((number, takes))) = (lead.offer, takes)
            && offer.to == from
            && offer.number == number
        {
            if takes {
                self.gives(from, step);
            } else {
                lead.offer = None;
                step.news.push(News::NotTaken(from));
            }
        }
    }

    /// Hosts no longer, and has everyone follow `to`: when enough are there to
    /// do so, and once every change of the roster is known.
    fn gives(&mut self, to: MemberId, step: &mut Step) {
        let (me, awake) = (self.me, self.awake());
        let State::Leads(lead) = &mut self.state else { return };
        if lead.before.is_some() || !lead.changes.is_empty() {
            return;
        }
        let is_there = |id| lead.is_kept(id, me, awake, SILENT) && !lead.left.contains(&id);
        if !self.roster.elects(is_there) {
            lead.offer = None;
            step.news.push(News::NotGiven(to));
            return;
        }
        self.gave = Some((self.term, to));
        self.lets_go(Some(to), step);
        step.news.push(News::Gave(to));
        self.state = State::Searches(Search {
            since: self.now(),
            first: vec![to, me],
            own: true,
            ..Search::default()
        });
    }

    /// Leads its term no longer, and says so to everyone at once: who does
    /// not hear it asks.
    fn lets_go(&mut self, next: Option<MemberId>, step: &mut Step) {
        self.followed = None;
        self.spoke = None;
        let word = Word::Free {
            term: self.term,
            next,
        };
        self.says_to_all(&word, step);
    }

    fn freed(&mut self, from: MemberId, term: Term, next: Option<MemberId>, step: &mut Step) {
        let Some(followed) = self.followed.as_mut() else { return };
        if followed.host != from || term != self.term || followed.free {
            return;
        }
        followed.free = true;
        self.spoke = None;
        if let State::Follows(follow) = &self.state {
            let takes = follow.takes.filter(|_| next == Some(self.me));
            if follow.offer.is_some() && follow.takes.is_none() {
                step.news.push(News::OfferedNoMore);
            }
            self.state = State::Searches(Search {
                since: self.last.steady,
                first: next.into_iter().chain([from]).collect(),
                lost: next.is_none().then_some(from),
                agreed: takes.is_some_and(|(_, takes)| takes),
                ..Search::default()
            });
        }
    }

    /// Is to host no more for now, and goes on with what it was about.
    fn withdraws(&mut self, step: &mut Step) {
        self.lets_go(None, step);
        let (me, now) = (self.me, self.now());
        let State::Leads(lead) = &mut self.state else { return };
        if let Stage::Claims(search) | Stage::Spreads(search) = &mut lead.stage {
            let place = self.roster.members.iter().filter(|member| member.id <= me).count();
            search.waits = now + APART.saturating_mul(u32::try_from(place).unwrap_or(u32::MAX));
            self.state = State::Searches(std::mem::take(search));
        }
    }

    fn with(
        &mut self,
        from: MemberId,
        how: Stand,
        refused: Vec<MemberId>,
        roster: Roster,
        step: &mut Step,
    ) {
        if roster.stamp > self.roster.stamp && self.is_to_host() {
            self.withdraws(step);
        }
        self.takes_anothers(roster);
        let now = self.now();
        let search = match &mut self.state {
            State::Searches(search) => search,
            // The host is found: who looks for one is told, and nobody else.
            State::Leads(lead) => {
                step.says.extend(
                    lead.pulse(from, self.run, self.term, &self.roster).map(|word| (from, word)),
                );
                match &mut lead.stage {
                    Stage::Claims(search) | Stage::Spreads(search) => search,
                    Stage::Hosts => return,
                }
            }
            State::Follows(_) | State::Over => return,
        };
        search.heard.insert(from, (now, how));
        let others = refused.into_iter().filter(|id| *id != self.me);
        search.refused.extend(others.filter(|id| self.roster.get(*id).is_some()));
        if matches!(how, Stand::Refuses | Stand::Over) {
            search.refused.insert(from);
        }
        // Told once a player that is asked.
        if how == Stand::Asked && search.told != Some(from) && !search.agreed {
            search.told = Some(from);
            step.news.push(News::Asking(from));
        }
    }

    /// Whether it leads, and does not host yet.
    fn is_to_host(&self) -> bool {
        matches!(&self.state, State::Leads(lead) if !matches!(lead.stage, Stage::Hosts))
    }

    fn says_with(&self, how: Stand, refused: Vec<MemberId>) -> Word {
        Word::With {
            term: self.seen,
            how,
            refused,
            roster: self.roster.clone(),
        }
    }

    fn says_to_all(&self, word: &Word, step: &mut Step) {
        let is_other = |member: &&Member| member.able && member.id != self.me;
        let others = self.roster.members.iter().filter(is_other);
        step.says.extend(others.map(|member| (member.id, word.clone())));
    }

    /// Whether it is time to say again what is said while there is no host.
    fn speaks(&mut self) -> bool {
        let speaks = self.spoke.is_none_or(|spoke| self.now() >= spoke + PULSE);
        if speaks {
            self.spoke = Some(self.now());
        }
        speaks
    }

    // What time brings.

    fn goes_on(&mut self, step: &mut Step) {
        self.passes_time(step);
        let is_out = !self.is_over() && self.roster.get(self.me).is_none();
        self.out = is_out.then(|| self.out.unwrap_or(self.now()));
        if self.out.is_some_and(|out| self.now() >= out + OUT) {
            self.is_over_now(step);
        }
        match &self.state {
            State::Leads(_) => self.leads(step),
            State::Searches(_) => self.searches(step),
            State::Follows(_) | State::Over => {}
        }
    }

    /// Ends what only time ends: a host's that may be one no longer, and a
    /// guest's waiting.
    fn passes_time(&mut self, step: &mut Step) {
        let (me, awake, now) = (self.me, self.awake(), self.now());
        match &mut self.state {
            State::Leads(lead) => {
                if matches!(lead.stage, Stage::Hosts) && !lead.holds(&self.roster, me, awake) {
                    step.news.push(News::Paused);
                    self.lets_go(None, step);
                    self.state = self.looks_for_guests();
                }
            }
            State::Follows(follow) => {
                let Some(followed) = self.followed else { return };
                if !follow.waiting && now >= followed.at + SILENT {
                    follow.waiting = true;
                    step.news.push(News::Waiting(followed.host));
                }
                if now >= followed.at + WAIT {
                    if follow.offer.is_some() && follow.takes.is_none() {
                        step.news.push(News::OfferedNoMore);
                    }
                    self.spoke = None;
                    self.state = State::Searches(Search {
                        since: now,
                        first: vec![followed.host],
                        lost: Some(followed.host),
                        ..Search::default()
                    });
                } else if follow.waiting && self.speaks() {
                    // It may have let go of its guests, and that been lost.
                    self.answers_pulse(step);
                }
            }
            State::Searches(_) | State::Over => {}
        }
    }

    fn looks_for_guests(&self) -> State {
        State::Searches(Search {
            since: self.now(),
            own: true,
            agreed: true,
            ..Search::default()
        })
    }

    fn leads(&mut self, step: &mut Step) {
        let (me, awake, now) = (self.me, self.awake(), self.now());
        let State::Leads(lead) = &mut self.state else { return };
        if let Stage::Claims(search) = &mut lead.stage
            && self.roster.elects(|id| id == me || lead.answered.contains_key(&id))
        {
            // More than half promised to follow nobody else. That they go by
            // its roster now makes sure that they never elect anyone by the
            // one before.
            lead.stage = Stage::Spreads(std::mem::take(search));
            let roster = Roster {
                stamp: Stamp {
                    term: self.term,
                    number: 1,
                },
                members: self.roster.members.clone(),
            };
            lead.before = Some(std::mem::replace(&mut self.roster, roster));
            lead.pulsed = None;
        }
        if let Stage::Spreads(search) = &lead.stage
            && self.roster.elects(|id| lead.has(id, me, self.roster.stamp))
        {
            step.news.push(if search.own { News::GoesOn } else { News::Hosts });
            lead.stage = Stage::Hosts;
            lead.since = now;
            lead.pulsed = None;
        }
        if !matches!(lead.stage, Stage::Hosts) {
            if now >= lead.since + CLAIM {
                self.withdraws(step);
                return self.searches(step);
            }
            return self.pulses(step);
        }
        // Some may have followed another who is not to host, and follow
        // nobody in a term before that any more.
        if self.seen > self.term && now >= lead.termed + AGAIN {
            self.term.round = self.seen.round + 1;
            self.seen = self.term;
            lead.termed = now;
            let before = self.roster.clone();
            self.roster.stamp = Stamp {
                term: self.term,
                number: 1,
            };
            lead.before.get_or_insert(before);
            lead.pulsed = None;
        }
        if let Some(offer) = lead.offer.take_if(|offer| now >= offer.since + ANSWER) {
            step.news.push(News::NotTaken(offer.to));
        }
        lead.settle(&self.roster, me);
        while lead.before.is_none()
            && let Some(change) = lead.changes.pop_front()
        {
            let before = self.roster.clone();
            let members = &mut self.roster.members;
            match change {
                Change::Add(member, since) if before.get(member.id).is_none() => {
                    let at = members.partition_point(|other| other.id < member.id);
                    members.insert(at, member);
                    let answered = lead.answered.entry(member.id).or_insert(since);
                    *answered = (*answered).max(since);
                }
                Change::Remove(id) => members.retain(|member| member.id != id),
                Change::Trust(id, trusted) => {
                    for member in members.iter_mut().filter(|member| member.id == id) {
                        member.trusted = trusted;
                    }
                }
                Change::Add(..) => {}
            }
            if self.roster.members != before.members {
                self.roster.stamp.number += 1;
                lead.before = Some(before);
                lead.pulsed = None;
                lead.settle(&self.roster, me);
            }
        }
        // Whoever is gone leaves the roster, or it would take ever fewer for
        // the room to stand still. It is known again, and has its place.
        if lead.before.is_none() && lead.changes.is_empty() {
            let is_gone = |member: &&Member| {
                member.able
                    && !lead.is_kept(member.id, me, awake, LEASE)
                    && now >= lead.since + LEASE
            };
            if let Some(gone) = self.roster.members.iter().find(is_gone).copied() {
                lead.changes.push_back(Change::Remove(gone.id));
                self.knows(gone);
            }
        }
        self.pulses(step);
    }

    fn pulses(&mut self, step: &mut Step) {
        let (awake, now) = (self.awake(), self.now());
        let State::Leads(lead) = &mut self.state else { return };
        if lead.pulsed.is_some_and(|pulsed| now < pulsed + PULSE) {
            return;
        }
        lead.pulsed = Some(now);
        self.number += 1;
        lead.sent.push_back((self.number, awake));
        // An answer to an older one promises nothing any more.
        lead.sent.retain(|(_, sent)| awake < *sent + LEASE);
        // Whoever was in the roster before is to know that it is not in this
        // one, and whoever was once may ask where the room is.
        let before = lead.before.iter().flat_map(|before| &before.members);
        let all = self.roster.members.iter().chain(before).chain(&self.known);
        let to = all.filter(|member| member.able && member.id != self.me);
        let to: BTreeSet<MemberId> = to.map(|member| member.id).collect();
        for id in to {
            let word = lead.pulse(id, self.run, self.term, &self.roster);
            step.says.extend(word.map(|word| (id, word)));
        }
    }

    fn searches(&mut self, step: &mut Step) {
        let (me, now, free) = (self.me, self.now(), self.is_free());
        let State::Searches(search) = &mut self.state else { return };
        let is_there = |search: &Search, id| id == me || search.stands(id, now).is_some();
        let enough = self.roster.elects(|id| is_there(search, id));
        search.enough = enough.then(|| search.enough.unwrap_or(now));
        if search.agreed && enough && free && now >= search.waits {
            return self.claims(step);
        }
        if search.is_asking() && search.asked.is_some_and(|asked| now >= asked + ANSWER) {
            search.refuses(me);
            self.spoke = None;
            step.news.push(News::AskNoMore);
        }
        if !search.own {
            // Too few could ever follow anyone; or those who are there do not
            // want to, and the host is not back either; or they do not find
            // together.
            let could = |id| {
                let is_over = search.heard.get(&id).is_some_and(|(_, how)| *how == Stand::Over);
                !is_over && (Some(id) != search.lost || is_there(search, id))
            };
            let wants = |id| is_there(search, id) && !search.refused.contains(&id);
            let waited = search.lost.is_none() || now >= search.since + WAIT;
            if !self.roster.elects(could)
                || (enough && waited && !self.roster.members.iter().any(|member| wants(member.id)))
                || now >= search.since + TRIES
            {
                self.is_over_now(step);
                return;
            }
        }
        // Whoever is asked is waited for. Then those in line before this
        // player have a while each to be asked, when they are there or may
        // yet come. Two who know another line each do not wait for each other
        // for ever by that.
        let mut others = self.roster.members.iter();
        if others.any(|member| search.stands(member.id, now) == Some(Stand::Asked)) {
            search.enough = None;
        }
        let line = self.roster.line();
        let mut order = search.first.clone();
        order.extend(line.into_iter().filter(|id| !search.first.contains(id)));
        let before: Vec<MemberId> = order.iter().copied().take_while(|id| *id != me).collect();
        let before = before.into_iter().filter(|id| !search.refused.contains(id));
        let (there, gone): (Vec<_>, Vec<_>) = before.partition(|id| is_there(search, *id));
        // The host was waited for already.
        let is_waited =
            gone.iter().all(|id| Some(*id) == search.lost) || now >= search.since + REACH;
        let behind = u32::try_from(there.len()).unwrap_or(u32::MAX);
        let is_next = order.contains(&me)
            && !search.refused.contains(&me)
            && is_waited
            && search.enough.is_some_and(|since| now >= since + REACH.saturating_mul(behind));
        if is_next && search.asked.is_none() && !search.agreed {
            // Whoever gave the room away takes it back unasked.
            if search.own {
                search.agreed = true;
            } else {
                search.asked = Some(now);
                step.news.push(News::AskMe);
            }
            self.spoke = None;
        }
        if !self.speaks() {
            return;
        }
        let State::Searches(search) = &self.state else { return };
        let how = if search.refused.contains(&me) {
            Stand::Refuses
        } else if enough && (search.asked.is_some() || search.agreed) {
            Stand::Asked
        } else {
            Stand::Looks
        };
        let word = self.says_with(how, search.refused.iter().copied().collect());
        self.says_to_all(&word, step);
        // One who was to host and does not, or the host before, says that
        // whoever followed it is free, which may have been lost.
        if self.followed.is_some_and(|followed| !followed.free) {
            self.answers_pulse(step);
        }
    }

    fn is_over_now(&mut self, step: &mut Step) {
        let mut refused = Vec::new();
        match &self.state {
            State::Searches(search) => {
                if search.is_asking() {
                    step.news.push(News::AskNoMore);
                }
                refused.extend(&search.refused);
            }
            State::Follows(follow) if follow.offer.is_some() && follow.takes.is_none() => {
                step.news.push(News::OfferedNoMore);
            }
            _ => {}
        }
        self.says_to_all(&self.says_with(Stand::Over, refused), step);
        self.state = State::Over;
        step.news.push(News::Over);
    }

    /// Is to host: it says so, and does once enough follow it and have its
    /// roster.
    fn claims(&mut self, step: &mut Step) {
        let State::Searches(search) = &mut self.state else { return };
        let search = std::mem::take(search);
        self.term = Term {
            round: self.seen.round + 1,
            host: self.me,
        };
        self.seen = self.term;
        self.followed = None;
        let lead = Lead::new(Stage::Claims(search), None, self.now());
        self.state = State::Leads(Box::new(lead));
        self.leads(step);
    }
}
