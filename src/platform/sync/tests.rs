use std::collections::HashSet;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};

use iroh::endpoint::{presets, Connection, ConnectionError, RecvStream, SendStream, VarInt};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::runtime::Runtime;

use std::cell::RefCell;

use super::files::{Offer, Shelf};
use super::link::ALPN;
use super::pair::Between;
use super::paired::Paired;
use super::wire::{Frame, Head};
use super::*;

/// How long anything is waited for.
const PATIENCE: Duration = Duration::from_secs(20);

/// A device as its app has it: an install of its own, which nothing of
/// leaves this computer. It is found by nobody, but told where others are.
struct Side {
    link: Link,
    events: Receiver<Event>,
    at: Address,
    devices: Vec<Device>,
}

/// Where a device keeps what outlasts its app.
struct Install {
    folder: TempDir,
    /// Whose files are taken as it is opened.
    takes: RefCell<Vec<DeviceId>>,
    free: Arc<AtomicU64>,
}

impl Install {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("Music")).unwrap();
        Self {
            folder,
            takes: RefCell::default(),
            free: Arc::new(AtomicU64::new(u64::MAX)),
        }
    }

    fn music(&self) -> PathBuf {
        self.folder.path().join("Music")
    }

    fn arriving(&self) -> PathBuf {
        self.folder.path().join("sync/arriving")
    }

    fn song(&self, name: &str, bytes: &[u8]) -> Outgoing {
        let path = self.music().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        Outgoing {
            file: 1,
            path,
            name: parts(Path::new(name)),
        }
    }

    /// Has it paired with `device` before its app is opened.
    fn knows(&self, device: DeviceId) {
        let mut paired = Paired::load(&self.folder.path().join("sync")).unwrap();
        paired.keep(device, "Other").unwrap();
        self.takes.borrow_mut().push(device);
    }

    fn opens(&self, name: &str) -> Side {
        self.opens_with(name, Some(self.music()))
    }

    fn opens_with(&self, name: &str, into: Option<PathBuf>) -> Side {
        let (link, events) = self.links();
        link.send(Command::Open {
            name: name.to_owned(),
            into,
        });
        let opened = events.recv_timeout(PATIENCE).expect("told in time");
        let Event::Opened(at) = opened else {
            panic!("not opened: {opened:?}");
        };
        for from in self.takes.borrow().iter().copied() {
            link.send(Command::Take { from, takes: true });
        }
        Side {
            link,
            events,
            at: at[0],
            devices: Vec::new(),
        }
    }

    fn links(&self) -> (Link, Receiver<Event>) {
        let (tell, events) = channel();
        let free = Arc::clone(&self.free);
        let setting = Setting {
            home: self.folder.path().to_path_buf(),
            free: Arc::new(move |_| Ok(free.load(Ordering::Relaxed))),
            alone: true,
        };
        (Link::spawn_with(setting, move |event| tell.send(event).is_ok()), events)
    }

    /// What arrived in part and is not in the library.
    fn left(&self) -> Vec<PathBuf> {
        let folders = fs::read_dir(self.arriving()).into_iter().flatten().flatten();
        let files = folders.flat_map(|folder| fs::read_dir(folder.path()).unwrap().flatten());
        files.map(|file| file.path()).collect()
    }
}

impl Side {
    fn send(&self, command: Command) {
        self.link.send(command);
    }

    fn id(&self) -> DeviceId {
        self.at.id
    }

    /// What `is` makes of the first event it makes something of.
    fn until<T>(&mut self, what: &str, mut is: impl FnMut(&Event) -> Option<T>) -> T {
        let mut before = Vec::new();
        loop {
            let Ok(event) = self.events.recv_timeout(PATIENCE) else {
                panic!("{what}: not in time, but {before:#?}");
            };
            if let Event::Devices(devices) = &event {
                self.devices.clone_from(devices);
            }
            if let Some(is) = is(&event) {
                return is;
            }
            before.push(event);
        }
    }

    fn until_ready(&mut self, other: DeviceId) -> Abilities {
        self.until("the other is ready", |event| match event {
            Event::Devices(devices) => {
                devices.iter().find(|device| device.id == other).and_then(|device| device.ready)
            }
            _ => None,
        })
    }

    /// Everything that is told of the file until it is done, or done for.
    fn until_over(&mut self, way: Way) -> Vec<Step> {
        let mut steps = Vec::new();
        self.until("the file is over", |event| {
            if let Event::File { way: of, step, .. } = event
                && *of == way
            {
                steps.push(step.clone());
                return matches!(step, Step::Done { .. } | Step::Failed(_)).then_some(());
            }
            None
        });
        steps
    }

    fn shows(&mut self) -> String {
        self.send(Command::ShowCode);
        self.until("a code", |event| match event {
            Event::Code { digits, lasts } => {
                assert!(!lasts.is_zero());
                Some(digits.clone())
            }
            _ => None,
        })
    }

    fn types(&self, code: &str, of: DeviceId) {
        self.send(Command::Pair {
            device: of,
            code: code.to_owned(),
        });
    }

    fn until_unpaired(&mut self) -> Unpaired {
        self.until("the pairing fails", |event| match event {
            Event::Unpaired { why, .. } => Some(*why),
            Event::Paired(_) => panic!("paired"),
            _ => None,
        })
    }

    fn until_paired(&mut self) -> DeviceId {
        self.until("paired", |event| match event {
            Event::Paired(device) => Some(*device),
            Event::Unpaired { why, .. } => panic!("not paired: {why:?}"),
            _ => None,
        })
    }

    /// Ends the app, and tells what it told last.
    fn ends(self) {
        self.link.finish();
        let last = self.events.iter().last();
        assert_eq!(last, Some(Event::Closed(None)));
    }
}

/// Two installs that know each other, open and ready.
fn paired() -> (Install, Side, Install, Side) {
    let (one, other) = (Install::new(), Install::new());
    let ids = [&one, &other].map(|install| {
        let side = install.opens("Not yet");
        let id = side.id();
        side.ends();
        id
    });
    one.knows(ids[1]);
    other.knows(ids[0]);
    let (mut a, mut b) = (one.opens("Computer"), other.opens("Phone"));
    a.send(Command::Dial(b.at));
    b.send(Command::Dial(a.at));
    a.until_ready(b.id());
    b.until_ready(a.id());
    (one, a, other, b)
}

