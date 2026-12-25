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
//! **One voice a term.** Every host has a term, one higher than any before
//! it. A player follows one host a term, and says so by answering its
//! pulses; there is no other vote. Two halves of one roster that are each
//! more than half share a player, and that one followed only one of them.
//!
//! **A promise with an end.** Who answers a pulse promises to follow nobody
//! else for [`WAIT`] from when it came. The host counts from when it *sent*
//! the pulse, which is earlier, and only for [`LEASE`], which is shorter.
//! Once so many promises are over that those players could be electing
//! another, it no longer hosts ([`Room::hosts`]), and does so again only
//! when enough of them answer. It is always the first to stop.
//!
//! **One change at a time.** The roster changes by one player, and again only
//! once enough of those in the one before know of it ([`Lead::settle`]), so
//! that whoever still goes by the one before cannot elect anyone.
//!
//! A computer that slept does not know by its steady clock for how long. A
//! host that finds the clock on the wall ahead of it takes that for time that
//! passed ([`Moment`]): a clock that was only put right costs it a moment's
//! pause.
//!
//! # How it goes
//!
//! Without a word from the host its guests wait for it [`WAIT`] long. Then
//! each reaches for the first in line ([`Roster::line`]): friends the host
//! trusted before others, and those before who came after. The first in line
//! that has more than half with it is asked, and leads once it said yes and
//! they follow. One that says no, says nothing for [`ANSWER`], or is not
//! there is passed over. When nobody is left, the room is over.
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

use std::collections::{HashMap, VecDeque};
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
/// How long a host is silent before its guests are told.
const SILENT: Duration = Duration::from_secs(6);
/// How long one in line is tried to be reached, or is silent once it was.
const REACH: Duration = Duration::from_secs(20);
/// How long the next in line waits for more than half to come to it: those
/// who lost the host later, or first tried another, are on their way.
const GATHER: Duration = Duration::from_secs(45);
/// How long one that said yes waits to be followed.
const CLAIM: Duration = Duration::from_secs(15);
/// For how long whoever came to one in line counts as being with it.
const WITH: Duration = Duration::from_secs(7);
/// How long a host that may not act as one waits for its guests before it
/// looks for whoever hosts by now.
const YIELD: Duration = Duration::from_secs(30);
/// The pulses a host remembers having sent.
const PULSES: usize = 64;
/// How far the clock on the wall runs ahead of the steady one before the
/// computer is taken to have slept.
const SLEPT: Duration = Duration::from_secs(2);
/// The players who left that a host knows again, at most.
const KNOWN: usize = 32;
/// The players in a room, at most: more than its link lets in.
const MOST: usize = 32;
/// How many terms further than the last one known another may be: there is
/// one more for each try, and no player makes up so many that none is left.
const TERMS: u64 = 1000;

/// A player in the room: the number its host gave it. Whoever comes back as
/// itself keeps it.
pub(crate) type MemberId = u64;

/// The public half of the key a player can be reached under once there is no
/// host: made as it came into this room, and good for nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

/// Which roster: the later one is the greater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Stamp {
    pub(crate) term: u64,
    pub(crate) number: u64,
}

/// Who is in the room, those who came first before the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Roster {
    pub(crate) stamp: Stamp,
    pub(crate) host: MemberId,
    pub(crate) members: Vec<Member>,
}

impl Roster {
    pub(crate) fn get(&self, id: MemberId) -> Option<&Member> {
        self.members.iter().find(|member| member.id == id)
    }

    /// Whether it can be one: as many as there may be at most, each of them
    /// once.
    fn is_sound(&self) -> bool {
        let is_once = |(at, member): (usize, &Member)| {
            let others = &self.members[..at];
            others.iter().all(|other| other.id != member.id && other.standby != member.standby)
        };
        self.members.len() <= MOST && self.members.iter().enumerate().all(is_once)
    }

    /// Whether those of whom `with` holds are more than half of the room, and
    /// so may have a host of their own.
    fn elects(&self, with: impl Fn(MemberId) -> bool) -> bool {
        2 * self.count(with) > self.members.len()
    }

    /// Whether all but those of whom `with` holds are too few to have a host
    /// of their own.
    fn is_held(&self, with: impl Fn(MemberId) -> bool) -> bool {
        !self.elects(|id| !with(id))
    }

    fn count(&self, with: impl Fn(MemberId) -> bool) -> usize {
        self.members.iter().filter(|member| member.able && with(member.id)).count()
    }

    /// Who may host after this roster's host, the next one first.
    pub(crate) fn line(&self) -> Vec<MemberId> {
        let able = |trusted| {
            self.members
                .iter()
                .filter(move |member| {
                    member.able && member.trusted == trusted && member.id != self.host
                })
                .map(|member| member.id)
        };
        able(true).chain(able(false)).collect()
    }
}

