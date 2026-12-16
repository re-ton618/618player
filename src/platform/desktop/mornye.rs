//! Mornye, the app that fetches music: this app asks a Mornye on the network
//! to queue what a link names, or a track a search found ([`catalog`]), and
//! Mornye downloads it with the service and the quality chosen there. It
//! tells how far its downloads are, and is opened when it is on this
//! computer and not running. Nothing is fetched here; what Mornye writes
//! shows once its folder is one of the library's.
//!
//! The desktop Mornye serves "Mornye Link" for its phone app: HTTPS on a port
//! of its own, behind a certificate it signed itself, which a device pins as
//! it pairs. Pairing proves the six digits Mornye shows together with the
//! certificate seen ([`proof`]) and is answered with the key every later
//! request carries. Read from Mornye's `rust_backend/crates/link`; its
//! contract is not published, so what Mornye answers is checked, never
//! trusted.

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

use crate::platform::mornye::{Download, Found, Paired, Stage};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-mornye-v1";

/// The first port Mornye Link tries (47710 to 47729): the one an address
/// without a port means.
const DEFAULT_PORT: u16 = 47710;
/// Who the certificate is for; the fingerprint is what is checked.
const SERVER_NAME: &str = "mornye.local";
/// What a proof is of, before the fingerprint and the device.
const PROOF_CONTEXT: &str = "mornye-link-pair-v1:";
/// The digits of the PIN Mornye shows.
const PIN_LENGTH: usize = 6;
/// The hex digits of the fingerprint Mornye shows as its security code.
const CODE_LENGTH: usize = 8;

const CONNECT: Duration = Duration::from_secs(5);
/// Mornye resolves a link before it answers: a long playlist takes a while.
const ANSWER: Duration = Duration::from_secs(90);
/// The most of an answer that is read.
const MOST_BYTES: u64 = 1024 * 1024;
/// How long a Mornye that is running takes to say so.
const KNOCK: Duration = Duration::from_secs(1);
/// How long Mornye has to open and to share, and how often it is asked.
const OPENING: Duration = Duration::from_secs(45);
const OPENING_STEP: Duration = Duration::from_millis(500);
/// What opens Mornye: its own scheme, which it reads nothing from.
const OPENER: &str = "mornye://618player";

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
    let address = authority(address)?;
    let pin = digits(pin)?;
    let path = host_path();
    // The same device to Mornye as before: pairing again replaces its key.
    let device = load_from(&path)
        .ok()
        .flatten()
        .map_or_else(new_device, |host| host.device);
    let host = pair_with(&address, &pin, &device)?;
    save_to(&path, &host).map_err(|error| format!("The pairing could not be kept: {error}"))?;
    Ok(host.shown())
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
    match fs::remove_file(host_path()) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => eprintln!("Mornye pairing removal failed: {error}"),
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

/// Writes the pairing where only the user reads it: it holds the key.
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
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(contents.as_bytes())?;
    Ok(())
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

