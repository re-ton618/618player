//! What carries a sync between devices: iroh, with everything that would
//! leave the network turned off (no relay, no lookup, no port of the
//! router's), so that a device is reached only at an address that was found
//! on this network ([`super::find`]) or typed. Either end of a connection
//! proves the key it is known by, and only the two read what is sent.
//!
//! Once two are connected, iroh looks for further ways between them by
//! itself, and has no switch for it: each end tells the other every address
//! it has, those of a VPN or of a computer's own inner networks among them,
//! and tries the ones it is told. Of the ways there are, one on this device's
//! own networks is always the one that is used ([`Nearest`]). Where there is
//! none any more, two that are paired go on over any private address, as over
//! a VPN both are on: each proved its key, and nobody else reads any of it. A
//! line that is left with a public one, or with one off this device's
//! networks before the two are paired, is closed ([`strays`]), so nothing is
//! sent there for longer than a moment. What remains is that the other device learns those addresses,
//! and that a few empty packets go to whatever address it names: this holds
//! for a device that is paired, and for one that is let in while a code is
//! shown.
//!
//! One loop ([`Syncing`]) decides everything; tasks do what waits, and tell
//! it what came of it ([`Met`]). It keeps one line ([`Line`]) to each
//! device it wants one to: those it is paired with, and while it shows a
//! code or its user picked a device, those that may be the other half.
//! Everyone else is closed on, which tells a device that thinks itself
//! paired that it is not.
//!
//! Both devices dial, as one of them may let nobody in: a firewall that
//! drops what comes unasked lets the answer to its own computer's dialing
//! through. Of two lines that come of it, both ends keep the same one
//! ([`replaces`]).
//!
//! Whoever connects is another device: until it is known to be paired it
//! gets a few small frames through and nothing else ([`transport`]), and
//! after that no more than is read.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use iroh::endpoint::transports::{FourTuple, PathSelection, PathSelectionContext, PathSelector};
use iroh::endpoint::{
    presets, ApplicationClose, Connection, ConnectionError, Incoming, IncomingAddr,
    NetReportConfig, PortmapperConfig, QuicTransportConfig, RecvStream, VarInt,
};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, TransportAddr};
use tokio::sync::mpsc::{channel, unbounded_channel, Receiver, Sender, UnboundedReceiver, UnboundedSender};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::AbortHandle;
use tokio::time::{interval, timeout, MissedTickBehavior};

use super::files::{self, Brought, Offer, Shelf, Taken, Talk, Trouble, Word, FLOODED};
use super::find::{is_near, own_addresses, Found, Networks, Reach, Search, Seen};
use super::pair::{self, Between, Moment, Shown};
use super::paired::Paired;
use super::place::Spot;
use super::wire::{Frame, Head, HEAD, MOST_FIRST, MOST_FRAME};
use super::{
    note, Abilities, Address, CodeOver, Command, Device, DeviceId, Event, Failure, Letter, Outgoing,
    Setting, Step, Unpaired, Way, MOST_LETTER, MOST_NAME, MOST_UNREAD, MOST_UNSENT,
};
use crate::names;
use crate::platform::keys::{self, Purpose, Unheld};
use crate::platform::pake::{Confirmations, Exchange};
use crate::platform::room::Pace;

/// What the two ends of a line agree to speak.
pub(super) const ALPN: &[u8] = b"618player/sync/1";

/// Why a line was closed, as its other end reads it: [`CLOSED`] says that the
/// whole link was, with its app or its tab. That the device is not
/// paired with the one that closes is what makes the other forget it too.
const CLOSED: u32 = 1;
const STRANGER: u32 = 2;
/// The two have another line.
const DOUBLE: u32 = 3;
/// What came in is nothing a device of this app's sends.
const UNFIT: u32 = 4;
const FULL: u32 = 5;
/// The line had only a way left that nothing goes ([`strays`]). Six is
/// [`FLOODED`].
const ASTRAY: u32 = 7;
const _: () = assert!(ASTRAY != FLOODED);

/// The bytes that are taken of a device and not read yet, on all its
/// streams: before it is known to be paired, and after. And on one stream.
const FIRST_WINDOW: u32 = 64 * 1024;
const WINDOW: u32 = 16 * 1024 * 1024;
const STREAM_WINDOW: u32 = 8 * 1024 * 1024;
/// The files that go each way at once: the next one is asked about while
/// one is still on its way. And those a device may have on offer: more than
/// that, as the end of one may be behind the start of the next.
const AT_ONCE: usize = 2;
const MOST_OFFERED: usize = 8;
/// The streams a paired device may have open: its files' and a letter's.
const MOST_STREAMS: u32 = 4;
/// How often a file that changed, or arrived as another, is sent anew.
const TRIES: u32 = 3;
/// The frames that wait to be sent on a line, and those of a file that wait
/// to be taken up.
const MOST_UNSAID: usize = 1024;
const MOST_WAITING: usize = 16;
/// The frames taken of a device at once, and how many a second from then
/// on; and so its letters.
const FRAMES: u32 = 256;
const FRAMES_A_SECOND: u32 = 256;
const LETTERS: u32 = 16;
/// The devices that are listed without being paired, and those of them
/// there is a line to at once, at most; and who may be connecting.
const MOST_SEEN: usize = 64;
const MOST_STRANGERS: usize = 8;
const MOST_CONNECTING: usize = 16;

/// How long a line may be silent before it is taken for broken; and how
/// often each end says it is there.
const SILENCE: Duration = Duration::from_secs(12);
const ALIVE: Duration = Duration::from_secs(3);
/// How long a device has to answer when it is dialed, or to start speaking
/// once it is connected.
const DIAL_TIME: Duration = Duration::from_secs(6);
const GREET_TIME: Duration = Duration::from_secs(10);
/// How long the one of two devices that dials second waits for the other's
/// line; and how long it is until a device that did not answer is dialed
/// again, twice as long each time up to the last.
const SECOND_DIAL: Duration = Duration::from_millis(1200);
const FIRST_AGAIN: Duration = Duration::from_millis(500);
const LAST_AGAIN: Duration = Duration::from_secs(4);
/// How long a device that is to be paired with has to be reached, and then
/// to answer.
const PAIR_REACH: Duration = Duration::from_secs(25);
const PAIR_ANSWER: Duration = Duration::from_secs(15);
/// How long a device that went in the middle of a sync is looked for,
/// without anyone asking for it.
const LOOKS_FOR: Duration = Duration::from_secs(10 * 60);
/// How often what is due is looked at; and how long it is until a search
/// that did not start is tried again.
const TICK: Duration = Duration::from_millis(250);
const SEARCH_AGAIN: Duration = Duration::from_secs(5);
/// How often the app is told how far a file is.
const TELL_TIME: Duration = Duration::from_millis(200);
/// How long lines have to be closed, and the runtime to wind down.
const CLOSE_TIME: Duration = Duration::from_secs(2);

/// What the tasks tell the loop.
pub(super) enum Met {
    Seen(Seen),
    /// A connection to a device is there.
    Reached {
        connection: Connection,
        dialed: bool,
    },
    Unreached(DeviceId),
    Said {
        line: u64,
        frame: Frame,
    },
    Stream {
        line: u64,
        file: u32,
        from: u64,
        stream: RecvStream,
    },
    Letter {
        line: u64,
        letter: Letter,
    },
    /// A line is over, and why its other end closed it when that did.
    Ended {
        line: u64,
        why: Option<u32>,
    },
    Moved {
        device: DeviceId,
        way: Way,
        file: u32,
        round: u64,
        bytes: u64,
    },
    /// What came of sending a file.
    Gave {
        device: DeviceId,
        line: u64,
        number: u32,
        round: u64,
        queued: Queued,
        gave: Result<bool, Trouble>,
    },
    /// What came of taking one.
    Took {
        device: DeviceId,
        line: u64,
        file: u32,
        round: u64,
        took: Result<Taken, Trouble>,
    },
}

/// A file that waits to be sent, and how often it went wrong.
pub(super) struct Queued {
    out: Outgoing,
    failed: u32,
}

