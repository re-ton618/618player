//! Mornye, the app that fetches music: this app asks a Mornye on the network
//! to queue what a link names, or a track a search found ([`catalog`]), and
//! Mornye downloads it with the service and the quality chosen there. It
//! tells how far its downloads are, and is opened when it is on this
//! computer and not running. Nothing is fetched here; what Mornye writes
//! shows once its folder is one of the library's.
//!
//! The desktop Mornye serves "Mornye Link" for its phone app: HTTPS on a port
//! of its own, behind a certificate it signed itself, which a device pins as
//! it pairs. The two agree on a key over the six digits Mornye shows and the
//! certificate seen ([`pake`]), and once each proved to have it, Mornye gives
//! the key every later request carries. This is how Mornye pairs since 5.6.0;
//! the way before let one in the middle find the digits, so an older one is
//! asked to be updated, never paired the old way. Read from Mornye's
//! `rust_backend/crates/link`; its contract is not published, so what Mornye
//! answers is checked, never trusted.

mod catalog;

use std::fs;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme,
    StreamOwned,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::hex;
use crate::platform::mornye::{Download, Found, Paired, Stage};
use crate::platform::pake::{self, Exchange, Parties};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-mornye-v1";

/// The first port Mornye Link tries (47710 to 47729): the one an address
/// without a port means.
const DEFAULT_PORT: u16 = 47710;
/// Who the certificate is for; the fingerprint is what is checked.
const SERVER_NAME: &str = "mornye.local";
/// The Mornye Link this app speaks, as its `info` tells it.
const PROTOCOL: u64 = 1;
/// What a Mornye that pairs over [`pake`] says it can, and the name that
/// exchange goes by.
const PAIRS: &str = "pair.pake";
const PAIRING: &str = "mornye-link-pair-v2";
/// The digits of the PIN Mornye shows.
const PIN_LENGTH: usize = 6;
/// The hex digits of the fingerprint Mornye shows as its security code.
const CODE_LENGTH: usize = 8;

const CONNECT: Duration = Duration::from_secs(5);
/// How long one connection may take, from the first knock to the end of the
/// answer. Mornye resolves a link before it answers: a long playlist takes a
/// while.
const ANSWER: Duration = Duration::from_secs(90);
/// How long a whole pairing may take. Mornye looks nothing up for it, and
/// forgets one that takes 30 seconds.
const PAIRING_TIME: Duration = Duration::from_secs(20);
/// The most of an answer that is read.
const MOST_BYTES: u64 = 1024 * 1024;
/// The most characters shown or kept of a text Mornye tells.
const MOST_TEXT: usize = 300;
/// The most bytes of what Mornye calls itself or a download, and of the key
/// it gives. These say nothing once cut, so a longer one is not taken.
const MOST_ID: usize = 200;
const MOST_KEY: usize = 512;
/// How long a Mornye that is running takes to say so.
const KNOCK: Duration = Duration::from_secs(1);
/// How long Mornye has to open and to share, and how often it is asked.
const OPENING: Duration = Duration::from_secs(45);
const OPENING_STEP: Duration = Duration::from_millis(500);
/// What opens Mornye: its own scheme, which it reads nothing from.
const OPENER: &str = "mornye://618player";

/// Said of a Mornye from before [`PAIRS`].
const TOO_OLD: &str =
    "This Mornye is too old to pair with. Update Mornye to 5.6.0 or newer, then pair again.";
const ANOTHER_CERTIFICATE: &str = "What answers here is behind another certificate than \
     Mornye's own. Nothing was paired.";

/// The Mornye paired with, as its file keeps it.
#[derive(Clone, PartialEq, Eq)]
struct Host {
    address: String,
    name: String,
    /// Lowercase hex SHA-256 of its certificate: what every connection is
    /// checked against.
    fingerprint: String,
    /// Who this app is to it.
    device: String,
    /// What it gave this device to ask with.
    key: String,
}

impl Host {
    fn shown(&self) -> Paired {
        let code = &self.fingerprint[..self.fingerprint.len().min(CODE_LENGTH)];
        let code = match code.split_at_checked(CODE_LENGTH / 2) {
            Some((start, end)) if !end.is_empty() => format!("{start} {end}"),
            _ => code.to_owned(),
        };
        Paired {
            name: self.name.clone(),
            address: self.address.clone(),
            code,
        }
    }
}

/// The key stays out of what is printed.
impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host")
            .field("address", &self.address)
            .field("name", &self.name)
            .field("fingerprint", &self.fingerprint)
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

/// The Mornye the app paired with last, if it still is.
pub(crate) fn saved() -> Option<Paired> {
    match load_from(&host_path()) {
        Ok(host) => host.map(|host| host.shown()),
        Err(error) => {
            eprintln!("Mornye pairing restore failed: {error}");
            None
        }
    }
}

/// Pairs with the Mornye at `address` (as its settings show it, the port
/// left out when it is the first), which shows `pin` while it pairs a
/// phone, and keeps it for the next launch. Waits for Mornye: off the UI
/// thread.
pub(crate) fn pair(address: &str, pin: &str) -> Result<Paired, String> {
    pair_in(&host_path(), address, pin, PAIRING_TIME)
}

/// Pairs within `patience`, and keeps it at `path`: what was there stays as
/// it is unless Mornye paired, or is put aside when it is no pairing.
fn pair_in(path: &Path, address: &str, pin: &str, patience: Duration) -> Result<Paired, String> {
    let address = authority(address)?;
    let pin = digits(pin)?;
    let device = device_in(path)?;
    let host = pair_with(&address, &pin, &device, Instant::now() + patience)?;
    save_to(path, &host).map_err(|error| format!("The pairing could not be kept: {error}"))?;
    Ok(host.shown())
}

/// Who this app is to pair as: the same device to Mornye as the pairing at
/// `path`, so that pairing again replaces its key, or a new one. A file there
/// that says no pairing is put aside, as the next pairing takes its place;
/// one that could not be read may well be a pairing, and stays.
fn device_in(path: &Path) -> Result<String, String> {
    let error = match load_from(path) {
        Ok(host) => return Ok(host.map_or_else(new_device, |host| host.device)),
        Err(error) => error,
    };
    let unread = error
        .downcast_ref::<io::Error>()
        .is_some_and(|error| error.kind() != io::ErrorKind::InvalidData);
    if unread {
        return Err(format!(
            "The pairing kept at {} could not be read: {error}. Nothing was paired.",
            path.display()
        ));
    }
    let aside = put_aside(path).map_err(|error| {
        format!(
            "The file at {} is no pairing this app can read, and could not be put aside: \
             {error}. Nothing was paired.",
            path.display()
        )
    })?;
    crate::platform::report_error(&format!(
        "Mornye pairing not read ({error}): put aside as {}",
        aside.display()
    ));
    Ok(new_device())
}

/// Renames the file at `path` to a name beside it that nothing has yet, and
/// tells which.
fn put_aside(path: &Path) -> io::Result<PathBuf> {
    let mut number = 1u32;
    loop {
        let aside = path.with_extension(format!("unread-{number}.txt"));
        // Taken first, as a rename would replace what has the name.
        match fs::OpenOptions::new().write(true).create_new(true).open(&aside) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                number += 1;
                continue;
            }
            Err(error) => return Err(error),
        }
        if let Err(error) = fs::rename(path, &aside) {
            let _ = remove(&aside);
            return Err(error);
        }
        return Ok(aside);
    }
}

/// The six digits of the code as typed: Mornye shows them in two threes,
/// so a space between them is as good as none. Its settings also show a
/// security code, eight of the fingerprint's digits, which pairs nothing.
fn digits(typed: &str) -> Result<String, String> {
    let pin: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    if pin.len() == PIN_LENGTH && pin.bytes().all(|digit| digit.is_ascii_digit()) {
        Ok(pin)
    } else if pin.len() == CODE_LENGTH && pin.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        Err(
            "That is Mornye's security code. Press Pair a phone there for the six-digit code."
                .to_owned(),
        )
    } else {
        Err("The code is the six digits Mornye shows after Pair a phone.".to_owned())
    }
}

/// Forgets the Mornye paired with. Mornye keeps the device until it is
/// removed there.
pub(crate) fn forget() {
    forget_in(&host_path());
}

