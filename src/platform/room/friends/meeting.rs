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
//! **Let in.** Until the host's user let the guest in, that is all there is to
//! say: a [`Meeting`] knows nothing of trusting. Once they are in a room
//! together it becomes a [`Together`], which does. Whoever has an invite and
//! waits outside can ask to be let in and for nothing else.
//!
//! **Trusting.** Either user says yes, which the other is told and nothing
//! more. Once both did, each gives its card: its key, its half of a new
//! secret, and a signature over both. Whoever says yes alone has told
//! nothing, and is trusted by nobody. The two keep each other when each has
//! the other's card; where the connection breaks just then, one may keep a
//! friend that does not know it, which gives neither anything.
//!
//! **No longer.** Either lets go at any time, also of a yes whose card was
//! given, and tells the other when it is there to hear it.

use std::fmt;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::super::{note, unhex};
use super::book::{Book, FriendId, Kept, Unkept, MOST_FRIENDS};
use super::proof::{Kind, Line, Role, TAG_LENGTH};
use crate::hex;

/// How long a host that answered a greeting waits for the guest's proof
/// before it asks its user about a guest like any other.
pub(crate) const RECOGNISE_TIME: Duration = Duration::from_secs(3);

/// Whom the other end of a connection proved to be: only a proof makes one,
/// so that nobody is taken for a friend by a name or a key alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Proven(FriendId);

impl Proven {
    pub(crate) fn id(self) -> FriendId {
        self.0
    }

    #[cfg(test)]
    pub(crate) fn test(id: FriendId) -> Self {
        Self(id)
    }
}

/// What a letter or a greeting comes to, for the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum News {
    /// The other end is this friend, and proved it.
    Recognised(Proven),
    /// The other user would like the two to trust each other: said once.
    Wished,
    /// Both said yes: the other end is a friend from now on.
    Trusted(Proven),
    /// The other user said no to this one's yes.
    Declined,
    /// The other user trusts this one no longer, and is no friend any more.
    Ended(FriendId),
    /// The two are no friends, as this player has as many as it may.
    Full,
    /// The two are no friends, as this could not be written down, here or at
    /// the other end.
    Unkept,
}

/// How this player's user and the one at the other end of a room's connection
/// stand, as far as either knows by now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Standing {
    /// The other's player knows of trust: one from before that is asked
    /// nothing.
    pub(crate) knows: bool,
    pub(crate) friend: Option<Proven>,
    /// The other would like the two to trust each other, and this one has
    /// not answered.
    pub(crate) wished: bool,
    /// This user said yes, and the two do not trust each other yet: it can
    /// be taken back.
    pub(crate) waiting: bool,
}

/// What this user says to the other about trusting each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Word {
    /// Yes: that the two trust each other.
    Trust,
    /// No to the other's wish.
    No,
    /// Their own yes, which the other had not answered, holds no longer.
    TakeBack,
    /// They trust the other no more.
    End,
}

/// What is to be told to the other end, a letter each, and to the app.
#[derive(Default, PartialEq, Eq)]
pub(crate) struct Said {
    pub(crate) letters: Vec<String>,
    pub(crate) news: Option<News>,
}

/// The letters stay out of what is logged: a card has half of a secret.
impl fmt::Debug for Said {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Said({} letters, {:?})", self.letters.len(), self.news)
    }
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

/// One connection's end before the guest is let in: whether the two know each
/// other is all that is told over it.
pub(crate) struct Meeting {
    book: Book,
    line: Line,
    /// What the other end calls itself, once it said so.
    name: String,
    known: Known,
    /// A guest's: what it greeted with. It is one and the same however often
    /// it is asked for, as two would tell which tags are made up.
    greeting: Option<String>,
    /// A host's: it was greeted, which is once.
    greeted: bool,
}

impl fmt::Debug for Meeting {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Meeting({:?}, {:?})", self.line, self.known)
    }
}

/// One connection's end from when the guest was let in: the two may trust
/// each other, and no longer.
#[derive(Debug)]
pub(crate) struct Together {
    meeting: Meeting,
    /// This user said yes, and the other.
    ours: bool,
    theirs: bool,
    /// The user was told once that the other would like it, and is not again.
    asked: bool,
    /// This end's half of the secret, once its card was given.
    half: Option<Half>,
    /// The friend was removed from the list, and has not been told so.
    untold: bool,
}

struct Half([u8; 32]);

impl fmt::Debug for Half {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Half(..)")
    }
}

impl Meeting {
    /// The end of `line` whose other end calls itself `name`. A guest is told
    /// that only as it is let in, and says nothing here.
    pub(crate) fn new(book: Book, line: Line, name: &str) -> Self {
        Self {
            book,
            line,
            name: name.to_owned(),
            known: Known::No,
            greeting: None,
            greeted: false,
        }
    }

