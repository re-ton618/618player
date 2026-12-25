//! Another device of the user's own, as the rest of the app sees it: looked
//! for on the same network ([`Command::Search`]), paired once over six
//! digits one of the two shows and the other is typed, and from then on
//! sent songs to, and told things, either way.
//!
//! This is all below the screens: the link ([`link`]) finds devices, keeps
//! a line to each that is paired, and carries files; what is to be synced
//! is the app's to say. It runs only between [`Command::Open`] and
//! [`Command::Close`], on a thread of its own.
//!
//! # What stays on the network
//!
//! Nothing here goes through a server: no relay, no lookup and no port of
//! the router's. Devices tell of themselves by mDNS ([`find`]), only while
//! the user looks for one or a sync that was cut off waits for the other,
//! and only what is needed to be dialed: a name, a key and an address. A
//! device that is not paired is told nothing more; it is not even listened
//! to unless this one shows a code, or its user picked it to pair with.
//!
//! # Pairing
//!
//! Each device has a key it keeps for good ([`super::keys`]), and is known
//! by it ([`DeviceId`]). [`Command::ShowCode`] shows six digits here;
//! [`Command::Pair`] is what was typed on the other device, for the one
//! picked from [`Event::Devices`]. Which of the two dials the other does
//! not matter: both try, as the firewall of a computer may let nobody in.
//! A name is a device's own word, and two may have the same.
//!
//! # A session
//!
//! A paired device that is there is ready ([`Device::ready`]) without the
//! app doing anything, and says what it can. Then, and only then:
//!
//! - [`Command::Tell`] tells it a letter: bytes of the app's own, at most
//!   [`MOST_LETTER`], which come out as [`Event::Told`] in the order they
//!   were told, whole or not at all. The link does not look into them, so
//!   what comes in is to be read as what it is: another device's word.
//!   A letter to a device that is not ready goes nowhere, and one on its
//!   way when the line breaks is lost with it. A device that lets more than
//!   [`MOST_UNSENT`] of them wait is taken for gone, so what is long is told
//!   a piece at a time, each once the one before was answered. Whoever read one lets go of
//!   it ([`Letter`]): the device's next ones wait for that.
//! - [`Command::Send`] sends it files. Each is told of as it goes
//!   ([`Event::File`]). What is not across when the line breaks waits, and
//!   goes on from the byte it had come to once the device is back, under
//!   whatever address. After a restart of either app the files are to be
//!   sent again: what had arrived of one is still there, and one that had
//!   arrived whole is not sent twice ([`Step::Done`], `already`).
//!
//! Nothing that comes in ever takes the place of a file that is there, and
//! nothing is ever deleted but what is left of files that did not arrive.

mod files;
mod find;
mod link;
mod pair;
mod paired;
mod place;
mod wire;

use std::fmt;
use std::net::SocketAddr;
use std::ops::Deref;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use data_encoding::BASE32_DNSSEC;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tokio::sync::OwnedSemaphorePermit;

/// The characters of a device's name that are shown, at most.
const MOST_NAME: usize = 40;
/// The bytes of a letter ([`Command::Tell`]), at most.
pub(crate) const MOST_LETTER: usize = 16 * 1024 * 1024;
/// The letters of one device that are held here at once, at most; and the
/// bytes of letters that wait for one that does not take them.
const MOST_UNREAD: usize = 2;
const MOST_UNSENT: usize = 4 * MOST_LETTER;
/// What a written address starts with ([`Address`]).
const PREFIX: &str = "618sync1-";

/// Tells the system's log, and the report the user may copy, what the link
/// did or what kept it from it. No code and no key is ever said.
fn note(said: impl fmt::Display) {
    super::report_error(&format!("Sync: {said}"));
}

/// A device, by the public half of the key it keeps: what it proves to be
/// its own on every line to it, which its name is not.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct DeviceId([u8; 32]);

