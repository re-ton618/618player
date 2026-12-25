//! Looking for friends' open rooms: each friend about once a minute, at a
//! moment of its own, so that nobody's app asks for all of them at once and
//! all apps do not ask together.
//!
//! Asking after a friend is one question to the lookup, and only a door that
//! stands there is knocked at. No more than [`MOST_A_MINUTE`] friends are
//! asked after in a minute, however many there are, and one not seen for a
//! week, or a month, is asked after less often still.
//!
//! While friends' rooms are on screen the doors of those that are open are
//! knocked at again every few seconds, without the lookup, so that a room
//! that was closed is offered for no more than ten. One that did not answer
//! is knocked at on until the next look, and offered again once it does: it
//! may only have been slow.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use iroh::{Endpoint, EndpointAddr, EndpointId};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{broadcast, watch, Mutex, Semaphore};
use tokio::task::JoinSet;
use tokio::time::{timeout, Instant};

use super::super::{note, Invite};
use super::book::{seconds, Book, FriendId, Kept};
use super::door::{knock, Board, Told};
use super::Event;

/// How long it is between two looks at one friend, about.
const LOOK_EVERY: Duration = Duration::from_secs(60);
/// The first look at each friend, once the app is open, comes within this.
const FIRST_LOOK: Duration = Duration::from_secs(12);
/// The friends asked after in a minute, at most, once each had its first
/// look; and how many at once.
const MOST_A_MINUTE: u32 = 12;
const MOST_AT_ONCE: usize = 3;
/// How long a friend was not seen, in seconds, to be asked after less often:
/// every so many looks.
const QUIET: u64 = 7 * 24 * 3600;
const QUIET_LOOKS: u32 = 5;
const SILENT: u64 = 30 * 24 * 3600;
const SILENT_LOOKS: u32 = 15;
/// How long a door that is told of and does not answer is left alone, at
/// most, unless another takes its place: a host that lost its power leaves
/// one behind that nobody takes down.
const MOST_LEFT_ALONE: Duration = Duration::from_secs(15 * 60);
/// The looks in a row that may come to nothing, as the network does, before
/// a room that was open is taken to be closed.
const MOST_MISSED: u32 = 2;

/// How long after the last time the door of an open room is knocked at again
/// while it is on screen, and how long it has to answer then: together less
/// than ten seconds, for which one that is gone is offered at most.
const KNOCK_AGAIN: Duration = Duration::from_secs(5);
const ANSWER_TIME: Duration = Duration::from_secs(4);

/// What one look at a friend came to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Seen {
    Open(Invite),
    Shut,
    /// The lookup or the door did not answer.
    Missed,
}

/// A door that did not answer.
struct Dead {
    door: EndpointId,
    /// How often in a row.
    knocked: u32,
    /// It is not knocked at again before then.
    until: Instant,
}

/// What is known of a friend from the last looks at it.
struct Watched {
    due: Instant,
    /// It is being looked at.
    looking: bool,
    /// What the look at it comes to is of before it was found to have no
    /// room open.
    stale: bool,
    open: Option<Invite>,
    /// The door that handed out the invite, also when it did not answer since
    /// the last look, and when it is knocked at next while rooms are on
    /// screen; none while it is being knocked at.
    door: Option<EndpointAddr>,
    knock: Option<Instant>,
    missed: u32,
    dead: Option<Dead>,
}