/// Removes the pairing at `path`, and what a save that was cut off left
/// beside it: both hold a key.
fn forget_in(path: &Path) {
    for path in [path, &scratch_of(path)] {
        if let Err(error) = remove(path) {
            eprintln!("Mornye pairing removal failed: {error}");
        }
    }
}

/// Removes the file at `path`, if there is one.
fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Asks the Mornye paired with to download what `link` names, with the
/// service and the quality chosen there: how many tracks it queued. Waits
/// for Mornye: off the UI thread.
pub(crate) fn queue(link: &str) -> Result<usize, String> {
    queue_in(&paired_host()?, link)
}

/// The tracks the catalog has for `query`. Waits for the catalog: off the
/// UI thread.
pub(crate) fn search(query: &str) -> Result<Vec<Found>, String> {
    catalog::search(query)
}

/// Asks the Mornye paired with to download `found`: how many tracks it
/// queued. Waits for the catalog and for Mornye: off the UI thread.
pub(crate) fn fetch(found: &Found) -> Result<usize, String> {
    let host = paired_host()?;
    fetch_in(&host, &catalog::track(found))
}

/// What the Mornye paired with is downloading and has downloaded, the
/// newest last. Waits for Mornye: off the UI thread.
pub(crate) fn downloads() -> Result<Vec<Download>, String> {
    downloads_in(&paired_host()?)
}

/// Whether the Mornye paired with is on this computer and not running (or
/// not sharing): what opening it may help.
pub(crate) fn asleep() -> bool {
    paired_host().is_ok_and(|host| here(&host.address) && !answers(&host.address))
}

/// Opens the Mornye on this computer and waits until it answers.
pub(crate) fn open() -> Result<(), String> {
    let host = paired_host()?;
    launch()?;
    let until = Instant::now() + OPENING;
    while Instant::now() < until {
        if answers(&host.address) {
            return Ok(());
        }
        thread::sleep(OPENING_STEP);
    }
    Err(
        "Mornye was opened but does not answer. There, turn on Settings, Mornye on your phone."
            .to_owned(),
    )
}

fn paired_host() -> Result<Host, String> {
    load_from(&host_path())
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Pair with Mornye first.".to_owned())
}

/// Whether `address` is this computer's own: the loopback, or where its
/// own packets to it would leave from.
fn here(address: &str) -> bool {
    let own = |there: SocketAddr| {
        let any: SocketAddr = if there.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        };
        UdpSocket::bind(any)
            .and_then(|socket| {
                // Nothing is sent: connecting only chooses the route.
                socket.connect(there)?;
                socket.local_addr()
            })
            .is_ok_and(|from| from.ip() == there.ip())
    };
    address
        .to_socket_addrs()
        .is_ok_and(|mut resolved| resolved.any(|there| there.ip().is_loopback() || own(there)))
}

/// Whether anything listens at `address`.
fn answers(address: &str) -> bool {
    address.to_socket_addrs().is_ok_and(|mut resolved| {
        resolved.any(|there| TcpStream::connect_timeout(&there, KNOCK).is_ok())
    })
}

/// Has the system open Mornye, by the scheme it registered.
fn launch() -> Result<(), String> {
    #[cfg(windows)]
    let mut opener = {
        use std::os::windows::process::CommandExt;
        /// No console flashes up for it.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut opener = Command::new("cmd");
        opener.args(["/C", "start", "", OPENER]);
        opener.creation_flags(CREATE_NO_WINDOW);
        opener
    };
    #[cfg(target_os = "macos")]
    let mut opener = {
        let mut opener = Command::new("open");
        opener.arg(OPENER);
        opener
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut opener = {
        let mut opener = Command::new("xdg-open");
        opener.arg(OPENER);
        opener
    };
    let mut opened = opener
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Mornye could not be opened from here.".to_owned())?;
    // Some openers stay for as long as what they opened.
    thread::spawn(move || {
        let _ = opened.wait();
    });
    Ok(())
}

fn host_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/mornye-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<Host>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<Host> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown Mornye pairing header".into());
    }
    let mut field = |name: &str| {
        lines
            .next()
            .and_then(|line| line.strip_prefix(name))
            .and_then(|line| line.strip_prefix('='))
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| format!("missing {name} line"))
    };
    Ok(Host {
        address: field("address")?,
        name: field("name")?,
        fingerprint: field("fingerprint")?,
        device: field("device")?,
        key: field("key")?,
    })
}

/// Where the pairing of `path` is written before it takes its place.
fn scratch_of(path: &Path) -> PathBuf {
    path.with_extension("tmp")
}

/// Writes the pairing where only the user reads it: it holds the key. The
/// whole file is on disk beside the old one before it takes its place, so
/// what fails halfway leaves the pairing there was.
fn save_to(path: &Path, host: &Host) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let Host {
        address,
        name,
        fingerprint,
        device,
        key,
    } = host;
    let contents = format!(
        "{HEADER}\naddress={address}\nname={name}\nfingerprint={fingerprint}\ndevice={device}\nkey={key}\n"
    );
    let mut options = fs::OpenOptions::new();
    // Made anew each time: one that is there keeps the permissions it has.
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let scratch = scratch_of(path);
    let written = remove(&scratch)
        .and_then(|()| options.open(&scratch))
        .and_then(|mut file| {
            file.write_all(contents.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&scratch, path));
    if written.is_err() {
        // No key is left lying about.
        let _ = remove(&scratch);
    }
    Ok(written?)
}

/// `host:port` of what the user typed: Mornye shows `https://host:port`,
/// and the port may be left out when it is the first.
fn authority(typed: &str) -> Result<String, String> {
    let typed = typed.trim();
    let rest = typed
        .strip_prefix("https://")
        .or_else(|| typed.strip_prefix("http://"))
        .unwrap_or(typed);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err("Enter the address Mornye shows.".to_owned());
    }
    let ported = host.rsplit_once(':').is_some_and(|(before, port)| {
        port.parse::<u16>().is_ok() && (!before.contains(':') || before.ends_with(']'))
    });
    Ok(if ported {
        host.to_owned()
    } else {
        format!("{host}:{DEFAULT_PORT}")
    })
}

/// Who this app is to a Mornye: told apart from another install, and
/// nothing to hide.
fn new_device() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let seed = format!("{now}:{}:{:p}", std::process::id(), &now);
    format!("618player-{}", &hex(&Sha256::digest(seed))[..16])
}

fn pair_with(address: &str, pin: &str, device: &str, until: Instant) -> Result<Host, String> {
    // Whatever answers is listened to: its certificate goes into the
    // exchange, so one in the middle proves nothing.
    let (mut stream, fingerprint) = open_stream(address, &resolved(address)?, None, until)?;
    // Mornye takes both halves of a pairing from one address only, and a
    // name may lead to several: all of it goes where the first came through.
    let at = stream.sock.socket.peer_addr().map_err(|error| error.to_string())?;
    let info = exchange(&mut stream, address, "GET", "/mornye/v1/info", None, None)?;
    let server = server_of(&info, address, &fingerprint)?;

    let ask = |path: &str, body: &Value| {
        let (mut stream, shown) = open_stream(address, &[at], None, until)?;
        if shown != fingerprint {
            return Err(ANOTHER_CERTIFICATE.to_owned());
        }
        let answer = exchange(&mut stream, address, "POST", path, None, Some(body))?;
        match pairing_refusal(&answer) {
            Some(why) => Err(why),
            None => Ok(answer),
        }
    };
    let parties = Parties {
        protocol: PAIRING,
        device,
        computer: server,
        fingerprint: &fingerprint,
    };
    let (exchange, message) = Exchange::start(parties, pin);
    let started = ask(
        "/mornye/v1/pair/start",
        &json!({ "deviceId": device, "method": pake::METHOD, "message": message }),
    )?;
    let (session, confirmations) = started
        .text("session")
        .zip(started.text("message"))
        .and_then(|(session, message)| Some((session, exchange.finish(message)?)))
        .ok_or("Mornye's answer to the pairing makes no sense. Nothing was paired.")?;
    let finished = ask(
        "/mornye/v1/pair/finish",
        &json!({
            "session": session,
            "name": crate::TITLE,
            "platform": std::env::consts::OS,
            "confirm": confirmations.device(),
        }),
    )?;
    // Nothing else it says counts before this: anyone can answer 200.
    if !finished
        .text("confirm")
        .is_some_and(|said| confirmations.proves(said))
    {
        return Err(
            "What answers did not prove that it is the Mornye showing the code. \
             Nothing was paired."
                .to_owned(),
        );
    }
    let told = finished.text("fingerprint");
    if !told.is_some_and(|told| told.eq_ignore_ascii_case(&fingerprint)) {
        return Err(ANOTHER_CERTIFICATE.to_owned());
    }
    if finished.text("serverId") != Some(server) {
        return Err("Another Mornye answered halfway. Nothing was paired.".to_owned());
    }
    // Kept as it is or not at all: a key cut or cleaned opens nothing.
    let key = finished
        .text("apiKey")
        .ok_or("Mornye paired without giving a key.")?;
    if key.len() > MOST_KEY || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("Mornye gave a key this app cannot use. Nothing was paired.".to_owned());
    }
    let named = |answer: &Answer| answer.text("name").map(line).filter(|name| !name.is_empty());
    Ok(Host {
        address: address.to_owned(),
        name: named(&finished)
            .or_else(|| named(&info))
            .unwrap_or_else(|| "Mornye".to_owned()),
        key: key.to_owned(),
        device: device.to_owned(),
        fingerprint,
    })
}

