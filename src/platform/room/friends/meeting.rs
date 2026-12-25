//! What two players say to each other about trust over one connection: that
//! they are friends already, that the users would like to be, or that one
//! would no longer. The room's link carries it, a letter at a time, and
//! reads nothing of it; a door's does too ([`super::door`]).
//!
//! **Known again.** A guest greets with tags ([`Meeting::greeting`]). A host
//! that finds a friend's among them answers with its own and a signature,
//! and only then does the guest sign: neither tells who it is before the
//! other showed the secret they share.
//!
//! **Trusting.** Either user says yes, which the other is told and nothing
//! more. Once both did, each gives its card: its key, its half of a new
//! secret, and a signature over both. Whoever says yes alone has told
//! nothing, and is trusted by nobody. The two keep each other when each has
//! the other's card; where the connection breaks just then, one may keep a
//! friend that does not know it, which gives neither anything.
//!
//! **No longer.** Either lets go at any time, and tells the other when it is
//! there to hear it.

use std::fmt;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::super::{note, unhex};
use super::book::{Book, FriendId, Kept, Unkept, MOST_FRIENDS};
use super::proof::{Kind, Line, Role, TAG_LENGTH};
use crate::hex;

/// How long a host that answered a greeting waits for the guest's proof
/// before it asks its user about a guest like any other.
#[allow(dead_code, reason = "a room knows no friend yet")]
pub(crate) const RECOGNISE_TIME: Duration = Duration::from_secs(3);

/// What a letter or a greeting comes to, for the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum News {
    /// The other end is this friend, and proved it.
    Recognised(FriendId),
    /// The other user would like the two to trust each other: said once.
    Wished,
    /// Both said yes: the other end is a friend from now on.
    Trusted(FriendId),
    /// The other user said no.
    Declined,
    /// The other user trusts this one no longer, and is no friend any more.
    Ended(FriendId),
    /// The two are no friends, as this player has as many as it may.
    Full,
    /// The two are no friends, as this could not be written down, here or at
    /// the other end.
    Unkept,
}

/// What is to be told to the other end, a letter each, and to the app.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Said {
    pub(crate) letters: Vec<String>,
    pub(crate) news: Option<News>,
}

impl Said {
    fn news(news: News) -> Self {
        Self {
            letters: Vec::new(),
            news: Some(news),
        }
    }

    fn letter(letter: String) -> Self {
        Self {
            letters: vec![letter],
            news: None,
        }
    }
}

/// How far a guest and its host are in knowing each other again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Known {
    /// Nothing was said of it, or it came to nothing.
    No,
    /// A guest's: it greeted, and may be answered once.
    Greeted,
    /// A host's: it answered this friend, which is to prove itself.
    Answered(FriendId),
    Yes(FriendId),
}

/// One connection's end, and what was said over it.
pub(crate) struct Meeting {
    book: Book,
    line: Line,
    /// What the other end calls itself.
    name: String,
    known: Known,
    /// A host's: it was greeted, which is once.
    greeted: bool,
    /// This user said yes, and the other.
    ours: bool,
    theirs: bool,
    /// The other was asked about, and is not asked about again.
    asked: bool,
    /// This end's half of the secret, once its card was given.
    half: Option<[u8; 32]>,
}

impl fmt::Debug for Meeting {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Meeting({:?}, {:?})", self.line, self.known)
    }
}

impl Meeting {
    pub(crate) fn new(book: Book, line: Line) -> Self {
        Self {
            book,
            line,
            name: String::new(),
            known: Known::No,
            greeted: false,
            ours: false,
            theirs: false,
            asked: false,
            half: None,
        }
    }

    /// The other end calls itself `name`.
    #[allow(dead_code, reason = "a room knows no friend yet")]
    pub(crate) fn named(&mut self, name: &str) {
        name.clone_into(&mut self.name);
        if let Known::Yes(friend) = self.known {
            self.book.met(friend, name);
        }
    }

    /// The friend the other end proved to be.
    pub(crate) fn friend(&self) -> Option<FriendId> {
        match self.known {
            Known::Yes(friend) => Some(friend),
            _ => None,
        }
    }

    /// What a guest greets a host with, whoever that is: a tag for each of
    /// its friends among random ones, always as many, in no order that tells
    /// anything. A host that is no friend learns not even whether there are
    /// any. Empty when the system gives no randomness to hide them in.
    #[allow(dead_code, reason = "a room knows no friend yet")]
    pub(crate) fn greeting(&mut self) -> String {
        let friends = self.book.kept();
        self.greet(&friends, MOST_FRIENDS)
    }

    /// What a friend's door is greeted with: that friend's tag alone.
    pub(super) fn greeting_to(&mut self, friend: &Kept) -> String {
        self.greet(std::slice::from_ref(friend), 1)
    }