/// Looks for the rooms of the friends in `book` until it is stopped, and
/// tells what it sees. A friend heard of by `unseen` has no room open after
/// all, whatever was seen. `near` is whether the open rooms are on screen.
pub(super) async fn look(
    book: Book,
    board: Board,
    tell: UnboundedSender<Event>,
    mut unseen: broadcast::Receiver<FriendId>,
    mut near: watch::Receiver<bool>,
) {
    let mut changes = book.changes();
    let mut watched: HashMap<FriendId, Watched> = HashMap::new();
    let mut looks: JoinSet<(FriendId, Option<EndpointAddr>, Seen)> = JoinSet::new();
    let mut knocks: JoinSet<(FriendId, EndpointId, Option<Invite>)> = JoinSet::new();
    let at_once = Arc::new(Semaphore::new(MOST_AT_ONCE));
    let knocker = Arc::new(Knocker::default());
    loop {
        let friends = book.kept();
        let now = Instant::now();
        let is_near = *near.borrow_and_update();
        let mut told = true;
        watched.retain(|&id, was| {
            let still = friends.iter().any(|kept| kept.id() == id);
            if !still && was.open.is_some() {
                told &= tell.send(Event::Shut(id)).is_ok();
            }
            still
        });
        if !told {
            return;
        }
        for friend in friends {
            let watched = watched.entry(friend.id()).or_insert_with(|| Watched {
                due: now + part_of(FIRST_LOOK),
                looking: false,
                stale: false,
                open: None,
                door: None,
                knock: None,
                missed: 0,
                dead: None,
            });
            if is_near
                && watched.knock.is_some_and(|at| at <= now)
                && let Some(door) = watched.door.clone()
            {
                watched.knock = None;
                let (friend, book, board) = (friend.clone(), book.clone(), board.clone());
                let knocker = Arc::clone(&knocker);
                knocks.spawn(async move {
                    let id = door.id;
                    let answer = async {
                        let endpoint = knocker.endpoint(&board).await?;
                        knock(&endpoint, door, &friend, &book).await
                    };
                    (friend.id(), id, timeout(ANSWER_TIME, answer).await.ok().flatten())
                });
            }
            if !watched.looking && watched.due <= now {
                watched.looking = true;
                let leave = watched.left_alone(now);
                let (book, board) = (book.clone(), board.clone());
                let (at_once, knocker) = (Arc::clone(&at_once), Arc::clone(&knocker));
                looks.spawn(async move {
                    let _turn = at_once.acquire().await;
                    let (door, seen) = look_at(&friend, &book, &board, &knocker, leave).await;
                    (friend.id(), door, seen)
                });
            }
        }
        // The endpoint to knock with goes once no door is there.
        if looks.is_empty() && knocks.is_empty() && watched.values().all(Watched::is_shut) {
            knocker.put_away().await;
        }
        let next = watched
            .values()
            .flat_map(|watched| {
                let look = (!watched.looking).then_some(watched.due);
                look.into_iter().chain(watched.knock.filter(|_| is_near))
            })
            .min();
        tokio::select! {
            changed = changes.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            Ok(()) = near.changed() => {}
            Some(knocked) = knocks.join_next() => {
                let Ok((id, door, invite)) = knocked else { continue };
                if let Some(watched) = watched.get_mut(&id)
                    && let Some(event) = watched.answered(id, door, invite, Instant::now())
                    && tell.send(event).is_err()
                {
                    return;
                }
            }
            Ok(friend) = unseen.recv() => {
                if let Some(watched) = watched.get_mut(&friend) {
                    watched.gone();
                }
            }
            () = tokio::time::sleep_until(next.unwrap_or(now)), if next.is_some() => {}
            Some(looked) = looks.join_next() => {
                let Ok((id, door, seen)) = looked else { continue };
                if matches!(seen, Seen::Open(_)) {
                    book.seen(id);
                }
                let friends = book.kept();
                let Some(watched) = watched.get_mut(&id) else { continue };
                watched.looking = false;
                let stale = std::mem::take(&mut watched.stale);
                if let Some(door) = &door {
                    watched.knocked(door.id, &seen, Instant::now());
                }
                if !stale && matches!(seen, Seen::Open(_)) {
                    watched.door = door;
                    watched.knock = Some(Instant::now() + KNOCK_AGAIN);
                } else if !stale && watched.open.is_none() {
                    (watched.door, watched.knock) = (None, None);
                }
                watched.due = Instant::now() + wait(&friends, id, seconds());
                if !stale
                    && let Some(event) = watched.take(id, seen)
                    && tell.send(event).is_err()
                {
                    return;
                }
            }
        }
    }
}

impl Watched {
    /// Its room is not there: seen from now on, it is news again.
    fn gone(&mut self) {
        (self.open, self.missed) = (None, 0);
        (self.door, self.knock) = (None, None);
        self.stale = self.looking;
    }

