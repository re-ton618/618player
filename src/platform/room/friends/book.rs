//! Who is trusted: a list beside this install's key for it, in a folder only
//! its user opens, as it has the secret shared with each friend. It is in no
//! backup and no share string: on another device it would be of no use, as
//! that has another key.
//!
//! The list names the key it was made under. A key made anew makes this
//! another install to every friend, and the friends of the one before go.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use iroh::SecretKey;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use super::super::super::keys::{self, Purpose, Unheld};
use super::super::{note, unhex};
use super::Me;
use crate::hex;

const HEADER: &str = "618player-friends-v1";
const FILE: &str = "friends-list-v1.txt";
/// The friends there may be, at most: as many tags a guest greets with.
pub(crate) const MOST_FRIENDS: usize = 64;
/// The characters kept of what a friend calls itself, at most.
const MOST_NAME: usize = 40;
/// How much later a friend's room has to be seen for it to be written down:
/// it only tells who was not seen for long.
const SEEN_STEP: u64 = 24 * 3600;

/// Names a friend: the public half of its install's key.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct FriendId(pub(super) [u8; 32]);

/// Its first digits, which tell it from others and no more.
impl fmt::Debug for FriendId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "FriendId({})", hex(&self.0[..4]))
    }
}

/// A friend, as the app is told of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Friend {
    pub(crate) id: FriendId,
    /// What it called itself last: its word, which anyone may choose too.
    pub(crate) name: String,
    /// When it was trusted, in seconds since 1970 by this device's clock.
    pub(crate) since: u64,
}

/// A friend as the list has it.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Kept {
    pub(super) friend: Friend,
    /// The secret this player and the friend share.
    pub(super) pair: [u8; 32],
    /// About when it was last seen or, at first, when it was trusted.
    pub(super) seen: u64,
}

impl Kept {
    pub(super) fn id(&self) -> FriendId {
        self.friend.id
    }

    /// The key under which the lookup tells where the door of the friend
    /// `host` of the two is. Only the two can reckon it, and it is another
    /// for each of them and for every other friend.
    pub(super) fn sign_of(&self, host: FriendId) -> SecretKey {
        let hash = Sha256::new()
            .chain_update(b"618player/friends/find/1\0")
            .chain_update(self.pair)
            .chain_update(host.0);
        SecretKey::from_bytes(&hash.finalize().into())
    }
}

/// Why a friend was not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unkept {
    /// There are as many as there may be.
    Full,
    /// This install's key or its list cannot be used.
    Failed,
}

struct Pages {
    folder: PathBuf,
    /// This install's key, held from when it is first needed.
    me: Option<Me>,
    friends: Vec<Kept>,
    /// The key the list was made under, when it has one.
    of: Option<FriendId>,
    /// The list is there and could not be read: it is not written over.
    unread: bool,
}

/// The list, shared by all that need it.
#[derive(Clone)]
pub(crate) struct Book {
    pages: Arc<Mutex<Pages>>,
    changed: Arc<watch::Sender<()>>,
}

impl fmt::Debug for Book {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Book(..)")
    }
}

impl Book {
    /// The list kept in `folder`. No key is made before a friend is.
    pub(super) fn open(folder: PathBuf) -> Self {
        let (friends, of, unread) = match read(&folder.join(FILE)) {
            Ok(Some((of, friends))) => (friends, Some(of), false),
            Ok(None) => (Vec::new(), None, false),
            Err(error) => {
                note(format_args!("the list of friends could not be read: {error}"));
                (Vec::new(), None, true)
            }
        };
        let book = Self {
            pages: Arc::new(Mutex::new(Pages {
                folder,
                me: None,
                friends,
                of,
                unread,
            })),
            changed: Arc::new(watch::Sender::new(())),
        };
        if !book.is_empty() {
            // It tells whether the list is this key's.
            book.me();
        }
        book
    }

