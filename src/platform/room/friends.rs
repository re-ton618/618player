//! Trusted friends: the players this one's user and theirs both said yes to
//! trusting while they were in a room together. Trust lets a friend be known
//! again, by a key of its own and never by a name, and gives two things:
//! what the user chose for a friend who asks to be let in, and, when the
//! user wants it, seeing that this player has a room open.
//!
//! Each install has one key for it ([`super::super::keys`]), which is never
//! an endpoint's: it signs, and is told to nobody but those the user trusts
//! ([`meeting`]). With each friend it also shares a secret, made by both as
//! they trusted each other, which nobody else has ([`book`]). What is said
//! to a friend is hidden behind that secret, so that whoever is no friend,
//! or is one no more, learns nothing, not even that there was something to
//! learn.
//!
//! A host that lets its friends see its room opens a door beside it: an
//! endpoint under a key made for that room, which hands the room's invite to
//! who proves to be a friend ([`door`]). Where the door is stands in n0's
//! lookup under one name a friendship, made from the secret of the two: only
//! they can reckon the name, and a friend who was removed looks at one where
//! nothing is written any more.
//!
//! Friends look about once a minute while their app is open. A friend whose
//! room is closed costs one question to the lookup, and one not seen for
//! long is asked after less often; while the rooms are on screen the doors
//! already known are asked every few seconds ([`looking`]). Nothing runs, and nothing
//! reaches for the network, while there is no friend, or neither a room to
//! show nor anybody looking.

mod book;
mod door;
mod looking;
mod meeting;
mod out;
mod proof;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::runtime::Builder;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::{broadcast, watch};

pub(crate) use book::{Book, Friend, FriendId, MOST_FRIENDS};
pub(crate) use meeting::{Meeting, News, Proven, Said, Standing, Together, Word, RECOGNISE_TIME};
pub(crate) use out::{PutOut, MOST_MARKS};
pub(crate) use proof::{Line, Place, Role};

use super::super::keys::Held;
use super::{note, Carrying, Invite, LEAVE_PATIENCE};
use door::{Board, Shut};

/// How long the runtime has to wind down once nothing is left to do.
const SHUTDOWN_TIME: Duration = Duration::from_secs(1);
/// How often it is tried again to write down that a friend was let go of.
const WRITE_AGAIN_TIME: Duration = Duration::from_secs(60);

/// What the app asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    /// The room this player hosts and lets its friends see; none when it
    /// hosts none, or shows it to nobody.
    Show(Option<Invite>),
    /// The app is open in front of its user, who is told of friends' rooms;
    /// or it is not, and nobody is looked for.
    Look(bool),
    /// Friends' open rooms are on screen, or no more: one that is closed is
    /// to be gone from there within seconds.
    Near(bool),
    /// The friend's room that was seen turned out not to be there: it is
    /// told of once it is seen again.
    Gone(FriendId),
    /// The friend is trusted no more.
    Remove(FriendId),
    /// The user calls the friend so from now on: a name it took and the user
    /// took note of, or one of the user's own.
    Call { friend: FriendId, name: String },
}

/// What the app is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    /// Everyone who is trusted: at first, and whenever that changes. And who
    /// was let go of and could not be taken off the list on disk yet, which
    /// is tried again: they are no friends now, and would be again if the
    /// app started anew before.
    Friends {
        friends: Vec<Friend>,
        unwritten: Vec<Friend>,
    },
    /// The friend has a room open, which this is the invite to.
    Open { friend: FriendId, invite: Invite },
    /// The friend's room is closed, or can no longer be told to be open.
    Shut(FriendId),
}

/// The handle of the friends' thread, which ends when this is dropped.
pub(crate) struct Friends {
    commands: UnboundedSender<Command>,
    book: Book,
    /// A door is open, or being taken down.
    showing: Arc<Carrying>,
}

/// The list of a player whose keys are kept in `folder`.
#[cfg(test)]
pub(crate) fn test_book(folder: PathBuf) -> Book {
    Book::open(folder)
}

impl Friends {
    /// Starts the thread, which reports through `emit` until that returns
    /// false. It waits, and reaches for no network, until there is a friend
    /// and something to do.
    pub(crate) fn spawn(emit: impl FnMut(Event) -> bool + Send + 'static) -> Self {
        let folder = super::super::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("618player/keys");
        Self::spawn_at(folder, Board::of_this_build, emit)
    }

