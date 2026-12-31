//! The parameters of the user's avatar that show what plays and control
//! it, under the names VRCOSC's media module gave them, so that the
//! prefabs made for that work.
//!
//! VRChat tells its parameters to whoever it finds by OSCQuery: an mDNS
//! service that says where a small web server is, which says where to send
//! them. So this takes any free port, and not the 9001 other apps share.
//! Whatever comes in is untrusted, and taken from the computer VRChat is on
//! alone.
//!
//! Ported from VRCOSC (<https://github.com/VolcanicArts/VRCOSC>, GPL-3.0).

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use serde_json::{json, Value};

use super::lock;
use super::osc::{self, Arg};
use crate::status::vrchat::Repeat;

const PREFIX: &str = "/avatar/parameters/VRCOSC/Media/";
/// What VRChat says as the user wears another avatar.
const CHANGE: &str = "/avatar/change";
/// What VRChat looks for its listeners under.
const SERVICE: &str = "_oscjson._tcp.local.";

/// How long VRChat may take to send back what it was sent.
const ECHOES: Duration = Duration::from_secs(2);
/// Two shares this close are one, as an echo goes.
const SAME: f32 = 0.01;
/// How long the app has to follow what the avatar set, before the avatar is
/// told what the app has instead: by the [`Avatar::tell`] that follows each
/// [`Heard`] a little later than this.
const FOLLOWS: Duration = Duration::from_millis(500);
/// How long a new avatar tells what its parameters rest at, which is
/// nobody's wish: the music would stop with each avatar put on. No longer
/// than [`FOLLOWS`], as the same telling puts it right.
const SETTLES: Duration = Duration::from_millis(500);

/// The longest datagram read, and the longest request.
const MOST_READ: usize = 2048;
/// How long a request may take to come.
const REQUEST_TIME: Duration = Duration::from_millis(500);
/// What Windows calls a datagram longer than what it is read into
/// (`WSAEMSGSIZE`); elsewhere the rest of one is just left out.
const TOO_LONG: i32 = 10040;
/// How long to leave a socket that fails alone.
const RETRY: Duration = Duration::from_millis(200);
/// How long the end of the announcement, or of a thread, is waited for.
const ENDS: Duration = Duration::from_secs(1);

/// What the parameters are to say.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct State {
    pub(super) playing: bool,
    pub(super) shuffled: bool,
    pub(super) repeat: Repeat,
    /// 0 to 1, as is the position.
    pub(super) volume: f32,
    pub(super) position: f32,
}

/// What was heard of the avatar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Heard {
    Play(bool),
    Next,
    Previous,
    Shuffle(bool),
    Repeat(Repeat),
    /// 0 to 1.
    Volume(f32),
    /// To this share of the song, 0 to 1.
    Seek(f32),
    /// The avatar is another: it is to be told the whole [`State`] again.
    Changed,
}

/// Tells the avatar, and is told by it, until it is dropped.
pub(super) struct Avatar {
    shared: Arc<Shared>,
    vrchat: SocketAddr,
    /// Where VRChat is told to send to.
    told: SocketAddr,
    /// The port the web server answers on.
    query_port: u16,
    threads: Vec<JoinHandle<()>>,
    daemon: Option<ServiceDaemon>,
}

/// What the threads and [`Avatar`] have in common.
struct Shared {
    socket: UdpSocket,
    link: Mutex<Link>,
    closing: AtomicBool,
}

impl Shared {
    fn is_closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }
}

impl Avatar {
    /// Announces this app to the VRChat at `vrchat`, and passes on what its
    /// avatar tells.
    pub(super) fn start(
        vrchat: SocketAddr,
        heard: impl Fn(Heard) + Send + 'static,
    ) -> io::Result<Self> {
        let mut avatar = Self::unannounced(vrchat, heard)?;
        avatar.announce().map_err(io::Error::other)?;
        Ok(avatar)
    }