/// What a device's endpoint takes of any other from the first packet on:
/// the one stream both speak on, a few frames of it, and nothing else. A
/// paired device is let do more once it is known to be one.
fn transport() -> QuicTransportConfig {
    let silence = SILENCE.try_into().expect("a few seconds are a timeout");
    QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(VarInt::from_u32(1))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .stream_receive_window(VarInt::from_u32(STREAM_WINDOW))
        .receive_window(VarInt::from_u32(FIRST_WINDOW))
        .datagram_receive_buffer_size(None)
        .max_idle_timeout(Some(silence))
        .default_path_max_idle_timeout(SILENCE)
        .default_path_keep_alive_interval(ALIVE)
        .keep_alive_interval(ALIVE)
        .build()
}

/// The app's link is open: [`super::leave`] waits for it to be closed.
#[cfg(target_os = "android")]
pub(super) static RUNS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The link's thread: waits to be opened, carries the sync until it is
/// closed, and waits again.
pub(super) fn run(
    mut commands: UnboundedReceiver<Command>,
    mut emit: impl FnMut(Event) -> bool,
    setting: &Setting,
) {
    while let Some(command) = commands.blocking_recv() {
        let Command::Open { name, into } = command else {
            // Asked of a link that is closed.
            continue;
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("sync-link")
            .enable_all()
            .build();
        #[cfg(target_os = "android")]
        RUNS.store(true, Ordering::Release);
        let why = match runtime {
            Ok(runtime) => {
                let why = runtime.block_on(async {
                    let (met, meets) = channel(MOST_WAITING);
                    let emit: &mut dyn FnMut(Event) -> bool = &mut emit;
                    match Syncing::open(name, into, setting, met, emit).await {
                        Ok(syncing) => {
                            syncing.run(&mut commands, meets).await;
                            None
                        }
                        Err(why) => Some(why),
                    }
                });
                #[cfg(target_os = "android")]
                RUNS.store(false, Ordering::Release);
                runtime.shutdown_timeout(CLOSE_TIME);
                why
            }
            Err(error) => Some(format!("The sync could not start: {error}")),
        };
        if let Some(why) = &why {
            note(why);
        }
        if !emit(Event::Closed(why)) {
            return;
        }
    }
}

/// Whether a line that was just made takes the place of the one there is to
/// the same device: `dialed` says of either whether this device, `me`, made
/// it. Both ends come to the same answer. Two of one device's making are
/// one after the other, and it makes another only when the one before is
/// gone; of one of each, that of the device with the lower key stays.
pub(super) fn replaces(me: DeviceId, other: DeviceId, there: bool, dialed: bool) -> bool {
    there == dialed || dialed == (me < other)
}

/// How much sooner another way as near answers before it is changed to.
const SOONER: Duration = Duration::from_millis(5);

/// Has iroh use the nearest way there is to a device, whatever else it
/// found: by itself it takes the quickest, and a VPN between two that lie
/// side by side may be that for a moment.
#[derive(Debug)]
struct Nearest;

impl PathSelector for Nearest {
    fn select(&self, there: &PathSelectionContext<'_>) -> PathSelection {
        let networks = Networks::now();
        let reach = |way: &FourTuple| match (way, &networks) {
            (FourTuple::Ip { remote, .. }, Some(networks)) => Reach::of(remote.ip(), networks),
            // Where the system does not tell its networks, all are alike.
            (FourTuple::Ip { .. }, None) => Reach::Near,
            _ => Reach::Public,
        };
        let ways = there.paths().filter_map(|way| {
            let key = (reach(way.network_path()), way.stats()?.rtt);
            Some((way, key))
        });
        let ways: Vec<_> = ways.collect();
        let mut chosen = PathSelection::none();
        let Some((best, (nearest, quickest))) = ways.iter().min_by_key(|(_, key)| *key) else {
            return chosen;
        };
        let used = ways.iter().filter(|(way, _)| Some(way.network_path()) == there.current());
        let stays = used.map(|(_, key)| key).min().is_some_and(|(reach, takes)| {
            reach == nearest && *takes <= *quickest + SOONER
        });
        if !stays {
            chosen.set(best);
        }
        chosen
    }
}

/// Whether what is said over `connection` goes where nothing of a line to a
/// device that `is_paired`, or is not, may go.
fn strays(connection: &Connection, networks: &Networks, is_paired: bool) -> bool {
    let paths = connection.paths();
    let ways = paths.iter().map(|path| {
        let at = match path.remote_addr() {
            TransportAddr::Ip(at) => Some(at.ip()),
            _ => None,
        };
        (path.is_selected(), at)
    });
    goes_astray(ways, networks, is_paired)
}

/// Whether the way that is used of all there are goes anywhere but to one
/// of `networks` or, between two that are paired, to a private address. The
/// others are kept in case, and carry nothing.
fn goes_astray(ways: impl Iterator<Item = (bool, Option<IpAddr>)>, networks: &Networks, is_paired: bool) -> bool {
    let farthest = if is_paired { Reach::Private } else { Reach::Near };
    ways.filter(|(is_used, _)| *is_used)
        .any(|(_, at)| at.is_none_or(|at| Reach::of(at, networks) > farthest))
}

/// A line to a device.
struct Line {
    number: u64,
    dialed: bool,
    talk: Talk,
    /// How long a frame may be that is read of it.
    most: Arc<AtomicUsize>,
    /// What the device called itself, once it said anything.
    greeted: Option<String>,
    /// What it can, once both said that they know each other.
    ready: Option<Abilities>,
    /// What the device its user types this one's code into is to prove.
    proving: Option<Confirmations>,
    /// The files that go each way on it, by their number on it.
    giving: HashMap<u32, Sender<Word>>,
    taking: HashMap<u32, Sender<Brought>>,
    letters: Option<Letters>,
    /// The number of the next file that is offered on it.
    next: u32,
}

/// The letters that wait to be sent on a line, and the bytes they are.
struct Letters {
    to: UnboundedSender<Vec<u8>>,
    unsent: Arc<AtomicUsize>,
}

impl Letters {
    /// Has the letter sent after those before it, unless too much waits
    /// already.
    fn send(&self, letter: Vec<u8>) -> bool {
        let length = letter.len();
        let fits = self.unsent.fetch_add(length, Ordering::Relaxed) + length <= MOST_UNSENT;
        if fits {
            let _ = self.to.send(letter);
        }
        fits
    }
}

impl Line {
    fn close(&self, why: u32) {
        self.talk.connection.close(VarInt::from_u32(why), b"");
    }

    fn say(&self, frame: &Frame) {
        // One that is over says so itself.
        let _ = self.talk.say(frame);
    }
}

/// The device whose code was typed here. What was typed is good for one
/// exchange: whoever answers may try one code on this side's proof, and one
/// that came back for another each time would find the right one. So
/// whatever breaks an exchange off ends it, and the user types it again.
struct Picked {
    device: DeviceId,
    code: String,
    until: Instant,
    stage: Stage,
}

enum Stage {
    /// It is yet to be spoken to.
    Reaching,
    Asked(Box<Exchange>),
    Proving(Confirmations),
}

/// When a device is dialed next.
struct Dial {
    /// None while it is being dialed.
    next: Option<Instant>,
    again: Duration,
    dialing: Option<AbortHandle>,
}

impl Dial {
    /// Dials no more for now: an answer would only make a second line.
    fn give_up(&mut self) {
        if let Some(dialing) = self.dialing.take() {
            dialing.abort();
        }
    }
}

impl Drop for Dial {
    fn drop(&mut self) {
        self.give_up();
    }
}

/// What goes to a device, over however many lines.
#[derive(Default)]
struct Queue {
    files: VecDeque<Queued>,
    /// Another each time everything is stopped: what is told of a file of
    /// an earlier one is nothing any more.
    round: u64,
}

/// The sync while it is open.
struct Syncing<'a> {
    me: DeviceId,
    name: String,
    endpoint: Endpoint,
    /// The device's own key, which no other player here has meanwhile.
    _held: keys::Held,
    paired: Paired,
    shelf: Arc<Shelf>,
    #[cfg_attr(not(test), allow(dead_code, reason = "what a test runs with"))]
    setting: &'a Setting,
    met: Sender<Met>,
    emit: &'a mut dyn FnMut(Event) -> bool,
    /// Someone still listens to what is emitted.
    heard: bool,
    /// The devices the app was told of last.
    told: Vec<Device>,

    /// Whether the user looks for devices, and the search while there is
    /// one, or when the next may be begun.
    searching: bool,
    search: Option<Search>,
    search_again: Instant,
    /// Why the last one did not begin, which is told once.
    search_failed: Option<String>,
    seen: BTreeMap<DeviceId, Found>,
    /// Those whose address was typed: they stay, found or not.
    typed: HashMap<DeviceId, SocketAddr>,
    dials: HashMap<DeviceId, Dial>,
    connecting: Arc<Semaphore>,

    lines: HashMap<DeviceId, Line>,
    last_line: u64,
    shown: Option<Shown>,
    picked: Option<Picked>,

    queues: HashMap<DeviceId, Queue>,
    /// Those whose files are taken.
    takes: HashSet<DeviceId>,
    /// How many more letters of each device may be held here, over however
    /// many lines.
    unread: HashMap<DeviceId, Arc<Semaphore>>,
    /// The devices that went with a file on its way, and when.
    lost: HashMap<DeviceId, Instant>,
}