impl DeviceId {
    /// The device that was `written`; none for what is no key.
    pub(crate) fn read(written: &str) -> Option<Self> {
        let bytes = BASE32_DNSSEC.decode(written.as_bytes()).ok()?;
        let bytes: [u8; 32] = bytes.try_into().ok()?;
        iroh::EndpointId::from_bytes(&bytes).ok()?;
        Some(Self(bytes))
    }
}

impl DeviceId {
    /// A few letters of its key, to tell it from another of its name. They
    /// prove nothing: who is who is told by the code.
    pub(crate) fn mark(self) -> String {
        self.to_string()[..6].to_uppercase()
    }
}

impl From<iroh::EndpointId> for DeviceId {
    fn from(id: iroh::EndpointId) -> Self {
        Self(*id.as_bytes())
    }
}

/// 52 lowercase letters and digits, which fit a label of a DNS name.
impl fmt::Display for DeviceId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&BASE32_DNSSEC.encode(&self.0))
    }
}

/// The start of it, which tells it from the others of a log.
impl fmt::Debug for DeviceId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:.8}", self.to_string())
    }
}

/// Where a device is, written out: for reaching one where nothing is found
/// by itself, as between a computer and an emulator on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Address {
    pub(crate) id: DeviceId,
    pub(crate) at: SocketAddr,
}

impl Address {
    /// The address that was `written`, as [`fmt::Display`] writes one.
    #[cfg_attr(not(test), allow(dead_code, reason = "no address is typed in the app yet"))]
    pub(crate) fn read(written: &str) -> Option<Self> {
        let (id, at) = written.trim().strip_prefix(PREFIX)?.split_once('@')?;
        Some(Self {
            id: DeviceId::read(id)?,
            at: at.parse().ok()?,
        })
    }
}

impl fmt::Display for Address {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{PREFIX}{}@{}", self.id, self.at)
    }
}

/// What a device says it can, once it is ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Abilities {
    /// It takes files: a phone before Android 11 has nowhere to put them.
    pub(crate) receives: bool,
}

/// A device that is paired, or that was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Device {
    pub(crate) id: DeviceId,
    /// What it calls itself: a claim, which any device may copy. Empty for
    /// one that has said nothing yet.
    pub(crate) name: String,
    /// Its mark is to be shown beside its name ([`DeviceId::mark`]): it is
    /// not paired, and any device may take the name of another, down to
    /// letters that only look the same; or another of the list goes by it.
    pub(crate) is_marked: bool,
    pub(crate) paired: bool,
    /// It was found on the network, or its address was typed.
    pub(crate) near: bool,
    /// There is a line to it, over which it said what it can: it can be
    /// told letters and sent files.
    pub(crate) ready: Option<Abilities>,
}

/// A file to be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outgoing {
    /// The app's number for it, which every [`Event::File`] of it carries.
    pub(crate) file: u32,
    pub(crate) path: PathBuf,
    /// The folders it is in and then its own name, from the library's
    /// folder on: where the other device puts it in its own ([`parts`]).
    pub(crate) name: Vec<String>,
}

