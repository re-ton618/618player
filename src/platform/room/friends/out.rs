//! Who was put out of a room, as whoever hosts it next is told: so that a
//! friend of that one's who is let in unasked is not, where the host before
//! put them out. Only who proved to be a friend of that host is known so:
//! anybody else has no key that the next one could know them by.
//!
//! The next host gets no names and no keys. A mark is a hash of the friend's
//! key and of bytes made for this room, which only somebody who has that key
//! in their own list can tell whose it is; and the marks of two rooms do not
//! show that they are of the same person.

use sha2::{Digest, Sha256};

use super::FriendId;
use crate::platform::room::note;

const DOMAIN: &[u8; 20] = b"618player/room/out/1";
const SALT: usize = 16;
const MARK: usize = 16;
/// The marks that are kept, at most: the last of them.
pub(crate) const MOST_MARKS: usize = 64;

type Mark = [u8; MARK];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct PutOut {
    /// None until there is anybody.
    salt: Option<[u8; SALT]>,
    marks: Vec<Mark>,
}

impl PutOut {
    /// As another player told it.
    pub(crate) fn told(salt: [u8; SALT], marks: Vec<Mark>) -> Self {
        Self {
            salt: Some(salt),
            marks: marks.into_iter().take(MOST_MARKS).collect(),
        }
    }

    /// What there is to tell; none while nobody was put out.
    pub(crate) fn tells(&self) -> Option<(&[u8; SALT], &[Mark])> {
        Some((self.salt.as_ref()?, &self.marks))
    }

    pub(crate) fn add(&mut self, friend: FriendId) {
        let salt = *self.salt.get_or_insert_with(|| {
            let mut salt = [0; SALT];
            if let Err(error) = getrandom::fill(&mut salt) {
                note(format_args!("no randomness for who was put out: {error}"));
            }
            salt
        });
        let mark = mark(&salt, friend);
        self.marks.retain(|known| *known != mark);
        if self.marks.len() >= MOST_MARKS {
            self.marks.remove(0);
        }
        self.marks.push(mark);
    }

    pub(crate) fn has(&self, friend: FriendId) -> bool {
        self.salt.is_some_and(|salt| self.marks.contains(&mark(&salt, friend)))
    }
}

fn mark(salt: &[u8; SALT], friend: FriendId) -> Mark {
    let hash = Sha256::new().chain_update(DOMAIN).chain_update(salt).chain_update(friend.0).finalize();
    std::array::from_fn(|at| hash[at])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_was_put_out_is_known_to_who_knows_them_and_not_the_same_in_two_rooms() {
        let [ada, bo] = [1, 2].map(|n| FriendId([n; 32]));
        let mut out = PutOut::default();
        assert!(!out.has(ada) && out.tells().is_none());
        out.add(ada);
        let (salt, marks) = out.tells().unwrap();
        let next = PutOut::told(*salt, marks.to_vec());
        assert!(next.has(ada) && !next.has(bo));
        let mut other = PutOut::default();
        other.add(ada);
        assert_ne!(other.tells().unwrap().1, marks);
        // The last of too many are.
        for n in 2..=MOST_MARKS as u8 + 1 {
            out.add(FriendId([n; 32]));
        }
        assert!(!out.has(ada) && out.has(bo));
    }
}