    /// The door of the open room was knocked at again, and handed out
    /// `invite` or did not answer: what is news of it.
    fn answered(
        &mut self,
        id: FriendId,
        door: EndpointId,
        invite: Option<Invite>,
        now: Instant,
    ) -> Option<Event> {
        // Another was found meanwhile, or the room is known to be closed.
        if self.door.as_ref().map(|known| known.id) != Some(door) {
            return None;
        }
        self.knock = Some(now + KNOCK_AGAIN);
        if let Some(invite) = invite {
            return self.take(id, Seen::Open(invite));
        }
        self.missed = 0;
        self.open.take()?;
        self.stale = self.looking;
        Some(Event::Shut(id))
    }

    /// Whether its room is closed, and no door left to knock at.
    fn is_shut(&self) -> bool {
        self.open.is_none() && self.door.is_none()
    }

    /// The door that is not knocked at, if it is still the one there is.
    fn left_alone(&self, now: Instant) -> Option<EndpointId> {
        self.dead.as_ref().filter(|dead| now < dead.until).map(|dead| dead.door)
    }

    /// `door` was knocked at, and `seen` came of it: one that does not
    /// answer is left alone twice as long every time from the second on.
    fn knocked(&mut self, door: EndpointId, seen: &Seen, now: Instant) {
        if *seen != Seen::Missed {
            self.dead = None;
            return;
        }
        let before = self.dead.as_ref().filter(|dead| dead.door == door);
        let knocked = before.map_or(0, |dead| dead.knocked).saturating_add(1);
        let alone = match knocked {
            1 => Duration::ZERO,
            _ => LOOK_EVERY.saturating_mul(2_u32.saturating_pow(knocked - 1)).min(MOST_LEFT_ALONE),
        };
        self.dead = Some(Dead {
            door,
            knocked,
            until: now + alone,
        });
    }

    /// Takes in what was seen of the friend `id`: what is news of it.
    fn take(&mut self, id: FriendId, seen: Seen) -> Option<Event> {
        match seen {
            Seen::Open(invite) => {
                self.missed = 0;
                if self.open.as_ref() == Some(&invite) {
                    return None;
                }
                self.open = Some(invite.clone());
                Some(Event::Open { friend: id, invite })
            }
            Seen::Shut => {
                self.missed = 0;
                self.open.take().map(|_| Event::Shut(id))
            }
            Seen::Missed => {
                self.missed = self.missed.saturating_add(1);
                if self.missed < MOST_MISSED {
                    return None;
                }
                self.open.take().map(|_| Event::Shut(id))
            }
        }
    }
}

/// How many looks one is worth at a friend last seen at `seen`. A clock that
/// was set back tells nothing of it, and it is looked at as any other.
fn looks_for(seen: u64, now: u64) -> u32 {
    match now.saturating_sub(seen) {
        SILENT.. => SILENT_LOOKS,
        QUIET.. => QUIET_LOOKS,
        _ => 1,
    }
}

/// How long until the friend `id` is looked at again, and a little more or
/// less, so that looks that came together do not stay so.
fn wait(friends: &[Kept], id: FriendId, now: u64) -> Duration {
    let looks = |kept: &Kept| looks_for(kept.seen, now);
    let own = friends.iter().find(|kept| kept.id() == id).map_or(1, looks);
    // Among many, what all of them come to in a minute stays as much.
    let load: f64 = friends.iter().map(|kept| 1.0 / f64::from(looks(kept))).sum();
    let stretch = (load / f64::from(MOST_A_MINUTE)).max(1.0);
    let whole = LOOK_EVERY.mul_f64(f64::from(own) * stretch);
    whole.mul_f64(0.9) + part_of(whole.mul_f64(0.2))
}

/// Some part of `whole`, by chance.
fn part_of(whole: Duration) -> Duration {
    let mut chance = [0; 4];
    // Without any it is the middle: they are spread less, and no worse.
    let part = getrandom::fill(&mut chance)
        .map_or(0.5, |()| f64::from(u32::from_le_bytes(chance)) / f64::from(u32::MAX));
    whole.mul_f64(part)
}