    fn pages(&self) -> MutexGuard<'_, Pages> {
        self.pages.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// This install's key, made if there is none yet; none while another
    /// player on this computer has it, or when it cannot be kept.
    pub(super) fn me(&self) -> Option<Me> {
        let mut pages = self.pages();
        if pages.unread {
            return None;
        }
        if pages.me.is_none() {
            match keys::hold(&pages.folder, Purpose::Friends) {
                Ok(held) => {
                    let me = FriendId(*held.key().public().as_bytes());
                    if pages.of.is_some_and(|of| of != me) {
                        note("this install's key is another one: its friends are strangers");
                        pages.friends.clear();
                    }
                    pages.of = Some(me);
                    pages.me = Some(Arc::new(held));
                }
                Err(Unheld::Taken) => note("another player on this computer has the friends' key"),
                Err(Unheld::Failed(error)) => {
                    note(format_args!("the friends' key could not be kept: {error}"));
                }
            }
        }
        pages.me.clone()
    }

    /// Hears whenever who is trusted, or what one is called, changes.
    pub(super) fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.pages().friends.is_empty()
    }

    pub(crate) fn friends(&self) -> Vec<Friend> {
        self.pages().friends.iter().map(|kept| kept.friend.clone()).collect()
    }

    pub(super) fn kept(&self) -> Vec<Kept> {
        self.pages().friends.clone()
    }

    pub(super) fn get(&self, id: FriendId) -> Option<Kept> {
        self.pages().friends.iter().find(|kept| kept.id() == id).cloned()
    }

    /// Whether there is room for one more.
    pub(super) fn has_room(&self) -> bool {
        self.pages().friends.len() < MOST_FRIENDS
    }

    /// Trusts `id`, which calls itself `name`, from now on. One that was
    /// trusted before is known by the new secret alone. It is trusted once
    /// it is written down, and not before.
    pub(super) fn add(&self, id: FriendId, pair: [u8; 32], name: &str) -> Result<(), Unkept> {
        let mut pages = self.pages();
        let mut friends = pages.friends.clone();
        friends.retain(|kept| kept.id() != id);
        if friends.len() >= MOST_FRIENDS {
            return Err(Unkept::Full);
        }
        let now = seconds();
        friends.push(Kept {
            friend: Friend {
                id,
                name: cleaned(name),
                since: now,
            },
            pair,
            seen: now,
        });
        pages.write(&friends).map_err(|error| {
            note(format_args!("a friend could not be written down: {error}"));
            Unkept::Failed
        })?;
        pages.friends = friends;
        drop(pages);
        self.changed.send_replace(());
        Ok(())
    }

    /// Trusts the friend no more: whether it was one. It is none for this
    /// run whatever comes of writing that down.
    pub(super) fn remove(&self, id: FriendId) -> bool {
        self.change(|friends| {
            let before = friends.len();
            friends.retain(|kept| kept.id() != id);
            friends.len() != before
        })
    }

    /// The friend was met, and calls itself `name` now.
    pub(super) fn met(&self, id: FriendId, name: &str) {
        let name = cleaned(name);
        self.change(|friends| {
            let kept = friends.iter_mut().find(|kept| kept.id() == id);
            let kept = kept.filter(|kept| !name.is_empty() && kept.friend.name != name);
            kept.map(|kept| kept.friend.name = name).is_some()
        });
        self.seen(id);
    }

    /// The friend was there just now.
    pub(super) fn seen(&self, id: FriendId) {
        let now = seconds();
        let mut pages = self.pages();
        let Some(kept) = pages.friends.iter_mut().find(|kept| kept.id() == id) else {
            return;
        };
        // A clock set back is put right as well.
        if kept.seen.abs_diff(now) >= SEEN_STEP {
            kept.seen = now;
            let friends = pages.friends.clone();
            if let Err(error) = pages.write(&friends) {
                note(format_args!("the list of friends was not saved: {error}"));
            }
        }
    }

    fn change(&self, change: impl FnOnce(&mut Vec<Kept>) -> bool) -> bool {
        let mut pages = self.pages();
        let changed = change(&mut pages.friends);
        if changed {
            let friends = pages.friends.clone();
            if let Err(error) = pages.write(&friends) {
                note(format_args!("the list of friends was not saved: {error}"));
            }
            drop(pages);
            self.changed.send_replace(());
        }
        changed
    }
}

