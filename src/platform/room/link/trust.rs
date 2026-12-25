//! What a room's connection carries of trusted friends: the letters of its
//! two ends, which [`friends`](super::super::friends) alone reads. A guest
//! that waits outside is a stranger yet, and may say a few of them and no
//! more ([`Waiting`]); one that was let in says them no faster than people
//! make up their minds ([`Trusting`]).

use std::collections::VecDeque;
use std::pin::Pin;
use std::time::{Duration, Instant};

use iroh::endpoint::{Connection, RecvStream};
use iroh::EndpointId;
use tokio::task::block_in_place;

use super::super::friends::{Book, Line, Meeting, News, Place, Role, Said, Standing, Together, Word};
use super::super::wire::{Frame, Sealed};
use super::super::{note, SECRET_LENGTH};
use super::{read, Pace, MOST_ASK};

/// The frames that are read of who waits to be let in, at most, whatever
/// they say: a friend sends one.
const MOST_WAITING: usize = 16;
/// How many letters are read at once, and how often one more is from then
/// on: two who trust each other write four.
const LETTERS_AT_ONCE: u32 = 16;
const LETTERS_EVERY: Duration = Duration::from_millis(500);
/// The letters that wait to be read, at most.
const LETTERS_WAITING: usize = 32;

/// The end `ours` of `connection`, under the endpoint key `me`, to the room
/// of `secret`: the other end calls itself `name`. None when nothing could
/// be proved over it.
pub(super) fn meeting(
    book: &Book,
    connection: &Connection,
    me: EndpointId,
    ours: Role,
    secret: &[u8; SECRET_LENGTH],
    name: &str,
) -> Option<Meeting> {
    let line = Line::of(connection, me, ours, Place::Room(secret))?;
    Some(Meeting::new(book.clone(), line, name))
}

/// `letters` as they are sent, in their order.
pub(super) fn written(letters: Vec<String>) -> Vec<u8> {
    letters.into_iter().flat_map(|letter| Frame::Friend(Sealed(letter)).written()).collect()
}

/// The next frame of a stream, with the stream itself: whoever waits for it
/// may do something else meanwhile, and nothing that was read is lost. None
/// once the stream ended.
pub(super) type Coming = Pin<Box<dyn Future<Output = Option<(RecvStream, Vec<u8>)>> + Send>>;

pub(super) fn coming(mut recv: RecvStream, most: usize) -> Coming {
    Box::pin(async move {
        let frame = read(&mut recv, most).await?;
        Some((recv, frame))
    })
}

/// What a guest says from when it asked until it is let in.
pub(super) struct Waiting {
    /// None once it says nothing more.
    coming: Option<Coming>,
    read: usize,
}

impl Waiting {
    pub(super) fn new(recv: RecvStream) -> Self {
        Self {
            coming: Some(coming(recv, MOST_ASK)),
            read: 0,
        }
    }

    /// The next letter it writes, however long that takes. None when it says
    /// more than anyone who waits has to. Nothing is lost when this is no
    /// longer waited for.
    pub(super) async fn letter(&mut self) -> Option<String> {
        loop {
            let Some(next) = &mut self.coming else {
                return std::future::pending().await;
            };
            let Some((recv, frame)) = next.as_mut().await else {
                self.coming = None;
                continue;
            };
            self.coming = Some(coming(recv, MOST_ASK));
            self.read += 1;
            if self.read > MOST_WAITING {
                return None;
            }
            // Anything else is a later version's to say.
            if let Some(Frame::Friend(letter)) = Frame::read(&frame) {
                return Some(letter.0);
            }
        }
    }

    /// It is let in: what it says from here on.
    pub(super) fn let_in(self) -> Option<Coming> {
        self.coming
    }
}

/// How the two ends of a connection stand to each other from when the guest
/// is let in, and what is said of it.
pub(super) struct Trusting {
    /// None when the other end's player knows of no trust, or nothing could
    /// be proved to it.
    together: Option<Together>,
    /// The other's letters that were not read yet.
    letters: VecDeque<String>,
    pace: Pace,
    told: Standing,
}

/// What a letter or a word came to: what the other end is to be sent, and
/// what the app is told when there is news.
pub(super) struct Came {
    pub(super) letters: Vec<String>,
    pub(super) told: Option<(Standing, Option<News>)>,
}

impl Trusting {
    pub(super) fn new(together: Option<Together>) -> Self {
        Self {
            told: together.as_ref().map(Together::standing).unwrap_or_default(),
            together,
            letters: VecDeque::new(),
            pace: Pace::new(LETTERS_AT_ONCE, LETTERS_EVERY, Instant::now()),
        }
    }

    pub(super) fn standing(&self) -> Standing {
        self.told
    }

    /// The other end wrote `letter`, which is read in its turn.
    pub(super) fn take(&mut self, letter: Sealed) {
        if self.together.is_none() {
            return;
        }
        if self.letters.len() >= LETTERS_WAITING {
            note("the other end writes more of trust than is read");
            return;
        }
        self.letters.push_back(letter.0);
    }

    /// Reads the next letter, once it may be.
    pub(super) fn read(&mut self) -> Option<Came> {
        if self.letters.is_empty() || self.pace.take(Instant::now()).is_some() {
            return None;
        }
        let letter = self.letters.pop_front()?;
        self.with(|together| together.hear(&letter))
    }

    /// This player's user says `word`.
    pub(super) fn say(&mut self, word: Word) -> Option<Came> {
        self.with(|together| together.say(word))
    }

    /// What it comes to may be written down.
    fn with(&mut self, does: impl FnOnce(&mut Together) -> Said) -> Option<Came> {
        let together = self.together.as_mut()?;
        let Said { letters, news } = block_in_place(|| does(together));
        let now = together.standing();
        let changed = std::mem::replace(&mut self.told, now) != now;
        Some(Came {
            letters,
            told: (changed || news.is_some()).then_some((now, news)),
        })
    }
}