    /// All of [`Self::start`] but what other computers would notice.
    fn unannounced(
        vrchat: SocketAddr,
        heard: impl Fn(Heard) + Send + 'static,
    ) -> io::Result<Self> {
        let any = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
        let own = if vrchat.ip().is_loopback() {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            // Nothing is sent: the system says which way it would go.
            let probe = UdpSocket::bind((any, 0))?;
            probe.connect(vrchat)?;
            probe.local_addr()?.ip()
        };
        // Not bound to an address of a network, which may go: the threads
        // are woken over the loopback one.
        let socket = UdpSocket::bind((if own.is_loopback() { own } else { any }, 0))?;
        let told = SocketAddr::new(own, socket.local_addr()?.port());
        // On every network even for a VRChat on this computer: mDNS tells it
        // this computer's address there ([`Self::announce`]).
        let listener = TcpListener::bind((any, 0))?;
        let query_port = listener.local_addr()?.port();
        let shared = Arc::new(Shared {
            socket,
            link: Mutex::default(),
            closing: AtomicBool::new(false),
        });
        let mut avatar = Self {
            shared: shared.clone(),
            vrchat,
            told,
            query_port,
            threads: Vec::with_capacity(2),
            daemon: None,
        };
        let hears = shared.clone();
        avatar.threads.push(
            thread::Builder::new()
                .name("vrchat-avatar".to_owned())
                .spawn(move || hear(&hears, vrchat.ip(), heard))?,
        );
        avatar.threads.push(
            thread::Builder::new()
                .name("vrchat-query".to_owned())
                .spawn(move || serve(&listener, &shared, vrchat.ip(), told))?,
        );
        Ok(avatar)
    }

    /// Has VRChat find the web server.
    fn announce(&mut self) -> Result<(), mdns_sd::Error> {
        #[allow(clippy::assertions_on_constants, reason = "it is one or the other when built")]
        {
            assert!(!cfg!(test), "a test tells of itself on a real network");
        }
        let daemon = self.daemon.insert(ServiceDaemon::new()?);
        daemon.disable_interface(IfKind::IPv6)?;
        // Of its own at each start: VRChat may hold on to a name, and to
        // the port it first had, and another computer here may run this too.
        let label = format!("618-Player-{}", self.query_port);
        let service = |ip: &str| {
            let host = format!("{label}.local.");
            ServiceInfo::new(SERVICE, &label, &host, ip, self.query_port, &[("txtvers", "1")][..])
        };
        // VRChat asks on every network but the loopback one, also for what
        // is on its own computer, and mDNS tells on a network only of
        // addresses there. So it is told this computer's on each; the web
        // server then says to send to the loopback one.
        daemon.register(if self.told.ip().is_loopback() {
            service("")?.enable_addr_auto()
        } else {
            service(&self.told.ip().to_string())?
        })
    }

    /// Tells the avatar what of `state` it was not told yet. What the avatar
    /// set less than [`FOLLOWS`] ago is left as it is, for the app to follow:
    /// this is to be called once more after that.
    pub(super) fn tell(&mut self, state: State) {
        lock(&self.shared.link).tell(state, Instant::now(), |parameter, arg| {
            let message = osc::message(parameter.address(), &[arg]);
            // One that did not go is still to be told.
            self.shared.socket.send_to(&message, self.vrchat).is_ok()
        });
    }

    /// The avatar knows nothing any more: the next [`Self::tell`] tells it
    /// everything, but what it set itself less than [`FOLLOWS`] ago.
    pub(super) fn forget(&mut self) {
        lock(&self.shared.link).forget();
    }
}

impl Drop for Avatar {
    fn drop(&mut self) {
        self.shared.closing.store(true, Ordering::Release);
        if let Some(daemon) = self.daemon.take() {
            // It says goodbye before it ends.
            match daemon.shutdown() {
                Ok(ended) => drop(ended.recv_timeout(ENDS)),
                Err(error) => eprintln!("VRChat: the announcement did not end: {error}"),
            }
        }
        // Each thread waits for its socket: something comes, and it ends.
        let home = |port| SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let _ = self.shared.socket.send_to(&[], home(self.told.port()));
        let _ = TcpStream::connect_timeout(&home(self.query_port), ENDS);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// The parameters that are told, by their place in [`Link::known`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Parameter {
    Play,
    Shuffle,
    Repeat,
    Volume,
    Position,
}

impl Parameter {
    const ALL: [Self; 5] =
        [Self::Play, Self::Shuffle, Self::Repeat, Self::Volume, Self::Position];