    fn greet(&mut self, friends: &[Kept], most: usize) -> String {
        let mut bytes = vec![[0; TAG_LENGTH]; most];
        if self.line.ours() != Role::Guest
            || bytes.iter_mut().any(|tag| getrandom::fill(tag).is_err())
        {
            return String::new();
        }
        if !friends.is_empty()
            && let Some(me) = self.book.me()
        {
            let me = FriendId(*me.key().public().as_bytes());
            for (tag, kept) in bytes.iter_mut().zip(friends) {
                *tag = self.line.tag(Role::Guest, &kept.pair, me, kept.id());
            }
        }
        bytes.sort_unstable();
        self.known = Known::Greeted;
        bytes.iter().map(|tag| hex(tag)).collect()
    }

    /// A host is greeted: what it answers a guest that says it is a friend.
    /// Nothing to anyone else.
    pub(crate) fn greeted(&mut self, greeting: &str) -> Option<String> {
        if self.line.ours() != Role::Host
            || std::mem::replace(&mut self.greeted, true)
            || greeting.len() > MOST_FRIENDS * TAG_LENGTH * 2
        {
            return None;
        }
        let friends = self.book.kept();
        if friends.is_empty() {
            return None;
        }
        let held = self.book.me()?;
        let me = FriendId(*held.key().public().as_bytes());
        let (tags, _) = greeting.as_bytes().as_chunks::<{ TAG_LENGTH * 2 }>();
        let tags: Vec<[u8; TAG_LENGTH]> = tags
            .iter()
            .filter_map(|tag| unhex(std::str::from_utf8(tag).ok()?))
            .collect();
        let friend = friends
            .iter()
            .find(|kept| tags.contains(&self.line.tag_of_other(&kept.pair, kept.id(), me)))?;
        self.known = Known::Answered(friend.id());
        let tag = self.line.tag(Role::Host, &friend.pair, me, friend.id());
        let signature = self.line.sign(held.key(), Kind::Known, Some(friend.id()));
        Some(format!("known {} {}", hex(&tag), hex(&signature)))
    }

    /// Takes a letter of the other end's. One this version does not know, or
    /// that comes when it says nothing, is passed over.
    pub(crate) fn hear(&mut self, letter: &str) -> Said {
        let mut words = letter.split(' ');
        let heard = match (words.next(), words.next(), words.next(), words.next()) {
            (Some("known"), Some(tag), Some(signature), None) => self.answered(tag, signature),
            (Some("proof"), Some(signature), None, _) => self.proved(signature),
            (Some("wish"), None, ..) => Some(self.wished()),
            (Some("no"), None, ..) => self.declined(),
            (Some("card"), Some(key), Some(half), Some(signature)) => {
                words.next().is_none().then(|| self.given(key, half, signature)).flatten()
            }
            (Some("gone"), None, ..) => self.ended(),
            _ => None,
        };
        heard.unwrap_or_default()
    }

    /// A guest's: the host is a friend, when it shows so, and is shown who
    /// this is.
    fn answered(&mut self, tag: &str, signature: &str) -> Option<Said> {
        if self.known != Known::Greeted {
            return None;
        }
        // Once: a host that is wrong is not told by how much.
        self.known = Known::No;
        let (tag, signature) = (unhex::<TAG_LENGTH>(tag)?, unhex(signature)?);
        let held = self.book.me()?;
        let me = FriendId(*held.key().public().as_bytes());
        let friends = self.book.kept();
        let host = friends
            .iter()
            .find(|kept| tag == self.line.tag_of_other(&kept.pair, kept.id(), me))?
            .id();
        if !self.line.proves(host, Kind::Known, Some(me), &signature) {
            note("a host said it is a friend and could not prove it");
            return None;
        }
        let proof = self.line.sign(held.key(), Kind::Known, Some(host));
        let mut said = self.recognised(host);
        said.letters.push(format!("proof {}", hex(&proof)));
        Some(said)
    }

    /// A host's: the guest it answered proves to be the friend.
    fn proved(&mut self, signature: &str) -> Option<Said> {
        let Known::Answered(guest) = self.known else {
            return None;
        };
        self.known = Known::No;
        let held = self.book.me()?;
        let me = FriendId(*held.key().public().as_bytes());
        // Who was removed meanwhile is a friend no more.
        self.book.get(guest)?;
        if !self.line.proves(guest, Kind::Known, Some(me), &unhex(signature)?) {
            note("a guest said it is a friend and could not prove it");
            return None;
        }
        Some(self.recognised(guest))
    }

    fn recognised(&mut self, friend: FriendId) -> Said {
        self.known = Known::Yes(friend);
        self.book.met(friend, &self.name);
        Said::news(News::Recognised(friend))
    }