/// Bytes that differ from place to place.
fn bytes(length: usize) -> Vec<u8> {
    (0..length as u64).map(|at| (at.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56) as u8).collect()
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// A device that says what a test has it say: another version, a broken
/// one, or one that means no good.
struct Peer {
    runtime: Runtime,
    endpoint: Endpoint,
}

/// A connection of its, and the stream both speak on.
struct Talks {
    connection: Connection,
    send: SendStream,
    recv: RecvStream,
}

impl Peer {
    fn new(seed: u8) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let endpoint = runtime.block_on(async {
            Endpoint::builder(presets::Minimal)
                .relay_mode(RelayMode::Disabled)
                .secret_key(iroh::SecretKey::from_bytes(&[seed; 32]))
                .alpns(vec![ALPN.to_vec()])
                .clear_ip_transports()
                .bind_addr("127.0.0.1:0")
                .unwrap()
                .bind()
                .await
                .unwrap()
        });
        Self { runtime, endpoint }
    }

    fn id(&self) -> DeviceId {
        self.endpoint.id().into()
    }

    fn at(&self) -> Address {
        Address {
            id: self.id(),
            at: self.endpoint.bound_sockets()[0],
        }
    }

    fn wait<T>(&self, doing: impl Future<Output = T>) -> T {
        self.runtime.block_on(async {
            tokio::time::timeout(PATIENCE, doing).await.expect("in time")
        })
    }

    fn connect(&self, to: Address) -> Connection {
        let id = EndpointId::from_bytes(&to.id.0).unwrap();
        let to = EndpointAddr::new(id).with_ip_addr(to.at);
        self.wait(self.endpoint.connect(to, ALPN)).unwrap()
    }

    /// Connects and says hello: what the other says to it is read.
    fn greets(&self, to: Address) -> Talks {
        let connection = self.connect(to);
        let (send, recv) = self.wait(connection.open_bi()).unwrap();
        let mut talks = Talks {
            connection,
            send,
            recv,
        };
        self.says(&mut talks, &Frame::Hello { name: "Peer".to_owned() });
        assert!(matches!(self.hears(&mut talks), Some(Frame::Hello { .. })));
        talks
    }

    /// As a paired device does until both are ready.
    fn opens(&self, to: Address) -> Talks {
        let mut talks = self.greets(to);
        assert!(matches!(self.hears(&mut talks), Some(Frame::Open(_))));
        self.says(&mut talks, &Frame::Open(Abilities { receives: true }));
        talks
    }

    fn says(&self, talks: &mut Talks, frame: &Frame) {
        self.writes(&mut talks.send, &frame.written());
    }

    fn writes(&self, stream: &mut SendStream, bytes: &[u8]) {
        self.wait(stream.write_all(bytes)).unwrap();
    }

    fn hears(&self, talks: &mut Talks) -> Option<Frame> {
        let body = self.wait(async {
            let mut head = [0; 4];
            talks.recv.read_exact(&mut head).await.ok()?;
            let mut body = vec![0; u32::from_be_bytes(head) as usize];
            talks.recv.read_exact(&mut body).await.ok()?;
            Some(body)
        })?;
        Some(Frame::read(&body).expect("a frame"))
    }

    /// Why the other closed the connection.
    fn closed(&self, connection: &Connection) -> u64 {
        match self.wait(connection.closed()) {
            ConnectionError::ApplicationClosed(closed) => closed.error_code.into_inner(),
            other => panic!("not closed by the other: {other:?}"),
        }
    }

    /// Sends the first `length` bytes of what a file's stream is.
    fn streams(&self, talks: &Talks, file: u32, from: u64, sent: &[u8]) -> SendStream {
        let mut stream = self.wait(talks.connection.open_uni()).unwrap();
        // In one go: a stream of no use may be stopped after its first bytes.
        self.writes(&mut stream, &[&Head::File { file, from }.written()[..], sent].concat());
        stream
    }
}

/// A file as a peer offers it.
fn offer(file: u32, name: &[&str], size: usize) -> Offer {
    Offer {
        file,
        of: file,
        name: name.iter().map(|part| (*part).to_owned()).collect(),
        size: size as u64,
        modified: 7,
    }
}

fn offered(offer: &Offer) -> Frame {
    Frame::Offer {
        file: offer.file,
        of: offer.of,
        name: offer.name.clone(),
        size: offer.size,
        modified: offer.modified,
    }
}

const STRANGER: u64 = 2;
const UNFIT: u64 = 4;

// Pairing.

#[test]
fn two_devices_pair_over_a_code_and_know_each_other_after_a_restart() {
    // Whichever of the two knows where the other is, and so dials.
    for (typing_dials, showing_dials) in [(true, false), (false, true), (true, true)] {
        let (one, other) = (Install::new(), Install::new());
        let mut shows = one.opens("Com\u{202e}puter");
        let mut types = other.opens_with("Phone", None);
        if typing_dials {
            types.send(Command::Dial(shows.at));
        }
        if showing_dials {
            shows.send(Command::Dial(types.at));
        }
        let code = shows.shows();
        types.types(&code, shows.id());
        assert_eq!(types.until_paired(), shows.id());
        let mut over = None;
        let with = shows.until("paired", |event| match event {
            Event::CodeOver(why) => {
                over = Some(*why);
                None
            }
            Event::Paired(device) => Some(*device),
            _ => None,
        });
        assert_eq!((with, over), (types.id(), Some(CodeOver::Used)));
        // Each says what it can, and is called what it calls itself.
        assert_eq!(types.until_ready(shows.id()), Abilities { receives: true });
        assert_eq!(shows.until_ready(types.id()), Abilities { receives: false });
        let device = &types.devices[0];
        assert_eq!((device.name.as_str(), device.paired, device.near), ("Computer", true, true));

        // The apps go, and come back at other addresses.
        let (id, before) = (shows.id(), shows.at);
        types.ends();
        shows.ends();
        let (mut shows, mut types) = (one.opens("Computer"), other.opens("Phone"));
        assert_eq!(shows.id(), id);
        assert_ne!(shows.at, before);
        types.send(Command::Dial(shows.at));
        types.until_ready(shows.id());
        shows.until_ready(types.id());
    }
}

#[test]
fn a_wrong_code_takes_a_try_and_the_last_of_them_takes_the_code() {
    let (one, other) = (Install::new(), Install::new());
    let (mut shows, mut types) = (one.opens("Computer"), other.opens("Phone"));
    types.send(Command::Dial(shows.at));
    types.types("12 34", shows.id());
    assert_eq!(types.until_unpaired(), Unpaired::NoCode);

    let code = shows.shows();
    let wrong = |code: &str| format!("{:06}", (code.parse::<u32>().unwrap() + 1) % 1_000_000);
    for left in [2, 1] {
        types.types(&wrong(&code), shows.id());
        assert_eq!(types.until_unpaired(), Unpaired::Wrong { left });
    }
    // Two wrong ones do not take the right one's place.
    types.types(&code, shows.id());
    types.until_paired();
    shows.until_paired();
    types.until_ready(shows.id());

    // Three do, and the right one is then no better.
    let third = Install::new();
    let mut types = third.opens("Another");
    types.send(Command::Dial(shows.at));
    let code = shows.shows();
    for left in [2, 1, 0] {
        types.types(&wrong(&code), shows.id());
        assert_eq!(types.until_unpaired(), Unpaired::Wrong { left });
    }
    shows.until("the code is over", |event| {
        (*event == Event::CodeOver(CodeOver::Tried)).then_some(())
    });
    // A new one is another chance.
    let code = shows.shows();
    types.types(&code, shows.id());
    types.until_paired();
}