/// `relative`, a path from the library's folder on, part by part, as it is
/// told to another device, whose paths may be written in another way.
pub(crate) fn parts(relative: &Path) -> Vec<String> {
    relative
        .components()
        .filter_map(|part| match part {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// What the app asks of the link.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Command {
    /// Starts it. This device calls itself `name`, and puts the files it is
    /// sent `into` a folder of its library, or takes none. What comes of it
    /// is [`Event::Opened`] or [`Event::Closed`].
    Open {
        name: String,
        into: Option<PathBuf>,
    },
    /// Looks for other devices and lets this one be found, or no longer.
    Search(bool),
    /// Takes this for where a device is, as if it had been found there.
    #[cfg_attr(not(test), allow(dead_code, reason = "no address is typed in the app yet"))]
    Dial(Address),
    /// Shows a new code here for another device to be typed, in place of the
    /// one before: once, for a few minutes and a few tries.
    ShowCode,
    HideCode,
    /// Pairs with the device that shows `code`.
    Pair { device: DeviceId, code: String },
    /// Pairs with no device any more, or not with the one that is picked.
    CancelPair,
    /// Forgets a device that is paired: neither knows the other from then
    /// on, and what is left here of files it had not sent whole goes.
    Forget(DeviceId),
    /// Sends files to a paired device, after those it is being sent.
    Send { to: DeviceId, files: Vec<Outgoing> },
    /// Takes the files a paired device offers from now on, or no longer. Any
    /// it offers without that are turned away: nothing comes but for a sync
    /// this device knows of.
    Take { from: DeviceId, takes: bool },
    /// Ends what is being sent either way. What arrived in part stays, to
    /// go on from.
    Stop(DeviceId),
    /// Tells a device that is ready something of the app's own.
    Tell { to: DeviceId, letter: Vec<u8> },
    /// Ends every line and stops. To be sent as soon as nobody looks for a
    /// device and nothing is being synced: while it is open, this device is
    /// awake a few times a second, and answers whoever knows it.
    Close,
}

/// The code stays out of what is logged.
impl fmt::Debug for Command {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Open { .. } => "Open",
            Self::Search(_) => "Search",
            Self::Dial(_) => "Dial",
            Self::ShowCode => "ShowCode",
            Self::HideCode => "HideCode",
            Self::Pair { .. } => "Pair",
            Self::CancelPair => "CancelPair",
            Self::Forget(_) => "Forget",
            Self::Send { .. } => "Send",
            Self::Take { .. } => "Take",
            Self::Stop(_) => "Stop",
            Self::Tell { .. } => "Tell",
            Self::Close => "Close",
        };
        formatter.write_str(name)
    }
}

/// What the link tells the app.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Event {
    /// It runs: where this device is, to be typed elsewhere.
    Opened(Vec<Address>),
    /// It does not run, or no longer: why, when it was not asked to stop.
    Closed(Option<String>),
    /// The devices that are paired or were found, whenever that changes.
    Devices(Vec<Device>),
    /// The digits to show, and how long they are good for.
    Code { digits: String, lasts: Duration },
    /// The code is good for nothing any more.
    CodeOver(CodeOver),
    /// The two are paired: said on both.
    Paired(DeviceId),
    /// Nothing came of [`Command::Pair`].
    Unpaired { device: DeviceId, why: Unpaired },
    /// A device is paired no more, as this one forgot it or, `by_it`, as it
    /// said it does not know this one.
    Forgotten { device: DeviceId, by_it: bool },
    /// How a file fares that goes to a device or comes from it.
    File {
        device: DeviceId,
        way: Way,
        file: u32,
        step: Step,
    },
    /// Every file either way was stopped, here or, `by_it`, by the device.
    Stopped { device: DeviceId, by_it: bool },
    /// A device closed its link, with its app or its tab: whatever it was at
    /// is over there. One that is gone without a word only is not ready.
    Left(DeviceId),
    /// The line to a device was closed as it had only a way left over the
    /// internet, which nothing goes.
    Strayed(DeviceId),
    /// A paired device told something ([`Command::Tell`]).
    Told { from: DeviceId, letter: Letter },
    /// Something that is wrong here and nothing else tells: a sentence.
    Trouble(String),
}

/// What a paired device told, as it arrived. No more than [`MOST_UNREAD`]
/// of one device are held at once: the next is taken only as one of these
/// is dropped, so whoever has read one lets go of it.
#[derive(Clone)]
pub(crate) struct Letter {
    bytes: Arc<Vec<u8>>,
    _held: Arc<OwnedSemaphorePermit>,
}