/// What players say to each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Word {
    /// The host is there; or one who is to be, once enough follow it.
    Pulse {
        number: u64,
        term: u64,
        host: MemberId,
        elected: bool,
        /// The roster it goes by, for one that was not elected: whoever knows
        /// a later one does not follow it.
        base: Stamp,
        /// The roster, for whoever has not said that it has it.
        roster: Option<Roster>,
        /// The room is offered to whom this is said.
        offered: bool,
    },
    /// The answer to a pulse: the last one that came.
    Heard {
        number: u64,
        term: u64,
        has: Stamp,
        /// The answer to an offer of the room.
        takes: Option<bool>,
    },
    /// There is no host here of this term, or no longer: whoever followed it
    /// is free to follow another at once; first of all `next`, when the host
    /// gave the room to that one.
    Free { term: u64, next: Option<MemberId> },
    /// The host is lost here, and whom this is said to is next in line.
    With { term: u64, roster: Roster },
    /// How it is with the one that is next in line; and the roster it goes
    /// by.
    Stands { how: Stand, roster: Roster },
    /// The term or the roster gone by is not the last one: this is.
    Later { term: u64, roster: Roster },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stand {
    /// It still waits for the host or for another in line.
    Elsewhere,
    /// It waits for more than half to come to it.
    Gathering,
    /// Its user is being asked.
    Asked,
    /// It does not host.
    Passes,
    /// There is a host, and it follows it.
    Follows { host: MemberId, term: u64 },
}

/// What a player is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Input {
    /// Time went by: about once a second, whatever else comes.
    Tick,
    /// A line to the player is open; whatever was said over one before may
    /// have been lost.
    Connected(MemberId),
    /// The player, which proved to be this one, says something.
    Said(MemberId, Word),
    /// A host's: the player was let in.
    Joined(Member),
    /// A host's: the player left, was put out, or is gone. One that was put
    /// out is not known again.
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
    /// It is back, or this player is.
    Back,
    /// The player is being asked whether it hosts.
    Asking(MemberId),
    /// This user is asked whether to host.
    AskMe,
    /// It is asked no more.
    AskNoMore,
    /// This user is offered the room.
    OfferedMe,
    /// The guest does not take the room, or did not answer.
    NotTaken(MemberId),
    /// This player hosts from here on.
    Hosts,
    /// This player hosts no longer for the moment: too many are out of reach.
    /// It is to do nothing as a host until it is told that it is again.
    Paused,
    /// The host is this one from here on.
    Follows(MemberId),
    /// Nobody hosts the room any more.
    Over,
}

/// What time it is: by a clock that only goes on, as it does, and by the one
/// on the wall, which goes on while a computer sleeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Moment {
    pub(crate) steady: Duration,
    pub(crate) wall: Duration,
}

/// What comes of an input: what to say, each to whom, and what to tell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) says: Vec<(MemberId, Word)>,
    pub(crate) news: Vec<News>,
}

/// The host a player follows, or followed last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Followed {
    host: MemberId,
    /// The last pulse that came of it, and when, by the steady clock.
    number: u64,
    at: Duration,
    /// It let go of this player: nothing was promised any more.
    free: bool,
}

/// One change of the roster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Add(Member),
    Remove(MemberId),
    Trust(MemberId, bool),
}

/// What a host has, and one who is to be.
#[derive(Debug)]
struct Lead {
    /// It has more than half: until then it is no host.
    elected: bool,
    since: Duration,
    /// The pulses sent, and when, by the clock that counts sleep.
    sent: VecDeque<(u64, Duration)>,
    pulsed: Option<Duration>,
    number: u64,
    /// The pulse last answered by each, as the time that was sent.
    answered: HashMap<MemberId, Duration>,
    /// The roster each has.
    has: HashMap<MemberId, Stamp>,
    /// The roster before, while some may elect a host by it.
    before: Option<Roster>,
    changes: VecDeque<Change>,
    /// Since when it may not act as a host.
    paused: Option<Duration>,
    /// Whom the room is offered to, and since when.
    offer: Option<(MemberId, Duration)>,
    /// Of one who is to be the host: the search it goes back to when it does
    /// not come to that.
    from: Option<Search>,
}

impl Lead {
    fn new(elected: bool, before: Option<Roster>, now: Duration) -> Self {
        Self {
            elected,
            since: now,
            sent: VecDeque::new(),
            pulsed: None,
            number: 0,
            answered: HashMap::new(),
            has: HashMap::new(),
            before,
            changes: VecDeque::new(),
            paused: None,
            offer: None,
            from: None,
        }
    }

    /// Whether what the player `id` promised holds still.
    fn is_kept(&self, id: MemberId, me: MemberId, now: Duration) -> bool {
        id == me || self.answered.get(&id).is_some_and(|sent| now < *sent + LEASE)
    }

    /// Whether no other can have become the host by any roster that some go
    /// by still.
    fn holds(&self, roster: &Roster, me: MemberId, now: Duration) -> bool {
        let kept = |id| self.is_kept(id, me, now);
        roster.is_held(kept) && self.before.as_ref().is_none_or(|before| before.is_held(kept))
    }

    /// Lets go of the roster before once enough of those in it have the one
    /// there is: whoever has not are too few to elect anyone.
    fn settle(&mut self, roster: &Roster, me: MemberId) {
        let knows = |id| id == me || self.has.get(&id) == Some(&roster.stamp);
        if self.before.as_ref().is_some_and(|before| before.is_held(knows)) {
            self.before = None;
        }
    }
}