#[test]
fn an_exchange_is_good_for_one_proof_and_a_code_for_one_device() {
    let install = Install::new();
    let mut shows = install.opens("Computer");
    let code = shows.shows();
    let (peer, other) = (Peer::new(1), Peer::new(2));
    let mut talks = peer.greets(shows.at);
    let mut others = other.greets(shows.at);
    let id = shows.id();
    let exchange = |peer: &Peer, talks: &mut Talks, code: &str| {
        let mut line = [0; 32];
        talks.connection.export_keying_material(&mut line, pair::LINE, b"").unwrap();
        let between = Between::new(peer.id(), id, &line);
        let (exchange, message) = between.typed(code);
        peer.says(talks, &Frame::Pair { message });
        let Some(Frame::Answer { message }) = peer.hears(talks) else {
            panic!("no answer");
        };
        exchange.finish(&message).unwrap()
    };
    // A second proof on one exchange is not looked at, right or wrong.
    let proving = exchange(&peer, &mut talks, &code);
    let closed = Some(Frame::Unpaired(Unpaired::Closed));
    peer.says(&mut talks, &Frame::Proof { proof: "AAAA".to_owned() });
    assert_eq!(peer.hears(&mut talks), Some(Frame::Unpaired(Unpaired::Wrong { left: 2 })));
    peer.says(&mut talks, &Frame::Proof { proof: proving.device() });
    assert_eq!(peer.hears(&mut talks), closed);

    // Nor one that was begun over the code before this one.
    let proving = exchange(&peer, &mut talks, &code);
    let code = shows.shows();
    peer.says(&mut talks, &Frame::Proof { proof: proving.device() });
    assert_eq!(peer.hears(&mut talks), closed);

    // A second device that has the code as well is late by one.
    let proving = exchange(&peer, &mut talks, &code);
    let late = exchange(&other, &mut others, &code);
    peer.says(&mut talks, &Frame::Proof { proof: proving.device() });
    let Some(Frame::Proved { proof }) = peer.hears(&mut talks) else {
        panic!("not paired");
    };
    assert!(proving.proves(&proof));
    assert_eq!(shows.until_paired(), peer.id());
    // It is told so, or only that it is nobody here any more.
    if other.wait(others.send.write_all(&Frame::Proof { proof: late.device() }.written())).is_ok() {
        let heard = other.hears(&mut others);
        assert!(heard.is_none() || heard == closed, "{heard:?}");
    }
    assert_eq!(other.closed(&others.connection), STRANGER);
    assert_eq!(shows.devices.iter().filter(|device| device.paired).count(), 0);
    shows.until("only the first is paired", |event| match event {
        Event::Devices(devices) => {
            let paired: Vec<_> = devices.iter().filter(|device| device.paired).collect();
            (paired.len() == 1).then(|| assert_eq!(paired[0].id, peer.id()))
        }
        _ => None,
    });
}

#[test]
fn a_pairing_that_is_cut_off_or_not_proven_pairs_nobody() {
    let install = Install::new();
    let mut types = install.opens("Phone");
    let peer = Peer::new(1);
    types.send(Command::Dial(peer.at()));
    let answers = |then: &dyn Fn(&mut Talks, &str)| {
        let connection = peer.wait(async { peer.endpoint.accept().await.unwrap().await.unwrap() });
        let (send, recv) = peer.wait(connection.accept_bi()).unwrap();
        let mut talks = Talks {
            connection,
            send,
            recv,
        };
        peer.says(&mut talks, &Frame::Hello { name: "Peer".to_owned() });
        assert!(matches!(peer.hears(&mut talks), Some(Frame::Hello { .. })));
        let Some(Frame::Pair { message }) = peer.hears(&mut talks) else {
            panic!("no exchange begun");
        };
        then(&mut talks, &message);
        talks
    };
    let hang_up = |talks: &Talks| talks.connection.close(VarInt::from_u32(1), b"");

    // Gone before it answers.
    types.types("123456", peer.id());
    answers(&|talks, _| hang_up(talks));
    assert_eq!(types.until_unpaired(), Unpaired::Interrupted);

    let shown = pair::Shown::new(pair::Moment::now()).unwrap();
    let id = types.id();
    let answered = |talks: &mut Talks, message: &str| {
        let mut line = [0; 32];
        talks.connection.export_keying_material(&mut line, pair::LINE, b"").unwrap();
        let between = Between::new(id, peer.id(), &line);
        let (proving, answer) = between.shown(&shown, message).unwrap();
        peer.says(talks, &Frame::Answer { message: answer });
        let Some(Frame::Proof { proof }) = peer.hears(talks) else {
            panic!("no proof");
        };
        (proving.proves_device(&proof), proving.computer())
    };

    // It answers without having shown the code that was typed, as one that
    // only calls itself what the user's own does would, and cannot prove a
    // thing.
    let other = if shown.digits() == "123456" { "654321" } else { "123456" };
    types.types(other, peer.id());
    let talks = answers(&|talks, message| {
        let (proven, proof) = answered(talks, message);
        assert!(!proven);
        peer.says(talks, &Frame::Proved { proof });
    });
    assert_eq!(types.until_unpaired(), Unpaired::Unproven);
    assert_eq!(peer.closed(&talks.connection), STRANGER);

    // Gone right after the proof: it has this device for paired by then,
    // and is told that it is not as it comes back.
    types.types(shown.digits(), peer.id());
    answers(&|talks, message| {
        assert!(answered(talks, message).0);
        hang_up(talks);
    });
    assert_eq!(types.until_unpaired(), Unpaired::Interrupted);
    assert_eq!(peer.closed(&peer.connect(types.at)), STRANGER);
    assert!(types.devices.iter().all(|device| !device.paired));
}

