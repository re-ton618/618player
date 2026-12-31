//! What plays, in VRChat: its chatbox over the user's head, and the
//! parameters of the user's avatar ([`avatar`]). Off, there is nothing of
//! it: no thread, no socket, no file read. On, one thread does it all, so
//! that the app never waits; VRChat is told in datagrams ([`osc`]), and
//! need not be running.
//!
//! What to do and when is [`Chatbox`]'s; [`Worker`] does it, asleep in
//! between. The app tells only what changes: how far the song is, the
//! thread reckons by itself.

mod avatar;
mod chatbox;
mod osc;
mod worlds;

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use self::avatar::{Avatar, Heard};
use self::chatbox::{Chatbox, Step};
use self::osc::Arg;
use self::worlds::{World, Worlds};
use super::media::{NowPlaying, Remote};
use crate::status::vrchat::{self as status, Preferences, Repeat};

/// What of the player VRChat is told beside the song: gathered while
/// [`Preferences::shown`] alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Player {
    /// In percent.
    pub(crate) volume: u8,
    pub(crate) shuffled: bool,
    pub(crate) repeat: Repeat,
}

/// What VRChat tells the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Told {
    /// Something listens where VRChat does (`Some(true)`), or nothing does;
    /// none when there is no knowing, as of another device.
    Reached(Option<bool>),
    /// The avatar, or a change of worlds, asks for this.
    Remote(Remote),
    /// In percent.
    Volume(u8),
    Shuffle(bool),
    Repeat(Repeat),
}

type Listener = Arc<dyn Fn(Told) + Send + Sync>;

static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);
static LINK: Mutex<Option<Link>> = Mutex::new(None);
/// [`LINK`] has a thread, or a song waiting for one: else what plays is
/// none of its business.
static HOLDS: AtomicBool = AtomicBool::new(false);

/// Has `listener` told what VRChat tells, on a thread of its own.
pub(crate) fn listen(listener: impl Fn(Told) + Send + Sync + 'static) {
    *lock(&LISTENER) = Some(Arc::new(listener));
}

/// Shows `now` as playing (or paused) in VRChat, or nothing.
pub(crate) fn show(now: Option<&NowPlaying>) {
    if now.is_none_or(|now| now.credits.is_none()) && !HOLDS.load(Ordering::Relaxed) {
        return;
    }
    with(|link| link.show(now, status::saved));
}

/// What of the player VRChat is told beside the song: told only while the
/// user has VRChat on, and before [`choose`] or [`show`].
pub(crate) fn tell(player: Player) {
    with(|link| link.tell(player, status::saved));
}

/// Shows by `preferences` from now on, or nothing at all, and keeps them.
pub(crate) fn choose(preferences: Preferences) {
    status::save(&preferences);
    with(|link| link.choose(preferences));
}

fn with(f: impl FnOnce(&mut Link)) {
    let mut link = lock(&LINK);
    let link = link.get_or_insert_with(|| Link::new(Arc::new(pass_on)));
    f(link);
    HOLDS.store(link.worker.is_some() || link.last.is_some(), Ordering::Relaxed);
}