/// Looks at a friend: the door it was knocked at, unless that is the one to
/// `leave` alone, and what came of it.
async fn look_at(
    friend: &Kept,
    book: &Book,
    board: &Board,
    knocker: &Knocker,
    leave: Option<EndpointId>,
) -> (Option<EndpointAddr>, Seen) {
    let sign = friend.sign_of(friend.id()).public();
    let door = match board.ask(sign).await {
        Told::Door(door) if Some(door.id) == leave => return (None, Seen::Missed),
        Told::Door(door) => door,
        Told::Nothing => return (None, Seen::Shut),
        Told::Unknown => return (None, Seen::Missed),
    };
    let Some(endpoint) = knocker.endpoint(board).await else {
        return (None, Seen::Missed);
    };
    let seen = match knock(&endpoint, door.clone(), friend, book).await {
        Some(invite) => Seen::Open(invite),
        None => Seen::Missed,
    };
    (Some(door), seen)
}

/// The endpoint doors are knocked at with, made when one is there: under a
/// key of its own that is good for nothing else, as a friend is told by its
/// proof and nobody else is to know this player by it.
#[derive(Default)]
struct Knocker(Mutex<Option<Endpoint>>);

impl Knocker {
    async fn endpoint(&self, board: &Board) -> Option<Endpoint> {
        let mut made = self.0.lock().await;
        if made.is_none() {
            *made = board
                .endpoint(false)
                .await
                .inspect_err(|error| note(format_args!("no friend can be asked: {error}")))
                .ok();
        }
        made.clone()
    }