#[test]
fn a_code_that_was_typed_is_good_for_one_exchange_however_often_the_other_comes_back() {
    // It comes back after the proof it was given, or before it took one.
    for takes_a_proof in [true, false] {
        let install = Install::new();
        let mut types = install.opens("Phone");
        let peer = Peer::new(1);
        types.types("123456", peer.id());
        let mut talks = peer.greets(types.at);
        let Some(Frame::Pair { message }) = peer.hears(&mut talks) else {
            panic!("no exchange begun");
        };
        if takes_a_proof {
            let mut line = [0; 32];
            talks.connection.export_keying_material(&mut line, pair::LINE, b"").unwrap();
            let guess = pair::Shown::new(pair::Moment::now()).unwrap();
            let between = Between::new(types.id(), peer.id(), &line);
            let (_, answer) = between.shown(&guess, &message).unwrap();
            peer.says(&mut talks, &Frame::Answer { message: answer });
            assert!(matches!(peer.hears(&mut talks), Some(Frame::Proof { .. })));
        }
        // The line it makes takes the place of the one there is.
        let again = peer.connect(types.at);
        assert_eq!(types.until_unpaired(), Unpaired::Interrupted);
        assert_eq!(peer.closed(&again), STRANGER);
    }
}

#[test]
fn who_is_not_paired_learns_a_name_and_nothing_else() {
    let install = Install::new();
    let mut side = install.opens("Computer");
    let peer = Peer::new(1);
    // Nothing at all while no code is shown.
    let connection = peer.connect(side.at);
    assert_eq!(peer.closed(&connection), STRANGER);

    side.shows();
    let mut talks = peer.greets(side.at);
    // It is told nothing for saying that it is paired, and has nowhere to
    // send a file or a letter.
    peer.says(&mut talks, &Frame::Open(Abilities { receives: true }));
    peer.runtime.block_on(async {
        let stream = tokio::time::timeout(Duration::from_millis(500), talks.connection.open_uni());
        assert!(stream.await.is_err());
        let mut head = [0; 1];
        let heard = tokio::time::timeout(Duration::from_millis(500), talks.recv.read(&mut head));
        assert!(heard.await.is_err());
    });
    // Files it speaks of all the same end the line.
    peer.says(&mut talks, &offered(&offer(1, &["One.mp3"], 1)));
    assert_eq!(peer.closed(&talks.connection), UNFIT);
    side.send(Command::HideCode);
    side.until("the code is over", |event| {
        (*event == Event::CodeOver(CodeOver::Hidden)).then_some(())
    });
    assert_eq!(peer.closed(&peer.connect(side.at)), STRANGER);
    assert!(install.left().is_empty());
}

#[test]
fn a_device_that_is_forgotten_forgets_too() {
    // While the two are connected.
    let (one, mut a, other, mut b) = paired();
    let forgotten = |side: &mut Side| {
        side.until("forgotten", |event| match event {
            Event::Forgotten { device, by_it } => Some((*device, *by_it)),
            _ => None,
        })
    };
    a.send(Command::Forget(b.id()));
    assert_eq!(forgotten(&mut a), (b.id(), false));
    assert_eq!(forgotten(&mut b), (a.id(), true));
    a.ends();
    b.ends();
    for install in [&one, &other] {
        assert!(Paired::load(&install.folder.path().join("sync")).unwrap().all().is_empty());
    }

    // While the other is away: it learns it as it comes back.
    let (one, mut a, other, b) = paired();
    let id = b.id();
    b.ends();
    let shelf = Shelf::new(one.arriving(), None, Arc::new(place::free));
    let partial = shelf.path(id, &offer(1, &["One.mp3"], 9));
    fs::create_dir_all(partial.parent().unwrap()).unwrap();
    fs::write(&partial, b"part").unwrap();
    a.send(Command::Forget(id));
    assert_eq!(forgotten(&mut a), (id, false));
    // What had come of its files is of no more use.
    assert!(!partial.exists());
    let mut b = other.opens("Phone");
    b.send(Command::Dial(a.at));
    assert_eq!(forgotten(&mut b), (a.id(), true));
}

#[test]
fn one_install_syncs_in_one_app_at_a_time() {
    let install = Install::new();
    let side = install.opens("Computer");
    let (link, events) = install.links();
    link.send(Command::Open {
        name: "Computer".to_owned(),
        into: None,
    });
    let told = events.recv_timeout(PATIENCE).unwrap();
    assert!(matches!(told, Event::Closed(Some(_))), "{told:?}");
    side.ends();
    link.send(Command::Open {
        name: "Computer".to_owned(),
        into: None,
    });
    assert!(matches!(events.recv_timeout(PATIENCE), Ok(Event::Opened(_))));
}

#[test]
fn of_two_lines_both_ends_keep_the_same() {
    let [low, high] = [DeviceId([1; 32]), DeviceId([2; 32])];
    for (first, second) in [(low, high), (high, low), (low, low), (high, high)] {
        // Each end tells of a line whether it dialed it itself.
        let stays = |me: DeviceId, other: DeviceId, there: DeviceId, new: DeviceId| {
            if link::replaces(me, other, there == me, new == me) { new } else { there }
        };
        // They may come to know of the two in another order.
        let kept: HashSet<DeviceId> = [
            stays(low, high, first, second),
            stays(high, low, first, second),
            stays(low, high, second, first),
            stays(high, low, second, first),
        ]
        .into();
        assert_eq!(kept.len(), 1, "{first:?} then {second:?}");
    }
}

#[test]
fn an_address_is_read_as_it_was_written() {
    let id: DeviceId = iroh::SecretKey::from_bytes(&[7; 32]).public().into();
    let address = Address {
        id,
        at: "192.168.1.7:41234".parse().unwrap(),
    };
    assert_eq!(Address::read(&format!(" {address}\n")), Some(address));
    let written = address.to_string();
    for wrong in [
        "",
        "192.168.1.7:41234",
        &written.replace(':', ";"),
        &written.replace("618sync1", "618sync2"),
        &written.replace('@', "a@"),
        "618sync1-@192.168.1.7:1",
    ] {
        assert_eq!(Address::read(wrong), None, "{wrong}");
    }
}

// Files.