/// Who the Mornye that told `info` is, once it is one this app pairs with
/// and behind the certificate it says is its own.
fn server_of<'a>(info: &'a Answer, address: &str, fingerprint: &str) -> Result<&'a str, String> {
    let protocol = info.body.get("protocol").and_then(Value::as_u64);
    let (Some(server), Some(own), Some(protocol), 200, None) = (
        info.text("serverId").filter(|id| id.len() <= MOST_ID),
        info.text("fingerprint"),
        protocol,
        info.status,
        info.error(),
    ) else {
        return Err(format!("What answers at {address} is not Mornye Link."));
    };
    if !own.eq_ignore_ascii_case(fingerprint) {
        return Err(ANOTHER_CERTIFICATE.to_owned());
    }
    if protocol != PROTOCOL {
        return Err("This Mornye speaks another version of Mornye Link. Update 618 Player and \
                    Mornye, then pair again."
            .to_owned());
    }
    let pairs = info
        .body
        .get("features")
        .and_then(Value::as_array)
        .is_some_and(|features| features.iter().any(|feature| feature == PAIRS));
    if pairs {
        Ok(server)
    } else {
        Err(TOO_OLD.to_owned())
    }
}

/// Why Mornye did not go along with a step of the pairing; none when it
/// did. An answer that names an error is no pairing, whatever its status:
/// Mornye tells apps that pair the old way so with a 200, and a key that is
/// none.
fn pairing_refusal(answer: &Answer) -> Option<String> {
    let error = answer.error();
    if answer.status == 200 && error.is_none() {
        return None;
    }
    let because = || {
        answer
            .text("message")
            .map_or_else(String::new, |said| format!(" ({})", line(said)))
    };
    Some(match (answer.status, error.and_then(Value::as_str)) {
        (_, Some("pairing_closed")) => {
            "Mornye is not pairing. There, open Settings, Mornye on your phone, Pair a phone."
                .to_owned()
        }
        (_, Some("bad_proof")) => "That is not the code Mornye shows, or another computer \
                                   stands between the two. After five wrong codes Mornye stops \
                                   pairing: Pair a phone there shows a new one."
            .to_owned(),
        (_, Some("session_expired")) => {
            "The pairing took too long, or was begun again. Press Pair once more.".to_owned()
        }
        (_, Some("update_required")) => "This Mornye pairs another way than this app does. Update \
                                         618 Player and Mornye, then pair again."
            .to_owned(),
        (_, Some("invalid")) => format!(
            "Mornye did not understand the pairing{}. Update 618 Player and Mornye, then pair \
             again.",
            because()
        ),
        (_, Some("internal")) => format!("Mornye could not keep the pairing{}.", because()),
        (429, _) | (_, Some("rate_limited")) => {
            "Mornye asks for a moment before another try.".to_owned()
        }
        (413, _) | (_, Some("too_large")) => {
            "Mornye turned the pairing away as too large.".to_owned()
        }
        // Where it has no such step, one from before it asks for a key.
        (401 | 404, _) => TOO_OLD.to_owned(),
        _ => answer.refusal(),
    })
}

fn queue_in(host: &Host, link: &str) -> Result<usize, String> {
    let link = link.trim();
    if link.is_empty() {
        return Err("Paste a link to an album, a playlist or a track.".to_owned());
    }
    queued(&ask(host, "POST", Some(&json!({ "url": link })))?)
}

fn fetch_in(host: &Host, track: &Value) -> Result<usize, String> {
    queued(&ask(host, "POST", Some(&json!({ "tracks": [track] })))?)
}

fn downloads_in(host: &Host) -> Result<Vec<Download>, String> {
    let answer = ask(host, "GET", None)?;
    if answer.status == 200 {
        Ok(downloads_of(&answer.body))
    } else {
        Err(answer.refusal())
    }
}

/// Asks the Mornye paired with of its downloads, behind the certificate it
/// paired with and with the key it gave.
fn ask(host: &Host, method: &str, body: Option<&Value>) -> Result<Answer, String> {
    let to = resolved(&host.address)?;
    let (mut stream, _) = open_stream(
        &host.address,
        &to,
        Some(&host.fingerprint),
        Instant::now() + ANSWER,
    )?;
    let answer = exchange(
        &mut stream,
        &host.address,
        method,
        "/mornye/v1/downloads",
        Some(&host.key),
        body,
    )?;
    if answer.status == 401 {
        return Err("Mornye no longer knows this app: pair again.".to_owned());
    }
    // The key is right; its owner turned off what a download needs.
    if answer.status == 403 && answer.text("error") == Some("forbidden") {
        return Err(
            "Mornye does not let 618 Player download. There, open Settings, Mornye on your \
             phone, 618 Player, and turn on Copy songs."
                .to_owned(),
        );
    }
    Ok(answer)
}

/// How many tracks Mornye said it queued.
fn queued(answer: &Answer) -> Result<usize, String> {
    if answer.status != 200 {
        return Err(answer.refusal());
    }
    Ok(answer
        .body
        .get("queued")
        .and_then(Value::as_u64)
        .map_or(0, |queued| usize::try_from(queued).unwrap_or(usize::MAX)))
}

/// Mornye's downloads as it tells them, those it names and calls
/// something; a stage this app does not know waits.
fn downloads_of(told: &Value) -> Vec<Download> {
    let text = |item: &Value, name: &str| {
        item.get(name)
            .and_then(Value::as_str)
            .map(line)
            .filter(|told| !told.is_empty())
    };
    let items = told.get("items").and_then(Value::as_array);
    items
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let stage = match item.get("status").and_then(Value::as_str) {
                Some("downloading") => Stage::Downloading,
                Some("finalizing") => Stage::Finalizing,
                Some("completed") => Stage::Completed,
                Some("failed") => Stage::Failed,
                Some("skipped") => Stage::Skipped,
                _ => Stage::Queued,
            };
            // Two that are cut could be taken for one.
            let id = text(item, "id").filter(|_| {
                let id = item.get("id").and_then(Value::as_str);
                id.is_some_and(|id| id.len() <= MOST_ID)
            })?;
            let progress = item.get("progress").and_then(Value::as_f64).unwrap_or(0.0);
            Some(Download {
                id,
                title: text(item, "title")?,
                artist: text(item, "artist").unwrap_or_default(),
                stage,
                percent: (progress.clamp(0.0, 1.0) * 100.0).round() as u8,
            })
        })
        .collect()
}

/// Lowercase hex SHA-256 of a DER certificate, as Mornye tells its own.
fn fingerprint(certificate: &[u8]) -> String {
    hex(&Sha256::digest(certificate))
}