    /// This user says yes to trusting the other: at once when the other did,
    /// and otherwise once it does.
    #[allow(dead_code, reason = "a room trusts nobody yet")]
    pub(crate) fn trust(&mut self) -> Said {
        if self.ours || self.friend().is_some() {
            return Said::default();
        }
        if !self.book.has_room() {
            return Said::news(News::Full);
        }
        self.ours = true;
        let mut said = Said::letter("wish".to_owned());
        if self.theirs {
            self.give(&mut said);
        }
        said
    }

    /// This user says no, or takes back a yes the other has not answered.
    #[allow(dead_code, reason = "a room trusts nobody yet")]
    pub(crate) fn decline(&mut self) -> Said {
        if self.friend().is_some() || self.half.is_some() || !(self.ours || self.theirs) {
            return Said::default();
        }
        (self.ours, self.theirs) = (false, false);
        Said::letter("no".to_owned())
    }

    /// This user trusts the other no longer.
    #[allow(dead_code, reason = "a room trusts nobody yet")]
    pub(crate) fn end(&mut self) -> Said {
        let Known::Yes(friend) = self.known else {
            return Said::default();
        };
        self.forget();
        self.book.remove(friend);
        Said::letter("gone".to_owned())
    }

    /// The two start over, as strangers. The other is not asked about again
    /// by what it says, only by what this user does.
    fn forget(&mut self) {
        self.known = Known::No;
        (self.ours, self.theirs, self.half) = (false, false, None);
    }

    fn wished(&mut self) -> Said {
        if self.theirs || self.friend().is_some() {
            return Said::default();
        }
        if self.ours {
            self.theirs = true;
            let mut said = Said::default();
            self.give(&mut said);
            return said;
        }
        // One who was told no does not ask over and over.
        if self.asked {
            return Said::default();
        }
        (self.theirs, self.asked) = (true, true);
        Said::news(News::Wished)
    }

    fn declined(&mut self) -> Option<Said> {
        if !(self.ours || self.theirs) || self.friend().is_some() {
            return None;
        }
        self.forget();
        Some(Said::news(News::Declined))
    }

    /// Gives this player's card, once.
    fn give(&mut self, said: &mut Said) {
        if self.half.is_some() {
            return;
        }
        let mut half = [0; 32];
        let held = self.book.me().filter(|_| getrandom::fill(&mut half).is_ok());
        let Some(held) = held else {
            self.forget();
            said.letters.push("gone".to_owned());
            said.news = Some(News::Unkept);
            return;
        };
        self.half = Some(half);
        let signature = self.line.sign(held.key(), Kind::Card(half), None);
        let key = held.key().public();
        said.letters.push(format!(
            "card {} {} {}",
            hex(key.as_bytes()),
            hex(&half),
            hex(&signature)
        ));
    }

    /// The other gives its card. It counts for one whose user said yes here,
    /// and who was given this player's.
    fn given(&mut self, key: &str, half: &str, signature: &str) -> Option<Said> {
        let ours = self.half.filter(|_| self.ours && self.theirs)?;
        if self.friend().is_some() {
            return None;
        }
        let (id, half) = (FriendId(unhex(key)?), unhex(half)?);
        let me = self.book.me()?;
        let sound = id.0 != *me.key().public().as_bytes()
            && self.line.proves(id, Kind::Card(half), None, &unhex(signature)?);
        if !sound {
            note("a card that was given is not its giver's");
            self.forget();
            return Some(Said {
                letters: vec!["gone".to_owned()],
                news: Some(News::Unkept),
            });
        }
        let (host, guest) = match self.line.ours() {
            Role::Host => (ours, half),
            Role::Guest => (half, ours),
        };
        let pair = Sha256::new()
            .chain_update(b"618player/friends/pair/1\0")
            .chain_update(host)
            .chain_update(guest)
            .finalize()
            .into();
        Some(match self.book.add(id, pair, &self.name) {
            Ok(()) => {
                self.known = Known::Yes(id);
                Said::news(News::Trusted(id))
            }
            Err(why) => {
                self.forget();
                Said {
                    letters: vec!["gone".to_owned()],
                    news: Some(match why {
                        Unkept::Full => News::Full,
                        Unkept::Failed => News::Unkept,
                    }),
                }
            }
        })
    }

    /// The other lets go, or could not keep this player.
    fn ended(&mut self) -> Option<Said> {
        let friend = self.friend();
        let was = friend.is_some() || self.half.is_some();
        self.forget();
        if let Some(friend) = friend {
            self.book.remove(friend);
            return Some(Said::news(News::Ended(friend)));
        }
        was.then(|| Said::news(News::Unkept))
    }
}