#[test]
fn songs_cross_either_way_and_leave_what_is_there() {
    let (one, mut a, other, mut b) = paired();
    let large = bytes(5 * 1024 * 1024 + 3);
    let song = |file: u32, install: &Install, name: &str, bytes: &[u8]| Outgoing {
        file,
        ..install.song(name, bytes)
    };
    // The other has one of the same name that is another, and one that is
    // the very same.
    other.song("A/Taken.mp3", b"mine");
    other.song("A/Same.mp3", b"same");
    let gone = song(5, &one, "A/Gone.mp3", b"gone");
    fs::remove_file(&gone.path).unwrap();
    let files = vec![
        song(1, &one, "A/B/Large.flac", &large),
        song(2, &one, "A/Taken.mp3", b"sent"),
        song(3, &one, "A/Same.mp3", b"same"),
        song(4, &one, "A/notes.txt", b"text"),
        gone,
        song(6, &one, "A/Empty.mp3", b""),
        song(7, &one, "A/One.ogg", b"o"),
    ];
    a.send(Command::Send { to: b.id(), files });
    b.send(Command::Send {
        to: a.id(),
        files: vec![song(9, &other, "Back.mp3", b"back")],
    });

    let mut over = std::collections::BTreeMap::new();
    a.until("every file is over", |event| {
        if let Event::File { way: Way::To, file, step, .. } = event
            && matches!(step, Step::Done { .. } | Step::Failed(_))
        {
            assert!(over.insert(*file, step.clone()).is_none(), "{file} is over twice");
        }
        (over.len() == 7).then_some(())
    });
    let done = |already| Step::Done { path: None, already };
    let failed = Step::Failed;
    let expected = [
        (1, done(false)),
        (2, done(false)),
        (3, done(true)),
        (4, failed(Failure::Unfit)),
        (5, failed(Failure::Unread)),
        (6, failed(Failure::Unfit)),
        (7, done(false)),
    ];
    assert_eq!(over.into_iter().collect::<Vec<_>>(), expected);
    let read = |install: &Install, name: &str| fs::read(install.music().join(name)).unwrap();
    assert!(read(&other, "A/B/Large.flac") == large);
    assert_eq!(read(&other, "A/Taken.mp3"), b"mine");
    assert_eq!(read(&other, "A/Taken (2).mp3"), b"sent");
    assert!(!other.music().join("A/Same (2).mp3").exists());
    assert!(!other.music().join("A/notes.txt").exists());
    assert_eq!(read(&other, "A/One.ogg"), b"o");
    assert!(other.left().is_empty(), "{:?}", other.left());

    b.until("the one that goes back is there", |event| match event {
        Event::File { way: Way::To, file: 9, step: Step::Done { .. }, .. } => Some(()),
        _ => None,
    });
    assert_eq!(read(&one, "Back.mp3"), b"back");

    // All of it once more: nothing is there twice.
    let again = vec![song(1, &one, "A/B/Large.flac", &large), song(2, &one, "A/Taken.mp3", b"sent")];
    a.send(Command::Send { to: b.id(), files: again });
    for _ in 0..2 {
        assert_eq!(a.until_over(Way::To).pop(), Some(done(true)));
    }
    assert!(!other.music().join("A/Taken (3).mp3").exists());
}

#[test]
fn a_file_for_a_device_that_is_not_paired_is_told_to_fail_at_once() {
    let install = Install::new();
    let mut side = install.opens("Computer");
    let song = install.song("One.mp3", b"one");
    side.send(Command::Send { to: Peer::new(1).id(), files: vec![song] });
    assert_eq!(side.until_over(Way::To), [Step::Failed(Failure::Unpaired)]);
}