impl Deref for Letter {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

#[cfg(test)]
impl From<Vec<u8>> for Letter {
    fn from(bytes: Vec<u8>) -> Self {
        let held = Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned();
        Self {
            bytes: Arc::new(bytes),
            _held: Arc::new(held.expect("nobody else has it")),
        }
    }
}

impl PartialEq for Letter {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes
    }
}

impl Eq for Letter {}

impl fmt::Debug for Letter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Letter({} bytes)", self.bytes.len())
    }
}

/// Why a code is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodeOver {
    /// A device was paired with it.
    Used,
    Expired,
    /// Too many wrong ones were typed, or guessed: anyone on the network may
    /// have. Another is shown only when the user asks for it, never by
    /// itself, as each gives whoever guesses as many tries again.
    Tried,
    Hidden,
}

/// Why two devices are not paired.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unpaired {
    /// What was typed is not six digits.
    NoCode,
    /// The device was not reached.
    Unreached,
    /// The device shows no code, or no longer.
    Closed,
    /// It is another code: how many more tries there are.
    Wrong { left: u32 },
    /// The line broke, or the device stopped answering.
    Interrupted,
    /// The device could not prove that it shows the code.
    Unproven,
    /// The pairing could not be kept, on either.
    Unkept,
}

impl fmt::Display for Unpaired {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoCode => "The code is the six digits the other device shows.",
            Self::Unreached => {
                "The device could not be reached. Both have to be on the same network, with \
                 this open."
            }
            Self::Closed => "The device shows no code any more. Have it show a new one.",
            Self::Wrong { left: 0 } => {
                "That was not the code. Have the device show a new one to try again."
            }
            Self::Wrong { .. } => "That is not the code the device shows.",
            Self::Interrupted => "The connection broke before the two were paired. Try again.",
            Self::Unproven => {
                "The device could not prove that it shows this code. It may not be the one it \
                 says it is."
            }
            Self::Unkept => "The pairing could not be saved.",
        })
    }
}

/// Which way a file goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Way {
    /// To the device: the number is the app's ([`Outgoing::file`]).
    To,
    /// From the device: the number is the link's, another each time the
    /// file is begun or gone on with ([`Step::Begun`] tells which it is).
    From,
}

/// How a file fares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// It is offered, or goes on: the number the app of the device that
    /// has it knows it by ([`Outgoing::file`]), what it is called here, and
    /// its bytes.
    Begun { of: u32, name: String, size: u64 },
    /// How many of its bytes are there, those from before included.
    Moved(u64),
    /// All of it is there, and is what was sent. Where, on the device it
    /// came to; `already` when it was there before.
    Done {
        path: Option<PathBuf>,
        already: bool,
    },
    /// The line broke: it goes on once the device is back.
    Waits,
    /// It does not go.
    Failed(Failure),
}

/// Why a file does not go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The one that has it cannot read it.
    Unread,
    /// It changed each time it was being sent.
    Changed,
    /// The one it goes to takes no files.
    Unwilling,
    /// It is no song by its name, is empty, or has no name to be kept by.
    Unfit,
    /// The one it goes to has no room for it.
    Full,
    /// The one it goes to cannot write it.
    Unwritten,
    /// What arrived is not what was sent, more than once.
    Garbled,
    /// It was still being offered as everything was stopped, or is for a
    /// device that is in no sync with this one any more.
    Stopped,
    /// It is for a device this one is not paired with.
    Unpaired,
}