impl Pages {
    /// Writes the list whole beside the one there is, then in its place.
    fn write(&self, friends: &[Kept]) -> io::Result<()> {
        // Without the key another player may have both, and write them too.
        let of = self.of.filter(|_| self.me.is_some() && !self.unread);
        let of = of.ok_or_else(|| io::Error::other("it is not this player's to write"))?;
        keys::make_private(&self.folder)?;
        keys::write_private(&self.folder.join(FILE), &text(of, friends))
    }
}

fn read(path: &Path) -> io::Result<Option<(FriendId, Vec<Kept>)>> {
    match fs::read_to_string(path) {
        Ok(contents) => parse(&contents)
            .map(Some)
            .ok_or_else(|| io::Error::other("it is no list this version knows")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn text(of: FriendId, friends: &[Kept]) -> String {
    let mut text = format!("{HEADER}\nme={}\n", hex(&of.0));
    for Kept { friend, pair, seen } in friends {
        text.push_str(&format!(
            "friend={} {} {} {seen} {}\n",
            hex(&friend.id.0),
            hex(pair),
            friend.since,
            friend.name
        ));
    }
    text
}

/// The list `contents` hold: a line that does not read is no friend, and a
/// list of another version is none at all.
fn parse(contents: &str) -> Option<(FriendId, Vec<Kept>)> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return None;
    }
    let of = FriendId(unhex(lines.next()?.strip_prefix("me=")?)?);
    let mut friends: Vec<Kept> = Vec::new();
    for kept in lines.filter_map(friend) {
        if friends.len() < MOST_FRIENDS && friends.iter().all(|had| had.id() != kept.id()) {
            friends.push(kept);
        }
    }
    Some((of, friends))
}

fn friend(line: &str) -> Option<Kept> {
    let mut parts = line.strip_prefix("friend=")?.splitn(5, ' ');
    let id = FriendId(unhex(parts.next()?)?);
    let pair = unhex(parts.next()?)?;
    let since = parts.next()?.parse().ok()?;
    let seen = parts.next()?.parse().ok()?;
    let name = cleaned(parts.next().unwrap_or_default());
    Some(Kept {
        friend: Friend { id, name, since },
        pair,
        seen,
    })
}

/// A name on one line and no longer than one is. How it is shown is the
/// app's to say.
fn cleaned(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(MOST_NAME).collect();
    name.trim().to_owned()
}

/// Now, in seconds since 1970.
pub(super) fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> FriendId {
        FriendId(*SecretKey::from_bytes(&[n; 32]).public().as_bytes())
    }

    fn held(folder: &Path) -> Book {
        let book = Book::open(folder.to_owned());
        assert!(book.me().is_some());
        book
    }

    #[test]
    fn friends_are_kept_with_their_names_until_they_are_removed() {
        let folder = tempfile::tempdir().unwrap();
        let book = held(folder.path());
        book.add(id(1), [1; 32], "Ada").unwrap();
        book.add(id(2), [2; 32], " Sam of\nthe = sign ").unwrap();
        book.met(id(1), "Ada L.");
        let friends = book.friends();
        assert_eq!(friends[0].name, "Ada L.");
        assert_eq!(friends[1].name, "Sam ofthe = sign");
        let kept = book.get(id(2)).unwrap();
        drop(book);

        let book = held(folder.path());
        assert_eq!(book.friends(), friends);
        assert!(book.get(id(2)) == Some(kept));
        assert!(book.remove(id(2)));
        assert!(!book.remove(id(2)));
        drop(book);
        assert_eq!(held(folder.path()).friends(), friends[..1]);
    }

    #[test]
    fn a_player_without_friends_makes_no_key_and_no_file() {
        let folder = tempfile::tempdir().unwrap();
        let keys = folder.path().join("keys");
        let book = Book::open(keys.clone());
        assert!(book.is_empty());
        assert!(!book.remove(id(1)));
        assert!(!keys.exists());
    }

    #[test]
    fn there_are_no_more_friends_than_there_may_be_and_none_twice() {
        let folder = tempfile::tempdir().unwrap();
        let book = held(folder.path());
        for n in 1..=u8::try_from(MOST_FRIENDS).unwrap() {
            assert!(book.has_room());
            book.add(id(n), [n; 32], "Ada").unwrap();
        }
        assert!(!book.has_room());
        assert_eq!(book.add(id(99), [9; 32], "Eve"), Err(Unkept::Full));
        // One who is there already takes no other's place, and has the
        // secret made last.
        book.add(id(1), [100; 32], "Ada").unwrap();
        assert_eq!(book.friends().len(), MOST_FRIENDS);
        assert_eq!(book.get(id(1)).unwrap().pair, [100; 32]);
    }

    #[test]
    fn a_key_made_anew_leaves_no_friends_of_the_one_before() {
        let folder = tempfile::tempdir().unwrap();
        held(folder.path()).add(id(1), [1; 32], "Ada").unwrap();
        fs::remove_file(folder.path().join("friends-v1.txt")).unwrap();
        assert_eq!(held(folder.path()).friends(), []);
    }

    #[test]
    fn a_list_a_later_version_wrote_is_neither_used_nor_written_over() {
        let folder = tempfile::tempdir().unwrap();
        let later = "618player-friends-v2\nwhat it has\n";
        fs::write(folder.path().join(FILE), later).unwrap();
        let book = Book::open(folder.path().to_owned());
        assert!(book.me().is_none());
        assert_eq!(book.add(id(1), [1; 32], "Ada"), Err(Unkept::Failed));
        assert!(book.is_empty());
        assert_eq!(fs::read_to_string(folder.path().join(FILE)).unwrap(), later);
    }

    #[test]
    fn a_second_player_on_the_computer_has_neither_the_key_nor_the_list() {
        let folder = tempfile::tempdir().unwrap();
        let book = held(folder.path());
        book.add(id(1), [1; 32], "Ada").unwrap();
        let second = Book::open(folder.path().to_owned());
        assert!(second.me().is_none());
        assert_eq!(second.add(id(2), [2; 32], "Sam"), Err(Unkept::Failed));
        drop(book);
        assert_eq!(held(folder.path()).friends().len(), 1);
    }

    #[test]
    fn a_line_that_does_not_read_takes_no_other_friend_with_it() {
        let good = |n: u8| format!("friend={} {} 5 6 Ada\n", hex(&id(n).0), hex(&[n; 32]));
        let list = format!(
            "{HEADER}\nme={}\n{}friend=ab cd 5 6 Eve\n\n{}{}",
            hex(&id(9).0),
            good(1),
            good(2),
            good(1)
        );
        let (of, friends) = parse(&list).unwrap();
        assert_eq!(of, id(9));
        assert_eq!(friends.iter().map(Kept::id).collect::<Vec<_>>(), [id(1), id(2)]);
        assert!(parse("618player-friends-v1\n").is_none());
    }

    #[test]
    fn what_is_logged_of_a_friend_has_no_secret() {
        let folder = tempfile::tempdir().unwrap();
        let book = held(folder.path());
        book.add(id(1), [0xab; 32], "Ada").unwrap();
        assert!(!format!("{book:?} {:?}", book.friends()).contains("abab"));
    }

    #[cfg(unix)]
    #[test]
    fn only_its_user_reads_the_list() {
        use std::os::unix::fs::PermissionsExt as _;

        let folder = tempfile::tempdir().unwrap();
        held(folder.path()).add(id(1), [1; 32], "Ada").unwrap();
        let mode = fs::metadata(folder.path().join(FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