/// As a file deep in its folders is told by, which may come before this
/// device has read that the other knows it.
#[test]
fn a_paired_device_may_say_long_things_from_the_start() {
    let install = Install::new();
    let peer = Peer::new(1);
    install.knows(peer.id());
    let side = install.opens("Computer");
    let mut talks = peer.greets(side.at);
    assert!(matches!(peer.hears(&mut talks), Some(Frame::Open(_))));
    // Of a later version, and passed over by this one.
    let long = format!(r#"{{"is":"later","more":"{}"}}"#, "a".repeat(2 * wire::MOST_FIRST));
    let long = [&(long.len() as u32).to_be_bytes()[..], long.as_bytes()].concat();
    peer.writes(&mut talks.send, &long);
    peer.says(&mut talks, &Frame::Open(Abilities { receives: true }));
    peer.says(&mut talks, &offered(&offer(1, &["One.mp3"], 5)));
    assert_eq!(peer.hears(&mut talks), Some(Frame::Want { file: 1, from: 0 }));
}

/// Cut off at `cut` bytes, after which the app that takes the file is
/// started anew, elsewhere.
#[test]
fn a_file_that_is_cut_off_goes_on_from_the_byte_it_had_come_to() {
    let file = bytes(700_000);
    for cut in [0, 1, 262_144, 300_001, 699_999, 700_000] {
        let install = Install::new();
        let peer = Peer::new(1);
        install.knows(peer.id());
        let offer = offer(1, &["A", "One.mp3"], file.len());
        let side = install.opens("Computer");
        let mut talks = peer.opens(side.at);
        peer.says(&mut talks, &offered(&offer));
        assert_eq!(peer.hears(&mut talks), Some(Frame::Want { file: 1, from: 0 }));
        let stream = peer.streams(&talks, 1, 0, &file[..cut]);
        // All that was sent is there before the line breaks.
        let shelf = Shelf::new(install.arriving(), None, Arc::new(place::free));
        let partial = shelf.path(peer.id(), &offer);
        let begun = std::time::Instant::now();
        while fs::metadata(&partial).map_or(0, |partial| partial.len()) < cut as u64 {
            assert!(begun.elapsed() < PATIENCE);
            std::thread::sleep(Duration::from_millis(5));
        }
        talks.connection.close(VarInt::from_u32(1), b"");
        drop(stream);
        side.ends();
        assert!(!install.music().join("A/One.mp3").exists());

        let mut side = install.opens("Computer");
        let mut talks = peer.opens(side.at);
        peer.says(&mut talks, &offered(&Offer { file: 4, ..offer }));
        let from = cut as u64;
        assert_eq!(peer.hears(&mut talks), Some(Frame::Want { file: 4, from }));
        let mut stream = peer.streams(&talks, 4, from, &file[cut..]);
        peer.writes(&mut stream, &hash(&file));
        assert_eq!(peer.hears(&mut talks), Some(Frame::Have { file: 4, already: false }));
        let path = install.music().join("A/One.mp3");
        let steps = side.until_over(Way::From);
        assert_eq!(steps[1], Step::Moved(from), "{steps:?}");
        assert_eq!(steps.last(), Some(&Step::Done { path: Some(path.clone()), already: false }));
        assert!(fs::read(path).unwrap() == file);
        assert!(install.left().is_empty());
    }
}

#[test]
fn a_sender_goes_on_from_where_it_is_asked_and_never_joins_two_files() {
    let install = Install::new();
    let peer = Peer::new(1);
    install.knows(peer.id());
    let mut side = install.opens("Computer");
    let first = bytes(900_000);
    let song = install.song("One.mp3", &first);
    let mut talks = peer.opens(side.at);
    side.send(Command::Send {
        to: peer.id(),
        files: vec![song.clone()],
    });
    let hears_offer = |talks: &mut Talks| match peer.hears(talks) {
        Some(Frame::Offer { file, of, name, size, modified }) => {
            assert_eq!(of, song.file);
            assert_eq!(name, ["One.mp3"]);
            (file, size, modified)
        }
        other => panic!("not an offer: {other:?}"),
    };
    let reads = |talks: &Talks| {
        let mut stream = peer.wait(talks.connection.accept_uni()).unwrap();
        peer.wait(stream.read_to_end(2_000_000))
    };
    let (number, size, modified) = hears_offer(&mut talks);
    assert_eq!(size, 900_000);
    // The line breaks, and the file is offered on the next as it was.
    talks.connection.close(VarInt::from_u32(1), b"");
    side.until("the file waits", |event| {
        matches!(event, Event::File { step: Step::Waits, .. }).then_some(())
    });
    let mut talks = peer.opens(side.at);
    let (_, again, still) = hears_offer(&mut talks);
    assert_eq!((again, still), (size, modified));
    peer.says(&mut talks, &Frame::Want { file: number, from: 400_000 });
    let sent = reads(&talks).unwrap();
    assert!(sent[13..] == [&first[400_000..], &hash(&first)].concat());
    // What came of it was not what was sent: it goes anew, twice.
    peer.says(&mut talks, &Frame::Refuse { file: number, why: Failure::Garbled });
    let (number, ..) = hears_offer(&mut talks);

    // It changes before it is wanted: it is not sent on as the old one.
    let other = bytes(900_001);
    fs::write(&song.path, &other).unwrap();
    peer.says(&mut talks, &Frame::Want { file: number, from: 400_000 });
    assert!(reads(&talks).is_err());
    let gone = Frame::Gone { file: number, why: Failure::Changed };
    assert_eq!(peer.hears(&mut talks), Some(gone));
    // And offered as what it is now.
    let (number, size, now) = hears_offer(&mut talks);
    assert_eq!(size, 900_001);
    assert_ne!(now, modified);
    peer.says(&mut talks, &Frame::Check { file: number });
    assert_eq!(peer.hears(&mut talks), Some(Frame::Sum { file: number, hash: hash(&other) }));
    peer.says(&mut talks, &Frame::Have { file: number, already: true });
    let steps = side.until_over(Way::To);
    assert_eq!(steps.last(), Some(&Step::Done { path: None, already: true }));
}

#[test]
fn what_arrived_of_a_file_is_not_gone_on_with_once_that_changed() {
    let install = Install::new();
    let peer = Peer::new(1);
    install.knows(peer.id());
    let mut side = install.opens("Computer");
    let file = bytes(1000);
    let shelf = Shelf::new(install.arriving(), None, Arc::new(place::free));
    let old = offer(1, &["One.mp3"], file.len());
    let begins = |offer: &Offer, bytes: &[u8]| {
        let path = shelf.path(peer.id(), offer);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    };
    // The same size, written at another time; another file is left alone.
    let partial = begins(&old, &file[..600]);
    let others = begins(&offer(1, &["Two.mp3"], file.len()), &file[..5]);
    let mut talks = peer.opens(side.at);
    peer.says(&mut talks, &offered(&Offer { modified: 8, ..old.clone() }));
    assert_eq!(peer.hears(&mut talks), Some(Frame::Want { file: 1, from: 0 }));
    assert!(!partial.exists() && others.exists());
    peer.says(&mut talks, &Frame::Gone { file: 1, why: Failure::Changed });
    assert_eq!(side.until_over(Way::From).pop(), Some(Step::Failed(Failure::Changed)));

    // A file that changed and says it did not: the hash tells, and all of
    // it is wanted once more.
    let mixed = Offer { file: 2, ..old.clone() };
    begins(&mixed, &[0; 600]);
    peer.says(&mut talks, &offered(&mixed));
    assert_eq!(peer.hears(&mut talks), Some(Frame::Want { file: 2, from: 600 }));
    let rest = [&file[600..], &hash(&file)].concat();
    peer.streams(&talks, 2, 600, &rest);
    assert_eq!(peer.hears(&mut talks), Some(Frame::Want { file: 2, from: 0 }));
    let whole = [&file[..], &hash(&file)].concat();
    peer.streams(&talks, 2, 0, &whole);
    assert_eq!(peer.hears(&mut talks), Some(Frame::Have { file: 2, already: false }));
    assert!(fs::read(install.music().join("One.mp3")).unwrap() == file);

    // More of it than there is, as after a disk that was cut off too.
    let longer = offer(3, &["Three.mp3"], 10);
    begins(&longer, &file);
    peer.says(&mut talks, &offered(&longer));
    assert_eq!(peer.hears(&mut talks), Some(Frame::Want { file: 3, from: 0 }));
    // Wrong from the first byte to the last: it is not taken.
    peer.streams(&talks, 3, 0, &[&file[..10], &[0; 32]].concat());
    assert_eq!(peer.hears(&mut talks), Some(Frame::Refuse { file: 3, why: Failure::Garbled }));
    assert!(!install.music().join("Three.mp3").exists());
    assert_eq!(install.left(), [others]);
}

#[test]
fn a_disk_without_room_takes_no_file_and_what_had_come_stays() {
    let (one, mut a, other, mut b) = paired();
    let file = bytes(3000);
    let send = |a: &Side, b: &Side| {
        let files = vec![one.song("One.mp3", &file)];
        a.send(Command::Send { to: b.id(), files });
    };
    // Room for the file, but none beside it.
    other.free.store(files::KEEP_FREE + 2999, Ordering::Relaxed);
    send(&a, &b);
    assert_eq!(a.until_over(Way::To).pop(), Some(Step::Failed(Failure::Full)));
    assert_eq!(b.until_over(Way::From).pop(), Some(Step::Failed(Failure::Full)));
    assert!(!other.music().join("One.mp3").exists());
    other.free.store(files::KEEP_FREE + 3000, Ordering::Relaxed);
    send(&a, &b);
    assert!(matches!(a.until_over(Way::To).pop(), Some(Step::Done { .. })));
    b.until_over(Way::From);

    // Full in the middle of it, whatever was said before.
    #[cfg(target_os = "linux")]
    {
        let song = one.song("Two.mp3", &file);
        let metadata = fs::metadata(&song.path).unwrap();
        let shelf = Shelf::new(other.arriving(), None, Arc::new(place::free));
        let offer = Offer {
            modified: crate::library::modified_ns(&metadata),
            ..offer(1, &["Two.mp3"], file.len())
        };
        let partial = shelf.path(a.id(), &offer);
        std::os::unix::fs::symlink("/dev/full", &partial).unwrap();
        a.send(Command::Send { to: b.id(), files: vec![song] });
        assert_eq!(b.until_over(Way::From).pop(), Some(Step::Failed(Failure::Full)));
        assert_eq!(a.until_over(Way::To).pop(), Some(Step::Failed(Failure::Full)));
        assert!(fs::symlink_metadata(&partial).is_ok());
        assert!(!other.music().join("Two.mp3").exists());
    }
}

#[test]
fn a_device_that_takes_no_files_is_sent_none_and_may_send() {
    let (one, other) = (Install::new(), Install::new());
    let peer = Peer::new(1);
    one.knows(peer.id());
    let phone = one.opens_with("Phone", None);
    let mut talks = peer.opens(phone.at);
    peer.says(&mut talks, &offered(&offer(1, &["One.mp3"], 5)));
    assert_eq!(peer.hears(&mut talks), Some(Frame::Refuse { file: 1, why: Failure::Unwilling }));
    phone.ends();

    let mut computer = other.opens("Computer");
    let code = computer.shows();
    let mut phone = one.opens_with("Phone", None);
    phone.send(Command::Dial(computer.at));
    phone.types(&code, computer.id());
    computer.until_ready(phone.id());
    computer.send(Command::Take { from: phone.id(), takes: true });
    computer.send(Command::Send {
        to: phone.id(),
        files: vec![other.song("One.mp3", b"one")],
    });
    assert_eq!(computer.until_over(Way::To), [Step::Failed(Failure::Unwilling)]);
    phone.send(Command::Send {
        to: computer.id(),
        files: vec![one.song("Two.mp3", b"two")],
    });
    assert!(matches!(phone.until_over(Way::To).pop(), Some(Step::Done { .. })));
    assert_eq!(fs::read(other.music().join("Two.mp3")).unwrap(), b"two");
}

#[test]
fn a_sync_that_is_stopped_by_either_ends_on_both_and_can_be_begun_again() {
    for stops_sending in [true, false] {
        let install = Install::new();
        let peer = Peer::new(1);
        install.knows(peer.id());
        let mut side = install.opens("Computer");
        let mut talks = peer.opens(side.at);
        // One on its way in, one on its way out, one that waits.
        peer.says(&mut talks, &offered(&offer(1, &["In.mp3"], 10)));
        assert_eq!(peer.hears(&mut talks), Some(Frame::Want { file: 1, from: 0 }));
        let _stream = peer.streams(&talks, 1, 0, &[1; 4]);
        let files = ["A.mp3", "B.mp3", "C.mp3"].map(|name| install.song(name, b"out"));
        side.send(Command::Send { to: peer.id(), files: files.to_vec() });
        for _ in 0..2 {
            assert!(matches!(peer.hears(&mut talks), Some(Frame::Offer { .. })));
        }
        if stops_sending {
            side.send(Command::Stop(peer.id()));
            assert_eq!(peer.hears(&mut talks), Some(Frame::Stop));
        } else {
            peer.says(&mut talks, &Frame::Stop);
        }
        let by_it = side.until("stopped", |event| match event {
            Event::Stopped { by_it, .. } => Some(*by_it),
            _ => None,
        });
        assert_eq!(by_it, !stops_sending);
        // Whoever offered them is told so, and nothing of the third.
        let mut gone = HashSet::new();
        for _ in 0..2 {
            match peer.hears(&mut talks) {
                Some(Frame::Gone { file, why: Failure::Stopped }) => gone.insert(file),
                other => panic!("not gone: {other:?}"),
            };
        }
        assert_eq!(gone.len(), 2);

        side.send(Command::Send { to: peer.id(), files: vec![files[2].clone()] });
        let Some(Frame::Offer { file, .. }) = peer.hears(&mut talks) else {
            panic!("not offered again");
        };
        peer.says(&mut talks, &Frame::Have { file, already: false });
        assert!(matches!(side.until_over(Way::To).pop(), Some(Step::Done { .. })));
        peer.says(&mut talks, &offered(&offer(2, &["In.mp3"], 10)));
        assert!(matches!(peer.hears(&mut talks), Some(Frame::Want { file: 2, .. })));
    }
}

// What means no good.

#[test]
fn nothing_a_device_calls_a_file_leaves_the_librarys_folder() {
    let install = Install::new();
    let peer = Peer::new(1);
    install.knows(peer.id());
    let side = install.opens("Computer");
    let mut talks = peer.opens(side.at);
    let names: [(&[&str], Option<&str>); 9] = [
        (&["..", "..", "up.mp3"], Some("up.mp3")),
        (&["../../up", "a.mp3"], Some("up/a.mp3")),
        (&["/etc", "/passwd.mp3"], Some("etc/passwd.mp3")),
        (&["C:\\Windows", "b.mp3"], Some("C Windows/b.mp3")),
        (&["a", "\0/../..\\.mp3"], Some("a/Track.mp3")),
        (&[".hidden", "\u{202e}3pm.c.mp3"], Some("hidden/3pm.c.mp3")),
        (&["run.sh"], None),
        (&["x.mp3/../../run.sh"], None),
        (&["x.mp3/"], None),
    ];
    for (number, (name, at)) in (1..).zip(names) {
        peer.says(&mut talks, &offered(&offer(number, name, 1)));
        match at {
            Some(at) => {
                assert_eq!(peer.hears(&mut talks), Some(Frame::Want { file: number, from: 0 }));
                peer.streams(&talks, number, 0, &[&b"x"[..], &hash(b"x")].concat());
                assert_eq!(peer.hears(&mut talks), Some(Frame::Have { file: number, already: false }));
                assert_eq!(fs::read(install.music().join(at)).unwrap(), b"x", "{name:?}");
            }
            None => {
                let refused = Frame::Refuse { file: number, why: Failure::Unfit };
                assert_eq!(peer.hears(&mut talks), Some(refused), "{name:?}");
            }
        }
    }
    let around = fs::read_dir(install.folder.path()).unwrap().flatten();
    let around: HashSet<_> = around.map(|entry| entry.file_name()).collect();
    assert_eq!(around, ["Music", "keys", "sync"].map(Into::into).into());
}

#[test]
fn a_file_is_taken_only_while_the_app_says_so() {
    let install = Install::new();
    let peer = Peer::new(1);
    install.knows(peer.id());
    let mut side = install.opens("Computer");
    let take = |takes| Command::Take { from: peer.id(), takes };
    side.send(take(false));
    let mut talks = peer.opens(side.at);
    side.until_ready(peer.id());
    peer.says(&mut talks, &offered(&offer(1, &["One.mp3"], 5)));
    let refused = Frame::Refuse { file: 1, why: Failure::Stopped };
    assert_eq!(peer.hears(&mut talks), Some(refused));
    side.send(take(true));
    // Another word of the app's, answered once that one is taken.
    side.shows();
    peer.says(&mut talks, &offered(&offer(2, &["One.mp3"], 5)));
    assert_eq!(peer.hears(&mut talks), Some(Frame::Want { file: 2, from: 0 }));
}

#[test]
fn what_no_device_of_this_apps_sends_ends_the_line_or_is_passed_over() {
    let install = Install::new();
    let peer = Peer::new(1);
    install.knows(peer.id());
    let mut side = install.opens("Computer");
    let raw = |body: &[u8]| [&(body.len() as u32).to_be_bytes()[..], body].concat();

    // Not spoken to before it said hello, nor a frame longer than any.
    let connection = peer.connect(side.at);
    let (mut send, _recv) = peer.wait(connection.open_bi()).unwrap();
    peer.writes(&mut send, &Frame::Stop.written());
    assert_eq!(peer.closed(&connection), UNFIT);
    for long in [&u32::MAX.to_be_bytes()[..], &raw(&vec![b' '; wire::MOST_FRAME + 1])] {
        let mut talks = peer.opens(side.at);
        let _ = peer.wait(talks.send.write_all(long));
        assert_eq!(peer.closed(&talks.connection), UNFIT);
    }
    // Of one that is not known a frame is shorter still.
    side.shows();
    let stranger = Peer::new(2);
    let mut talks = stranger.greets(side.at);
    let _ = stranger.wait(talks.send.write_all(&raw(&vec![b' '; wire::MOST_FIRST + 1])));
    assert_eq!(stranger.closed(&talks.connection), UNFIT);
    side.send(Command::HideCode);

    // What does not read as a frame, and what is of no file there is.
    let mut talks = peer.opens(side.at);
    for body in [&b"{}"[..], b"\xff\xfe", b"{\"is\":\"later\"}", b"[[[[", b""] {
        peer.writes(&mut talks.send, &raw(body));
    }
    for frame in [
        Frame::Want { file: 9, from: 0 },
        Frame::Check { file: 9 },
        Frame::Sum { file: 9, hash: [0; 32] },
        Frame::Have { file: 9, already: true },
        Frame::Gone { file: 9, why: Failure::Full },
        Frame::Proof { proof: "AAAA".to_owned() },
        Frame::Hello { name: "Another".to_owned() },
    ] {
        peer.says(&mut talks, &frame);
    }
    assert_eq!(peer.hears(&mut talks), Some(Frame::Unpaired(Unpaired::Closed)));
    peer.streams(&talks, 9, 0, b"of nothing");
    let mut stream = peer.wait(talks.connection.open_uni()).unwrap();
    peer.writes(&mut stream, &[0xff; 64]);
    let mut stream = peer.wait(talks.connection.open_uni()).unwrap();
    peer.writes(&mut stream, &Head::Letter { length: u32::MAX }.written());

    // It still takes a file, though not one that is not all there is.
    peer.says(&mut talks, &offered(&offer(1, &["One.mp3"], 5)));
    assert_eq!(peer.hears(&mut talks), Some(Frame::Want { file: 1, from: 0 }));
    // From elsewhere than was asked.
    peer.streams(&talks, 1, 3, b"on");
    assert_eq!(peer.hears(&mut talks), Some(Frame::Refuse { file: 1, why: Failure::Unfit }));
    // A size there is no room for on any disk.
    install.free.store(u64::MAX - 1, Ordering::Relaxed);
    let endless = Offer { size: u64::MAX, ..offer(2, &["Two.mp3"], 0) };
    peer.says(&mut talks, &offered(&endless));
    assert_eq!(peer.hears(&mut talks), Some(Frame::Refuse { file: 2, why: Failure::Full }));

    // More on offer at once than any of them has.
    for number in 10..20 {
        let name = format!("{number}.mp3");
        let offer = offered(&offer(number, &[&name], 5));
        if peer.wait(talks.send.write_all(&offer.written())).is_err() {
            break;
        }
    }
    assert_eq!(peer.closed(&talks.connection), UNFIT);
    assert_eq!(fs::read_dir(install.music()).unwrap().count(), 0);
    // And none of it kept the next from being heard.
    peer.opens(side.at);
}

// Letters.

#[test]
fn letters_come_whole_and_in_their_order() {
    let (_one, mut a, _other, mut b) = paired();
    let letters = [bytes(3 * 1024 * 1024), Vec::new(), b"three".to_vec()];
    for letter in &letters {
        a.send(Command::Tell {
            to: b.id(),
            letter: letter.clone(),
        });
    }
    a.send(Command::Tell {
        to: b.id(),
        letter: vec![0; MOST_LETTER + 1],
    });
    b.send(Command::Tell {
        to: a.id(),
        letter: b"back".to_vec(),
    });
    let told = |event: &Event| match event {
        Event::Told { from, letter } => Some((*from, letter.to_vec())),
        _ => None,
    };
    for letter in letters {
        assert!(b.until("a letter", told) == (a.id(), letter));
    }
    assert_eq!(a.until("a letter", told), (b.id(), b"back".to_vec()));
}

#[test]
fn a_device_has_no_more_letters_here_than_are_read() {
    let install = Install::new();
    let peer = Peer::new(1);
    install.knows(peer.id());
    let mut side = install.opens("Computer");
    let mut talks = peer.opens(side.at);
    let tells = |talks: &Talks, letter: &[u8]| {
        let mut stream = peer.wait(talks.connection.open_uni()).unwrap();
        let length = letter.len() as u32;
        peer.writes(&mut stream, &[&Head::Letter { length }.written()[..], letter].concat());
        stream.finish().unwrap();
    };
    let told = |event: &Event| match event {
        Event::Told { letter, .. } => Some(letter.clone()),
        _ => None,
    };
    for letter in [b"1", b"2", b"3"] {
        tells(&talks, letter);
    }
    let first = side.until("a letter", told);
    let second = side.until("a letter", told);
    assert_eq!((&first[..], &second[..]), (&b"1"[..], &b"2"[..]));
    let none = |side: &Side| {
        let begun = std::time::Instant::now();
        while let Some(left) = Duration::from_millis(600).checked_sub(begun.elapsed()) {
            if let Ok(event) = side.events.recv_timeout(left) {
                assert!(told(&event).is_none(), "a third is held");
            }
        }
    };
    none(&side);
    // Nor for coming back on another line.
    talks = peer.opens(side.at);
    tells(&talks, b"4");
    none(&side);
    drop(first);
    assert_eq!(&side.until("the next", told)[..], b"4");
    drop(second);
}

#[test]
fn a_device_that_takes_no_letters_does_not_have_them_pile_up_here() {
    let install = Install::new();
    let peer = Peer::new(1);
    install.knows(peer.id());
    let mut side = install.opens("Computer");
    let talks = peer.opens(side.at);
    side.until_ready(peer.id());
    // The peer takes the streams in, and reads none of them.
    for _ in 0..6 {
        side.send(Command::Tell {
            to: peer.id(),
            letter: vec![0; MOST_LETTER],
        });
    }
    match peer.wait(talks.connection.closed()) {
        ConnectionError::ApplicationClosed(closed) => {
            assert_eq!(closed.error_code.into_inner(), u64::from(files::FLOODED));
        }
        // Why is said once. When that is lost, the side that closed has
        // forgotten the line by the time it is asked again, and says only
        // that: it is over all the same.
        ConnectionError::Reset => {}
        other => panic!("not closed by the other: {other:?}"),
    }
}

#[cfg(target_os = "linux")]
mod network;