/// One line of a file or a strip: the start of what Mornye told, without
/// what would end the line.
fn line(told: &str) -> String {
    told.trim()
        .chars()
        .take(MOST_TEXT)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Takes the certificate whose fingerprint is `wanted`, or any when none is
/// wanted yet (pairing, where the exchange stands for it). Who signed it and
/// who it names say nothing: Mornye signs its own.
#[derive(Debug)]
struct Pinned {
    provider: Arc<CryptoProvider>,
    wanted: Option<String>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match &self.wanted {
            Some(wanted) if *wanted != fingerprint(end_entity) => {
                Err(CertificateError::ApplicationVerificationFailure.into())
            }
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Connects to the Mornye at `address`, which is one of `to` ([`resolved`]),
/// and shakes hands: the stream, and the fingerprint of the certificate it
/// showed (`pinned`, when one is). The stream is good `until` then.
fn open_stream(
    address: &str,
    to: &[SocketAddr],
    pinned: Option<&str>,
    until: Instant,
) -> Result<(StreamOwned<ClientConnection, Timed>, String), String> {
    // ring, which nsh already builds. rustls 0.23.48 deprecates it for its
    // lack of post-quantum key exchange, which a certificate pinned on the
    // local network does without; aws-lc-rs would add a C build.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(Pinned {
        provider: Arc::clone(&provider),
        wanted: pinned.map(str::to_owned),
    });
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| error.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let name = ServerName::try_from(SERVER_NAME).map_err(|error| error.to_string())?;
    let mut connection =
        ClientConnection::new(Arc::new(config), name).map_err(|error| error.to_string())?;

    let mut socket = connect(address, to, until)?;
    while connection.is_handshaking() {
        connection
            .complete_io(&mut socket)
            .map_err(|error| unanswered(address, &error))?;
    }
    let shown = connection
        .peer_certificates()
        .and_then(<[CertificateDer<'_>]>::first)
        .map(|certificate| fingerprint(certificate))
        .ok_or("Mornye showed no certificate.")?;
    Ok((StreamOwned::new(connection, socket), shown))
}

fn unreachable(address: &str) -> String {
    format!("Nothing answers at {address}. Is Mornye open, and sharing?")
}

/// Where `address` leads.
fn resolved(address: &str) -> Result<Vec<SocketAddr>, String> {
    address
        .to_socket_addrs()
        .map(Iterator::collect)
        .map_err(|_| unreachable(address))
}

/// Connects to the first of `to` that answers.
fn connect(address: &str, to: &[SocketAddr], until: Instant) -> Result<Timed, String> {
    to.iter()
        .find_map(|to| {
            let patience = left(until).ok()?.min(CONNECT);
            TcpStream::connect_timeout(to, patience).ok()
        })
        .map(|socket| Timed { socket, until })
        .ok_or_else(|| unreachable(address))
}

/// A socket that is good until a moment, however little comes at a time: a
/// timeout of the socket's own starts anew with every byte.
struct Timed {
    socket: TcpStream,
    until: Instant,
}

/// The time there is until then, or that there is none.
fn left(until: Instant) -> io::Result<Duration> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        Err(io::ErrorKind::TimedOut.into())
    } else {
        Ok(left)
    }
}

impl Read for Timed {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.socket.set_read_timeout(Some(left(self.until)?))?;
        self.socket.read(buffer)
    }
}

impl Write for Timed {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.socket.set_write_timeout(Some(left(self.until)?))?;
        self.socket.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

/// Why a handshake or a request came to nothing, as the user is told.
fn unanswered(address: &str, error: &io::Error) -> String {
    let another = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        .is_some_and(|error| {
            matches!(
                error,
                rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)
            )
        });
    if another {
        "This is not the Mornye the app paired with: pair again.".to_owned()
    } else if matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ) {
        format!("Mornye at {address} took too long to answer.")
    } else {
        format!("What answers at {address} is not Mornye Link ({error}).")
    }
}

/// What Mornye answered: its status, and the JSON it said (null when it
/// said none).
#[derive(PartialEq)]
struct Answer {
    status: u16,
    body: Value,
}

/// What it says stays out of what is printed: a pairing's session and key
/// are in it.
impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Answer")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl Answer {
    /// What it says under `name`, as it says it; none when that is nothing.
    fn text(&self, name: &str) -> Option<&str> {
        self.body
            .get(name)
            .and_then(Value::as_str)
            .filter(|said| !said.is_empty())
    }

    /// The error it names, whatever it is.
    fn error(&self) -> Option<&Value> {
        self.body.get("error").filter(|error| !error.is_null())
    }

    /// What Mornye said was wrong, or the status alone.
    fn refusal(&self) -> String {
        let said = ["message", "error"]
            .into_iter()
            .find_map(|name| self.body.get(name).and_then(Value::as_str))
            .map(str::trim)
            .filter(|said| !said.is_empty());
        match said {
            Some(said) => format!("Mornye: {}", line(said)),
            None => format!("Mornye answered {}.", self.status),
        }
    }
}