/// What one who lost the host is about.
#[derive(Debug, Default)]
struct Search {
    since: Duration,
    /// Who goes before the line: whom the host gave the room to, then the
    /// host itself.
    first: Vec<MemberId>,
    /// The host that is lost: it is none of those in line.
    lost: Option<MemberId>,
    /// Those who do not host.
    passed: Vec<MemberId>,
    /// Who is next, since when, and when something came of it last.
    at: Option<(MemberId, Duration)>,
    heard: Option<Duration>,
    /// Of this player, while it is next: who is with it and since when it
    /// said so last; since when its user is asked; and that it said yes.
    with: HashMap<MemberId, Duration>,
    asked: Option<Duration>,
    agreed: bool,
    /// Another says that this is the host.
    told: Option<MemberId>,
}

#[derive(Debug)]
enum State {
    Leads(Box<Lead>),
    Follows {
        /// The user was told that nothing is heard of the host.
        waiting: bool,
        /// The room is offered to this user, and what it answered.
        offered: bool,
        takes: Option<bool>,
    },
    Searches(Search),
    Over,
}

impl State {
    fn follows() -> Self {
        Self::Follows {
            waiting: false,
            offered: false,
            takes: None,
        }
    }
}

/// The room as one player in it sees it.
#[derive(Debug)]
pub(crate) struct Room {
    me: MemberId,
    /// The last term this player followed or led: it does neither in any
    /// before it, nor twice in one.
    term: u64,
    roster: Roster,
    followed: Option<Followed>,
    /// The last term anyone was heard to speak of.
    seen: u64,
    /// The last term it led and leads no more, and whom it gave the room to.
    let_go: Option<(u64, Option<MemberId>)>,
    /// When it last said again what it says while there is no host.
    spoke: Option<Duration>,
    state: State,
    /// Those who were in the room and are not in the roster any more.
    known: VecDeque<Member>,
    last: Option<Moment>,
    /// How long the computer slept in all.
    slept: Duration,
    /// By the steady clock.
    now: Duration,
}

/// What a host keeps on disk of a room it has open, to go on with after its
/// player was cut short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Kept {
    pub(crate) roster: Roster,
    /// The one before, when it still counted.
    pub(crate) before: Option<Roster>,
}

impl Room {
    /// A room just opened, by `me`.
    pub(crate) fn opened(me: Member, now: Moment) -> Self {
        let roster = Roster {
            stamp: Stamp { term: 1, number: 1 },
            host: me.id,
            members: vec![me],
        };
        let lead = Lead::new(true, None, now.steady);
        Self::made(me.id, 1, roster, State::Leads(Box::new(lead)), now)
    }

    /// The room a host had open when its player was cut short. It hosts once
    /// enough of the others answer, and not before.
    pub(crate) fn reopened(kept: Kept, now: Moment) -> Self {
        let (me, term) = (kept.roster.host, kept.roster.stamp.term);
        let mut lead = Lead::new(true, kept.before, now.steady);
        lead.paused = Some(now.steady);
        Self::made(me, term, kept.roster, State::Leads(Box::new(lead)), now)
    }

    /// The room `me` was let into, whose host told `roster`.
    pub(crate) fn entered(me: MemberId, roster: Roster, now: Moment) -> Self {
        let (term, host) = (roster.stamp.term, roster.host);
        let mut room = Self::made(me, term, roster, State::follows(), now);
        room.followed = Some(Followed {
            host,
            number: 0,
            at: now.steady,
            free: false,
        });
        room
    }