    const fn address(self) -> &'static str {
        match self {
            Self::Play => "/avatar/parameters/VRCOSC/Media/Play",
            Self::Shuffle => "/avatar/parameters/VRCOSC/Media/Shuffle",
            Self::Repeat => "/avatar/parameters/VRCOSC/Media/Repeat",
            Self::Volume => "/avatar/parameters/VRCOSC/Media/Volume",
            Self::Position => "/avatar/parameters/VRCOSC/Media/Position",
        }
    }

    /// How far off the avatar may be without being told. The app's volume is
    /// in whole percents, and an avatar's is finer.
    const fn slack(self) -> f32 {
        match self {
            Self::Volume => 0.006,
            _ => 0.0,
        }
    }

    /// Its value in `state`: as a number, to be compared, and as it is sent.
    fn of(self, state: State) -> (f32, Arg<'static>) {
        let share = |share| (share, Arg::Float(share));
        let is = |is: bool| (f32::from(u8::from(is)), Arg::Bool(is));
        match self {
            Self::Play => is(state.playing),
            Self::Shuffle => is(state.shuffled),
            Self::Repeat => (f32::from(state.repeat as u8), Arg::Int(state.repeat as i32)),
            Self::Volume => share(state.volume),
            Self::Position => share(state.position),
        }
    }
}

/// What is known of one parameter of the avatar.
#[derive(Debug, Default)]
struct Known {
    /// What it is there, as far as that was told or heard.
    value: Option<f32>,
    /// When the avatar last set it itself.
    wished: Option<Instant>,
    /// What was sent and did not come back yet, the oldest first.
    sent: VecDeque<(f32, Instant)>,
}

impl Known {
    fn drop_old(&mut self, now: Instant) {
        while self.sent.front().is_some_and(|(_, at)| now.duration_since(*at) > ECHOES) {
            self.sent.pop_front();
        }
    }

    /// Whether `value`, which was heard, is what was sent coming back.
    /// Something sent before it that did not come is not waited for.
    fn is_echo(&mut self, value: f32, now: Instant) -> bool {
        self.drop_old(now);
        let Some(at) = self.sent.iter().position(|(sent, _)| (sent - value).abs() <= SAME) else {
            self.value = Some(value);
            return false;
        };
        let (sent, _) = self.sent[at];
        self.sent.drain(..=at);
        if self.sent.is_empty() {
            self.value = Some(sent);
        }
        true
    }
}

/// What is known of the avatar.
#[derive(Debug, Default)]
struct Link {
    known: [Known; Parameter::ALL.len()],
    /// The user holds the position, and where, once that was heard.
    seeking: Option<Option<f32>>,
    /// When the avatar became another.
    changed: Option<Instant>,
}

impl Link {
    fn forget(&mut self) {
        for known in &mut self.known {
            *known = Known { wished: known.wished, ..Known::default() };
        }
    }