impl<'a> Syncing<'a> {
    async fn open(
        name: String,
        into: Option<PathBuf>,
        setting: &'a Setting,
        met: Sender<Met>,
        emit: &'a mut dyn FnMut(Event) -> bool,
    ) -> Result<Self, String> {
        let unopened = |error: &dyn std::fmt::Display| format!("The sync could not start: {error}");
        let held = keys::hold(&setting.home.join("keys"), Purpose::Sync).map_err(|why| match why {
            Unheld::Taken => "Another 618 Player on this computer is open to sync.".to_owned(),
            Unheld::Failed(error) => unopened(&error),
        })?;
        let home = setting.home.join("sync");
        let paired = Paired::load(&home).map_err(|error| unopened(&error))?;
        let shelf = Shelf::new(home.join("arriving"), into, Arc::clone(&setting.free));
        shelf.tidy();
        #[cfg(not(test))]
        let ip = Ipv4Addr::UNSPECIFIED;
        #[cfg(test)]
        let ip = if setting.alone { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
        let endpoint = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .portmapper_config(PortmapperConfig::Disabled)
            .net_report_config(NetReportConfig::minimal())
            .secret_key(held.key().clone())
            .alpns(vec![ALPN.to_vec()])
            .transport_config(transport())
            .path_selector(Arc::new(Nearest))
            .clear_ip_transports()
            .bind_addr(SocketAddr::from((ip, 0)))
            .map_err(|error| unopened(&error))?
            .bind()
            .await
            .map_err(|error| unopened(&error))?;
        let now = Instant::now();
        Ok(Self {
            me: endpoint.id().into(),
            name: names::called(&name, MOST_NAME),
            endpoint,
            _held: held,
            paired,
            shelf: Arc::new(shelf),
            setting,
            met,
            emit,
            heard: true,
            told: Vec::new(),
            searching: false,
            search: None,
            search_again: now,
            search_failed: None,
            seen: BTreeMap::new(),
            typed: HashMap::new(),
            dials: HashMap::new(),
            connecting: Arc::new(Semaphore::new(MOST_CONNECTING)),
            lines: HashMap::new(),
            last_line: 0,
            shown: None,
            picked: None,
            queues: HashMap::new(),
            unread: HashMap::new(),
            lost: HashMap::new(),
            takes: HashSet::new(),
        })
    }

    /// Carries the sync until it is closed.
    async fn run(mut self, commands: &mut UnboundedReceiver<Command>, mut meets: Receiver<Met>) {
        let id = self.me;
        let at = self.endpoint.bound_sockets().into_iter().flat_map(own_addresses);
        let at = at.map(|at| Address { id, at }).collect();
        self.tell(Event::Opened(at));
        self.tell_devices();
        let mut tick = interval(TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        while self.heard {
            tokio::select! {
                command = commands.recv() => match command {
                    None | Some(Command::Close) => break,
                    Some(command) => self.asked(command),
                },
                incoming = self.endpoint.accept() => match incoming {
                    Some(incoming) => self.admit(incoming),
                    None => break,
                },
                Some(met) = meets.recv() => {
                    self.met(met);
                    continue;
                }
                _ = tick.tick() => self.tick(Instant::now()),
            }
            self.tell_devices();
        }
        drop(self.search.take());
        for line in self.lines.values() {
            line.close(CLOSED);
        }
        self.lines.clear();
        self.dials.clear();
        // Whoever still has something to tell stops at once.
        drop(meets);
        let _ = timeout(CLOSE_TIME, self.endpoint.close()).await;
    }

    fn tell(&mut self, event: Event) {
        self.heard = self.heard && (self.emit)(event);
    }

    /// Tells the app of the devices when anything of them changed.
    fn tell_devices(&mut self) {
        let device = |id: DeviceId, kept: Option<&str>| {
            let line = self.lines.get(&id);
            let said = line.and_then(|line| line.greeted.as_deref());
            let found = self.seen.get(&id).map(|found| found.name.as_str());
            // What it said itself, on a line only it speaks on, and then what
            // is kept of that. Anyone on the network may say the rest.
            let mut names = [said, kept, found].into_iter().flatten();
            let name = names.find(|name| !name.is_empty()).unwrap_or_default();
            Device {
                id,
                name: name.to_owned(),
                is_marked: false,
                paired: kept.is_some(),
                near: self.seen.contains_key(&id) || line.is_some(),
                ready: line.and_then(|line| line.ready),
            }
        };
        let mut devices: Vec<Device> = self
            .paired
            .all()
            .iter()
            .map(|(id, name)| device(*id, Some(name)))
            .collect();
        let strangers = self.seen.keys().filter(|id| !self.paired.has(**id));
        devices.extend(strangers.map(|id| device(*id, None)));
        let mut looks: HashMap<String, usize> = HashMap::new();
        for device in &devices {
            *looks.entry(names::look(&device.name)).or_default() += 1;
        }
        for device in &mut devices {
            device.is_marked = !device.paired || looks[&names::look(&device.name)] > 1;
        }
        if devices != self.told {
            self.told.clone_from(&devices);
            self.tell(Event::Devices(devices));
        }
    }

    fn asked(&mut self, command: Command) {
        let now = Instant::now();
        match command {
            Command::Open { .. } | Command::Close => {}
            Command::Search(searching) => {
                self.searching = searching;
                self.search_again = now;
            }
            Command::Dial(Address { id, at }) => {
                if id != self.me {
                    self.typed.insert(id, at);
                    self.seen.entry(id).or_insert_with(|| Found {
                        id,
                        name: String::new(),
                        at: Vec::new(),
                    });
                    self.dials.remove(&id);
                }
            }
            Command::ShowCode => match Shown::new(Moment::now()) {
                Ok(shown) => {
                    let digits = shown.digits().to_owned();
                    let lasts = shown.left(Moment::now()).unwrap_or_default();
                    self.shown = Some(shown);
                    self.end_proofs();
                    self.dials.clear();
                    self.tell(Event::Code { digits, lasts });
                }
                Err(error) => {
                    self.tell(Event::Trouble(format!("No code could be made: {error}")));
                }
            },
            Command::HideCode => self.end_code(CodeOver::Hidden),
            Command::Pair { device, code } => match pair::code(&code) {
                Some(code) => {
                    self.picked = Some(Picked {
                        device,
                        code,
                        until: now + PAIR_REACH,
                        stage: Stage::Reaching,
                    });
                    self.dials.remove(&device);
                    self.start_pairing();
                }
                None => {
                    let why = Unpaired::NoCode;
                    self.tell(Event::Unpaired { device, why });
                }
            },
            Command::CancelPair => self.picked = None,
            Command::Forget(device) => self.forget(device, false),
            Command::Send { to, files } if !self.paired.has(to) => {
                for Outgoing { file, .. } in files {
                    self.tell_file(to, Way::To, file, Step::Failed(Failure::Unpaired));
                }
            }
            Command::Send { to, files } => {
                let queued = files.into_iter().map(|out| Queued { out, failed: 0 });
                self.queues.entry(to).or_default().files.extend(queued);
                if !self.is_ready(to) {
                    self.lost.insert(to, now);
                }
                self.send_next(to);
            }
            Command::Take { from, takes: true } => drop(self.takes.insert(from)),
            Command::Take { from, takes: false } => drop(self.takes.remove(&from)),
            Command::Stop(device) => {
                if let Some(line) = self.lines.get(&device) {
                    line.say(&Frame::Stop);
                }
                self.stop(device, false);
            }
            Command::Tell { to, letter } => {
                let line = self.lines.get(&to);
                match line.and_then(|line| Some((line, line.letters.as_ref()?))) {
                    Some((line, letters)) if letter.len() <= MOST_LETTER => {
                        if !letters.send(letter) {
                            note(format_args!("{to:?} takes none of its letters"));
                            line.close(FLOODED);
                        }
                    }
                    Some(_) => note("a letter is longer than any that is taken"),
                    None => note(format_args!("{to:?} is not ready for a letter")),
                }
            }
        }
    }

    fn is_ready(&self, device: DeviceId) -> bool {
        self.lines.get(&device).is_some_and(|line| line.ready.is_some())
    }

    /// Whether a line to `device` is wanted now. One to a device that is not
    /// paired only while one may come to be.
    fn wants(&self, device: DeviceId) -> bool {
        self.paired.has(device)
            || self.shown.is_some()
            || self.picked.as_ref().is_some_and(|picked| picked.device == device)
    }

    /// What is due.
    fn tick(&mut self, now: Instant) {
        if self.shown.as_ref().is_some_and(|shown| shown.left(Moment::now()).is_none()) {
            self.end_code(CodeOver::Expired);
        }
        if let Some(picked) = self.picked.take_if(|picked| picked.until <= now) {
            let why = match picked.stage {
                Stage::Reaching => Unpaired::Unreached,
                Stage::Asked(_) | Stage::Proving(_) => Unpaired::Interrupted,
            };
            self.tell(Event::Unpaired {
                device: picked.device,
                why,
            });
        }
        // Whoever was let in to be paired with goes once that is over.
        let over: Vec<DeviceId> =
            self.lines.keys().copied().filter(|device| !self.wants(*device)).collect();
        for device in over {
            self.lines[&device].close(STRANGER);
            self.end_line(device);
        }
        // Where the system does not tell its networks, none is left.
        if !self.lines.is_empty()
            && let Some(networks) = Networks::now()
        {
            let astray = self.lines.iter().filter(|(device, line)| {
                strays(&line.talk.connection, &networks, self.paired.has(**device))
            });
            let astray: Vec<DeviceId> = astray.map(|(device, _)| *device).collect();
            for device in astray {
                note(format_args!("the line to {device:?} left the network"));
                self.lines[&device].close(ASTRAY);
                self.end_line(device);
                self.tell(Event::Strayed(device));
            }
        }
        self.lost.retain(|_, since| now.saturating_duration_since(*since) < LOOKS_FOR);
        self.look(now);
        self.dial(now);
    }

    /// Has a search under way while one is wanted: by the user, or by a sync
    /// that waits for its device.
    fn look(&mut self, now: Instant) {
        #[cfg(test)]
        if self.setting.alone {
            return;
        }
        let waits = self.lost.keys().any(|device| !self.lines.contains_key(device));
        let port = self.endpoint.bound_sockets().first().map(SocketAddr::port);
        let Some(port) = port.filter(|_| self.searching || waits) else {
            if self.search.take().is_some() {
                let typed = &self.typed;
                self.seen.retain(|device, _| typed.contains_key(device));
            }
            return;
        };
        // Another network may have brought another port with it.
        if self.search.as_ref().is_some_and(|search| search.port == port) || now < self.search_again {
            return;
        }
        self.search = None;
        self.search_again = now + SEARCH_AGAIN;
        match Search::start(self.me, &self.name, port, self.met.clone()) {
            Ok(search) => {
                self.search = Some(search);
                self.search_failed = None;
            }
            Err(error) => {
                let why = format!("The network could not be searched: {error}");
                if self.search_failed.as_ref() != Some(&why) {
                    note(&why);
                    self.search_failed = Some(why.clone());
                    self.tell(Event::Trouble(why));
                }
            }
        }
    }

    /// Dials the devices there is to be a line to and is none.
    fn dial(&mut self, now: Instant) {
        let wanted: Vec<DeviceId> = self
            .seen
            .keys()
            .copied()
            .filter(|device| self.wants(*device) && !self.lines.contains_key(device))
            .collect();
        for device in wanted {
            // Two that dial at once make two lines: one lets the other try.
            let first = if self.me < device { now } else { now + SECOND_DIAL };
            let dial = self.dials.entry(device).or_insert(Dial {
                next: Some(first),
                again: FIRST_AGAIN,
                dialing: None,
            });
            if dial.next.is_none_or(|next| next > now) {
                continue;
            }
            let Ok(id) = EndpointId::from_bytes(&device.0) else {
                continue;
            };
            let found = self.seen.get(&device).map(|found| found.at.as_slice());
            let at = found.unwrap_or_default().iter().chain(self.typed.get(&device));
            let to = at.fold(EndpointAddr::new(id), |to, at| to.with_ip_addr(*at));
            if to.is_empty() {
                continue;
            }
            dial.next = None;
            let (endpoint, met) = (self.endpoint.clone(), self.met.clone());
            let dialing = tokio::spawn(async move {
                let reached = match timeout(DIAL_TIME, endpoint.connect(to, ALPN)).await {
                    Ok(Ok(connection)) => Met::Reached {
                        connection,
                        dialed: true,
                    },
                    Ok(Err(_)) | Err(_) => Met::Unreached(device),
                };
                let _ = met.send(reached).await;
            });
            dial.dialing = Some(dialing.abort_handle());
        }
    }

    /// Lets someone connect who dialed this device, from its own network and
    /// not with too many others.
    fn admit(&self, incoming: Incoming) {
        let from = match incoming.remote_addr() {
            IncomingAddr::Ip(from) => from,
            _ => return incoming.ignore(),
        };
        if !is_near(from.ip()) {
            return incoming.ignore();
        }
        let Ok(permit) = Arc::clone(&self.connecting).try_acquire_owned() else {
            return incoming.refuse();
        };
        let met = self.met.clone();
        tokio::spawn(async move {
            let _permit: OwnedSemaphorePermit = permit;
            if let Ok(Ok(connection)) = timeout(GREET_TIME, incoming).await {
                let _ = met.send(Met::Reached { connection, dialed: false }).await;
            }
        });
    }

    /// Takes what a task tells, and tells the app of the devices when that
    /// is of one there is a line to. What the network says of any waits for
    /// the next tick: it may say more than a screen shows.
    fn met(&mut self, met: Met) {
        if let Met::Seen(seen) = met {
            return self.saw(seen);
        }
        self.met_on_a_line(met);
        self.tell_devices();
    }

    fn met_on_a_line(&mut self, met: Met) {
        match met {
            Met::Seen(_) => {}
            Met::Reached { connection, dialed } => self.reached(connection, dialed),
            Met::Unreached(device) => self.dial_later(device),
            Met::Said { line, frame } => {
                if let Some(device) = self.device_of(line) {
                    self.said(device, frame);
                }
            }
            Met::Stream {
                line,
                file,
                from,
                stream,
            } => {
                let device = self.device_of(line);
                let line = device.and_then(|device| self.lines.get(&device));
                // One of a file that is done with is dropped, and so cut.
                if let Some(taking) = line.and_then(|line| line.taking.get(&file)) {
                    let _ = taking.try_send(Brought::Stream { from, stream });
                }
            }
            Met::Letter { line, letter } => {
                if let Some(from) = self.device_of(line) {
                    self.tell(Event::Told { from, letter });
                }
            }
            Met::Ended { line, why } => {
                let Some(device) = self.device_of(line) else {
                    return;
                };
                self.end_line(device);
                match why {
                    Some(STRANGER) if self.paired.has(device) => self.forget(device, true),
                    Some(CLOSED) => self.tell(Event::Left(device)),
                    Some(ASTRAY) => self.tell(Event::Strayed(device)),
                    _ => {}
                }
            }
            Met::Moved {
                device,
                way,
                file,
                round,
                bytes,
            } => {
                if self.queues.get(&device).is_some_and(|queue| queue.round == round) {
                    self.tell_file(device, way, file, Step::Moved(bytes));
                }
            }
            Met::Gave {
                device,
                line,
                number,
                round,
                queued,
                gave,
            } => self.gave(device, line, number, round, queued, gave),
            Met::Took {
                device,
                line,
                file,
                round,
                took,
            } => self.took(device, line, file, round, took),
        }
    }

    fn device_of(&self, number: u64) -> Option<DeviceId> {
        let line = self.lines.iter().find(|(_, line)| line.number == number)?;
        Some(*line.0)
    }

    fn searches(&self) -> bool {
        #[cfg(test)]
        if self.setting.alone {
            return self.searching;
        }
        self.search.is_some()
    }

    fn saw(&mut self, seen: Seen) {
        match seen {
            // Told before the search ended, and come by only now.
            Seen::Here(_) if !self.searches() => {}
            Seen::Here(found) => {
                let is_known = self.seen.contains_key(&found.id) || self.paired.has(found.id);
                if found.id == self.me || !is_known && self.seen.len() >= MOST_SEEN {
                    return;
                }
                // At another address it may answer at once.
                if self.seen.get(&found.id).is_none_or(|before| before.at != found.at)
                    && let Some(dial) = self.dials.get(&found.id)
                    && dial.next.is_some()
                {
                    self.dials.remove(&found.id);
                }
                self.seen.insert(found.id, found);
            }
            Seen::Gone(device) => {
                if !self.typed.contains_key(&device) {
                    self.seen.remove(&device);
                    self.dials.remove(&device);
                }
            }
            Seen::Ended => self.search = None,
        }
    }

    /// Has a device that did not answer, or went, dialed again in a while:
    /// one there is an address of. Anyone may connect under any number of
    /// keys, and none of those leaves anything behind.
    fn dial_later(&mut self, device: DeviceId) {
        if !self.seen.contains_key(&device) {
            // Found again, it is dialed as if for the first time.
            self.dials.remove(&device);
            return;
        }
        let again = self.dials.get(&device).map_or(FIRST_AGAIN, |dial| dial.again);
        self.dials.insert(
            device,
            Dial {
                next: Some(Instant::now() + again),
                again: (again * 2).min(LAST_AGAIN),
                dialing: None,
            },
        );
    }

    /// Makes a line of a connection, unless there is to be none.
    fn reached(&mut self, connection: Connection, dialed: bool) {
        let device = DeviceId::from(connection.remote_id());
        let close = |why: u32| connection.close(VarInt::from_u32(why), b"");
        if !self.wants(device) {
            close(STRANGER);
            return self.dial_later(device);
        }
        if let Some(line) = self.lines.get(&device) {
            if !replaces(self.me, device, line.dialed, dialed) {
                return close(DOUBLE);
            }
            line.close(DOUBLE);
            self.end_line(device);
        }
        let strangers = self.lines.keys().filter(|device| !self.paired.has(**device)).count();
        if !self.paired.has(device) && strangers >= MOST_STRANGERS {
            close(FULL);
            return self.dial_later(device);
        }
        self.last_line += 1;
        let number = self.last_line;
        let (frames, unsaid) = channel(MOST_UNSAID);
        // One that is paired may offer a file before it is ready here.
        let most = if self.paired.has(device) { MOST_FRAME } else { MOST_FIRST };
        let most = Arc::new(AtomicUsize::new(most));
        let talk = Talk { connection, frames };
        tokio::spawn(speak(
            talk.connection.clone(),
            dialed,
            number,
            unsaid,
            Arc::clone(&most),
            self.met.clone(),
        ));
        let line = Line {
            number,
            dialed,
            talk,
            most,
            greeted: None,
            ready: None,
            proving: None,
            giving: HashMap::new(),
            taking: HashMap::new(),
            letters: None,
            next: 1,
        };
        line.say(&Frame::Hello {
            name: self.name.clone(),
        });
        self.lines.insert(device, line);
        if let Some(dial) = self.dials.get_mut(&device) {
            dial.give_up();
        }
    }

    /// Lets go of the line to `device`, which is closed or about to be: the
    /// files on it end as those who carry them find nobody to ask. Another
    /// is made in a while, if there is to be one.
    fn end_line(&mut self, device: DeviceId) {
        let Some(line) = self.lines.remove(&device) else {
            return;
        };
        let queued = self.queues.get(&device).is_some_and(|queue| !queue.files.is_empty());
        if queued || !line.giving.is_empty() || !line.taking.is_empty() {
            self.lost.insert(device, Instant::now());
        }
        self.dial_later(device);
        if let Some(picked) = self.picked.take_if(|picked| {
            picked.device == device && !matches!(picked.stage, Stage::Reaching)
        }) {
            self.tell(Event::Unpaired {
                device: picked.device,
                why: Unpaired::Interrupted,
            });
        }
    }

    fn said(&mut self, device: DeviceId, frame: Frame) {
        let Some(line) = self.lines.get_mut(&device) else {
            return;
        };
        if line.greeted.is_none() && !matches!(frame, Frame::Hello { .. }) {
            return line.close(UNFIT);
        }
        let is_ready = line.ready.is_some();
        match frame {
            // It is said once.
            Frame::Hello { .. } if line.greeted.is_some() => {}
            Frame::Hello { name } => {
                let name = names::called(&name, MOST_NAME);
                line.greeted = Some(name.clone());
                if self.paired.has(device) {
                    if !name.is_empty()
                        && let Err(error) = self.paired.keep(device, &name)
                    {
                        note(format_args!("a device's new name was not kept: {error}"));
                    }
                    self.know(device);
                }
                self.start_pairing();
            }
            Frame::Pair { message } => self.answer(device, &message),
            Frame::Answer { message } => self.prove(device, &message),
            Frame::Proof { proof } => self.check(device, &proof),
            Frame::Proved { proof } => self.checked(device, &proof),
            Frame::Unpaired(why) => {
                if let Some(picked) = self.picked.take_if(|picked| picked.device == device) {
                    self.tell(Event::Unpaired {
                        device: picked.device,
                        why,
                    });
                }
            }
            Frame::Open(can) => {
                if self.paired.has(device) {
                    self.opened(device, can);
                }
            }
            Frame::Offer {
                file,
                of,
                name,
                size,
                modified,
            } if is_ready => {
                let offer = Offer {
                    file,
                    of,
                    name,
                    size,
                    modified,
                };
                self.offered(device, offer);
            }
            Frame::Want { file, from } => line.word(file, Word::Want(from)),
            Frame::Check { file } => line.word(file, Word::Check),
            Frame::Have { file, already } => line.word(file, Word::Have { already }),
            Frame::Refuse { file, why } => line.word(file, Word::Refuse(why)),
            Frame::Sum { file, hash } => line.bring(file, Brought::Sum(hash)),
            Frame::Gone { file, why } => line.bring(file, Brought::Gone(why)),
            Frame::Stop if is_ready => self.stop(device, true),
            // Said before the two know each other: a paired device waits.
            Frame::Offer { .. } | Frame::Stop => line.close(UNFIT),
        }
    }

    /// Tells a paired device that it is known here, and what this one can.
    fn know(&self, device: DeviceId) {
        if let Some(line) = self.lines.get(&device) {
            line.say(&Frame::Open(Abilities {
                receives: self.shelf.into.is_some(),
            }));
        }
    }

    /// The two know each other: files and letters may go.
    fn opened(&mut self, device: DeviceId, can: Abilities) {
        let Some(line) = self.lines.get_mut(&device) else {
            return;
        };
        if line.ready.replace(can).is_none() {
            let connection = &line.talk.connection;
            line.most.store(MOST_FRAME, Ordering::Relaxed);
            connection.set_receive_window(VarInt::from_u32(WINDOW));
            connection.set_max_concurrent_uni_streams(VarInt::from_u32(MOST_STREAMS));
            let (to, waiting) = unbounded_channel();
            let unsent = Arc::new(AtomicUsize::new(0));
            line.letters = Some(Letters {
                to,
                unsent: Arc::clone(&unsent),
            });
            tokio::spawn(send_letters(connection.clone(), waiting, unsent));
            let new = || Arc::new(Semaphore::new(MOST_UNREAD));
            let unread = Arc::clone(self.unread.entry(device).or_insert_with(new));
            let (connection, number) = (connection.clone(), line.number);
            tokio::spawn(take_streams(connection, number, unread, self.met.clone()));
        }
        self.dials.remove(&device);
        self.lost.remove(&device);
        self.send_next(device);
    }

    // Pairing.

    fn end_code(&mut self, why: CodeOver) {
        if self.shown.take().is_some() {
            self.end_proofs();
            self.tell(Event::CodeOver(why));
        }
    }

    /// What was begun over a code that is shown no more proves nothing.
    fn end_proofs(&mut self) {
        for line in self.lines.values_mut() {
            line.proving = None;
        }
    }

    /// Whom a code is between that `types` was typed: none on a line that is
    /// over.
    fn between(&self, device: DeviceId, types: bool) -> Option<Between> {
        let line = self.lines.get(&device)?;
        let mut secret = [0; 32];
        let told = line.talk.connection.export_keying_material(&mut secret, pair::LINE, b"");
        told.ok()?;
        Some(match types {
            true => Between::new(self.me, device, &secret),
            false => Between::new(device, self.me, &secret),
        })
    }

    /// Starts to pair with the device that was picked, once it speaks.
    fn start_pairing(&mut self) {
        let Some(device) = self.picked.as_ref().map(|picked| picked.device) else {
            return;
        };
        let speaks = self.lines.get(&device).is_some_and(|line| line.greeted.is_some());
        let Some(between) = speaks.then(|| self.between(device, true)).flatten() else {
            return;
        };
        if let Some(picked) = &mut self.picked
            && matches!(picked.stage, Stage::Reaching)
        {
            let (exchange, message) = between.typed(&picked.code);
            picked.stage = Stage::Asked(Box::new(exchange));
            picked.until = Instant::now() + PAIR_ANSWER;
            self.lines[&device].say(&Frame::Pair { message });
        }
    }

    /// The code this device shows was typed into `device`, or another was.
    fn answer(&mut self, device: DeviceId, message: &str) {
        let between = self.between(device, false);
        let is_good = |shown: &&Shown| shown.left(Moment::now()).is_some();
        let answered = self
            .shown
            .as_ref()
            .filter(is_good)
            .and_then(|shown| between?.shown(shown, message));
        let Some(line) = self.lines.get_mut(&device) else {
            return;
        };
        match answered {
            Some((proving, message)) => {
                line.proving = Some(proving);
                line.say(&Frame::Answer { message });
            }
            None => line.say(&Frame::Unpaired(Unpaired::Closed)),
        }
    }

    /// The device that shows the code answered: it is shown that this one
    /// has the code too.
    fn prove(&mut self, device: DeviceId, message: &str) {
        let Some(picked) = self.picked.take_if(|picked| picked.device == device) else {
            return;
        };
        let Stage::Asked(exchange) = picked.stage else {
            self.picked = Some(picked);
            return;
        };
        match exchange.finish(message) {
            Some(proving) => {
                self.lines[&device].say(&Frame::Proof {
                    proof: proving.device(),
                });
                self.picked = Some(Picked {
                    stage: Stage::Proving(proving),
                    ..picked
                });
            }
            None => self.tell(Event::Unpaired {
                device,
                why: Unpaired::Unproven,
            }),
        }
    }

    /// Whether `device` proved that the code this one shows was typed into
    /// it: then the two are paired here, and it is told so with this one's
    /// own proof. A wrong one takes a try, and the last of them the code.
    fn check(&mut self, device: DeviceId, proof: &str) {
        let Some(line) = self.lines.get_mut(&device) else {
            return;
        };
        let Some(proving) = line.proving.take() else {
            return line.say(&Frame::Unpaired(Unpaired::Closed));
        };
        let Some(shown) = self.shown.as_mut().filter(|shown| shown.left(Moment::now()).is_some())
        else {
            return line.say(&Frame::Unpaired(Unpaired::Closed));
        };
        if !proving.proves_device(proof) {
            let left = shown.wrong();
            line.say(&Frame::Unpaired(Unpaired::Wrong { left }));
            if left == 0 {
                self.end_code(CodeOver::Tried);
            }
            return;
        }
        let name = line.greeted.clone().unwrap_or_default();
        if let Err(error) = self.paired.keep(device, &name) {
            note(format_args!("a pairing was not kept: {error}"));
            line.say(&Frame::Unpaired(Unpaired::Unkept));
            self.tell(Event::Trouble(Unpaired::Unkept.to_string()));
            return;
        }
        line.say(&Frame::Proved {
            proof: proving.computer(),
        });
        self.end_code(CodeOver::Used);
        self.tell(Event::Paired(device));
        self.know(device);
    }

    /// Whether the device that was picked proved that it shows the code.
    fn checked(&mut self, device: DeviceId, proof: &str) {
        let Some(picked) = self.picked.take_if(|picked| {
            picked.device == device && matches!(picked.stage, Stage::Proving(_))
        }) else {
            return;
        };
        let Stage::Proving(proving) = picked.stage else {
            return;
        };
        let line = &self.lines[&device];
        let kept = if proving.proves(proof) {
            let name = line.greeted.clone().unwrap_or_default();
            self.paired.keep(device, &name).map_err(|error| {
                note(format_args!("a pairing was not kept: {error}"));
                Unpaired::Unkept
            })
        } else {
            Err(Unpaired::Unproven)
        };
        match kept {
            Ok(()) => {
                self.tell(Event::Paired(device));
                self.know(device);
            }
            Err(why) => {
                // The other side may think the two are paired.
                line.close(STRANGER);
                self.end_line(device);
                self.tell(Event::Unpaired { device, why });
            }
        }
    }

    /// Knows `device` no more: as the user said or, `by_it`, as it said.
    fn forget(&mut self, device: DeviceId, by_it: bool) {
        if !self.paired.has(device) {
            return;
        }
        if let Err(error) = self.paired.forget(device) {
            note(format_args!("a device was not forgotten: {error}"));
            self.tell(Event::Trouble(format!("The device could not be forgotten: {error}")));
            return;
        }
        if let Some(line) = self.lines.get(&device) {
            line.close(STRANGER);
        }
        self.stop(device, by_it);
        self.end_line(device);
        self.queues.remove(&device);
        self.lost.remove(&device);
        self.shelf.clear(device);
        self.tell(Event::Forgotten { device, by_it });
    }

    // Files.

    fn tell_file(&mut self, device: DeviceId, way: Way, file: u32, step: Step) {
        self.tell(Event::File {
            device,
            way,
            file,
            step,
        });
    }

    /// Offers the next files to `device`, while it is there.
    fn send_next(&mut self, device: DeviceId) {
        let Some(queue) = self.queues.get_mut(&device) else {
            return;
        };
        let Some(line) = self.lines.get_mut(&device) else {
            return;
        };
        let Some(can) = line.ready else {
            return;
        };
        let mut begun = Vec::new();
        while line.giving.len() < AT_ONCE
            && let Some(queued) = queue.files.pop_front()
        {
            let file = queued.out.file;
            if !can.receives {
                begun.push((file, Step::Failed(Failure::Unwilling)));
                continue;
            }
            let name = queued.out.name.last().cloned().unwrap_or_default();
            let size = std::fs::metadata(&queued.out.path).map_or(0, |file| file.len());
            begun.push((file, Step::Begun { of: file, name, size }));
            let number = line.next;
            line.next = line.next.wrapping_add(1);
            let (word, mut words) = channel(MOST_WAITING);
            line.giving.insert(number, word);
            let (talk, met) = (line.talk.clone(), self.met.clone());
            let (line, round) = (line.number, queue.round);
            tokio::spawn(async move {
                let moved = telling(met.clone(), device, Way::To, file, round);
                let gave = files::give(&talk, number, &queued.out, &mut words, moved).await;
                let _ = met
                    .send(Met::Gave {
                        device,
                        line,
                        number,
                        round,
                        queued,
                        gave,
                    })
                    .await;
            });
        }
        for (file, step) in begun {
            self.tell_file(device, Way::To, file, step);
        }
    }

    fn gave(
        &mut self,
        device: DeviceId,
        line: u64,
        number: u32,
        round: u64,
        mut queued: Queued,
        gave: Result<bool, Trouble>,
    ) {
        let there = self.lines.get_mut(&device).filter(|there| there.number == line);
        if let Some(there) = there {
            there.giving.remove(&number);
            // The other side waits to be told why nothing more comes. On a
            // line that still is, only a stop ends a file without a reason.
            match gave {
                Ok(_) | Err(Trouble::Ended(_)) => {}
                Err(Trouble::Failed(why)) => there.say(&Frame::Gone { file: number, why }),
                Err(Trouble::Lost) => there.say(&Frame::Gone {
                    file: number,
                    why: Failure::Stopped,
                }),
            }
        }
        let Some(queue) = self.queues.get_mut(&device).filter(|queue| queue.round == round) else {
            return;
        };
        let file = queued.out.file;
        let step = match gave {
            Ok(already) => Step::Done {
                path: None,
                already,
            },
            Err(Trouble::Lost) => {
                queue.files.push_front(queued);
                Step::Waits
            }
            Err(Trouble::Failed(why) | Trouble::Ended(why)) => {
                queued.failed += 1;
                let again = matches!(why, Failure::Changed | Failure::Garbled);
                if again && queued.failed < TRIES {
                    queue.files.push_front(queued);
                    return self.send_next(device);
                }
                Step::Failed(why)
            }
        };
        self.tell_file(device, Way::To, file, step);
        self.send_next(device);
    }

    /// Takes a file that `device` offers, if any are taken of it now.
    fn offered(&mut self, device: DeviceId, offer: Offer) {
        if !self.takes.contains(&device) {
            if let Some(line) = self.lines.get(&device) {
                line.say(&Frame::Refuse {
                    file: offer.file,
                    why: Failure::Stopped,
                });
            }
            return;
        }
        let round = self.queues.entry(device).or_default().round;
        let Some(line) = self.lines.get_mut(&device) else {
            return;
        };
        if line.taking.len() >= MOST_OFFERED || line.taking.contains_key(&offer.file) {
            return line.close(UNFIT);
        }
        let (file, of) = (offer.file, offer.of);
        let spot = self.shelf.into.as_deref().and_then(|into| Spot::of(into, &offer.name));
        let size = offer.size;
        let (bring, mut brought) = channel(MOST_WAITING);
        line.taking.insert(file, bring);
        let (talk, met, shelf) = (line.talk.clone(), self.met.clone(), Arc::clone(&self.shelf));
        let line = line.number;
        tokio::spawn(async move {
            let moved = telling(met.clone(), device, Way::From, file, round);
            let took = files::take(&talk, &shelf, device, &offer, &mut brought, moved).await;
            let _ = met
                .send(Met::Took {
                    device,
                    line,
                    file,
                    round,
                    took,
                })
                .await;
        });
        if let Some(name) = spot.map(|spot| spot.name()) {
            self.tell_file(device, Way::From, file, Step::Begun { of, name, size });
        }
    }

    fn took(
        &mut self,
        device: DeviceId,
        line: u64,
        file: u32,
        round: u64,
        took: Result<Taken, Trouble>,
    ) {
        if let Some(there) = self.lines.get_mut(&device).filter(|there| there.number == line) {
            there.taking.remove(&file);
            match &took {
                Ok(taken) => there.say(&Frame::Have {
                    file,
                    already: taken.already,
                }),
                Err(Trouble::Failed(why)) => there.say(&Frame::Refuse { file, why: *why }),
                Err(Trouble::Lost | Trouble::Ended(_)) => {}
            }
        }
        if self.queues.get(&device).is_none_or(|queue| queue.round != round) {
            return;
        }
        let step = match took {
            Ok(Taken { path, already }) => Step::Done {
                path: Some(path),
                already,
            },
            Err(Trouble::Lost) => Step::Waits,
            Err(Trouble::Failed(why) | Trouble::Ended(why)) => Step::Failed(why),
        };
        self.tell_file(device, Way::From, file, step);
    }

    /// Ends every file to and from `device`: those on their way find nobody
    /// to ask any more.
    fn stop(&mut self, device: DeviceId, by_it: bool) {
        let queue = self.queues.entry(device).or_default();
        let mut stopped = !queue.files.is_empty();
        queue.files.clear();
        queue.round += 1;
        if let Some(line) = self.lines.get_mut(&device) {
            stopped |= !line.giving.is_empty() || !line.taking.is_empty();
            // Files offered from here on are of the next round.
            line.giving.clear();
            for (_, bring) in line.taking.drain() {
                drop(bring);
            }
        }
        self.lost.remove(&device);
        if stopped {
            self.tell(Event::Stopped { device, by_it });
        }
    }
}

impl Line {
    /// Passes on what the device says of a file it is sent. A file that is
    /// done with takes no word any more.
    fn word(&self, file: u32, word: Word) {
        if let Some(giving) = self.giving.get(&file) {
            let _ = giving.try_send(word);
        }
    }

    fn bring(&self, file: u32, brought: Brought) {
        if let Some(taking) = self.taking.get(&file) {
            let _ = taking.try_send(brought);
        }
    }
}

/// Tells the loop how far a file is, now and then: not when it has no time
/// to hear it.
fn telling(
    met: Sender<Met>,
    device: DeviceId,
    way: Way,
    file: u32,
    round: u64,
) -> impl FnMut(u64) {
    let mut last: Option<Instant> = None;
    move |bytes| {
        let now = Instant::now();
        if last.is_none_or(|last| now.saturating_duration_since(last) >= TELL_TIME) {
            last = Some(now);
            let _ = met.try_send(Met::Moved {
                device,
                way,
                file,
                round,
                bytes,
            });
        }
    }
}

/// Speaks on a line until it is over: says the frames that come on `unsaid`
/// and passes on those the device says, none longer than `most` and no
/// faster than they are taken ([`Pace`]).
async fn speak(
    connection: Connection,
    dialed: bool,
    line: u64,
    mut unsaid: Receiver<Vec<u8>>,
    most: Arc<AtomicUsize>,
    met: Sender<Met>,
) {
    let greeting = async {
        match dialed {
            true => connection.open_bi().await,
            false => connection.accept_bi().await,
        }
    };
    if let Ok(Ok((mut send, mut recv))) = timeout(GREET_TIME, greeting).await {
        // What is said goes before the files.
        let _ = send.set_priority(1);
        let saying = async {
            while let Some(frame) = unsaid.recv().await {
                if send.write_all(&frame).await.is_err() {
                    return;
                }
            }
            // Nobody says anything any more: the line is let go.
            std::future::pending::<()>().await;
        };
        let hearing = async {
            let each = Duration::from_secs(1) / FRAMES_A_SECOND;
            let mut pace = Pace::new(FRAMES, each, Instant::now());
            while let Some(body) = read_frame(&mut recv, &most).await {
                while let Some(wait) = pace.take(Instant::now()) {
                    tokio::time::sleep(wait).await;
                }
                // What is no frame is one of a later version's.
                if let Some(frame) = Frame::read(&body)
                    && met.send(Met::Said { line, frame }).await.is_err()
                {
                    return;
                }
            }
        };
        tokio::select! {
            () = saying => {}
            () = hearing => {}
        }
    }
    // It is closed already, or is of no more use.
    let why = match timeout(Duration::from_millis(200), connection.closed()).await {
        Ok(ConnectionError::ApplicationClosed(ApplicationClose { error_code, .. })) => {
            u32::try_from(error_code.into_inner()).ok()
        }
        _ => None,
    };
    connection.close(VarInt::from_u32(UNFIT), b"");
    let _ = met.send(Met::Ended { line, why }).await;
}

/// The next frame's JSON; none once the stream is over, or for one that is
/// longer than it may be.
async fn read_frame(recv: &mut RecvStream, most: &AtomicUsize) -> Option<Vec<u8>> {
    let mut head = [0; 4];
    recv.read_exact(&mut head).await.ok()?;
    let length = usize::try_from(u32::from_be_bytes(head)).ok()?;
    if length > most.load(Ordering::Relaxed) {
        return None;
    }
    let mut body = vec![0; length];
    recv.read_exact(&mut body).await.ok()?;
    Some(body)
}

/// Sends letters, one after another, each on a stream of its own, and
/// takes each off `unsent` once it is out of hand.
async fn send_letters(
    connection: Connection,
    mut letters: UnboundedReceiver<Vec<u8>>,
    unsent: Arc<AtomicUsize>,
) {
    while let Some(letter) = letters.recv().await {
        let Ok(length) = u32::try_from(letter.len()) else {
            continue;
        };
        let Ok(mut stream) = connection.open_uni().await else {
            return;
        };
        let head = Head::Letter { length }.written();
        if stream.write_all(&head).await.is_err() || stream.write_all(&letter).await.is_err() {
            return;
        }
        let _ = stream.finish();
        unsent.fetch_sub(letter.len(), Ordering::Relaxed);
    }
}

/// Takes the streams a paired device opens, in their order: a file's is
/// passed on as it is, a letter is read first, once there is room for one
/// (`unread`). One that starts with neither is dropped, which has its
/// sender stop.
async fn take_streams(
    connection: Connection,
    line: u64,
    unread: Arc<Semaphore>,
    met: Sender<Met>,
) {
    let mut pace = Pace::new(LETTERS, Duration::from_secs(1), Instant::now());
    while let Ok(mut stream) = connection.accept_uni().await {
        let mut head = [0; HEAD];
        let read = timeout(GREET_TIME, stream.read_exact(&mut head)).await;
        let Ok(Ok(())) = read else {
            continue;
        };
        let told = match Head::read(head) {
            Some(Head::File { file, from }) => Met::Stream {
                line,
                file,
                from,
                stream,
            },
            Some(Head::Letter { length }) => {
                while let Some(wait) = pace.take(Instant::now()) {
                    tokio::time::sleep(wait).await;
                }
                let held = tokio::select! {
                    // Nobody waits on a line that is over.
                    _ = connection.closed() => return,
                    held = Arc::clone(&unread).acquire_owned() => held,
                };
                let Ok(held) = held else {
                    return;
                };
                let Some(bytes) = read_letter(stream, length).await else {
                    continue;
                };
                let letter = Letter {
                    bytes: Arc::new(bytes),
                    _held: Arc::new(held),
                };
                Met::Letter { line, letter }
            }
            None => continue,
        };
        if met.send(told).await.is_err() {
            return;
        }
    }
}

/// A letter that says it is `length` bytes: none when that is more than one
/// has, or it is not as long. Room is made for it only as it comes.
async fn read_letter(mut stream: RecvStream, length: u32) -> Option<Vec<u8>> {
    const PIECE: usize = 64 * 1024;
    let length = usize::try_from(length).ok().filter(|length| *length <= MOST_LETTER)?;
    let mut letter = Vec::new();
    while letter.len() < length {
        let at = letter.len();
        letter.resize(length.min(at + PIECE), 0);
        stream.read_exact(&mut letter[at..]).await.ok()?;
    }
    Some(letter)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(home: &tempfile::TempDir) -> Setting {
        Setting {
            home: home.path().to_path_buf(),
            free: Arc::new(super::super::place::free),
            alone: true,
        }
    }

    fn device(seed: u8) -> DeviceId {
        iroh::SecretKey::from_bytes(&[seed; 32]).public().into()
    }

    fn found(id: DeviceId, name: &str) -> Found {
        Found {
            id,
            name: name.to_owned(),
            at: Vec::new(),
        }
    }

    #[test]
    fn only_the_way_that_is_used_counts_as_one_off_the_network() {
        let networks = Networks::of(&[("192.168.1.7", "255.255.255.0")]);
        let ip = |ip: &str| Some(ip.parse().unwrap());
        let (near, vpn) = (ip("192.168.1.20"), ip("100.64.0.9"));
        let public = ip("8.8.8.8");
        let astray = |ways: &[(bool, Option<IpAddr>)], is_paired| {
            goes_astray(ways.iter().copied(), &networks, is_paired)
        };
        for is_paired in [true, false] {
            assert!(!astray(&[(true, near), (false, vpn), (false, public)], is_paired));
            // A VPN will do for two that proved who they are, and no others.
            assert_eq!(astray(&[(false, near), (true, vpn)], is_paired), !is_paired);
            assert!(astray(&[(false, near), (true, public)], is_paired));
            assert!(astray(&[(true, None)], is_paired));
            assert!(!astray(&[], is_paired));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_paired_device_goes_by_the_name_it_said_and_not_by_what_the_network_says() {
        let home = tempfile::tempdir().unwrap();
        let setting = setting(&home);
        let mut told = Vec::new();
        let mut emit = |event| {
            if let Event::Devices(devices) = event {
                told = devices;
            }
            true
        };
        let (met, _meets) = channel(1);
        let mut syncing = Syncing::open("Here".into(), None, &setting, met, &mut emit).await.unwrap();
        syncing.paired.keep(device(1), "Phone").unwrap();
        syncing.paired.keep(device(2), "").unwrap();
        for (seed, name) in [(1, "Laptop"), (2, "Tablet"), (3, "Phone"), (4, "\u{420}hone")] {
            syncing.seen.insert(device(seed), found(device(seed), name));
        }
        syncing.tell_devices();
        drop(syncing);
        let name = |seed| told.iter().find(|told| told.id == device(seed)).unwrap().name.as_str();
        // One that never said a name goes by what there is.
        assert_eq!([name(1), name(2), name(3)], ["Phone", "Tablet", "Phone"]);
        // Two that look alike are told apart by a mark, and one that is not
        // paired has it whatever it is called: this one's P is Cyrillic.
        let marked = |seed| told.iter().find(|told| told.id == device(seed)).unwrap().is_marked;
        assert_eq!([1, 2, 3, 4].map(marked), [true, false, true, true]);
        assert_ne!(device(1).mark(), device(3).mark());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_strangers_do_on_the_network_neither_piles_up_nor_floods_the_screen() {
        let home = tempfile::tempdir().unwrap();
        let setting = setting(&home);
        let told = std::cell::Cell::new(0);
        let mut emit = |_| {
            told.set(told.get() + 1);
            true
        };
        let (met, _meets) = channel(1);
        let mut syncing = Syncing::open("Here".into(), None, &setting, met, &mut emit).await.unwrap();
        // Those that connect without being found are not dialed back.
        for seed in 1..200 {
            syncing.dial_later(device(seed));
        }
        assert!(syncing.dials.is_empty());

        // What is told once nobody looks any more is of no use.
        let here = |name: &str| Met::Seen(Seen::Here(found(device(1), name)));
        syncing.met(here("Late"));
        assert!(syncing.seen.is_empty());
        syncing.searching = true;
        for name in 0..100 {
            syncing.met(here(&name.to_string()));
        }
        assert_eq!((syncing.seen.len(), told.get()), (1, 0));
        syncing.tell_devices();
        assert_eq!(told.get(), 1);
        syncing.dial_later(device(1));
        assert_eq!(syncing.dials.len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_device_that_was_not_reached_as_a_search_ended_is_dialed_once_it_is_found_again() {
        let home = tempfile::tempdir().unwrap();
        let setting = setting(&home);
        let mut emit = |_| true;
        let (met, _meets) = channel(1);
        let mut syncing = Syncing::open("Here".into(), None, &setting, met, &mut emit).await.unwrap();
        syncing.paired.keep(device(1), "Phone").unwrap();
        let near = Found {
            at: vec!["127.0.0.1:9".parse().unwrap()],
            ..found(device(1), "Phone")
        };
        let later = Instant::now() + SECOND_DIAL;
        let is_dialing = |syncing: &Syncing<'_>| {
            syncing.dials.get(&device(1)).is_some_and(|dial| dial.dialing.is_some())
        };
        syncing.searching = true;
        syncing.met(Met::Seen(Seen::Here(near.clone())));
        syncing.dial(later);
        syncing.dial(later + SECOND_DIAL);
        assert!(is_dialing(&syncing));
        // The search ends, and only then nobody answers.
        syncing.seen.clear();
        syncing.met(Met::Unreached(device(1)));
        syncing.met(Met::Seen(Seen::Here(near)));
        syncing.dial(later);
        syncing.dial(later + SECOND_DIAL);
        assert!(is_dialing(&syncing), "it is not dialed any more");
    }
}