    /// The guest was let in: from here on the two can trust each other. The
    /// other end calls itself `name`.
    pub(crate) fn let_in(mut self, name: &str) -> Together {
        name.clone_into(&mut self.name);
        if let Some(friend) = self.friend() {
            self.book.met(friend.id(), name);
        }
        Together {
            meeting: self,
            ours: false,
            theirs: false,
            asked: false,
            half: None,
            untold: false,
        }
    }

    /// A host's: whether the guest it answered is still to prove who it is.
    pub(crate) fn awaits_proof(&self) -> bool {
        matches!(self.known, Known::Answered(_))
    }

    /// How the two stand while the guest is not let in: whether it is a
    /// friend is all that is known.
    pub(crate) fn standing(&self) -> Standing {
        Standing {
            knows: true,
            friend: self.friend(),
            ..Standing::default()
        }
    }

    /// The friend the other end proved to be, for as long as it is one.
    pub(crate) fn friend(&self) -> Option<Proven> {
        match self.known {
            Known::Yes(friend) if self.book.get(friend).is_some() => Some(Proven(friend)),
            _ => None,
        }
    }

    /// What a guest greets a host with, whoever that is: a tag for each of
    /// its friends among random ones, always as many, in no order that tells
    /// anything. A host that is no friend learns not even whether there are
    /// any. Empty when the system gives no randomness to hide them in.
    pub(crate) fn greeting(&mut self) -> String {
        let friends = self.book.kept();
        self.greet(&friends, MOST_FRIENDS)
    }

    /// What a friend's door is greeted with: that friend's tag alone.
    pub(super) fn greeting_to(&mut self, friend: &Kept) -> String {
        self.greet(std::slice::from_ref(friend), 1)
    }