    fn made(me: MemberId, term: u64, roster: Roster, state: State, now: Moment) -> Self {
        Self {
            me,
            term,
            roster,
            followed: None,
            seen: term,
            let_go: None,
            spoke: None,
            state,
            known: VecDeque::new(),
            last: Some(now),
            slept: Duration::ZERO,
            now: now.steady,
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
                lead.elected
                    && lead.paused.is_none()
                    && lead.holds(&self.roster, self.me, now.steady + self.slept_by(now))
            }
            _ => false,
        }
    }

    pub(crate) fn is_over(&self) -> bool {
        matches!(self.state, State::Over)
    }

    /// What a host keeps on disk, written before anything of a step is said,
    /// and taken away once it leads no more (none).
    pub(crate) fn kept(&self) -> Option<Kept> {
        match &self.state {
            State::Leads(lead) if lead.elected => Some(Kept {
                roster: self.roster.clone(),
                before: lead.before.clone(),
            }),
            _ => None,
        }
    }

    /// Whether others may look for this player under its standby key.
    pub(crate) fn is_looked_for(&self) -> bool {
        match &self.state {
            State::Follows { waiting, .. } => *waiting,
            State::Leads(_) => self.term > 1 || !self.known.is_empty(),
            State::Searches(_) => true,
            State::Over => false,
        }
    }

    /// The players there is to be a line to, which is opened from here: under
    /// their standby keys, and for the first host under the room's own.
    pub(crate) fn reaches(&self) -> Vec<MemberId> {
        let mut reaches: Vec<MemberId> = match &self.state {
            State::Leads(_) | State::Over => Vec::new(),
            State::Follows { .. } => self.followed.iter().map(|followed| followed.host).collect(),
            State::Searches(search) => {
                let next = search.at.map(|(id, _)| id);
                search.lost.into_iter().chain(next).chain(search.told).collect()
            }
        };
        reaches.retain(|id| *id != self.me);
        reaches.dedup();
        reaches
    }

    /// Whose standby key it is: one in the room, or one who was in it and is
    /// known again.
    pub(crate) fn who(&self, standby: Standby) -> Option<MemberId> {
        self.roster
            .members
            .iter()
            .chain(&self.known)
            .find(|member| member.able && member.standby == standby)
            .map(|member| member.id)
    }

    fn slept_by(&self, now: Moment) -> Duration {
        let slept = self.last.map_or(Duration::ZERO, |last| {
            let steady = now.steady.saturating_sub(last.steady);
            let ahead = now.wall.saturating_sub(last.wall).saturating_sub(steady);
            if ahead > SLEPT { ahead } else { Duration::ZERO }
        });
        self.slept + slept
    }

    /// The time as a host reckons its guests' promises: what the computer
    /// slept through counts.
    fn awake(&self) -> Duration {
        self.now + self.slept
    }

    /// Takes in what came, at `now`.
    pub(crate) fn step(&mut self, now: Moment, input: Input) -> Step {
        self.slept = self.slept_by(now);
        self.now = self.now.max(now.steady);
        self.last = Some(now);
        let mut step = Step::default();
        // First of all, what time alone brought: a host that no longer is one
        // does nothing more, and a promise that is over binds nobody.
        self.pause(&mut step);
        if matches!(self.state, State::Follows { .. }) {
            self.follows(&mut step);
        }
        match input {
            Input::Tick => {}
            Input::Connected(id) => self.connected(id),
            Input::Said(from, word) if from != self.me => self.said(from, word, &mut step),
            Input::Said(..) => {}
            Input::Joined(member) => self.change(Change::Add(member)),
            Input::Left { id, put_out } => self.left(id, put_out),
            Input::Trusts(id, trusted) => self.change(Change::Trust(id, trusted)),
            Input::Offers(to) => self.offers(to),
            Input::Answers(yes) => self.answers(yes, &mut step),
        }
        self.goes_on(&mut step);
        step
    }

    fn connected(&mut self, id: MemberId) {
        match &mut self.state {
            State::Leads(lead) => {
                lead.has.remove(&id);
                lead.pulsed = None;
            }
            // Over the new line the host may count its pulses anew.
            _ => {
                if let Some(followed) = self.followed.as_mut().filter(|followed| followed.host == id) {
                    followed.number = 0;
                }
            }
        }
    }

    fn change(&mut self, change: Change) {
        if let State::Leads(lead) = &mut self.state
            && lead.elected
        {
            lead.changes.push_back(change);
        }
    }

    fn left(&mut self, id: MemberId, put_out: bool) {
        if id == self.me || !matches!(self.state, State::Leads(_)) {
            return;
        }
        if put_out {
            self.known.retain(|member| member.id != id);
        } else if let Some(member) = self.roster.get(id).copied() {
            self.knows(member);
        }
        self.change(Change::Remove(id));
    }

    fn knows(&mut self, member: Member) {
        self.known.retain(|known| known.id != member.id);
        self.known.push_back(member);
        if self.known.len() > KNOWN {
            self.known.pop_front();
        }
    }

    fn offers(&mut self, to: Option<MemberId>) {
        let to = to.filter(|id| {
            *id != self.me && self.roster.get(*id).is_some_and(|member| member.able)
        });
        let now = self.now;
        if let State::Leads(lead) = &mut self.state
            && lead.elected
        {
            lead.offer = to.map(|id| (id, now));
            lead.pulsed = None;
        }
    }

    fn answers(&mut self, yes: bool, step: &mut Step) {
        match &mut self.state {
            State::Follows { offered, takes, .. } if *offered => {
                *takes = Some(yes);
                self.answer_pulse(step);
            }
            State::Searches(search) if search.asked.is_some() && !search.agreed => {
                step.news.push(News::AskNoMore);
                if yes {
                    search.agreed = true;
                } else {
                    self.passes(self.me);
                }
            }
            _ => {}
        }
    }

    // What others say.

    fn said(&mut self, from: MemberId, word: Word, step: &mut Step) {
        let term = match &word {
            Word::Pulse { term, .. }
            | Word::Heard { term, .. }
            | Word::Free { term, .. }
            | Word::With { term, .. }
            | Word::Later { term, .. } => *term,
            Word::Stands { .. } => self.seen,
        };
        if matches!(self.state, State::Over) || term > self.seen.saturating_add(TERMS) {
            return;
        }
        self.seen = self.seen.max(term);
        match word {
            Word::Pulse {
                number,
                term,
                host,
                elected,
                base,
                roster,
                offered,
            } => {
                // Nobody says for another that it is there.
                if host == from {
                    self.pulse((from, number, term, elected), base, roster, offered, step);
                }
            }
            Word::Heard { number, term, has, takes } => {
                self.heard(from, (number, term, has), takes, step);
            }
            Word::Free { term, next } => self.freed(from, term, next),
            Word::With { roster, .. } => self.with(from, roster, step),
            Word::Stands { how, roster } => self.stands(from, how, roster, step),
            Word::Later { term, roster } => self.later(from, term, roster, step),
        }
    }

    /// Takes a roster that is later than the one gone by.
    fn takes(&mut self, roster: Roster) {
        if roster.stamp > self.roster.stamp && roster.is_sound() {
            self.roster = roster;
        }
    }

    /// Takes a roster of another's than the host's: only while there is no
    /// host, which would tell its own.
    fn takes_anothers(&mut self, roster: Roster) {
        if matches!(self.state, State::Searches(_)) {
            self.takes(roster);
        }
    }

    /// Whether this player is free to follow another than it did: that one
    /// let go of it, or was not heard of for as long as was promised.
    fn is_free(&self) -> bool {
        self.followed
            .is_none_or(|followed| followed.free || self.now >= followed.at + WAIT)
    }

    fn pulse(
        &mut self,
        (from, number, term, elected): (MemberId, u64, u64, bool),
        base: Stamp,
        roster: Option<Roster>,
        offered: bool,
        step: &mut Step,
    ) {
        let same = term == self.term
            && self.followed.is_some_and(|followed| followed.host == from && !followed.free);
        // One that hosts already was let to by more than half, and whoever
        // hosted before does so no more: also a host that is paused takes
        // its word. Any other goes by what it promised, so that nobody who
        // only says it hosts takes the room from a host that is there.
        let free = match &self.state {
            State::Leads(lead) => elected && (!lead.elected || lead.paused.is_some()),
            _ => self.is_free() && (elected || base >= self.roster.stamp),
        };
        let follows = same || (term > self.term && free);
        if !follows {
            if term < self.term || (!elected && base < self.roster.stamp) {
                step.says.push((from, self.says_later()));
            }
            return;
        }
        if let State::Leads(_) = self.state {
            self.let_go = Some((self.term, None));
        }
        let was = self.followed.map(|followed| (followed.host, self.term));
        // One that a later one overtook tells of an offer what is no longer so.
        let late = same && self.followed.is_some_and(|followed| number < followed.number);
        self.term = term;
        // The state goes first: a host takes no roster but its own.
        let had = std::mem::replace(&mut self.state, State::Over);
        self.state = match had {
            State::Follows { waiting, takes, offered: before } if was == Some((from, term)) => {
                let offered = if late { before } else { offered };
                if waiting {
                    step.news.push(News::Back);
                }
                if offered && !before {
                    step.news.push(News::OfferedMe);
                }
                State::Follows {
                    waiting: false,
                    offered,
                    takes: takes.filter(|_| offered),
                }
            }
            // It follows one who is to host, once that is settled.
            State::Searches(search) if !elected => State::Searches(search),
            had => {
                if let State::Searches(search) = &had
                    && search.asked.is_some()
                    && !search.agreed
                {
                    step.news.push(News::AskNoMore);
                }
                let back = matches!(&had, State::Searches(search) if search.lost == Some(from));
                step.news.push(if back { News::Back } else { News::Follows(from) });
                if offered {
                    step.news.push(News::OfferedMe);
                }
                State::Follows {
                    waiting: false,
                    offered,
                    takes: None,
                }
            }
        };
        // A pulse that was overtaken by a later one is none the less a sign
        // of life, of when it came at the latest.
        let last = self.followed.filter(|_| was == Some((from, term)));
        self.followed = Some(Followed {
            host: from,
            number: number.max(last.map_or(0, |last| last.number)),
            at: self.now,
            free: false,
        });
        if let State::Searches(search) = &mut self.state {
            search.heard = Some(self.now);
        }
        if let Some(roster) = roster.filter(|roster| roster.host == from) {
            self.takes(roster);
        }
        self.answer_pulse(step);
    }

    fn answer_pulse(&self, step: &mut Step) {
        if let Some(followed) = self.followed {
            let takes = match self.state {
                State::Follows { takes, .. } => takes,
                _ => None,
            };
            step.says.push((
                followed.host,
                Word::Heard {
                    number: followed.number,
                    term: self.term,
                    has: self.roster.stamp,
                    takes,
                },
            ));
        }
    }

    fn heard(
        &mut self,
        from: MemberId,
        (number, term, has): (u64, u64, Stamp),
        takes: Option<bool>,
        step: &mut Step,
    ) {
        let hosts = self.is_host_now();
        let State::Leads(lead) = &mut self.state else {
            return self.frees(from, term, step);
        };
        if term != self.term {
            return self.frees(from, term, step);
        }
        let Some((_, sent)) = lead.sent.iter().find(|(sent, _)| *sent == number).copied() else {
            return;
        };
        let answered = lead.answered.entry(from).or_insert(sent);
        *answered = (*answered).max(sent);
        lead.has.insert(from, has);
        // One who was out of reach for long follows again: it is in the room.
        if lead.elected
            && self.roster.get(from).is_none()
            && let Some(back) = self.known.iter().find(|known| known.id == from)
            && !lead.changes.iter().any(|change| matches!(change, Change::Add(add) if add.id == from))
        {
            lead.changes.push_back(Change::Add(*back));
        }
        if let (Some((to, _)), Some(takes)) = (lead.offer, takes)
            && to == from
        {
            if !takes {
                lead.offer = None;
                step.news.push(News::NotTaken(from));
            } else if hosts {
                // Only a host can give the room away.
                self.gives(from, step);
            }
        }
    }

    /// Whoever follows this player in a term it leads no more is let go.
    fn frees(&self, from: MemberId, term: u64, step: &mut Step) {
        if term <= self.term {
            let next = self.let_go.filter(|(led, _)| *led == term).and_then(|(_, next)| next);
            step.says.push((from, Word::Free { term, next }));
        }
    }

    /// Leads its term no longer, and says so to everyone at once: who does
    /// not hear it asks.
    fn lets_go(&mut self, next: Option<MemberId>, step: &mut Step) {
        self.let_go = Some((self.term, next));
        self.followed = None;
        let word = Word::Free {
            term: self.term,
            next,
        };
        let others = self.roster.members.iter().filter(|member| member.able && member.id != self.me);
        step.says.extend(others.map(|member| (member.id, word.clone())));
    }

    fn is_host_now(&self) -> bool {
        match &self.state {
            State::Leads(lead) => {
                lead.elected
                    && lead.paused.is_none()
                    && lead.holds(&self.roster, self.me, self.awake())
            }
            _ => false,
        }
    }

    /// Hosts no longer, and has everyone follow `to`.
    fn gives(&mut self, to: MemberId, step: &mut Step) {
        self.lets_go(Some(to), step);
        self.spoke = None;
        self.state = State::Searches(Search {
            since: self.now,
            first: vec![to, self.me],
            ..Search::default()
        });
    }

    fn freed(&mut self, from: MemberId, term: u64, next: Option<MemberId>) {
        let Some(followed) = self.followed.as_mut() else { return };
        if followed.host != from || term != self.term || followed.free {
            return;
        }
        followed.free = true;
        self.spoke = None;
        match &mut self.state {
            State::Follows { takes, .. } => {
                let agreed = next == Some(self.me) && *takes == Some(true);
                self.state = State::Searches(Search {
                    since: self.now,
                    first: next.map_or(Vec::new(), |next| vec![next, from]),
                    lost: next.is_none().then_some(from),
                    agreed,
                    ..Search::default()
                });
            }
            // One who was to host is not to.
            State::Searches(_) => self.passes(from),
            State::Leads(_) | State::Over => {}
        }
    }

    fn says_later(&self) -> Word {
        Word::Later {
            term: self.seen,
            roster: self.roster.clone(),
        }
    }

    fn later(&mut self, from: MemberId, term: u64, roster: Roster, step: &mut Step) {
        let State::Leads(lead) = &mut self.state else {
            return self.takes_anothers(roster);
        };
        if term <= self.term && roster.stamp < self.roster.stamp {
            return;
        }
        if lead.elected {
            // One that followed another since is lost to this host: it takes
            // enough of them for it to be one no more, and they are counted.
            lead.answered.remove(&from);
            return;
        }
        // One who is to host by what is no longer the last begins anew.
        self.withdraw(step);
        self.takes_anothers(roster);
    }

    /// Is to host no more for now, and is next in line still.
    fn withdraw(&mut self, step: &mut Step) {
        self.lets_go(None, step);
        self.spoke = None;
        let State::Leads(lead) = &mut self.state else { return };
        // The same players, and whoever was the host is out of the line yet.
        if let Some(before) = lead.before.take() {
            self.roster.host = before.host;
        }
        self.state = State::Searches(lead.from.take().unwrap_or_default());
    }

    fn with(&mut self, from: MemberId, roster: Roster, step: &mut Step) {
        self.takes_anothers(roster);
        let how = match &mut self.state {
            // Its pulse tells whoever looks for a host that it is found.
            State::Leads(lead) => {
                lead.pulsed = None;
                return;
            }
            State::Follows { waiting: false, .. } => match self.followed {
                Some(followed) => Stand::Follows {
                    host: followed.host,
                    term: self.term,
                },
                None => Stand::Elsewhere,
            },
            State::Follows { .. } => Stand::Elsewhere,
            State::Searches(search) if search.passed.contains(&self.me) => Stand::Passes,
            State::Searches(search) => {
                search.with.insert(from, self.now);
                match search.at {
                    Some((at, _)) if at == self.me && search.asked.is_some() => Stand::Asked,
                    Some((at, _)) if at == self.me => Stand::Gathering,
                    _ => Stand::Elsewhere,
                }
            }
            State::Over => Stand::Passes,
        };
        let roster = self.roster.clone();
        step.says.push((from, Word::Stands { how, roster }));
    }

    fn stands(&mut self, from: MemberId, how: Stand, roster: Roster, step: &mut Step) {
        self.takes_anothers(roster);
        let now = self.now;
        let State::Searches(search) = &mut self.state else { return };
        if search.at.is_none_or(|(at, _)| at != from) {
            return;
        }
        // One that follows the host lost here is no help: it is passed over in
        // a while.
        if !matches!(how, Stand::Follows { host, .. } if Some(host) == search.lost) {
            search.heard = Some(now);
        }
        match how {
            Stand::Elsewhere | Stand::Gathering => {}
            Stand::Asked => {
                if search.asked.is_none() {
                    // Told once a player that is asked.
                    search.asked = Some(now);
                    step.news.push(News::Asking(from));
                }
            }
            Stand::Passes => self.passes(from),
            Stand::Follows { host, .. } => search.told = Some(host),
        }
    }

    fn passes(&mut self, id: MemberId) {
        if let State::Searches(search) = &mut self.state {
            if !search.passed.contains(&id) {
                search.passed.push(id);
            }
            search.at = None;
            search.asked = None;
            search.agreed = false;
            self.spoke = None;
        }
    }

    // What time brings.

    /// A host that may be one no longer stops, and one that is again goes on.
    fn pause(&mut self, step: &mut Step) {
        let (me, awake, now) = (self.me, self.awake(), self.now);
        let State::Leads(lead) = &mut self.state else { return };
        if !lead.elected {
            return;
        }
        let holds = lead.holds(&self.roster, me, awake);
        match (holds, lead.paused) {
            (false, None) => {
                lead.paused = Some(now);
                step.news.push(News::Paused);
            }
            (true, Some(_)) => {
                lead.paused = None;
                step.news.push(News::Hosts);
            }
            _ => {}
        }
    }

    fn goes_on(&mut self, step: &mut Step) {
        self.pause(step);
        match &self.state {
            State::Leads(_) => self.leads(step),
            State::Follows { .. } => self.follows(step),
            State::Searches(_) => self.searches(step),
            State::Over => {}
        }
    }

    fn leads(&mut self, step: &mut Step) {
        let (me, awake, now) = (self.me, self.awake(), self.now);
        let State::Leads(lead) = &mut self.state else { return };
        if !lead.elected {
            let with = |id| id == me || lead.answered.contains_key(&id);
            if self.roster.elects(with) {
                lead.elected = true;
                step.news.push(News::Hosts);
            } else if now >= lead.since + CLAIM {
                self.withdraw(step);
                self.passes(me);
                return self.searches(step);
            }
        }
        let State::Leads(lead) = &mut self.state else { return };
        if lead.paused.is_some_and(|paused| now >= paused + YIELD) {
            // Too many are gone for too long: there may be another by now,
            // and there will be none here.
            self.lets_go(None, step);
            self.spoke = None;
            self.state = State::Searches(Search {
                since: now,
                lost: Some(me),
                ..Search::default()
            });
            return self.searches(step);
        }
        if let Some((to, _)) = lead.offer.filter(|(_, since)| now >= *since + ANSWER) {
            lead.offer = None;
            step.news.push(News::NotTaken(to));
        }
        lead.settle(&self.roster, me);
        while lead.elected
            && lead.before.is_none()
            && let Some(change) = lead.changes.pop_front()
        {
            let before = self.roster.clone();
            let members = &mut self.roster.members;
            match change {
                Change::Add(member) if before.get(member.id).is_none() => members.push(member),
                Change::Remove(id) if id != me => members.retain(|member| member.id != id),
                Change::Trust(id, trusted) => {
                    for member in members.iter_mut().filter(|member| member.id == id) {
                        member.trusted = trusted;
                    }
                }
                _ => {}
            }
            if self.roster.members == before.members {
                continue;
            }
            self.roster.stamp.number += 1;
            if let Change::Add(member) = change {
                self.known.retain(|known| known.id != member.id);
                // It was told of the room only now, and promises from then on
                // what everyone does.
                lead.answered.entry(member.id).or_insert(awake);
            }
            lead.before = Some(before);
            lead.pulsed = None;
            lead.settle(&self.roster, me);
        }
        // Whoever is gone for good leaves the roster, or it would take ever
        // fewer to be paused.
        if lead.elected && lead.paused.is_none() && lead.before.is_none() && lead.changes.is_empty() {
            let is_gone = |member: &&Member| {
                member.able
                    && !lead.is_kept(member.id, me, awake)
                    && now >= lead.since + LEASE
            };
            if let Some(gone) = self.roster.members.iter().find(is_gone).copied() {
                lead.changes.push_back(Change::Remove(gone.id));
                self.knows(gone);
            }
        }
        let State::Leads(lead) = &mut self.state else { return };
        if lead.pulsed.is_some_and(|pulsed| now < pulsed + PULSE) {
            return;
        }
        lead.pulsed = Some(now);
        lead.number += 1;
        lead.sent.push_back((lead.number, awake));
        if lead.sent.len() > PULSES {
            lead.sent.pop_front();
        }
        let base = lead.before.as_ref().filter(|_| !lead.elected);
        let base = base.map_or(self.roster.stamp, |before| before.stamp);
        // Whoever was in the roster before is to know that it is not in this
        // one, and whoever was once may ask where the room is.
        let before = lead.before.iter().flat_map(|before| &before.members);
        let mut to: Vec<MemberId> = self
            .roster
            .members
            .iter()
            .chain(before)
            .chain(&self.known)
            .filter(|member| member.able && member.id != me)
            .map(|member| member.id)
            .collect();
        to.sort_unstable();
        to.dedup();
        for id in to {
            let has = lead.has.get(&id) == Some(&self.roster.stamp);
            let word = Word::Pulse {
                number: lead.number,
                term: self.term,
                host: me,
                elected: lead.elected,
                base,
                roster: (!has).then(|| self.roster.clone()),
                offered: lead.offer.is_some_and(|(to, _)| to == id),
            };
            step.says.push((id, word));
        }
    }

    fn follows(&mut self, step: &mut Step) {
        let Some(followed) = self.followed else { return };
        let State::Follows { waiting, .. } = &mut self.state else { return };
        if !*waiting && self.now >= followed.at + SILENT {
            *waiting = true;
            step.news.push(News::Waiting(followed.host));
        }
        let waits = *waiting;
        if self.now >= followed.at + WAIT {
            self.state = State::Searches(Search {
                since: self.now,
                lost: Some(followed.host),
                ..Search::default()
            });
            self.spoke = None;
            self.searches(step);
        } else if waits && self.speaks() {
            // It may have let go of its guests, and that been lost.
            self.answer_pulse(step);
        }
    }

    /// Whether it is time to say again what is said while there is no host.
    fn speaks(&mut self) -> bool {
        let speaks = self.spoke.is_none_or(|spoke| self.now >= spoke + PULSE);
        if speaks {
            self.spoke = Some(self.now);
        }
        speaks
    }

    fn searches(&mut self, step: &mut Step) {
        let (me, now, free) = (self.me, self.now, self.is_free());
        loop {
            // Without enough who could follow anyone the room is over. The
            // host that is lost could, had it given up being one.
            let State::Searches(search) = &mut self.state else { return };
            let could = |id| Some(id) != search.lost || id == me;
            let long = ANSWER + GATHER + REACH + CLAIM;
            let members = u32::try_from(self.roster.members.len()).unwrap_or(u32::MAX);
            if !self.roster.elects(could) || now >= search.since + long.saturating_mul(members) {
                return self.is_over_now(step);
            }
            if search.at.is_none() {
                let line = self.roster.line();
                let may = |id: &&MemberId| {
                    !search.passed.contains(id)
                        && Some(**id) != search.lost
                        && self.roster.get(**id).is_some_and(|member| member.able)
                };
                let next = search.first.iter().chain(&line).find(may).copied();
                let Some(next) = next else {
                    return self.is_over_now(step);
                };
                search.at = Some((next, now));
                search.heard = None;
                // Whoever gave the room away takes it back unasked.
                if next == me && search.first.get(1) == Some(&me) {
                    search.agreed = true;
                }
            }
            let Some((at, since)) = search.at else { return };
            if at != me {
                let heard = search.heard.unwrap_or(since);
                if now < heard + REACH {
                    let told = search.told.filter(|told| *told != at && *told != me);
                    if self.speaks() {
                        for to in std::iter::once(at).chain(told) {
                            let word = Word::With {
                                term: self.seen,
                                roster: self.roster.clone(),
                            };
                            step.says.push((to, word));
                        }
                        self.ask_to_be_let_go(at, step);
                    }
                    return;
                }
                self.passes(at);
                continue;
            }
            let with = |id| {
                id == me || search.with.get(&id).is_some_and(|said| now < *said + WITH)
            };
            let enough = self.roster.elects(with);
            if search.agreed && enough && free {
                return self.claims(step);
            }
            let limit = match search.asked {
                Some(asked) if !search.agreed => asked + ANSWER,
                Some(asked) => asked + ANSWER + CLAIM,
                None => since + GATHER,
            };
            if now >= limit {
                if search.asked.is_some() && !search.agreed {
                    step.news.push(News::AskNoMore);
                }
                self.passes(me);
                continue;
            }
            if enough && search.asked.is_none() && !search.agreed {
                search.asked = Some(now);
                step.news.push(News::AskMe);
            }
            if self.speaks() {
                self.ask_to_be_let_go(me, step);
            }
            return;
        }
    }

    /// One who was to host and does not said that whoever followed it is
    /// free, which may have been lost.
    fn ask_to_be_let_go(&self, at: MemberId, step: &mut Step) {
        if self.followed.is_some_and(|followed| followed.host != at && !followed.free) {
            self.answer_pulse(step);
        }
    }

    /// Is to host: it says so, and does once enough follow it.
    fn claims(&mut self, step: &mut Step) {
        let State::Searches(search) = &mut self.state else { return };
        let search = std::mem::take(search);
        let before = self.roster.clone();
        self.term = self.seen.max(self.term) + 1;
        self.seen = self.term;
        self.roster.stamp = Stamp {
            term: self.term,
            number: 1,
        };
        self.roster.host = self.me;
        self.followed = None;
        let mut lead = Lead::new(false, Some(before), self.awake());
        (lead.since, lead.from) = (self.now, Some(search));
        self.state = State::Leads(Box::new(lead));
        self.leads(step);
    }

    fn is_over_now(&mut self, step: &mut Step) {
        self.state = State::Over;
        step.news.push(News::Over);
    }
}