    fn spawn_at(
        folder: PathBuf,
        board: impl Fn() -> Result<Board, String> + Send + 'static,
        emit: impl FnMut(Event) -> bool + Send + 'static,
    ) -> Self {
        let (commands, receiver) = unbounded_channel();
        let book = Book::open(folder);
        let showing = Arc::new(Carrying::default());
        let (kept, shown) = (book.clone(), Arc::clone(&showing));
        if let Err(error) = std::thread::Builder::new()
            .name("friends".to_owned())
            .spawn(move || run(receiver, &kept, &board, emit, &shown))
        {
            note(format_args!("the friends' thread did not start: {error}"));
        }
        Self {
            commands,
            book,
            showing,
        }
    }

    pub(crate) fn send(&self, command: Command) {
        match command {
            // Written down here and now: the thread may be waiting for a
            // door to close, and the app be gone before it comes to it.
            Command::Remove(friend) => {
                self.book.remove(friend);
                return;
            }
            Command::Call { friend, name } => return self.book.call(friend, &name),
            Command::Show(Some(_)) => self.showing.set(true),
            Command::Show(None) | Command::Look(_) | Command::Near(_) | Command::Gone(_) => {}
        }
        // The thread only goes away with the app.
        let _ = self.commands.send(command);
    }

    /// Who is trusted, for the link of a room: its [`Meeting`]s need it.
    pub(crate) fn book(&self) -> Book {
        self.book.clone()
    }

    /// Waits, a moment at most, until friends no longer read of a room this
    /// player showed: for when the app is about to go, having taken it back
    /// ([`Command::Show`]).
    pub(crate) fn wait_until_hidden(&self) {
        self.showing.wait_until_none(LEAVE_PATIENCE);
    }
}

/// What there is to do, as the app last said.
#[derive(Default)]
struct Wanted {
    room: Option<Invite>,
    looks: bool,
    near: bool,
    /// Whose rooms were not there, for who looks for them.
    gone: Vec<FriendId>,
}

impl Wanted {
    fn take(&mut self, command: Command) {
        match command {
            Command::Show(room) => self.room = room,
            Command::Look(looks) => self.looks = looks,
            Command::Near(near) => self.near = near,
            // The list's own, which the thread hears of from it.
            Command::Remove(_) | Command::Call { .. } => {}
            Command::Gone(friend) => self.gone.push(friend),
        }
    }

    /// The room to show and whether to look, for one who has friends.
    fn for_friends(&self, book: &Book) -> (Option<Invite>, bool) {
        if book.is_empty() {
            return (None, false);
        }
        (self.room.clone(), self.looks)
    }
}

impl Event {
    fn friends(book: &Book) -> Self {
        Self::Friends {
            friends: book.friends(),
            unwritten: book.unwritten(),
        }
    }
}

/// Tries every so often to write down who was let go of, while somebody is
/// not.
async fn write_again(book: &Book) {
    if book.unwritten().is_empty() {
        return std::future::pending().await;
    }
    tokio::time::sleep(WRITE_AGAIN_TIME).await;
    book.write_again();
}

/// The friends' thread: waits until there is something to do, does it on a
/// runtime that lasts as long, and waits again.
fn run(
    mut commands: UnboundedReceiver<Command>,
    book: &Book,
    board: &impl Fn() -> Result<Board, String>,
    mut emit: impl FnMut(Event) -> bool,
    showing: &Carrying,
) {
    // It only waits, and has no socket.
    let waiting = match Builder::new_current_thread().enable_time().build() {
        Ok(waiting) => waiting,
        Err(error) => {
            showing.set(false);
            return note(format_args!("friends are not looked for: {error}"));
        }
    };
    let mut wanted = Wanted::default();
    let mut changes = book.changes();
    if !emit(Event::friends(book)) {
        return;
    }
    loop {
        let (room, looks) = wanted.for_friends(book);
        if room.is_none() && !looks {
            showing.set(false);
            let goes_on = waiting.block_on(async {
                tokio::select! {
                    command = commands.recv() => match command {
                        Some(command) => {
                            wanted.take(command);
                            true
                        }
                        None => false,
                    },
                    _ = changes.changed() => emit(Event::friends(book)),
                    () = write_again(book) => true,
                }
            });
            if !goes_on {
                return;
            }
            continue;
        }
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("friends-link")
            .enable_all()
            .build();
        let goes_on = match runtime {
            Ok(runtime) => {
                let goes_on = runtime.block_on(async {
                    match board() {
                        Ok(board) => {
                            let hears = (&mut commands, &mut changes);
                            work(hears, &mut wanted, book, &board, &mut emit, showing).await
                        }
                        Err(error) => {
                            note(format_args!("friends are not looked for: {error}"));
                            wanted = Wanted::default();
                            true
                        }
                    }
                });
                runtime.shutdown_timeout(SHUTDOWN_TIME);
                goes_on
            }
            Err(error) => {
                note(format_args!("friends are not looked for: {error}"));
                wanted = Wanted::default();
                true
            }
        };
        if !goes_on {
            showing.set(false);
            return;
        }
    }
}