    fn greet(&mut self, friends: &[Kept], most: usize) -> String {
        if let Some(greeting) = &self.greeting {
            return greeting.clone();
        }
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
        let greeting: String = bytes.iter().map(|tag| hex(tag)).collect();
        self.greeting = Some(greeting.clone());
        greeting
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

    /// Takes a letter of the other end's: what tells who it is. Any other is
    /// passed over here, one that asks for trust as well.
    pub(crate) fn hear(&mut self, letter: &str) -> Said {
        let mut words = letter.split(' ');
        let heard = match (words.next(), words.next(), words.next(), words.next()) {
            (Some("known"), Some(tag), Some(signature), None) => self.answered(tag, signature),
            (Some("proof"), Some(signature), None, _) => self.proved(signature),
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
        Said::news(News::Recognised(Proven(friend)))
    }
}

impl Together {
    /// The friend the other end proved to be or became, for as long as it is
    /// one.
    pub(crate) fn friend(&self) -> Option<Proven> {
        self.meeting.friend()
    }

    pub(crate) fn standing(&self) -> Standing {
        Standing {
            wished: self.theirs && !self.ours,
            // For as long as nothing came of it: one who holds its card
            // back may still make a friend of it.
            waiting: self.ours,
            ..self.meeting.standing()
        }
    }

    /// This user says `word`.
    pub(crate) fn say(&mut self, word: Word) -> Said {
        match word {
            Word::Trust => self.trust(),
            Word::No => self.decline(),
            // The other said yes as this one thought better of it.
            Word::TakeBack if self.friend().is_some() => self.end(),
            Word::TakeBack => self.decline(),
            Word::End => self.end(),
        }
    }

    /// Takes a letter of the other end's. One this version does not know, or
    /// that comes when it says nothing, is passed over.
    pub(crate) fn hear(&mut self, letter: &str) -> Said {
        let gone = self.notices_removal();
        let mut words = letter.split(' ');
        let heard = match (words.next(), words.next(), words.next(), words.next()) {
            (Some("wish"), None, ..) => Some(self.wished()),
            (Some("no"), None, ..) => self.declined(),
            (Some("card"), Some(key), Some(half), Some(signature)) => {
                words.next().is_none().then(|| self.given(key, half, signature)).flatten()
            }
            (Some("gone"), None, ..) => self.ended(),
            _ => Some(self.meeting.hear(letter)),
        };
        let mut said = heard.unwrap_or_default();
        said.letters.splice(0..0, gone);
        said
    }

    /// The friend was removed from the list since: a yes from before that is
    /// none any more, whatever the other makes of it, and is taken back by
    /// this letter. The other's own yes stands.
    fn notices_removal(&mut self) -> Option<String> {
        if !matches!(self.meeting.known, Known::Yes(_)) || self.friend().is_some() {
            return None;
        }
        self.meeting.known = Known::No;
        self.untold = !self.ours;
        self.ours.then(|| {
            self.start_over();
            "gone".to_owned()
        })
    }

    /// This user says yes to trusting the other: at once when the other did,
    /// and otherwise once it does.
    pub(crate) fn trust(&mut self) -> Said {
        let gone = self.notices_removal();
        if self.ours || (self.friend().is_some() && !self.theirs) {
            return Said::default();
        }
        self.ours = true;
        let mut said = Said::letter("wish".to_owned());
        said.letters.splice(0..0, gone);
        if self.theirs {
            self.give(&mut said);
        }
        said
    }

    /// This user says no, or takes a yes back for as long as nothing came of
    /// it. Once this player's card was given the other may be holding
    /// on to its own, or have kept this one already: it is told that it is
    /// over, and its card counts for nothing any more.
    pub(crate) fn decline(&mut self) -> Said {
        if !(self.ours || self.theirs) {
            return Said::default();
        }
        let given = self.half.is_some();
        self.start_over();
        Said::letter(if given { "gone" } else { "no" }.to_owned())
    }

    /// This user trusts the other no longer. The other is told also when the
    /// list let go of it before this.
    pub(crate) fn end(&mut self) -> Said {
        if let Known::Yes(friend) = self.meeting.known {
            self.meeting.book.remove(friend);
        } else if !self.untold {
            return Said::default();
        }
        self.forget();
        Said::letter("gone".to_owned())
    }

    /// Neither said yes or no to anything. The user is not told of the
    /// other's wish again by what the other says, only by what it does itself.
    fn start_over(&mut self) {
        (self.ours, self.theirs, self.half) = (false, false, None);
    }

    /// The two are strangers again.
    fn forget(&mut self) {
        self.meeting.known = Known::No;
        self.untold = false;
        self.start_over();
    }

    /// The other says yes. One that is a friend here and asks again let go of
    /// this player and thought better of it: the two may trust each other
    /// anew.
    fn wished(&mut self) -> Said {
        if self.theirs {
            return Said::default();
        }
        self.theirs = true;
        if self.ours {
            let mut said = Said::default();
            self.give(&mut said);
            return said;
        }
        // One who was told no does not ask over and over: it is known, should
        // this user think better of it, and not told.
        match std::mem::replace(&mut self.asked, true) {
            true => Said::default(),
            false => Said::news(News::Wished),
        }
    }

    fn declined(&mut self) -> Option<Said> {
        if !(self.ours || self.theirs) {
            return None;
        }
        // A no that crossed this user's yes: the other has that one still.
        let crossed = self.ours;
        self.start_over();
        Some(Said {
            letters: if crossed { vec!["no".to_owned()] } else { Vec::new() },
            // Who thought better of its own yes says no to nobody.
            news: crossed.then_some(News::Declined),
        })
    }

    /// Gives this player's card, once.
    fn give(&mut self, said: &mut Said) {
        if self.half.is_some() {
            return;
        }
        let mut half = [0; 32];
        let held = self.meeting.book.me().filter(|_| getrandom::fill(&mut half).is_ok());
        let Some(held) = held else {
            self.start_over();
            said.letters.push("gone".to_owned());
            said.news = Some(News::Unkept);
            return;
        };
        self.half = Some(Half(half));
        let signature = self.meeting.line.sign(held.key(), Kind::Card(half), None);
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
        let ours = self.half.as_ref().filter(|_| self.ours && self.theirs)?.0;
        let (id, half) = (FriendId(unhex(key)?), unhex(half)?);
        let me = self.meeting.book.me()?;
        let me = FriendId(*me.key().public().as_bytes());
        let sound = id != me
            && self.meeting.line.proves(id, Kind::Card(half), None, &unhex(signature)?);
        if !sound {
            note("a card that was given is not its giver's");
            self.start_over();
            return Some(Said {
                letters: vec!["gone".to_owned()],
                news: Some(News::Unkept),
            });
        }
        // Both keys are part of it: whoever is a friend of two players cannot
        // have them share one secret by passing on the halves.
        let ((host, by_host), (guest, by_guest)) = match self.meeting.line.ours() {
            Role::Host => ((ours, me), (half, id)),
            Role::Guest => ((half, id), (ours, me)),
        };
        let pair = Sha256::new()
            .chain_update(b"618player/friends/pair/1\0")
            .chain_update(host)
            .chain_update(guest)
            .chain_update(by_host.0)
            .chain_update(by_guest.0)
            .finalize()
            .into();
        self.start_over();
        Some(match self.meeting.book.add(id, pair, &self.meeting.name) {
            Ok(()) => {
                self.meeting.known = Known::Yes(id);
                Said::news(News::Trusted(Proven(id)))
            }
            Err(why) => Said {
                letters: vec!["gone".to_owned()],
                news: Some(match why {
                    Unkept::Full => News::Full,
                    Unkept::Failed => News::Unkept,
                }),
            },
        })
    }

    /// The other lets go, or could not keep this player.
    fn ended(&mut self) -> Option<Said> {
        let friend = self.friend();
        let was = friend.is_some() || self.half.is_some();
        self.forget();
        if let Some(friend) = friend {
            self.meeting.book.remove(friend.id());
            return Some(Said::news(News::Ended(friend.id())));
        }
        was.then(|| Said::news(News::Unkept))
    }
}