fn pair_with(address: &str, pin: &str, device: &str) -> Result<Host, String> {
    // Whatever answers is listened to: the proof ties its certificate to
    // the PIN, so another's certificate is turned away by Mornye.
    let (mut stream, fingerprint) = open_stream(address, None)?;
    let body = json!({
        "deviceId": device,
        "name": crate::TITLE,
        "platform": std::env::consts::OS,
        "proof": proof(pin, &fingerprint, device),
    });
    let answer = exchange(
        &mut stream,
        address,
        "POST",
        "/mornye/v1/pair",
        None,
        Some(&body),
    )?;
    let text = |name: &str| {
        answer
            .body
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    match (answer.status, text("error")) {
        (200, _) => {}
        (403, Some("pairing_closed")) => {
            return Err(
                "Mornye is not pairing. There, open Settings, Mornye on your phone, Pair a phone."
                    .to_owned(),
            );
        }
        (403, Some("bad_proof")) => return Err("That is not the code Mornye shows.".to_owned()),
        (429, _) => return Err("Mornye asks for a moment before another try.".to_owned()),
        _ => return Err(answer.refusal()),
    }
    if text("fingerprint").is_some_and(|told| told != fingerprint) {
        return Err("Mornye answered behind another certificate than its own.".to_owned());
    }
    let key = text("apiKey").ok_or("Mornye paired without giving a key.")?;
    Ok(Host {
        address: address.to_owned(),
        name: line(text("name").unwrap_or("Mornye")),
        fingerprint,
        device: device.to_owned(),
        key: line(key),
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
    let (mut stream, _) = open_stream(&host.address, Some(&host.fingerprint))?;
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
            let progress = item.get("progress").and_then(Value::as_f64).unwrap_or(0.0);
            Some(Download {
                id: text(item, "id")?,
                title: text(item, "title")?,
                artist: text(item, "artist").unwrap_or_default(),
                stage,
                percent: (progress.clamp(0.0, 1.0) * 100.0).round() as u8,
            })
        })
        .collect()
}

/// What a device sends to pair: the PIN keys a MAC of the certificate it
/// saw and of who it is, so the PIN never crosses and a relay behind
/// another certificate proves nothing.
fn proof(pin: &str, fingerprint: &str, device: &str) -> String {
    let message = format!("{PROOF_CONTEXT}{fingerprint}:{device}");
    hex(&hmac_sha256(pin.as_bytes(), message.as_bytes()))
}

/// HMAC-SHA256 (RFC 2104), which sha2 alone does not make.
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner = Sha256::new()
        .chain_update(block.map(|byte| byte ^ 0x36))
        .chain_update(message)
        .finalize();
    let outer = Sha256::new()
        .chain_update(block.map(|byte| byte ^ 0x5c))
        .chain_update(inner)
        .finalize();
    let mut mac = [0u8; 32];
    mac.copy_from_slice(&outer);
    mac
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// Lowercase hex SHA-256 of a DER certificate, as Mornye tells its own.
fn fingerprint(certificate: &[u8]) -> String {
    hex(&Sha256::digest(certificate))
}

/// One line of a file: what Mornye told, without what would end it.
fn line(told: &str) -> String {
    told.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Takes the certificate whose fingerprint is `wanted`, or any when none is
/// wanted yet (pairing, where the proof stands for it). Who signed it and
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

/// Connects to the Mornye at `address` and shakes hands: the stream, and
/// the fingerprint of the certificate it showed (`pinned`, when one is).
fn open_stream(
    address: &str,
    pinned: Option<&str>,
) -> Result<(StreamOwned<ClientConnection, TcpStream>, String), String> {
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

    let mut socket = connect(address)?;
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

fn connect(address: &str) -> Result<TcpStream, String> {
    let unreachable = || format!("Nothing answers at {address}. Is Mornye open, and sharing?");
    let mut last = None;
    for resolved in address.to_socket_addrs().map_err(|_| unreachable())? {
        match TcpStream::connect_timeout(&resolved, CONNECT) {
            Ok(socket) => {
                socket
                    .set_read_timeout(Some(ANSWER))
                    .and_then(|()| socket.set_write_timeout(Some(ANSWER)))
                    .map_err(|error| error.to_string())?;
                return Ok(socket);
            }
            Err(error) => last = Some(error),
        }
    }
    drop(last);
    Err(unreachable())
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
#[derive(Debug, PartialEq)]
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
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

    /// A Mornye Link that answers `requests` requests as Mornye does: it
    /// pairs who proves the PIN, and queues three tracks for who holds
    /// the key.
    fn mornye(requests: usize) -> (String, thread::JoinHandle<()>) {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(CERTIFICATE.to_vec())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
            )
            .unwrap();
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let served = thread::spawn(move || {
            for _ in 0..requests {
                let (socket, _) = listener.accept().unwrap();
                let connection = ServerConnection::new(Arc::clone(&config)).unwrap();
                let mut stream = StreamOwned::new(connection, socket);
                // One the client turns away never asks.
                let Some((head, body)) = asked(&mut stream) else {
                    continue;
                };
                let (status, said) = answered(&head, &body);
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
        let shown = fingerprint(CERTIFICATE);
        if head.starts_with("POST /mornye/v1/pair ") {
            let device = body["deviceId"].as_str().unwrap();
            return if body["proof"] == proof(PIN, &shown, device) {
                let paired = json!({
                    "apiKey": API_KEY,
                    "serverId": "server",
                    "name": "Studio\n",
                    "fingerprint": shown,
                });
                (200, paired)
            } else {
                (403, json!({ "error": "bad_proof" }))
            };
        }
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
    fn a_proof_is_the_pins_mac_of_the_certificate_and_the_device() {
        // RFC 4231's second case.
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // A key longer than a block is hashed first (its sixth case).
        assert_eq!(
            hex(&hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
        // As `openssl dgst -sha256 -hmac 123456` makes it.
        assert_eq!(
            proof("123456", "abc", "618player-1"),
            "01a8c4f5f99ba16913b733c5be59a61d35010b4f347dc3eb2980780433db6c08"
        );
        assert_eq!(
            fingerprint(CERTIFICATE),
            "f7a31a564407b82fe2e8a52857a502f9d4b78a2f6f6a52d03fe1f8fb168ca1ee"
        );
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
    fn pairing_proves_the_pin_and_pins_the_certificate_mornye_showed() {
        let (address, served) = mornye(2);

        assert_eq!(
            pair_with(&address, "000000", "618player-1"),
            Err("That is not the code Mornye shows.".to_owned())
        );
        let paired = pair_with(&address, PIN, "618player-1").unwrap();
        served.join().unwrap();

        assert_eq!(paired.fingerprint, fingerprint(CERTIFICATE));
        assert_eq!(paired.key, API_KEY);
        // What Mornye calls itself is kept to a line.
        assert_eq!(paired.name, "Studio");
        assert_eq!(paired.address, address);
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