    async fn put_away(&self) {
        let made = self.0.lock().await.take();
        if let Some(endpoint) = made {
            endpoint.close().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::test_invite;
    use super::super::book::test_kept;
    use super::*;

    const NOW: u64 = 2_000_000_000;

    fn friends(many: u8, quiet_for: u64) -> Vec<Kept> {
        (0..many)
            .map(|n| test_kept(n, NOW - quiet_for))
            .collect()
    }

    /// The looks a minute all of `friends` come to, at most.
    fn a_minute(friends: &[Kept]) -> f64 {
        let each = |kept: &Kept| 60.0 / wait(friends, kept.id(), NOW).as_secs_f64();
        friends.iter().map(each).sum()
    }

    #[test]
    fn a_few_friends_are_looked_at_about_once_a_minute_each() {
        let few = friends(5, 3600);
        for kept in &few {
            let wait = wait(&few, kept.id(), NOW).as_secs_f64();
            assert!((53.0..=67.0).contains(&wait), "{wait}");
        }
    }

    #[test]
    fn however_many_friends_there_are_few_are_looked_at_in_a_minute() {
        assert!(a_minute(&friends(64, 3600)) < 14.0);
        // Those not seen for weeks take next to none of it.
        assert!(a_minute(&friends(64, 40 * 24 * 3600)) < 5.0);
        let mut mixed = friends(64, 40 * 24 * 3600);
        mixed[0].seen = NOW;
        assert!(wait(&mixed, mixed[0].id(), NOW) < Duration::from_secs(67));
    }

    #[test]
    fn a_clock_that_was_set_back_makes_nobody_quiet() {
        assert_eq!(looks_for(NOW + 1_000_000, NOW), 1);
        assert_eq!(looks_for(NOW, NOW), 1);
        assert_eq!(looks_for(NOW - QUIET, NOW), QUIET_LOOKS);
        assert_eq!(looks_for(0, NOW), SILENT_LOOKS);
    }

    #[test]
    fn a_room_is_told_once_and_is_closed_when_it_is_or_stays_unanswered() {
        let id = FriendId([1; 32]);
        let mut watched = Watched {
            due: Instant::now(),
            looking: false,
            stale: false,
            open: None,
            door: None,
            knock: None,
            missed: 0,
            dead: None,
        };
        let open = || Seen::Open(test_invite());
        let news = Event::Open {
            friend: id,
            invite: test_invite(),
        };
        assert_eq!(watched.take(id, Seen::Missed), None);
        assert_eq!(watched.take(id, Seen::Missed), None);
        assert_eq!(watched.take(id, open()), Some(news.clone()));
        assert_eq!(watched.take(id, open()), None);
        // One look that came to nothing is no news; the next one is.
        assert_eq!(watched.take(id, Seen::Missed), None);
        assert_eq!(watched.take(id, open()), None);
        assert_eq!(watched.take(id, Seen::Missed), None);
        assert_eq!(watched.take(id, Seen::Missed), Some(Event::Shut(id)));
        assert_eq!(watched.take(id, Seen::Missed), None);
        assert_eq!(watched.take(id, open()), Some(news));
        assert_eq!(watched.take(id, Seen::Shut), Some(Event::Shut(id)));
        assert_eq!(watched.take(id, Seen::Shut), None);
    }

    #[test]
    fn a_room_found_to_be_gone_is_told_of_again_once_it_is_seen_anew() {
        let id = FriendId([1; 32]);
        let mut watched = Watched {
            due: Instant::now(),
            looking: true,
            stale: false,
            open: Some(test_invite()),
            door: None,
            knock: None,
            missed: 1,
            dead: None,
        };
        watched.gone();
        assert!(watched.stale, "the look that was on its way tells of before");
        watched.looking = false;
        assert_eq!(watched.take(id, Seen::Shut), None);
        let news = Event::Open {
            friend: id,
            invite: test_invite(),
        };
        assert_eq!(watched.take(id, Seen::Open(test_invite())), Some(news));
        watched.gone();
        watched.gone();
        assert!(watched.open.is_none());
    }

    #[test]
    fn a_door_on_screen_is_knocked_at_on_unless_the_room_is_known_to_be_gone() {
        let id = FriendId([1; 32]);
        let door = iroh::SecretKey::from_bytes(&[1; 32]).public();
        let now = Instant::now();
        let mut watched = Watched {
            due: now,
            looking: false,
            stale: false,
            open: Some(test_invite()),
            door: Some(EndpointAddr::new(door)),
            knock: None,
            missed: 0,
            dead: None,
        };
        let news = Event::Open {
            friend: id,
            invite: test_invite(),
        };
        assert_eq!(watched.answered(id, door, None, now), Some(Event::Shut(id)));
        // It is told once, and it is knocked at on.
        assert_eq!(watched.answered(id, door, None, now), None);
        assert_eq!(watched.knock, Some(now + KNOCK_AGAIN));
        assert_eq!(watched.answered(id, door, Some(test_invite()), now), Some(news));
        // An answer on its way as the room turned out to be gone is none.
        watched.gone();
        assert_eq!(watched.answered(id, door, Some(test_invite()), now), None);
        assert_eq!(watched.knock, None);
        assert!(watched.is_shut());
    }

    #[test]
    fn a_door_that_does_not_answer_is_left_alone_ever_longer_until_there_is_another() {
        let door = |n: u8| iroh::SecretKey::from_bytes(&[n; 32]).public();
        let mut now = Instant::now();
        let mut watched = Watched {
            due: now,
            looking: false,
            stale: false,
            open: None,
            door: None,
            knock: None,
            missed: 0,
            dead: None,
        };
        // The network may have failed the first time.
        watched.knocked(door(1), &Seen::Missed, now);
        assert_eq!(watched.left_alone(now), None);
        let mut knocks = 0;
        let day = now + Duration::from_secs(24 * 3600);
        while now < day {
            now += LOOK_EVERY;
            if watched.left_alone(now).is_none() {
                watched.knocked(door(1), &Seen::Missed, now);
                knocks += 1;
            }
        }
        assert!((90..=105).contains(&knocks), "{knocks}");

        // Another is knocked at, though the one before is left alone.
        watched.knocked(door(1), &Seen::Missed, now);
        assert_eq!(watched.left_alone(now), Some(door(1)));
        watched.knocked(door(2), &Seen::Missed, now);
        assert_eq!(watched.left_alone(now), None);
        // And one that answered starts over.
        watched.knocked(door(2), &Seen::Missed, now);
        watched.knocked(door(2), &Seen::Open(test_invite()), now);
        watched.knocked(door(2), &Seen::Missed, now);
        assert_eq!(watched.left_alone(now), None);
    }
}