/// One request and its answer over `stream`, which Mornye then closes.
fn exchange(
    stream: &mut (impl Read + Write),
    address: &str,
    method: &str,
    path: &str,
    key: Option<&str>,
    body: Option<&Value>,
) -> Result<Answer, String> {
    let body = body.map(Value::to_string);
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nAccept: application/json\r\n\
         Connection: close\r\n"
    );
    if let Some(body) = &body {
        request.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    if let Some(key) = key {
        request.push_str(&format!("Authorization: Bearer {key}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body.as_deref().unwrap_or_default());
    let sent = stream
        .write_all(request.as_bytes())
        .and_then(|()| stream.flush());
    sent.map_err(|error| unanswered(address, &error))?;

    let mut answer = Vec::new();
    match stream.take(MOST_BYTES).read_to_end(&mut answer) {
        Ok(_) => {}
        // Closed without a goodbye: what came is the answer.
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof && !answer.is_empty() => {}
        Err(error) => return Err(unanswered(address, &error)),
    }
    parse_answer(&answer).ok_or_else(|| format!("What answers at {address} is not Mornye Link."))
}

/// An HTTP/1.1 answer read to its end: its status and its body, the
/// chunks of one sent in chunks put together.
fn parse_answer(answer: &[u8]) -> Option<Answer> {
    let end = answer.windows(4).position(|window| window == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&answer[..end]);
    let mut lines = head.split("\r\n");
    let status = lines
        .next()?
        .strip_prefix("HTTP/1.")?
        .split(' ')
        .nth(1)?
        .parse()
        .ok()?;
    let mut chunked = false;
    let mut length = None;
    for header in lines {
        let Some((name, value)) = header.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = value.to_ascii_lowercase().contains("chunked");
        } else if name.eq_ignore_ascii_case("content-length") {
            length = value.parse::<usize>().ok();
        }
    }
    let rest = &answer[end + 4..];
    let body = if chunked {
        unchunked(rest)?
    } else {
        rest[..length.map_or(rest.len(), |length| length.min(rest.len()))].to_vec()
    };
    Some(Answer {
        status,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    })
}

fn unchunked(mut rest: &[u8]) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let end = rest.windows(2).position(|window| window == b"\r\n")?;
        let size = std::str::from_utf8(&rest[..end]).ok()?;
        let size = usize::from_str_radix(size.split(';').next()?.trim(), 16).ok()?;
        rest = &rest[end + 2..];
        if size == 0 {
            return Some(body);
        }
        body.extend_from_slice(rest.get(..size)?);
        rest = rest.get(size + 2..)?;
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use rustls::{ServerConfig, ServerConnection};
    use tempfile::tempdir;

    use super::*;

    /// A certificate as Mornye makes its own (P-256, for `mornye.local`,
    /// signed by itself) and its key, made for these tests alone.
    const CERTIFICATE: &[u8] = include_bytes!("mornye/test-host.crt");
    const KEY: &[u8] = include_bytes!("mornye/test-host.p8");
    /// Another, for what is not that Mornye.
    const OTHER_CERTIFICATE: &[u8] = include_bytes!("mornye/other-host.crt");
    const OTHER_KEY: &[u8] = include_bytes!("mornye/other-host.p8");
    const SERVER: &str = "server-of-the-test";
    const PIN: &str = "428113";
    const API_KEY: &str = "key-of-the-test";

    fn host(address: &str) -> Host {
        Host {
            address: address.to_owned(),
            name: "Studio".to_owned(),
            fingerprint: fingerprint(CERTIFICATE),
            device: "618player-0123456789abcdef".to_owned(),
            key: API_KEY.to_owned(),
        }
    }

    /// The computer's side of a pairing, as Mornye 5.6.0 has it
    /// (`pairing.rs`, `pake.rs`) and written apart from this app's side.
    struct Computer {
        /// Whether Pair a phone was pressed there.
        open: bool,
        /// From before `pair.pake`: it tells of no features, and asks for a
        /// key where it has no such step.
        old: bool,
        /// Someone just began a pairing.
        busy: bool,
        /// How long a pairing may take from its start.
        patience: Duration,
        begun: Option<Begun>,
    }

    struct Begun {
        at: Instant,
        /// What the device is to prove itself with, and what proves this
        /// computer to it.
        device: String,
        own: String,
    }

    impl Computer {
        fn pairing() -> Self {
            Self {
                open: true,
                old: false,
                busy: false,
                patience: Duration::from_secs(30),
                begun: None,
            }
        }

        fn answer(&mut self, head: &str, body: &Value) -> (u16, Value) {
            let refused = |status, error: &str| (status, json!({ "error": error }));
            match head.split(' ').nth(1).unwrap() {
                "/mornye/v1/info" => {
                    let mut info = json!({
                        "serverId": SERVER,
                        "name": "Studio",
                        "protocol": 1,
                        "appVersion": "5.6.0",
                        "fingerprint": fingerprint(CERTIFICATE),
                        "pairing": self.open,
                        "features": ["downloads", "permissions", "pair.pake"],
                    });
                    if self.old {
                        info["features"] = json!(["downloads", "open"]);
                    }
                    (200, info)
                }
                "/mornye/v1/pair/start" if self.old => refused(401, "unauthorized"),
                "/mornye/v1/pair/start" if self.busy => refused(429, "rate_limited"),
                "/mornye/v1/pair/start" | "/mornye/v1/pair/finish" if !self.open => {
                    refused(403, "pairing_closed")
                }
                "/mornye/v1/pair/start" => {
                    assert_eq!(body["method"], "pin");
                    let device = body["deviceId"].as_str().unwrap();
                    let (said, begun) = begin(device, body["message"].as_str().unwrap());
                    self.begun = Some(begun);
                    (200, json!({ "session": "session-1", "message": said }))
                }
                "/mornye/v1/pair/finish" => {
                    assert_eq!(body["session"], "session-1");
                    assert_eq!(body["name"], crate::TITLE);
                    assert_eq!(body["platform"], std::env::consts::OS);
                    let begun = self.begun.take();
                    let Some(begun) = begun.filter(|begun| begun.at.elapsed() < self.patience)
                    else {
                        return refused(403, "session_expired");
                    };
                    if body["confirm"] != begun.device {
                        return refused(403, "bad_proof");
                    }
                    self.open = false;
                    let paired = json!({
                        "confirm": begun.own,
                        "apiKey": API_KEY,
                        "serverId": SERVER,
                        "name": "Studio\n",
                        "fingerprint": fingerprint(CERTIFICATE),
                    });
                    (200, paired)
                }
                _ => answered(head, body),
            }
        }
    }

    /// Answers `message` as a computer that shows [`PIN`]: its own message,
    /// and what the two are to prove themselves with.
    fn begin(device: &str, message: &str) -> (String, Begun) {
        use data_encoding::BASE64URL_NOPAD;
        use spake2::{Ed25519Group, Identity, Password, Spake2};

        let shown = fingerprint(CERTIFICATE);
        let message = BASE64URL_NOPAD.decode(message.as_bytes()).unwrap();
        let (exchange, own) = Spake2::<Ed25519Group>::start_b(
            &Password::new(format!("pin:{PIN}")),
            &Identity::new(format!("mornye-link-pair-v2:phone:{device}").as_bytes()),
            &Identity::new(format!("mornye-link-pair-v2:computer:{SERVER}:{shown}").as_bytes()),
        );
        let key = exchange.finish(&message).unwrap();
        let mut said = Vec::new();
        for field in [
            &b"mornye-link-pair-v2"[..],
            b"pin",
            device.as_bytes(),
            SERVER.as_bytes(),
            shown.as_bytes(),
            &message,
            &own,
        ] {
            said.extend((field.len() as u64).to_be_bytes());
            said.extend(field);
        }
        let transcript = Sha256::digest(&said);
        let extracted = pake::hmac_sha256(&transcript, &key);
        let proof = |info: &[u8]| {
            let key = pake::hmac_sha256(&extracted, info);
            BASE64URL_NOPAD.encode(&pake::hmac_sha256(&key, &transcript))
        };
        let begun = Begun {
            at: Instant::now(),
            device: proof(b"mornye-link-pair-v2 phone confirms\x01"),
            own: proof(b"mornye-link-pair-v2 computer confirms\x01"),
        };
        (BASE64URL_NOPAD.encode(&own), begun)
    }

    /// A Mornye Link that answers `requests` requests as Mornye does: it
    /// pairs who types the PIN, and queues three tracks for who holds the
    /// key.
    fn mornye(requests: usize) -> (String, thread::JoinHandle<Vec<String>>) {
        let mut computer = Computer::pairing();
        serve(requests, usize::MAX, move |head, body| {
            computer.answer(head, body)
        })
    }

    /// How a server behind `certificate` shakes hands.
    fn behind(certificate: &[u8], key: &[u8]) -> Arc<ServerConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(certificate.to_vec())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.to_vec())),
            )
            .unwrap();
        Arc::new(config)
    }

    /// Takes `connections` connections and has `answer` answer what each
    /// asks, those from the `other`th on behind [`OTHER_CERTIFICATE`]. Tells
    /// what was asked.
    fn serve(
        connections: usize,
        other: usize,
        mut answer: impl FnMut(&str, &Value) -> (u16, Value) + Send + 'static,
    ) -> (String, thread::JoinHandle<Vec<String>>) {
        let own = behind(CERTIFICATE, KEY);
        let others = behind(OTHER_CERTIFICATE, OTHER_KEY);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let served = thread::spawn(move || {
            let mut paths = Vec::new();
            for number in 0..connections {
                let (socket, _) = listener.accept().unwrap();
                let config = if number < other { &own } else { &others };
                let connection = ServerConnection::new(Arc::clone(config)).unwrap();
                let mut stream = StreamOwned::new(connection, socket);
                // One the client turns away never asks.
                let Some((head, body)) = asked(&mut stream) else {
                    continue;
                };
                paths.push(head.split(' ').nth(1).unwrap().to_owned());
                let (status, said) = answer(&head, &body);
                let said = said.to_string();
                let answer = format!(
                    "HTTP/1.1 {status} OK\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{said}",
                    said.len()
                );
                stream.write_all(answer.as_bytes()).unwrap();
                stream.conn.send_close_notify();
                let _ = stream.flush();
            }
            paths
        });
        (address, served)
    }

    /// The head and the JSON of the request on `stream`.
    fn asked(stream: &mut impl Read) -> Option<(String, Value)> {
        let mut request = Vec::new();
        let mut byte = [0u8; 1];
        while !request.ends_with(b"\r\n\r\n") {
            if stream.read(&mut byte).ok()? == 0 {
                return None;
            }
            request.push(byte[0]);
        }
        let head = String::from_utf8(request).unwrap();
        // A request that asks with nothing says no length.
        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .map_or(0, |length| length.parse::<usize>().unwrap());
        let mut body = vec![0u8; length];
        stream.read_exact(&mut body).unwrap();
        Some((head, serde_json::from_slice(&body).unwrap_or(Value::Null)))
    }

    fn answered(head: &str, body: &Value) -> (u16, Value) {
        if !head.contains(&format!("Authorization: Bearer {API_KEY}\r\n")) {
            return (401, json!({ "error": "unauthorized" }));
        }
        if head.starts_with("GET /mornye/v1/downloads ") {
            let items = json!({
                "items": [
                    { "id": "a-1", "title": "First", "artist": "Someone", "status": "completed", "progress": 1.0 },
                    { "id": "b-2", "title": "Second\n", "artist": "Someone", "status": "downloading", "progress": 0.416 },
                    { "id": "c-3", "title": "Third", "status": "queued", "progress": 0.0 },
                    { "id": "d-4", "title": "Fourth", "artist": "Other", "status": "verifying", "progress": 7 },
                    // Nothing to call it by.
                    { "id": "e-5", "artist": "Nobody", "status": "failed" },
                ],
            });
            return (200, items);
        }
        if head.starts_with("POST /mornye/v1/downloads ") {
            if let Some(tracks) = body["tracks"].as_array() {
                let known = tracks.iter().all(|track| track["id"] == "deezer:3135556");
                return if known {
                    (200, json!({ "queued": tracks.len() }))
                } else {
                    let refused = json!({
                        "error": "unavailable",
                        "message": "No download provider",
                    });
                    (503, refused)
                };
            }
            return if body["url"] == "https://music.example/album/1" {
                (200, json!({ "queued": 3 }))
            } else {
                let refused = json!({
                    "error": "invalid",
                    "message": "No extension handles this link",
                });
                (400, refused)
            };
        }
        (404, json!({ "error": "not_found" }))
    }

    #[test]
    fn an_address_is_read_as_mornye_shows_it_and_takes_the_first_port() {
        for (typed, read) in [
            ("https://192.168.1.20:47712", "192.168.1.20:47712"),
            (" https://192.168.1.20:47712/ ", "192.168.1.20:47712"),
            ("192.168.1.20", "192.168.1.20:47710"),
            ("studio.local", "studio.local:47710"),
            (
                "http://studio.local:47711/mornye/v1/info",
                "studio.local:47711",
            ),
            ("[fe80::1]:47715", "[fe80::1]:47715"),
            ("[fe80::1]", "[fe80::1]:47710"),
        ] {
            assert_eq!(authority(typed).as_deref(), Ok(read), "{typed}");
        }
        for typed in ["", "   ", "https://", "studio pc"] {
            assert!(authority(typed).is_err(), "{typed:?}");
        }
    }

    #[test]
    fn the_code_is_six_digits_however_spaced_and_never_the_security_code() {
        for typed in ["428113", "428 113", " 428 113\n", "4 2 8 1 1 3"] {
            assert_eq!(digits(typed).as_deref(), Ok("428113"), "{typed:?}");
        }
        for typed in ["f7a3 1a56", "1234 5678", "F7A31A56"] {
            let said = digits(typed).unwrap_err();
            assert!(said.contains("security code"), "{typed:?}: {said}");
        }
        for typed in ["", "42811", "4281134", "42811x", "f7a3 1a5"] {
            let said = digits(typed).unwrap_err();
            assert!(said.contains("six digits"), "{typed:?}: {said}");
        }
    }

    #[test]
    fn a_pairing_round_trips_and_its_key_is_not_printed() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/mornye.txt");
        assert_eq!(load_from(&path).unwrap(), None);

        let host = host("192.168.1.20:47710");
        save_to(&path, &host).unwrap();
        assert_eq!(load_from(&path).unwrap(), Some(host.clone()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // One that cannot be written leaves the one there is.
        let scratch = path.with_extension("tmp");
        assert!(!scratch.exists());
        fs::create_dir(&scratch).unwrap();
        let next = Host {
            key: "another".to_owned(),
            ..host.clone()
        };
        assert!(save_to(&path, &next).is_err());
        assert_eq!(load_from(&path).unwrap(), Some(host.clone()));
        fs::remove_dir(&scratch).unwrap();

        assert!(!format!("{host:?}").contains(API_KEY));
        assert_eq!(
            host.shown(),
            Paired {
                name: "Studio".to_owned(),
                address: "192.168.1.20:47710".to_owned(),
                code: "f7a3 1a56".to_owned(),
            }
        );
        assert!(parse("618player-mornye-v9\naddress=a\n").is_err());
        assert!(parse(&format!("{HEADER}\naddress=a\nname=b\n")).is_err());
    }

    #[test]
    fn an_answer_is_read_whole_or_in_chunks_and_says_what_was_wrong() {
        let whole = b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\n{\"queued\":2}trailing";
        assert_eq!(
            parse_answer(whole),
            Some(Answer {
                status: 200,
                body: json!({ "queued": 2 }),
            })
        );
        let chunks = b"HTTP/1.1 403 Forbidden\r\nTransfer-Encoding: chunked\r\n\r\n\
            8\r\n{\"error\"\r\n9;x=1\r\n:\"closed\"\r\n1\r\n}\r\n0\r\n\r\n";
        let refused = parse_answer(chunks).unwrap();
        assert_eq!(refused.status, 403);
        assert_eq!(refused.refusal(), "Mornye: closed");

        let bare = parse_answer(b"HTTP/1.1 502 Bad Gateway\r\n\r\n<html>").unwrap();
        assert_eq!(bare.body, Value::Null);
        assert_eq!(bare.refusal(), "Mornye answered 502.");
        assert_eq!(parse_answer(b"SSH-2.0-OpenSSH\r\n\r\n"), None);
        assert_eq!(parse_answer(b"HTTP/1.1 200 OK\r\n"), None);
    }

    #[test]
    fn pairing_agrees_on_the_pin_and_pins_the_certificate_mornye_showed() {
        let (address, served) = mornye(3);
        let directory = tempdir().unwrap();
        let path = directory.path().join("mornye.txt");
        let before = host("192.168.1.20:47710");
        save_to(&path, &before).unwrap();

        let paired = pair_in(&path, &address, "428 113", PAIRING_TIME).unwrap();
        assert_eq!(
            served.join().unwrap(),
            [
                "/mornye/v1/info",
                "/mornye/v1/pair/start",
                "/mornye/v1/pair/finish"
            ]
        );

        // What Mornye calls itself is kept to a line.
        assert_eq!(paired.name, "Studio");
        assert_eq!(paired.code, "f7a3 1a56");
        // It takes the place of the one before, as the same device.
        let kept = load_from(&path).unwrap().unwrap();
        assert_eq!(
            kept,
            Host {
                address,
                fingerprint: fingerprint(CERTIFICATE),
                ..before
            }
        );
    }

    #[test]
    fn a_pairing_that_comes_to_nothing_says_why_and_leaves_the_one_there_was() {
        /// Changes what the computer answers at a path.
        type Meddler = fn(&str, &mut (u16, Value));
        const INFO: &str = "/mornye/v1/info";
        const START: &str = "/mornye/v1/pair/start";
        const FINISH: &str = "/mornye/v1/pair/finish";
        /// As Mornye 5.6.0 answers an app that pairs the old way.
        fn outdated() -> (u16, Value) {
            let fake = json!({
                "error": "update_required",
                "message": "Pairing needs the current version of Mornye",
                "apiKey": "update_required",
                "serverId": "update_required",
            });
            (200, fake)
        }

        let directory = tempdir().unwrap();
        let path = directory.path().join("mornye.txt");
        save_to(&path, &host("192.168.1.20:47710")).unwrap();
        let before = fs::read(&path).unwrap();
        // `asked` is how many of the three steps are asked, `other` the
        // connection from which another certificate shows.
        let fails_behind = |computer: Computer,
                            pin: &str,
                            asked: usize,
                            other: usize,
                            meddler: Meddler,
                            why: &str| {
            let mut computer = computer;
            let connections = asked + usize::from(other != usize::MAX && other >= asked);
            let (address, served) = serve(connections, other, move |head, body| {
                let mut answer = computer.answer(head, body);
                meddler(head.split(' ').nth(1).unwrap(), &mut answer);
                answer
            });
            let said = pair_in(&path, &address, pin, PAIRING_TIME).unwrap_err();
            assert!(said.contains(why), "{why:?}: {said}");
            assert_eq!(served.join().unwrap(), [INFO, START, FINISH][..asked], "{why}");
            assert_eq!(fs::read(&path).unwrap(), before, "{why}");
            assert!(!path.with_extension("tmp").exists(), "{why}");
        };
        let fails = |computer, pin: &str, asked, why: &str| {
            fails_behind(computer, pin, asked, usize::MAX, |_, _| {}, why);
        };
        let meddled = |asked, meddler, why: &str| {
            fails_behind(Computer::pairing(), PIN, asked, usize::MAX, meddler, why);
        };

        fails(Computer::pairing(), "000000", 3, "not the code Mornye shows");
        let closed = Computer {
            open: false,
            ..Computer::pairing()
        };
        fails(closed, PIN, 2, "Mornye is not pairing.");
        let hasty = Computer {
            patience: Duration::ZERO,
            ..Computer::pairing()
        };
        fails(hasty, PIN, 3, "took too long");
        let busy = Computer {
            busy: true,
            ..Computer::pairing()
        };
        fails(busy, PIN, 2, "asks for a moment");
        // An old one is not even told a message.
        let old = Computer {
            old: true,
            ..Computer::pairing()
        };
        fails(old, PIN, 1, "Update Mornye to 5.6.0");

        // The certificate changes after the first connection, and between
        // the two halves: what is behind the other is told nothing.
        for other in [1, 2] {
            fails_behind(
                Computer::pairing(),
                PIN,
                other,
                other,
                |_, _| {},
                "another certificate",
            );
        }
        // One in the middle: it passes on what Mornye says of itself, and
        // cannot say the certificate it shows is Mornye's.
        fails_behind(
            Computer::pairing(),
            PIN,
            1,
            0,
            |_, _| {},
            "another certificate",
        );
        // Or it says so of its own, and the two sides then disagree.
        fails_behind(
            Computer::pairing(),
            PIN,
            3,
            0,
            |path, (_, said)| {
                if path == INFO {
                    said["fingerprint"] = json!(fingerprint(OTHER_CERTIFICATE));
                }
            },
            "stands between the two",
        );

        // A 200 that names an error, and the key that is none, at each step.
        meddled(
            1,
            |_, answer| *answer = outdated(),
            "is not Mornye Link",
        );
        meddled(
            2,
            |path, answer| {
                if path == START {
                    *answer = outdated();
                }
            },
            "pairs another way",
        );
        meddled(
            3,
            |path, answer| {
                if path == FINISH {
                    *answer = outdated();
                }
            },
            "pairs another way",
        );
        // An error counts even beside the right proof, and whatever it is.
        meddled(
            3,
            |path, (_, said)| {
                if path == FINISH {
                    said["error"] = json!({ "code": 7 });
                }
            },
            "Mornye answered 200.",
        );

        // Who answers has to prove itself before what it says counts.
        meddled(
            3,
            |path, (_, said)| {
                if path == FINISH {
                    said["confirm"] = json!("AAAA");
                }
            },
            "did not prove",
        );
        meddled(
            3,
            |path, (_, said)| {
                if path == FINISH {
                    said.as_object_mut().unwrap().remove("confirm");
                }
            },
            "did not prove",
        );
        meddled(
            3,
            |path, (_, said)| {
                if path == FINISH {
                    said["fingerprint"] = json!("00");
                }
            },
            "another certificate",
        );
        meddled(
            3,
            |path, (_, said)| {
                if path == FINISH {
                    said["serverId"] = json!("another");
                }
            },
            "Another Mornye answered",
        );
        meddled(
            3,
            |path, (_, said)| {
                if path == FINISH {
                    said["apiKey"] = json!("");
                }
            },
            "without giving a key",
        );
        // A key is taken as it is or not at all.
        for meddler in [
            (|path, (_, said)| {
                if path == FINISH {
                    said["apiKey"] = json!("k".repeat(MOST_KEY + 1));
                }
            }) as Meddler,
            |path, (_, said)| {
                if path == FINISH {
                    said["apiKey"] = json!("key\nof-the-test");
                }
            },
            |path, (_, said)| {
                if path == FINISH {
                    said["apiKey"] = json!("key-of-the-test ");
                }
            },
        ] {
            meddled(3, meddler, "a key this app cannot use");
        }
        // Who it is goes into the exchange whole, so it is not cut either.
        meddled(
            1,
            |_, (_, said)| said["serverId"] = json!("s".repeat(MOST_ID + 1)),
            "is not Mornye Link",
        );
        meddled(
            2,
            |path, (_, said)| {
                if path == START {
                    said["message"] = json!("AAAA");
                }
            },
            "makes no sense",
        );
        meddled(
            1,
            |_, (_, said)| said["protocol"] = json!(2),
            "another version of Mornye Link",
        );
    }

    #[test]
    fn each_way_mornye_refuses_a_pairing_has_words_of_its_own() {
        let said = |status, body| pairing_refusal(&Answer { status, body });
        assert_eq!(said(200, json!({ "session": "s", "error": null })), None);
        for (status, body, why) in [
            (403, json!({ "error": "pairing_closed" }), "Pair a phone"),
            (403, json!({ "error": "bad_proof" }), "not the code"),
            (403, json!({ "error": "session_expired" }), "too long"),
            (429, json!({ "error": "rate_limited" }), "a moment"),
            (
                400,
                json!({ "error": "invalid", "message": "Unknown method" }),
                "did not understand the pairing (Unknown method)",
            ),
            (413, json!({ "error": "too_large" }), "too large"),
            (
                500,
                json!({ "error": "internal", "message": "disk\nfull" }),
                "could not keep the pairing (disk full)",
            ),
            (401, json!({ "error": "unauthorized" }), "too old"),
            (404, json!({ "error": "not_found" }), "too old"),
            (502, Value::Null, "Mornye answered 502."),
        ] {
            let said = said(status, body).unwrap();
            assert!(said.contains(why), "{why:?}: {said}");
        }
    }

    #[test]
    fn what_mornye_tells_is_shown_and_kept_only_up_to_a_length() {
        let long = "\u{e9}".repeat(MOST_BYTES as usize / 4);
        let cut = "\u{e9}".repeat(MOST_TEXT);
        assert_eq!(line(&format!(" \n {long}")), cut);
        for error in ["invalid", "internal", "unheard_of"] {
            let answer = Answer {
                status: 400,
                body: json!({ "error": error, "message": long }),
            };
            let said = pairing_refusal(&answer).unwrap();
            assert!(said.contains(&cut), "{error}");
            assert!(said.chars().count() < MOST_TEXT + 150, "{error}");
        }

        let directory = tempdir().unwrap();
        let path = directory.path().join("mornye.txt");
        let mut computer = Computer::pairing();
        let name = long.clone();
        let (address, served) = serve(3, usize::MAX, move |head, body| {
            let (status, mut said) = computer.answer(head, body);
            said["name"] = json!(name);
            (status, said)
        });
        assert_eq!(
            pair_in(&path, &address, PIN, PAIRING_TIME).unwrap().name,
            cut
        );
        served.join().unwrap();
        assert_eq!(load_from(&path).unwrap().unwrap().name, cut);

        // Of two ids that begin alike neither may pass for the other: one
        // that is too long is no download's.
        let told = json!({ "items": [
            { "id": "a-1", "title": long, "artist": long },
            { "id": "i".repeat(MOST_ID + 1), "title": "Second" },
        ] });
        let downloads = downloads_of(&told);
        assert_eq!(downloads.len(), 1);
        assert_eq!(downloads[0].id, "a-1");
        assert_eq!(downloads[0].title, cut);
        assert_eq!(downloads[0].artist, cut);
    }

    #[test]
    fn a_host_that_drips_its_bytes_is_given_up_on_when_the_time_is_over() {
        /// Sends `bytes` one at a time, each long before a read would time
        /// out, for as long as someone listens.
        fn drip(stream: &mut impl Write, bytes: &[u8]) {
            for byte in bytes {
                if stream.write_all(&[*byte]).and_then(|()| stream.flush()).is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        const PATIENCE: Duration = Duration::from_millis(400);
        // Dripping takes several times that, and then the host hangs up.
        const DRIPS: usize = 200;
        let directory = tempdir().unwrap();
        let path = directory.path().join("mornye.txt");

        // In the handshake: a record that is never whole.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let served = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut record = vec![0u8; DRIPS];
            record[..5].copy_from_slice(&[0x16, 3, 3, 0x40, 0]);
            drip(&mut socket, &record);
        });
        let slow = |address: &str| format!("Mornye at {address} took too long to answer.");
        assert_eq!(
            pair_in(&path, &address, PIN, PATIENCE),
            Err(slow(&address))
        );
        served.join().unwrap();

        // In the answer, once the hands are shaken.
        let config = behind(CERTIFICATE, KEY);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let served = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let connection = ServerConnection::new(config).unwrap();
            let mut stream = StreamOwned::new(connection, socket);
            if asked(&mut stream).is_some() {
                let mut answer = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
                answer.resize(DRIPS, b' ');
                drip(&mut stream, &answer);
            }
        });
        assert_eq!(
            pair_in(&path, &address, PIN, PATIENCE),
            Err(slow(&address))
        );
        served.join().unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn what_a_save_that_was_cut_off_left_is_neither_written_into_nor_kept() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("mornye.txt");
        let scratch = scratch_of(&path);
        // One anyone may read, and longer than what is written.
        fs::write(&scratch, "key=left over\n".repeat(100)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&scratch, fs::Permissions::from_mode(0o644)).unwrap();
        }

        let host = host("192.168.1.20:47710");
        save_to(&path, &host).unwrap();
        assert_eq!(load_from(&path).unwrap(), Some(host));
        assert!(!scratch.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        fs::write(&scratch, "key=left over\n").unwrap();
        forget_in(&path);
        assert!(!path.exists());
        assert!(!scratch.exists());
        // Also when it is all there is.
        fs::write(&scratch, "key=left over\n").unwrap();
        forget_in(&path);
        assert!(!scratch.exists());
    }

    #[test]
    fn a_file_that_is_no_pairing_is_put_aside_before_mornye_is_asked() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("mornye.txt");
        let aside = |number: usize| path.with_extension(format!("unread-{number}.txt"));
        let unread: [&[u8]; 3] = [
            b"618player-mornye-v9\nkey=of-a-newer-app\n",
            b"618player-mornye-v1\naddress=cut-off\n",
            b"618player-mornye-v1\naddress=\xff\n",
        ];

        // Mornye does not pair: the file is not lost for that.
        fs::write(&path, unread[0]).unwrap();
        let (address, served) = serve(1, usize::MAX, |_, _| (404, Value::Null));
        assert!(pair_in(&path, &address, PIN, PAIRING_TIME).is_err());
        served.join().unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read(aside(1)).unwrap(), unread[0]);

        // It pairs, as a new device each time, and none put aside before
        // is replaced.
        let mut devices = Vec::new();
        for (number, contents) in unread.iter().enumerate().skip(1) {
            fs::write(&path, contents).unwrap();
            let (address, served) = mornye(3);
            pair_in(&path, &address, PIN, PAIRING_TIME).unwrap();
            served.join().unwrap();
            assert_eq!(fs::read(aside(number + 1)).unwrap(), *contents);
            devices.push(load_from(&path).unwrap().unwrap().device);
        }
        assert_ne!(devices[0], devices[1]);
        assert_eq!(fs::read(aside(1)).unwrap(), unread[0]);
        assert_eq!(fs::read(aside(2)).unwrap(), unread[1]);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 4);
    }

    /// Pairs at `path`, which fails before anything is asked: tells why.
    fn unasked(path: &Path) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let said = pair_in(path, &address, PIN, Duration::from_millis(400)).unwrap_err();
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err(), "Mornye was asked: {said}");
        said
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_put_aside_stops_the_pairing_and_stays() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempdir().unwrap();
        let folder = directory.path().join("kept");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("mornye.txt");
        fs::write(&path, "618player-mornye-v9\n").unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
        // Permissions hold nobody back who runs the tests as root.
        if fs::write(folder.join("probe"), "").is_ok() {
            return;
        }

        let said = unasked(&path);
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(said.contains("could not be put aside"), "{said}");
        assert_eq!(fs::read(&path).unwrap(), b"618player-mornye-v9\n");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    }

    #[test]
    fn a_pairing_that_could_not_be_read_stops_the_next_and_is_not_put_aside() {
        let directory = tempdir().unwrap();
        // A folder in its place: reading fails whoever asks.
        let path = directory.path().join("mornye.txt");
        fs::create_dir(&path).unwrap();
        let said = unasked(&path);
        assert!(said.contains("could not be read"), "{said}");
        assert!(path.is_dir());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = directory.path().join("closed.txt");
            save_to(&path, &host("192.168.1.20:47710")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
            // Root reads it all the same.
            if fs::read(&path).is_err() {
                let said = unasked(&path);
                assert!(said.contains("could not be read"), "{said}");
                assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
            }
        }
    }

    #[test]
    fn an_answer_keeps_what_it_says_out_of_what_is_printed() {
        let answer = Answer {
            status: 200,
            body: json!({ "session": "session-1", "apiKey": API_KEY }),
        };
        let printed = format!("{answer:?}");
        assert!(printed.contains("200"), "{printed}");
        assert!(!printed.contains("session-1"), "{printed}");
        assert!(!printed.contains(API_KEY), "{printed}");
    }

    #[test]
    fn a_connection_goes_where_the_name_led_once_and_asks_for_it_no_more() {
        let (address, served) = mornye(1);
        let at = address.parse().unwrap();
        // A name that leads nowhere: only `at` can be what is connected to.
        let (mut stream, shown) = open_stream(
            "mornye.invalid:47710",
            &[at],
            None,
            Instant::now() + PAIRING_TIME,
        )
        .unwrap();
        assert_eq!(shown, fingerprint(CERTIFICATE));
        stream.conn.send_close_notify();
        let _ = stream.flush();
        drop(stream);
        assert!(served.join().unwrap().is_empty());
    }

    #[test]
    fn a_mornye_that_does_not_let_the_app_download_says_where_to_allow_it() {
        let (address, served) = serve(2, usize::MAX, |_, _| {
            let refused = json!({
                "error": "forbidden",
                "permission": "transfers",
                "message": "This device is not allowed transfers here",
            });
            (403, refused)
        });
        let paired = host(&address);
        let queued = queue_in(&paired, "https://music.example/album/1").unwrap_err();
        assert!(queued.contains("turn on Copy songs"), "{queued}");
        assert_eq!(downloads_in(&paired), Err(queued));
        served.join().unwrap();
    }

    #[test]
    fn a_link_is_queued_by_the_mornye_paired_with_and_by_no_other() {
        let (address, served) = mornye(4);
        let paired = host(&address);

        assert_eq!(queue_in(&paired, " https://music.example/album/1 "), Ok(3));
        assert_eq!(
            queue_in(&paired, "https://music.example/nothing"),
            Err("Mornye: No extension handles this link".to_owned())
        );
        let unknown = Host {
            key: "another".to_owned(),
            ..paired.clone()
        };
        assert_eq!(
            queue_in(&unknown, "https://music.example/album/1"),
            Err("Mornye no longer knows this app: pair again.".to_owned())
        );
        // Another certificate at the address: nothing is asked of it.
        let another = Host {
            fingerprint: "00".repeat(32),
            ..paired.clone()
        };
        assert_eq!(
            queue_in(&another, "https://music.example/album/1"),
            Err("This is not the Mornye the app paired with: pair again.".to_owned())
        );
        served.join().unwrap();

        assert_eq!(
            queue_in(&paired, "  "),
            Err("Paste a link to an album, a playlist or a track.".to_owned())
        );
    }

    #[test]
    fn a_found_track_is_queued_and_mornye_tells_how_far_its_downloads_are() {
        let (address, served) = mornye(3);
        let paired = host(&address);

        let track = json!({ "id": "deezer:3135556", "name": "Harder, Better, Faster, Stronger" });
        assert_eq!(fetch_in(&paired, &track), Ok(1));
        assert_eq!(
            fetch_in(&paired, &json!({ "id": "deezer:1" })),
            Err("Mornye: No download provider".to_owned())
        );

        let download = |id: &str, title: &str, artist: &str, stage, percent| Download {
            id: id.to_owned(),
            title: title.to_owned(),
            artist: artist.to_owned(),
            stage,
            percent,
        };
        assert_eq!(
            downloads_in(&paired),
            Ok(vec![
                download("a-1", "First", "Someone", Stage::Completed, 100),
                download("b-2", "Second", "Someone", Stage::Downloading, 42),
                download("c-3", "Third", "", Stage::Queued, 0),
                // A stage this app does not know waits; what is told is
                // kept to what it can be.
                download("d-4", "Fourth", "Other", Stage::Queued, 100),
            ])
        );
        served.join().unwrap();
    }

    #[test]
    fn a_mornye_on_this_computer_is_told_from_one_elsewhere_and_from_one_asleep() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        assert!(here(&address));
        assert!(answers(&address));
        drop(listener);
        assert!(!answers(&address));

        // An address kept for documentation: nobody's.
        assert!(!here("192.0.2.1:47710"));
        assert!(!here("not an address"));
    }
}