/// Shows the room and looks for friends' as is wanted, until neither is:
/// whether anybody still listens.
async fn work(
    (commands, changes): (&mut UnboundedReceiver<Command>, &mut watch::Receiver<()>),
    wanted: &mut Wanted,
    book: &Book,
    board: &Board,
    emit: &mut impl FnMut(Event) -> bool,
    showing: &Carrying,
) -> bool {
    let (tell, mut told) = unbounded_channel();
    // The door that is open, to which room, and whom it was made for.
    let mut open: Option<(Invite, Vec<FriendId>, door::Open)> = None;
    let mut looker: Option<tokio::task::JoinHandle<()>> = None;
    let (unseen, _) = broadcast::channel(MOST_FRIENDS);
    let (near, _) = watch::channel(wanted.near);
    let goes_on = loop {
        let (room, looks) = wanted.for_friends(book);
        let friends: Vec<FriendId> = book.friends().iter().map(|friend| friend.id).collect();
        // One who was let go of knows the door there is: the others get
        // another. Who came since is told of the one there is.
        let same = open.as_ref().is_some_and(|(_, those, _)| {
            those.iter().all(|friend| friends.contains(friend))
        });
        if open.as_ref().map(|(invite, ..)| invite) != room.as_ref() || !(same || open.is_none()) {
            let mut left = door::Left::default();
            if let Some((invite, _, door)) = open.take() {
                let stays = room.as_ref() == Some(&invite);
                left = door.shut(if stays { Shut::Moved } else { Shut::ForGood }).await;
            }
            showing.set(room.is_some());
            open = room.map(|invite| {
                let door = door::Open::start(invite.clone(), book.clone(), board.clone(), left);
                (invite, friends, door)
            });
        } else if let Some((_, those, _)) = &mut open {
            *those = friends;
        }
        near.send_replace(wanted.near);
        match (looker.take(), looks) {
            (None, true) => {
                let (tell, unseen) = (tell.clone(), unseen.subscribe());
                let looking =
                    looking::look(book.clone(), board.clone(), tell, unseen, near.subscribe());
                looker = Some(tokio::spawn(looking));
            }
            (Some(looking), false) => {
                looking.abort();
                // Until it is over it may tell something, and what it told
                // last is told no more once it is not kept up.
                let _ = looking.await;
                while told.try_recv().is_ok() {}
            }
            (looking, _) => looker = looking,
        }
        for friend in wanted.gone.drain(..) {
            // Nobody looks: nobody is told of it either.
            let _ = unseen.send(friend);
        }
        if open.is_none() && looker.is_none() {
            break true;
        }
        let goes_on = tokio::select! {
            command = commands.recv() => match command {
                Some(command) => {
                    wanted.take(command);
                    true
                }
                None => false,
            },
            Some(event) = told.recv() => emit(event),
            _ = changes.changed() => emit(Event::friends(book)),
            () = write_again(book) => true,
        };
        if !goes_on {
            break false;
        }
    };
    if let Some(looking) = looker {
        looking.abort();
    }
    if let Some((_, _, door)) = open {
        door.shut(Shut::ForGood).await;
    }
    goes_on
}

/// This install's own key, as a proof is made with it.
type Me = Arc<Held>;

/// A friend that is told from others by `n`.
#[cfg(test)]
pub(crate) fn test_friend(n: u8, name: &str) -> Friend {
    Friend {
        id: FriendId([n; 32]),
        name: name.to_owned(),
        claims: None,
        since: 0,
    }
}