/// Tells the app, with nothing locked meanwhile.
fn pass_on(told: Told) {
    let listener = lock(&LISTENER).clone();
    if let Some(listener) = listener {
        listener(told);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The app's end of the thread.
struct Link {
    /// The user's choice is known: it was made, or read.
    known: bool,
    /// What plays, and since when it is where it is, while there is no
    /// thread to know it.
    last: Option<(NowPlaying, Instant)>,
    player: Player,
    worker: Option<Running>,
    /// The thread before, which may not have ended yet.
    ended: Option<Thread>,
    told: Listener,
}

struct Running {
    orders: Sender<Order>,
    line: Arc<Mutex<Line>>,
    thread: Thread,
}

/// It ends with when it last told the chatbox anything, which the next one
/// waits after too.
type Thread = JoinHandle<Option<Instant>>;

impl Link {
    fn new(told: Listener) -> Self {
        Self {
            known: false,
            last: None,
            player: Player {
                volume: 100,
                shuffled: false,
                repeat: Repeat::Off,
            },
            worker: None,
            ended: None,
            told,
        }
    }

    fn show(&mut self, now: Option<&NowPlaying>, saved: impl FnOnce() -> Preferences) {
        let at = Instant::now();
        if let Some(worker) = &self.worker {
            // Here and not on the thread, which the app may not live to see
            // awake: it stops what plays as it closes.
            lock(&worker.line).hush(now.is_none());
            let now = now.map(|now| (now.clone(), at));
            worker.orders.send(Order::Show(now)).ok();
            return;
        }
        self.last = now
            .filter(|now| now.credits.is_some())
            .map(|now| (now.clone(), at));
        if self.last.is_some() && !self.known {
            self.choose(saved());
        }
    }

    fn tell(&mut self, player: Player, saved: impl FnOnce() -> Preferences) {
        self.player = player;
        if let Some(worker) = &self.worker {
            worker.orders.send(Order::Tell(player)).ok();
        } else if !self.known {
            // The avatar controls the player before any song is loaded.
            self.choose(saved());
        }
    }

    fn choose(&mut self, preferences: Preferences) {
        self.known = true;
        if preferences.shown {
            match &self.worker {
                Some(worker) => {
                    worker.orders.send(Order::Choose(preferences)).ok();
                }
                None => match self.start(preferences) {
                    Ok(worker) => self.worker = Some(worker),
                    Err(error) => eprintln!("VRChat status unavailable: {error}"),
                },
            }
        } else {
            self.last = None;
            if let Some(worker) = self.worker.take() {
                lock(&worker.line).hush(true);
                worker.orders.send(Order::End).ok();
                self.ended = Some(worker.thread);
            }
        }
    }

    fn start(&mut self, preferences: Preferences) -> io::Result<Running> {
        let line = Arc::new(Mutex::new(Line::to(preferences.address)?));
        let (orders, heard) = mpsc::channel();
        let mut chatbox = Chatbox::new(preferences, self.player);
        if let Some((now, at)) = self.last.take() {
            chatbox.show(now, at);
        }
        let mut worker = Worker {
            chatbox,
            line: Arc::clone(&line),
            orders: orders.clone(),
            told: Arc::clone(&self.told),
            avatar: None,
            avatar_failed: false,
            worlds: None,
        };
        let ended = self.ended.take();
        let thread = thread::Builder::new()
            .name("vrchat-status".into())
            .spawn(move || {
                // What the one before still says comes first.
                let sent = ended.and_then(|thread| thread.join().ok());
                worker.chatbox.sent = sent.flatten();
                worker.run(&heard)
            })?;
        Ok(Running {
            orders,
            line,
            thread,
        })
    }
}

/// What the thread is told.
enum Order {
    /// What plays, and when it was where it says it is.
    Show(Option<(NowPlaying, Instant)>),
    Tell(Player),
    Choose(Preferences),
    Heard(Heard),
    World(World),
    End,
}

/// The way to VRChat's chatbox: the thread's, and the app's to clear it.
struct Line {
    socket: UdpSocket,
    /// Where to; none when the socket is connected, so that it hears when
    /// nothing listens there.
    to: Option<SocketAddr>,
    /// The chatbox shows a text.
    showing: bool,
    /// Nothing is to be said until something plays again.
    hushed: bool,
}

impl Line {
    fn to(address: SocketAddr) -> io::Result<Self> {
        let local = is_local(address);
        let from = if local {
            Ipv4Addr::LOCALHOST
        } else {
            Ipv4Addr::UNSPECIFIED
        };
        let socket = UdpSocket::bind((IpAddr::from(from), 0))?;
        socket.set_nonblocking(true)?;
        if local {
            socket.connect(address)?;
        }
        Ok(Self {
            socket,
            to: (!local).then_some(address),
            showing: false,
            hushed: false,
        })
    }

    /// Leaves nothing behind where it led, and leads to `address`.
    fn lead_to(&mut self, address: SocketAddr) -> io::Result<()> {
        self.clear();
        *self = Self {
            hushed: self.hushed,
            ..Self::to(address)?
        };
        Ok(())
    }

    /// Whether what was sent last came back.
    fn refused(&self) -> bool {
        self.socket.recv(&mut [0; 16]).is_err_and(|error| {
            matches!(
                error.kind(),
                io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset
            )
        })
    }

    /// Has the chatbox show `text`, at once (not in VRChat's keyboard) and
    /// without its sound.
    fn input(&self, text: &str) {
        self.send(
            "/chatbox/input",
            &[Arg::Text(text), Arg::Bool(true), Arg::Bool(false)],
        );
    }

    /// What does not get away is lost, as any datagram may be: it is told
    /// again before long.
    fn send(&self, address: &str, args: &[Arg<'_>]) {
        // Else what came back before is what sending fails with now.
        if self.to.is_none() {
            self.refused();
        }
        let message = osc::message(address, args);
        match self.to {
            Some(address) => self.socket.send_to(&message, address),
            None => self.socket.send(&message),
        }
        .ok();
    }

    fn say(&mut self, text: &str) {
        if !self.hushed {
            self.showing = true;
            self.input(text);
        }
    }

    /// Sends what shows nothing, for whether it comes back: that nobody is
    /// typing.
    fn probe(&self) {
        self.send("/chatbox/typing", &[Arg::Bool(false)]);
    }

    fn clear(&mut self) {
        if std::mem::take(&mut self.showing) {
            self.input("");
        }
    }

    /// Clears it once more, unless it shows something by now.
    fn clear_again(&self) {
        if !self.showing {
            self.input("");
        }
    }

    /// Clears the chatbox at once and keeps it so, or lets it speak again.
    fn hush(&mut self, hushed: bool) {
        self.hushed = hushed;
        if hushed {
            self.clear();
        }
    }
}

/// VRChat runs on this computer, which knows whether it listens.
fn is_local(address: SocketAddr) -> bool {
    address.ip().is_loopback()
}

struct Worker {
    chatbox: Chatbox,
    line: Arc<Mutex<Line>>,
    /// Its own, for what the avatar and the worlds tell.
    orders: Sender<Order>,
    told: Listener,
    avatar: Option<Avatar>,
    /// It could not be started, which was said.
    avatar_failed: bool,
    /// With whether they know the clubs.
    worlds: Option<(bool, Worlds)>,
}

impl Worker {
    /// Until it is to end: when it last told the chatbox anything.
    fn run(mut self, heard: &Receiver<Order>) -> Option<Instant> {
        self.attend();
        loop {
            let order = match self.chatbox.next(Instant::now()) {
                Step::Say(text) => {
                    lock(&self.line).say(&text);
                    continue;
                }
                Step::Clear => {
                    lock(&self.line).clear();
                    continue;
                }
                Step::ClearAgain => {
                    lock(&self.line).clear_again();
                    continue;
                }
                Step::Probe => {
                    lock(&self.line).probe();
                    continue;
                }
                Step::Report(reached) => {
                    (self.told)(Told::Reached(reached));
                    continue;
                }
                Step::Attend => {
                    self.attend();
                    continue;
                }
                Step::Listen => {
                    let there = !lock(&self.line).refused();
                    self.reached(there);
                    continue;
                }
                Step::Tell(state) => {
                    if let Some(avatar) = &mut self.avatar {
                        avatar.tell(state);
                    }
                    continue;
                }
                Step::Sleep(None) => heard.recv().ok(),
                Step::Sleep(Some(rest)) => heard.recv_timeout(rest).ok(),
            };
            match order {
                None => {}
                Some(Order::Show(Some((now, at)))) => self.chatbox.show(now, at),
                Some(Order::Show(None)) => self.chatbox.stop(Instant::now()),
                Some(Order::Tell(player)) => self.chatbox.tell(player),
                Some(Order::Choose(preferences)) => self.choose(preferences),
                Some(Order::Heard(heard)) => self.heard(heard),
                Some(Order::World(world)) => {
                    // One told just before they were given up may come after.
                    if self.worlds.is_some()
                        && let Some(remote) = self.chatbox.world(world)
                    {
                        (self.told)(Told::Remote(remote));
                    }
                }
                Some(Order::End) => break,
            }
        }
        // The avatar is not left showing that it plays.
        let now = Instant::now();
        self.chatbox.stop(now);
        if let Some(avatar) = &mut self.avatar {
            avatar.tell(self.chatbox.state(now));
        }
        if self.chatbox.reported.is_some() {
            (self.told)(Told::Reached(None));
        }
        self.chatbox.sent
    }

    fn choose(&mut self, preferences: Preferences) {
        let address = preferences.address;
        if self.chatbox.choose(preferences) {
            if let Err(error) = lock(&self.line).lead_to(address) {
                eprintln!("VRChat status: {error}");
            }
            self.avatar = None;
            self.worlds = None;
        }
        self.attend();
    }

    /// Has the avatar and the worlds heard, or not, as was chosen.
    fn attend(&mut self) {
        let preferences = &self.chatbox.preferences;
        if !preferences.avatar {
            self.avatar = None;
        } else if self.avatar.is_none() {
            let orders = self.orders.clone();
            let heard = move |heard| {
                orders.send(Order::Heard(heard)).ok();
            };
            match Avatar::start(preferences.address, heard) {
                Ok(avatar) => {
                    self.avatar = Some(avatar);
                    self.avatar_failed = false;
                }
                Err(error) => {
                    if !std::mem::replace(&mut self.avatar_failed, true) {
                        eprintln!("VRChat avatar unavailable: {error}");
                    }
                }
            }
        }
        // This computer's log says nothing of a VRChat elsewhere.
        let clubs = (is_local(preferences.address)
            && (preferences.quiet_in_clubs || preferences.between_worlds))
            .then_some(preferences.quiet_in_clubs);
        if self.worlds.as_ref().map(|(clubs, _)| *clubs) != clubs {
            self.worlds = clubs.map(|clubs| {
                let orders = self.orders.clone();
                let seen = move |world| {
                    orders.send(Order::World(world)).ok();
                };
                (clubs, Worlds::watch(clubs, seen))
            });
        }
        self.chatbox.has_avatar(self.avatar.is_some(), Instant::now());
    }

    /// VRChat is there, or is not.
    fn reached(&mut self, there: bool) {
        let before = self.chatbox.reached;
        if let Some(remote) = self.chatbox.answered(there, Instant::now()) {
            (self.told)(Told::Remote(remote));
        }
        // It was started since, and its avatar knows nothing.
        if there
            && before == Some(false)
            && let Some(avatar) = &mut self.avatar
        {
            avatar.forget();
        }
    }

    fn heard(&mut self, heard: Heard) {
        // Whoever tells is there.
        if self.chatbox.reached == Some(false) {
            self.reached(true);
        }
        self.chatbox.settle(Instant::now());
        let told = match heard {
            Heard::Play(true) => Told::Remote(Remote::Play),
            Heard::Play(false) => Told::Remote(Remote::Pause),
            Heard::Next => Told::Remote(Remote::Next),
            Heard::Previous => Told::Remote(Remote::Previous),
            Heard::Shuffle(on) => Told::Shuffle(on),
            Heard::Repeat(repeat) => Told::Repeat(repeat),
            Heard::Volume(share) => Told::Volume((share * 100.0).round() as u8),
            Heard::Seek(share) => {
                let Some(duration) = self.chatbox.duration_ms() else {
                    return;
                };
                let to = f64::from(share) * duration as f64;
                Told::Remote(Remote::Seek(to as u64))
            }
            Heard::Changed => {
                self.chatbox.untold = true;
                return;
            }
        };
        (self.told)(told);
    }
}

#[cfg(test)]
mod tests {
    use super::chatbox::tests::{SECOND, showing, song};
    use super::*;
    use crate::status::vrchat::Part;

    /// The text of the next `/chatbox/input` that reaches `vrchat`.
    fn hears(vrchat: &UdpSocket) -> String {
        let mut datagram = [0; 1024];
        let length = vrchat.recv(&mut datagram).unwrap();
        match osc::read(&datagram[..length]) {
            Some(("/chatbox/input", Some(Arg::Text(text)))) => text.to_owned(),
            other => panic!("not a text: {other:?}"),
        }
    }

    #[test]
    fn turned_off_and_on_again_it_still_tells_vrchat_no_faster() {
        let vrchat = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        vrchat.set_read_timeout(Some(10 * SECOND)).unwrap();
        let on = Preferences {
            address: vrchat.local_addr().unwrap(),
            ..showing(&[Part::Title])
        };
        let off = Preferences {
            shown: false,
            ..on.clone()
        };
        let mut link = Link::new(Arc::new(|_| {}));
        link.show(Some(&song("One", true)), || on.clone());
        assert_eq!(hears(&vrchat), "One");
        link.choose(off.clone());
        assert_eq!(hears(&vrchat), "");
        let cleared = Instant::now();
        link.choose(on);
        link.show(Some(&song("One", true)), || unreachable!("it was chosen"));
        assert_eq!(hears(&vrchat), "One");
        // The clearing is counted from when it was sent, just before.
        assert!(cleared.elapsed() > SECOND);
        link.choose(off);
    }

    #[test]
    fn the_player_told_of_with_no_song_starts_it_by_what_was_saved() {
        let player = Player {
            volume: 40,
            shuffled: false,
            repeat: Repeat::Off,
        };
        let mut off = Link::new(Arc::new(|_| {}));
        off.tell(player, Preferences::default);
        assert!(off.worker.is_none());
        off.tell(player, || unreachable!("it is read once"));
        let mut on = Link::new(Arc::new(|_| {}));
        on.tell(player, || showing(&[Part::Title]));
        assert!(on.worker.is_some());
        on.choose(Preferences::default());
    }

    #[test]
    fn a_port_nothing_listens_at_is_told_as_vrchat_not_being_there() {
        let gone = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = gone.local_addr().unwrap();
        drop(gone);
        let (tells, told) = mpsc::channel();
        let mut link = Link::new(Arc::new(move |tell| {
            tells.send(tell).ok();
        }));
        let on = Preferences {
            address,
            ..showing(&[Part::Title])
        };
        link.show(Some(&song("One", true)), || on);
        assert_eq!(
            told.recv_timeout(10 * SECOND),
            Ok(Told::Reached(Some(false)))
        );
        link.choose(Preferences::default());
        assert_eq!(told.recv_timeout(10 * SECOND), Ok(Told::Reached(None)));
    }

    #[test]
    fn vrchat_shows_what_plays_and_nothing_once_it_is_off() {
        let vrchat = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        vrchat.set_read_timeout(Some(10 * SECOND)).unwrap();
        let on = Preferences {
            address: vrchat.local_addr().unwrap(),
            ..showing(&[Part::Title])
        };
        let (tells, told) = mpsc::channel();
        let mut link = Link::new(Arc::new(move |tell| {
            tells.send(tell).ok();
        }));
        link.show(Some(&song("One", true)), || on.clone());
        assert_eq!(hears(&vrchat), "One");
        assert_eq!(
            told.recv_timeout(10 * SECOND),
            Ok(Told::Reached(Some(true)))
        );
        link.choose(Preferences { shown: false, ..on });
        assert_eq!(hears(&vrchat), "");
        assert_eq!(told.recv_timeout(10 * SECOND), Ok(Told::Reached(None)));
        link.ended.take().unwrap().join().unwrap();
        // It ends once cleared, and says nothing more.
        vrchat.set_nonblocking(true).unwrap();
        assert!(vrchat.recv(&mut [0; 16]).is_err());
        link.show(Some(&song("Two", true)), || unreachable!("it was chosen"));
        assert!(link.worker.is_none());
    }
}