impl Failure {
    /// What it is called on the way to another device.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Unread => "unread",
            Self::Changed => "changed",
            Self::Unwilling => "unwilling",
            Self::Unfit => "unfit",
            Self::Full => "full",
            Self::Unwritten => "unwritten",
            Self::Garbled => "garbled",
            Self::Stopped => "stopped",
            Self::Unpaired => "unpaired",
        }
    }

    /// The failure a device told of. One this version does not know is told
    /// as the least it can be: the file was not taken.
    pub(crate) fn of_code(code: &str) -> Self {
        match code {
            "unread" => Self::Unread,
            "changed" => Self::Changed,
            "unwilling" => Self::Unwilling,
            "full" => Self::Full,
            "unwritten" => Self::Unwritten,
            "garbled" => Self::Garbled,
            "stopped" => Self::Stopped,
            "unpaired" => Self::Unpaired,
            _ => Self::Unfit,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unread => "The file could not be read.",
            Self::Changed => "The file kept changing while it was sent.",
            Self::Unwilling => "The other device takes no songs.",
            Self::Unfit => "The file is not one a library takes.",
            Self::Full => "There is not enough room for it.",
            Self::Unwritten => "The file could not be written.",
            Self::Garbled => "What arrived is not what was sent.",
            Self::Stopped => "The sync was stopped.",
            Self::Unpaired => "The two devices are not paired any more.",
        })
    }
}

/// How many bytes are free where `path` is.
pub(crate) fn free(path: &Path) -> std::io::Result<u64> {
    place::free(path)
}

/// Tells how many bytes are free where a path is.
type Free = Arc<dyn Fn(&Path) -> std::io::Result<u64> + Send + Sync>;

/// What a link runs with that is not the app's to say.
struct Setting {
    /// Where its key, whom it is paired with and what arrived in part are.
    home: PathBuf,
    free: Free,
    /// Nothing of it leaves this computer, and nothing is looked for.
    #[cfg(test)]
    alone: bool,
}

/// The app's link, for [`leave`].
#[cfg(target_os = "android")]
static LINK: std::sync::Mutex<Option<UnboundedSender<Command>>> = std::sync::Mutex::new(None);

/// Closes the app's link from whatever thread this is, and gives it a moment
/// to say so to the other device: the system ends the app as soon as this
/// returns, and what is told only by a silence comes late and says less.
#[cfg(target_os = "android")]
pub(crate) fn leave() {
    use std::sync::atomic::Ordering;

    const MOMENT: Duration = Duration::from_millis(500);
    let link = LINK.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    let Some(link) = link else {
        return;
    };
    let _ = link.send(Command::Close);
    let begun = std::time::Instant::now();
    while link::RUNS.load(Ordering::Acquire) && begun.elapsed() < MOMENT {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The handle of the link's thread, which ends when this is dropped.
pub(crate) struct Link {
    commands: UnboundedSender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl Link {
    /// Starts the link, which reports through `emit` until it returns false
    /// (nobody listens any more). It waits, and touches neither the network
    /// nor the disk, until it is opened.
    pub(crate) fn spawn(emit: impl FnMut(Event) -> bool + Send + 'static) -> Self {
        let home = super::data_local_dir().unwrap_or_else(std::env::temp_dir);
        let link = Self::spawn_with(
            Setting {
                home: home.join("618player"),
                free: Arc::new(place::free),
                #[cfg(test)]
                alone: false,
            },
            emit,
        );
        #[cfg(target_os = "android")]
        LINK.lock().unwrap_or_else(std::sync::PoisonError::into_inner).replace(link.commands.clone());
        link
    }

    fn spawn_with(setting: Setting, emit: impl FnMut(Event) -> bool + Send + 'static) -> Self {
        let (commands, receiver) = unbounded_channel();
        let thread = std::thread::Builder::new()
            .name("sync".to_owned())
            .spawn(move || link::run(receiver, emit, &setting))
            .inspect_err(|error| note(format_args!("the link's thread did not start: {error}")))
            .ok();
        Self { commands, thread }
    }

    pub(crate) fn send(&self, command: Command) {
        // The link only goes away with the app.
        let _ = self.commands.send(command);
    }

    /// Closes the link and waits until those it was connected to were told,
    /// a few seconds at most: for when the app is about to go. Cut short,
    /// they would find out only by the silence.
    pub(crate) fn finish(mut self) {
        self.send(Command::Close);
        drop(self.commands);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests;