    /// Has `send` send what of `state` the avatar does not know.
    fn tell(&mut self, state: State, now: Instant, send: impl Fn(Parameter, Arg<'_>) -> bool) {
        for parameter in Parameter::ALL {
            if parameter == Parameter::Position && self.seeking.is_some() {
                continue;
            }
            let (value, arg) = parameter.of(state);
            let known = &mut self.known[parameter as usize];
            let is_known = known.value.is_some_and(|known| (known - value).abs() <= parameter.slack());
            let is_followed = known.wished.is_some_and(|at| now.duration_since(at) < FOLLOWS);
            if !is_known && !is_followed && send(parameter, arg) {
                known.drop_old(now);
                known.value = Some(value);
                known.sent.push_back((value, now));
            }
        }
    }

    /// What `datagram` asks for, if anything.
    fn hear(&mut self, datagram: &[u8], now: Instant) -> Option<Heard> {
        // An avatar tells hundreds of others a second.
        if !datagram.starts_with(PREFIX.as_bytes()) {
            if !datagram.starts_with(CHANGE.as_bytes()) || osc::read(datagram)?.0 != CHANGE {
                return None;
            }
            *self = Self { changed: Some(now), ..Self::default() };
            return Some(Heard::Changed);
        }
        let (address, arg) = osc::read(datagram)?;
        match (address.strip_prefix(PREFIX)?, arg?) {
            ("Play", Arg::Bool(plays)) => {
                self.is_wish(Parameter::Play, f32::from(u8::from(plays)), now).then_some(Heard::Play(plays))
            }
            ("Shuffle", Arg::Bool(shuffles)) => self
                .is_wish(Parameter::Shuffle, f32::from(u8::from(shuffles)), now)
                .then_some(Heard::Shuffle(shuffles)),
            ("Repeat", Arg::Int(repeat)) => {
                let repeat = match repeat {
                    0 => Repeat::Off,
                    1 => Repeat::One,
                    2 => Repeat::All,
                    _ => return None,
                };
                self.is_wish(Parameter::Repeat, f32::from(repeat as u8), now)
                    .then_some(Heard::Repeat(repeat))
            }
            ("Volume", Arg::Float(volume)) => {
                let volume = share(volume)?;
                self.is_wish(Parameter::Volume, volume, now).then_some(Heard::Volume(volume))
            }
            ("Position", Arg::Float(position)) => {
                let position = share(position)?;
                let is_echo = self.known[Parameter::Position as usize].is_echo(position, now);
                if let Some(target) = self.seeking.as_mut().filter(|_| !is_echo) {
                    *target = Some(position);
                }
                None
            }
            ("Seeking", Arg::Bool(true)) => {
                self.seeking.get_or_insert(None);
                None
            }
            ("Seeking", Arg::Bool(false)) => {
                let target = self.seeking.take()??;
                self.known[Parameter::Position as usize].wished = Some(now);
                Some(Heard::Seek(target))
            }
            ("Next", Arg::Bool(true)) => (!self.settles(now)).then_some(Heard::Next),
            ("Previous", Arg::Bool(true)) => (!self.settles(now)).then_some(Heard::Previous),
            _ => None,
        }
    }

    /// Whether the user set `parameter` to `value` on the avatar.
    fn is_wish(&mut self, parameter: Parameter, value: f32, now: Instant) -> bool {
        let settles = self.settles(now);
        let known = &mut self.known[parameter as usize];
        if known.is_echo(value, now) || settles {
            return false;
        }
        known.wished = Some(now);
        true
    }

    fn settles(&self, now: Instant) -> bool {
        self.changed.is_some_and(|at| now.duration_since(at) < SETTLES)
    }
}

/// `heard` as a share, 0 to 1; none of what is no number.
fn share(heard: f32) -> Option<f32> {
    heard.is_finite().then(|| heard.clamp(0.0, 1.0))
}

/// Passes on what comes from `vrchat`, until the end.
fn hear(shared: &Shared, vrchat: IpAddr, heard: impl Fn(Heard)) {
    let mut datagram = [0; MOST_READ];
    loop {
        let came = shared.socket.recv_from(&mut datagram);
        if shared.is_closing() {
            return;
        }
        match came {
            Ok((length, from)) if from.ip() == vrchat => {
                let asks = lock(&shared.link).hear(&datagram[..length], Instant::now());
                if let Some(asks) = asks {
                    heard(asks);
                }
            }
            Ok(_) => {}
            // Windows says so of something sent before, with VRChat not on.
            Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
            Err(error) if error.raw_os_error() == Some(TOO_LONG) => {}
            Err(_) => thread::sleep(RETRY),
        }
    }
}

/// Answers VRChat's requests, one after another, until the end.
fn serve(listener: &TcpListener, shared: &Shared, vrchat: IpAddr, told: SocketAddr) {
    loop {
        let came = listener.accept();
        if shared.is_closing() {
            return;
        }
        match came {
            Ok((stream, from)) => {
                let is_vrchats = if vrchat.is_loopback() {
                    stream.local_addr().is_ok_and(|own| own.ip() == from.ip())
                } else {
                    from.ip() == vrchat
                };
                if is_vrchats {
                    // Who asks badly, or went, gets no answer.
                    let _ = answer(stream, told);
                }
            }
            Err(_) => thread::sleep(RETRY),
        }
    }
}

/// Answers the one request `stream` is for.
fn answer(mut stream: TcpStream, told: SocketAddr) -> io::Result<()> {
    let until = Instant::now() + REQUEST_TIME;
    let mut request = [0; MOST_READ];
    let mut length = 0;
    while !request[..length].windows(4).any(|end| end == b"\r\n\r\n") {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        // Nothing is read either once the request is too long.
        match stream.read(&mut request[length..])? {
            0 => return Err(ErrorKind::InvalidData.into()),
            read => length += read,
        }
    }
    let (status, body) = match asked(&request[..length]) {
        Some(target) => match told_of(target, told) {
            Some(body) => ("200 OK", body.to_string()),
            None => ("404 Not Found", String::new()),
        },
        None => ("405 Method Not Allowed", String::new()),
    };
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Pragma: no-cache\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.set_write_timeout(Some(REQUEST_TIME))?;
    stream.write_all(answer.as_bytes())
}

/// What `request` is to get.
fn asked(request: &[u8]) -> Option<&str> {
    let line = request.split(|byte| *byte == b'\r').next()?;
    std::str::from_utf8(line).ok()?.strip_prefix("GET ")?.split(' ').next()
}

/// The OSCQuery answer for `target`: who listens at `told`, or to what.
fn told_of(target: &str, told: SocketAddr) -> Option<Value> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if query.contains("HOST_INFO") {
        return Some(json!({
            "NAME": "618 Player",
            "OSC_IP": told.ip().to_string(),
            "OSC_PORT": told.port(),
            "OSC_TRANSPORT": "UDP",
            "EXTENSIONS": {
                "ACCESS": false,
                "VALUE": false,
                "RANGE": false,
                "DESCRIPTION": false,
                "TAGS": false,
                "EXTENDED_TYPE": false,
                "UNIT": false,
                "CRITICAL": false,
                "CLIPMODE": false,
                "OVERLOADS": false,
                "LISTEN": false,
                "PATH_CHANGED": false,
            },
        }));
    }
    // VRChat sends all it has to whoever has any address of its own here,
    // and nothing to who has none.
    (path == "/").then(|| {
        json!({
            "FULL_PATH": "/",
            "CONTENTS": {
                "avatar": {
                    "FULL_PATH": "/avatar",
                    "CONTENTS": {
                        "change": {
                            "FULL_PATH": CHANGE,
                            "TYPE": "s",
                            "ACCESS": 2,
                            "VALUE": [""],
                        },
                    },
                },
            },
        })
    })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver, TryRecvError};

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);
    const STATE: State =
        State { playing: true, shuffled: false, repeat: Repeat::Off, volume: 0.5, position: 0.25 };

    fn parameter(name: &str, arg: Arg<'_>) -> Vec<u8> {
        osc::message(&format!("{PREFIX}{name}"), &[arg])
    }

    /// What is sent of `state` at `now`.
    fn sent(link: &mut Link, state: State, now: Instant) -> Vec<Parameter> {
        let sent = std::cell::RefCell::new(Vec::new());
        link.tell(state, now, |parameter, _| {
            sent.borrow_mut().push(parameter);
            true
        });
        sent.into_inner()
    }

    /// A VRChat on this computer, and what its avatar told.
    fn started() -> (UdpSocket, Avatar, Receiver<Heard>) {
        let vrchat = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        vrchat.set_read_timeout(Some(WAIT)).unwrap();
        let (tells, heard) = mpsc::channel();
        let avatar = Avatar::unannounced(vrchat.local_addr().unwrap(), move |heard| {
            let _ = tells.send(heard);
        });
        (vrchat, avatar.unwrap(), heard)
    }

    fn get(avatar: &Avatar, request: &str) -> (String, String) {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, avatar.query_port)).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        (head.to_owned(), body.to_owned())
    }

    #[test]
    fn vrchat_is_told_where_to_send_and_that_all_is_wanted() {
        let (_vrchat, avatar, _heard) = started();
        let (head, body) = get(&avatar, "GET /?HOST_INFO HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        assert!(head.contains(&format!("Content-Length: {}\r\n", body.len())), "{head}");
        let info: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(info["NAME"], "618 Player");
        assert_eq!(info["OSC_IP"], "127.0.0.1");
        assert_eq!(info["OSC_PORT"], avatar.shared.socket.local_addr().unwrap().port());
        assert_eq!(info["OSC_TRANSPORT"], "UDP");

        let (_, body) = get(&avatar, "GET / HTTP/1.1\r\n\r\n");
        let root: Value = serde_json::from_str(&body).unwrap();
        let change = &root["CONTENTS"]["avatar"]["CONTENTS"]["change"];
        assert_eq!(change["FULL_PATH"], "/avatar/change");
        assert_eq!(change["ACCESS"], 2);

        assert!(get(&avatar, "GET /else HTTP/1.1\r\n\r\n").0.starts_with("HTTP/1.1 404"));
        assert!(get(&avatar, "POST / HTTP/1.1\r\n\r\n").0.starts_with("HTTP/1.1 405"));
    }

    #[test]
    fn the_avatar_and_the_app_tell_each_other() {
        let (vrchat, mut avatar, heard) = started();
        avatar.tell(STATE);
        let mut datagram = [0; MOST_READ];
        let mut got = Vec::new();
        for _ in Parameter::ALL {
            let (length, from) = vrchat.recv_from(&mut datagram).unwrap();
            assert_eq!(from, avatar.told);
            let (address, arg) = osc::read(&datagram[..length]).unwrap();
            got.push((address.to_owned(), format!("{:?}", arg.unwrap())));
            // As VRChat does.
            vrchat.send_to(&datagram[..length], avatar.told).unwrap();
        }
        let expected = [
            ("Play", Arg::Bool(true)),
            ("Shuffle", Arg::Bool(false)),
            ("Repeat", Arg::Int(0)),
            ("Volume", Arg::Float(0.5)),
            ("Position", Arg::Float(0.25)),
        ]
        .map(|(name, arg)| (format!("{PREFIX}{name}"), format!("{arg:?}")));
        assert_eq!(got, expected);

        vrchat.send_to(&parameter("Play", Arg::Bool(false)), avatar.told).unwrap();
        vrchat.send_to(&osc::message(CHANGE, &[Arg::Text("avtr_1")]), avatar.told).unwrap();
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::Play(false)));
        assert_eq!(heard.recv_timeout(WAIT), Ok(Heard::Changed));
    }

    #[test]
    fn only_the_computer_vrchat_is_on_is_heard() {
        let (tells, heard) = mpsc::channel();
        let avatar = Avatar::unannounced("127.0.0.9:9000".parse().unwrap(), move |heard| {
            let _ = tells.send(heard);
        })
        .unwrap();
        let other = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        other.send_to(&parameter("Next", Arg::Bool(true)), avatar.told).unwrap();
        assert_eq!(heard.recv_timeout(Duration::from_millis(200)), Err(mpsc::RecvTimeoutError::Timeout));
    }

    #[test]
    fn datagrams_too_long_to_read_hold_nothing_up() {
        let (vrchat, avatar, heard) = started();
        for _ in 0..10 {
            vrchat.send_to(&[b'/'; 2 * MOST_READ], avatar.told).unwrap();
        }
        vrchat.send_to(&parameter("Next", Arg::Bool(true)), avatar.told).unwrap();
        assert_eq!(heard.recv_timeout(5 * RETRY), Ok(Heard::Next));
    }

    #[test]
    fn nothing_is_left_once_it_is_dropped() {
        let (_vrchat, avatar, heard) = started();
        let (told, query) = (avatar.told, avatar.query_port);
        // One that asks nothing keeps it no longer than its request may take.
        let _silent = TcpStream::connect((Ipv4Addr::LOCALHOST, query)).unwrap();
        let from = Instant::now();
        drop(avatar);
        assert!(from.elapsed() < WAIT);
        assert_eq!(heard.try_recv(), Err(TryRecvError::Disconnected));
        assert!(UdpSocket::bind(told).is_ok());
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, query)).is_err());
    }

    #[test]
    fn each_parameter_asks_for_its_own() {
        let now = Instant::now();
        let hear = |name, arg| Link::default().hear(&parameter(name, arg), now);
        assert_eq!(hear("Play", Arg::Bool(true)), Some(Heard::Play(true)));
        assert_eq!(hear("Shuffle", Arg::Bool(true)), Some(Heard::Shuffle(true)));
        assert_eq!(hear("Repeat", Arg::Int(1)), Some(Heard::Repeat(Repeat::One)));
        assert_eq!(hear("Repeat", Arg::Int(2)), Some(Heard::Repeat(Repeat::All)));
        assert_eq!(hear("Volume", Arg::Float(0.3)), Some(Heard::Volume(0.3)));
        assert_eq!(hear("Volume", Arg::Float(7.0)), Some(Heard::Volume(1.0)));
        assert_eq!(hear("Next", Arg::Bool(true)), Some(Heard::Next));
        assert_eq!(hear("Previous", Arg::Bool(true)), Some(Heard::Previous));

        for (name, arg) in [
            ("Next", Arg::Bool(false)),
            ("Previous", Arg::Bool(false)),
            ("Repeat", Arg::Int(3)),
            ("Repeat", Arg::Int(-1)),
            ("Volume", Arg::Float(f32::NAN)),
            ("Volume", Arg::Float(f32::INFINITY)),
            ("Volume", Arg::Int(1)),
            ("Play", Arg::Float(1.0)),
            ("Position", Arg::Float(0.5)),
            ("Other", Arg::Bool(true)),
        ] {
            assert_eq!(hear(name, arg), None, "{name} {arg:?}");
        }
    }

    #[test]
    fn what_is_not_the_medias_or_is_broken_is_passed_over() {
        let now = Instant::now();
        let mut link = Link::default();
        let play = parameter("Play", Arg::Bool(true));
        for datagram in [
            &osc::message("/avatar/parameters/Next", &[Arg::Bool(true)])[..],
            &osc::message("/avatar/changed", &[Arg::Text("avtr_1")]),
            &osc::message("/chatbox/input", &[]),
            &play[..PREFIX.len()],
            &play[..play.len() - 4],
            b"/avatar/change",
            b"#bundle\0",
            b"",
        ] {
            assert_eq!(link.hear(datagram, now), None, "{datagram:?}");
        }
    }

    #[test]
    fn what_comes_back_is_no_wish_but_a_change_after_it_is() {
        let start = Instant::now();
        let mut link = Link::default();
        let volume = |volume| State { volume, ..STATE };
        for (at, share) in [0.1, 0.2, 0.3].into_iter().enumerate() {
            let now = start + Duration::from_millis(50 * at as u64);
            assert!(sent(&mut link, volume(share), now).contains(&Parameter::Volume));
        }
        let now = start + Duration::from_millis(300);
        for share in [0.1, 0.2, 0.301] {
            assert_eq!(link.hear(&parameter("Volume", Arg::Float(share)), now), None);
        }
        // Each came back once: the same again is the user's.
        assert_eq!(link.hear(&parameter("Volume", Arg::Float(0.1)), now), Some(Heard::Volume(0.1)));

        // Played, paused and played in the app at once.
        let mut link = Link::default();
        for playing in [true, false, true] {
            sent(&mut link, State { playing, ..STATE }, start);
        }
        for playing in [true, false, true] {
            assert_eq!(link.hear(&parameter("Play", Arg::Bool(playing)), now), None);
        }
        assert_eq!(link.hear(&parameter("Play", Arg::Bool(false)), now), Some(Heard::Play(false)));

        // One that never came back is not waited for forever.
        let mut link = Link::default();
        sent(&mut link, STATE, start);
        let later = start + ECHOES + Duration::from_millis(1);
        assert_eq!(link.hear(&parameter("Play", Arg::Bool(true)), later), Some(Heard::Play(true)));
    }

    #[test]
    fn only_what_changed_is_told_and_not_against_the_avatar() {
        let start = Instant::now();
        let mut link = Link::default();
        assert_eq!(sent(&mut link, STATE, start), Parameter::ALL);
        assert_eq!(sent(&mut link, STATE, start), []);
        let louder = State { volume: 0.51, ..STATE };
        assert_eq!(sent(&mut link, louder, start), [Parameter::Volume]);

        // Dragged on the avatar, with the app a little behind.
        assert!(link.hear(&parameter("Volume", Arg::Float(0.804)), start).is_some());
        let soon = start + Duration::from_millis(100);
        assert_eq!(sent(&mut link, State { volume: 0.7, ..STATE }, soon), []);
        let later = start + FOLLOWS;
        assert_eq!(sent(&mut link, State { volume: 0.8, ..STATE }, later), []);
        // An app that did not follow is right in the end.
        assert_eq!(sent(&mut link, louder, later), [Parameter::Volume]);

        link.forget();
        assert_eq!(sent(&mut link, louder, later), Parameter::ALL);
    }

    #[test]
    fn a_wish_just_heard_outlives_forgetting() {
        let start = Instant::now();
        let mut link = Link::default();
        sent(&mut link, STATE, start);
        // The first press is also how VRChat is known to be there again.
        assert!(link.hear(&parameter("Play", Arg::Bool(false)), start).is_some());
        link.forget();
        let others = [Parameter::Shuffle, Parameter::Repeat, Parameter::Volume, Parameter::Position];
        assert_eq!(sent(&mut link, STATE, start), others);
        let paused = State { playing: false, ..STATE };
        assert_eq!(sent(&mut link, paused, start + FOLLOWS), [Parameter::Play]);
    }

    #[test]
    fn a_seek_is_where_the_position_was_let_go() {
        let start = Instant::now();
        let mut link = Link::default();
        sent(&mut link, STATE, start);
        let hear = |link: &mut Link, name, arg| link.hear(&parameter(name, arg), start);
        assert_eq!(hear(&mut link, "Seeking", Arg::Bool(true)), None);
        // Ours of before, on its way back: no place the user went to.
        assert_eq!(hear(&mut link, "Position", Arg::Float(0.25)), None);
        assert_eq!(hear(&mut link, "Seeking", Arg::Bool(false)), None);

        assert_eq!(hear(&mut link, "Seeking", Arg::Bool(true)), None);
        assert_eq!(hear(&mut link, "Position", Arg::Float(0.6)), None);
        assert_eq!(hear(&mut link, "Position", Arg::Float(0.7)), None);
        let on = State { position: 0.26, ..STATE };
        assert_eq!(sent(&mut link, on, start), []);
        assert_eq!(hear(&mut link, "Seeking", Arg::Bool(false)), Some(Heard::Seek(0.7)));
        assert_eq!(hear(&mut link, "Seeking", Arg::Bool(false)), None);
        assert_eq!(sent(&mut link, on, start), []);
        let there = State { position: 0.71, ..STATE };
        assert_eq!(sent(&mut link, there, start + FOLLOWS), [Parameter::Position]);
    }

    #[test]
    fn what_a_new_avatar_rests_at_is_no_wish() {
        let start = Instant::now();
        let mut link = Link::default();
        link.hear(&parameter("Seeking", Arg::Bool(true)), start);
        assert_eq!(link.hear(&osc::message(CHANGE, &[Arg::Text("avtr_1")]), start), Some(Heard::Changed));
        // Told again as a whole, and the position too.
        assert_eq!(sent(&mut link, STATE, start), Parameter::ALL);
        assert_eq!(link.hear(&parameter("Play", Arg::Bool(false)), start), None);
        assert_eq!(link.hear(&parameter("Volume", Arg::Float(0.0)), start), None);
        assert_eq!(sent(&mut link, STATE, start), [Parameter::Play, Parameter::Volume]);
        let settled = start + ECHOES + SETTLES;
        assert_eq!(link.hear(&parameter("Play", Arg::Bool(false)), settled), Some(Heard::Play(false)));
    }
}
