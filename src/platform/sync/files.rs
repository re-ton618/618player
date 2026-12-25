//! A file on its way between two devices: the side that has it ([`give`])
//! and the side it goes to ([`take`]), each from the offer to the end of
//! it, over one line. When the line breaks both end ([`Trouble::Lost`]),
//! and what is there of the file waits for the next line.
//!
//! What arrives is written to a file in the app's own folder ([`Shelf`]),
//! in order and only ever at its end, so that its length says how far it
//! came. It is named for the device, for what that calls the file, and for
//! the size and the time the file has there: after any restart the same
//! file finds the same bytes, and one that changed meanwhile finds none.
//! Whole, it counts once its hash is the one the other device has, and
//! only then goes into the library ([`Spot::put`]).

use std::collections::hash_map::{Entry, HashMap};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use iroh::endpoint::{Connection, ReadError, ReadExactError, RecvStream, VarInt, WriteError};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc::{error::TrySendError, Receiver, Sender};
use tokio::task::block_in_place;
use tokio::time::timeout;

use super::place::{self, Spot};
use super::wire::{self, Frame, Head};
use super::{note, DeviceId, Failure, Free, Outgoing};
use crate::library::modified_ns;

/// The bytes that are read, sent and written at once.
const PIECE: usize = 256 * 1024;
/// The bytes that stay free on every disk a file is written to: a system
/// without any does worse things than not to sync.
pub(super) const KEEP_FREE: u64 = 256 * 1024 * 1024;
/// How long what arrived in part is kept when nothing goes on with it.
const KEPT_FOR: Duration = Duration::from_secs(60 * 24 * 3600);
/// What a file that arrives is named with: no kind of file any library
/// takes.
const PARTIAL: &str = "part";
/// How often a file is asked for before its device takes it to be no use:
/// for its hash, for its bytes, and for those once more from the start.
const MOST_ASKED: u32 = 4;
/// How long a device whose stream was cut short has to say why.
const REASON_TIME: Duration = Duration::from_secs(10);
/// Why a stream was cut short, or a line closed that takes nothing any more.
const CUT: u32 = 1;
pub(super) const FLOODED: u32 = 6;

/// Why a file does not go further.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Trouble {
    /// The line broke, or everything was stopped here.
    Lost,
    /// It failed here: the other side is to be told.
    Failed(Failure),
    /// The other side ended it, and said why.
    Ended(Failure),
}

impl From<Failure> for Trouble {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

/// A line to a device, as those who speak on it have it.
#[derive(Clone)]
pub(super) struct Talk {
    pub(super) connection: Connection,
    pub(super) frames: Sender<Vec<u8>>,
}

impl Talk {
    /// Says `frame` once those before it are said. A device that reads none
    /// is let go before they pile up.
    pub(super) fn say(&self, frame: &Frame) -> Result<(), Trouble> {
        self.frames.try_send(frame.written()).map_err(|error| {
            if matches!(error, TrySendError::Full(_)) {
                self.connection.close(VarInt::from_u32(FLOODED), b"");
            }
            Trouble::Lost
        })
    }
}

/// What the side a file goes to says of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Word {
    Want(u64),
    Check,
    Have { already: bool },
    Refuse(Failure),
}

/// What the side that has a file says of it, and sends.
pub(super) enum Brought {
    Stream { from: u64, stream: RecvStream },
    Sum([u8; 32]),
    Gone(Failure),
}

/// A file as it is offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Offer {
    pub(super) file: u32,
    pub(super) of: u32,
    pub(super) name: Vec<String>,
    pub(super) size: u64,
    pub(super) modified: i64,
}

/// The file at `path` as it was when it was offered.
struct Source {
    file: File,
    size: u64,
    modified: i64,
}

impl Source {
    fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::other("it is no file"));
        }
        Ok(Self {
            size: metadata.len(),
            modified: modified_ns(&metadata),
            file,
        })
    }

    /// Whether it is still as large and as old.
    fn is_unchanged(&self) -> bool {
        self.file.metadata().is_ok_and(|metadata| {
            metadata.len() == self.size && modified_ns(&metadata) == self.modified
        })
    }
}

/// Hashes the bytes of `file` from where it is, `length` of them, a piece
/// at a time: whoever waits for this may stop waiting between two.
async fn hash_on(file: &mut File, length: u64, hash: &mut Sha256) -> io::Result<()> {
    let mut buffer = vec![0; PIECE];
    let mut left = length;
    while left > 0 {
        let most = usize::try_from(left).map_or(PIECE, |left| left.min(PIECE));
        block_in_place(|| file.read_exact(&mut buffer[..most]))?;
        hash.update(&buffer[..most]);
        left -= most as u64;
        tokio::task::yield_now().await;
    }
    Ok(())
}

/// The next word on a file, unless there is nobody left to say one.
async fn next<T>(words: &mut Receiver<T>) -> Result<T, Trouble> {
    words.recv().await.ok_or(Trouble::Lost)
}

/// Offers the file `out` as `number` and sends what the other side wants of
/// it, until that has it: whether it did before. `moved` is told how many
/// of its bytes are across.
pub(super) async fn give(
    talk: &Talk,
    number: u32,
    out: &Outgoing,
    words: &mut Receiver<Word>,
    mut moved: impl FnMut(u64),
) -> Result<bool, Trouble> {
    if !wire::is_tellable(&out.name) {
        return Err(Failure::Unfit.into());
    }
    let mut source = block_in_place(|| Source::open(&out.path)).map_err(|error| {
        note(format_args!("a file to send could not be read: {error}"));
        Failure::Unread
    })?;
    talk.say(&Frame::Offer {
        file: number,
        of: out.file,
        name: out.name.clone(),
        size: source.size,
        modified: source.modified,
    })?;
    let mut asked = 0;
    loop {
        let word = next(words).await?;
        asked += 1;
        match word {
            Word::Have { already } => return Ok(already),
            Word::Refuse(why) => return Err(Trouble::Ended(why)),
            Word::Want(_) | Word::Check if asked > MOST_ASKED => return Err(Failure::Unfit.into()),
            Word::Check => {
                let mut hash = Sha256::new();
                let hashed = async {
                    source.file.seek(SeekFrom::Start(0))?;
                    hash_on(&mut source.file, source.size, &mut hash).await
                };
                tokio::select! {
                    biased;
                    word = words.recv() => return Err(cut_by(word)),
                    hashed = hashed => hashed.map_err(|_| Failure::Changed)?,
                }
                if !source.is_unchanged() {
                    return Err(Failure::Changed.into());
                }
                talk.say(&Frame::Sum {
                    file: number,
                    hash: hash.finalize().into(),
                })?;
            }
            Word::Want(from) if from <= source.size => {
                tokio::select! {
                    biased;
                    word = words.recv() => return Err(cut_by(word)),
                    sent = send(&talk.connection, number, &mut source, from, &mut moved) => sent?,
                }
            }
            Word::Want(_) => return Err(Failure::Unfit.into()),
        }
    }
}

/// What a word in the middle of something means for a file.
fn cut_by(word: Option<Word>) -> Trouble {
    match word {
        None => Trouble::Lost,
        Some(Word::Refuse(why)) => Trouble::Ended(why),
        Some(_) => Failure::Unfit.into(),
    }
}

/// Sends the bytes of `source` from `from` on, then the hash of all of it.
/// One the other side takes no more of is no trouble here: it says why. One
/// that is dropped halfway is cut short there.
async fn send(
    connection: &Connection,
    number: u32,
    source: &mut Source,
    from: u64,
    moved: &mut impl FnMut(u64),
) -> Result<(), Trouble> {
    let mut stream = connection.open_uni().await.map_err(|_| Trouble::Lost)?;
    let stopped = |error: WriteError| match error {
        WriteError::Stopped(_) => Ok(()),
        _ => Err(Trouble::Lost),
    };
    let head = Head::File { file: number, from };
    if let Err(error) = stream.write_all(&head.written()).await {
        return stopped(error);
    }
    // What the other side has is read as well: the hash is of all of it.
    let mut hash = Sha256::new();
    let mut read = source.file.seek(SeekFrom::Start(0)).map(drop);
    if read.is_ok() {
        read = hash_on(&mut source.file, from, &mut hash).await;
    }
    let mut buffer = vec![0; PIECE];
    let mut at = from;
    while read.is_ok() && at < source.size {
        let most = usize::try_from(source.size - at).map_or(PIECE, |left| left.min(PIECE));
        let bytes = &mut buffer[..most];
        read = block_in_place(|| source.file.read_exact(bytes));
        if read.is_ok() {
            hash.update(&*bytes);
            if let Err(error) = stream.write_all(bytes).await {
                return stopped(error);
            }
            at += most as u64;
            moved(at);
        }
    }
    if read.is_err() || !source.is_unchanged() {
        let _ = stream.reset(VarInt::from_u32(CUT));
        return Err(Failure::Changed.into());
    }
    let hash: [u8; 32] = hash.finalize().into();
    if let Err(error) = stream.write_all(&hash).await {
        return stopped(error);
    }
    let _ = stream.finish();
    Ok(())
}

/// Where files arrive: a folder of the app's own, with one for each device
/// in it. And where they go from there.
pub(super) struct Shelf {
    folder: PathBuf,
    /// The library's folder; none when this device takes no files.
    pub(super) into: Option<PathBuf>,
    free: Free,
    /// The files that are being written, and the bytes that are yet to be
    /// written for each: one is held by one at a time, and what one was let
    /// have no other is. Those that are written are no longer free, and are
    /// not counted here as well.
    held: Mutex<HashMap<PathBuf, u64>>,
}

/// What arrives of one file, held until this is dropped.
struct Holding<'a> {
    shelf: &'a Shelf,
    path: PathBuf,
}

impl Holding<'_> {
    /// So many more bytes of it are written.
    fn wrote(&self, bytes: u64) {
        if let Some(left) = self.shelf.held().get_mut(&self.path) {
            *left = left.saturating_sub(bytes);
        }
    }
}

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        self.shelf.held().remove(&self.path);
    }
}

impl Shelf {
    pub(super) fn new(folder: PathBuf, into: Option<PathBuf>, free: Free) -> Self {
        Self {
            folder,
            into,
            free,
            held: Mutex::default(),
        }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, u64>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn folder_of(&self, device: DeviceId) -> PathBuf {
        self.folder.join(device.to_string())
    }

    /// Where the file `offer` is of arrives: `<its name>-<its state>`, each
    /// told by a hash.
    pub(super) fn path(&self, device: DeviceId, offer: &Offer) -> PathBuf {
        let mut name = Sha256::new();
        for part in &offer.name {
            name.update((part.len() as u64).to_be_bytes());
            name.update(part.as_bytes());
        }
        let state = Sha256::new()
            .chain_update(offer.size.to_be_bytes())
            .chain_update(offer.modified.to_be_bytes())
            .finalize();
        let (name, state) = (crate::hex(&name.finalize()[..16]), crate::hex(&state[..8]));
        self.folder_of(device).join(format!("{name}-{state}.{PARTIAL}"))
    }

    /// Holds the file at `path`, once whoever does lets go of it: one that
    /// was on a line that broke is a moment behind.
    async fn hold(&self, path: PathBuf) -> Holding<'_> {
        // Looked for and taken under one lock: two that came at once would
        // both write to it.
        while !self.takes(&path) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Holding { shelf: self, path }
    }

    fn takes(&self, path: &Path) -> bool {
        match self.held().entry(path.to_path_buf()) {
            Entry::Vacant(free) => {
                free.insert(0);
                true
            }
            Entry::Occupied(_) => false,
        }
    }

    /// Takes away what a device's file had come to while it was another:
    /// it is not gone on with.
    fn drop_earlier(&self, path: &Path) {
        let name = |path: &Path| {
            let name = path.file_name()?.to_str()?;
            Some(name.split_once('-')?.0.to_owned())
        };
        let Some(folder) = path.parent().and_then(|folder| fs::read_dir(folder).ok()) else {
            return;
        };
        for other in folder.flatten().map(|entry| entry.path()) {
            if other != path && name(&other) == name(path) && !self.held().contains_key(&other) {
                let _ = fs::remove_file(&other);
            }
        }
    }

    /// Whether there is room for `left` more bytes of the file that arrives
    /// at `holding`, for the copy of all its `size` it may take to put it at
    /// `spot`, and for what the others were let have.
    fn has_room(&self, holding: &Holding<'_>, spot: &Spot, into: &Path, left: u64, size: u64) -> io::Result<bool> {
        let folder = holding.path.parent().unwrap_or(&self.folder);
        let copied = if spot.is_apart(folder) { size } else { 0 };
        let mut held = self.held();
        let others: u64 = held
            .iter()
            .filter(|(path, _)| **path != holding.path)
            .fold(0, |all, (_, bytes)| all.saturating_add(*bytes));
        let wanted = |bytes: u64| bytes.saturating_add(others).saturating_add(KEEP_FREE);
        // A phone's two places are one disk that says it is two.
        let needed = left.saturating_add(copied);
        let has = (self.free)(folder)? >= wanted(needed)
            && (copied == 0 || (self.free)(into)? >= wanted(copied));
        if has {
            held.insert(holding.path.clone(), needed);
        }
        Ok(has)
    }

    /// Takes away what nothing went on with for long, and what a run that
    /// ended left of its last step.
    pub(super) fn tidy(&self) {
        let devices = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        for folder in devices {
            for file in fs::read_dir(folder.path()).into_iter().flatten().flatten() {
                let path = file.path();
                match path.extension().and_then(OsStr::to_str) {
                    Some(place::COPYING) => {
                        place::clear_copy(&path);
                        continue;
                    }
                    Some(place::NAMING) => {
                        place::clear_name(&path);
                        continue;
                    }
                    _ => {}
                }
                let age = file
                    .metadata()
                    .and_then(|metadata| metadata.modified())
                    .ok()
                    .and_then(|written| written.elapsed().ok());
                if age.is_some_and(|age| age > KEPT_FOR) {
                    let _ = fs::remove_file(&path);
                }
            }
            // Goes only when it is empty.
            let _ = fs::remove_dir(folder.path());
        }
    }

    /// Takes away everything that arrived in part from `device`.
    pub(super) fn clear(&self, device: DeviceId) {
        let _ = fs::remove_dir_all(self.folder_of(device));
    }
}

/// A file that is in the library: where, and whether it was before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Taken {
    pub(super) path: PathBuf,
    pub(super) already: bool,
}

/// What came of one stream of a file.
enum Received {
    Whole,
    /// The bytes that are there are not those of the other side's file.
    Mixed,
}

/// Takes the file `device` offers: finds what is there of it, wants the
/// rest, and puts it in the library. `moved` is told how many of its bytes
/// are there.
pub(super) async fn take(
    talk: &Talk,
    shelf: &Shelf,
    device: DeviceId,
    offer: &Offer,
    brought: &mut Receiver<Brought>,
    moved: impl FnMut(u64),
) -> Result<Taken, Trouble> {
    let holding = shelf.hold(shelf.path(device, offer)).await;
    let taken = take_held(talk, shelf, &holding, offer, brought, moved).await;
    if let Err(Trouble::Ended(Failure::Changed) | Trouble::Failed(Failure::Garbled)) = taken {
        // Nothing goes on with these bytes any more.
        let _ = fs::remove_file(&holding.path);
    }
    taken
}

async fn take_held(
    talk: &Talk,
    shelf: &Shelf,
    holding: &Holding<'_>,
    offer: &Offer,
    brought: &mut Receiver<Brought>,
    mut moved: impl FnMut(u64),
) -> Result<Taken, Trouble> {
    let into = shelf.into.as_deref().ok_or(Failure::Unwilling)?;
    let spot = Spot::of(into, &offer.name).filter(|_| offer.size > 0).ok_or(Failure::Unfit)?;
    let file = offer.file;
    let path = holding.path.as_path();
    let unwritten = |error: io::Error| {
        note(format_args!("a file that arrives could not be written: {error}"));
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Failure::Full,
            _ => Failure::Unwritten,
        }
    };
    block_in_place(|| {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        shelf.drop_earlier(path);
        io::Result::Ok(())
    })
    .map_err(unwritten)?;

    // One of that name and that size is there: is it this one?
    let alike = block_in_place(|| spot.alike(offer.size));
    if !alike.is_empty() {
        talk.say(&Frame::Check { file })?;
        let hash = match next(brought).await? {
            Brought::Sum(hash) => hash,
            Brought::Gone(why) => return Err(Trouble::Ended(why)),
            Brought::Stream { .. } => return Err(Failure::Unfit.into()),
        };
        for there in alike {
            let mut reckoned = Sha256::new();
            let hashed = async {
                hash_on(&mut File::open(&there)?, offer.size, &mut reckoned).await
            };
            tokio::select! {
                biased;
                word = brought.recv() => return Err(ended_by(word)),
                hashed = hashed => if hashed.is_err() { continue },
            }
            if <[u8; 32]>::from(reckoned.finalize()) == hash {
                let _ = fs::remove_file(path);
                return Ok(Taken { path: there, already: true });
            }
        }
    }

    let mut again = false;
    loop {
        let from = block_in_place(|| match fs::metadata(path) {
            // More than there is of it: not of this file.
            Ok(there) if there.len() > offer.size => fs::remove_file(path).map(|()| 0),
            Ok(there) => Ok(there.len()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(error),
        })
        .map_err(unwritten)?;
        let has_room = block_in_place(|| {
            shelf.has_room(holding, &spot, into, offer.size - from, offer.size)
        });
        if !has_room.map_err(unwritten)? {
            return Err(Failure::Full.into());
        }
        talk.say(&Frame::Want { file, from })?;
        moved(from);
        let stream = match next(brought).await? {
            Brought::Stream { from: at, stream } if at == from => stream,
            Brought::Gone(why) => return Err(Trouble::Ended(why)),
            _ => return Err(Failure::Unfit.into()),
        };
        let mut counted = from;
        let mut written = |at: u64| {
            holding.wrote(at - counted);
            counted = at;
            moved(at);
        };
        match receive(path, offer.size, from, stream, brought, &mut written, unwritten).await? {
            Received::Whole => break,
            Received::Mixed => {
                let _ = fs::remove_file(path);
                // What was there from before may be what was wrong; what
                // came in one go and is wrong would be again.
                if from == 0 || again {
                    return Err(Failure::Garbled.into());
                }
                again = true;
            }
        }
    }
    let path = block_in_place(|| spot.put(path)).map_err(unwritten)?;
    Ok(Taken { path, already: false })
}

/// What a word in the middle of something means for a file that arrives.
fn ended_by(word: Option<Brought>) -> Trouble {
    match word {
        None => Trouble::Lost,
        Some(Brought::Gone(why)) => Trouble::Ended(why),
        Some(_) => Failure::Unfit.into(),
    }
}

/// Why a file's stream ended before the file did: its device says so right
/// after, or is given up on.
async fn cut_short(brought: &mut Receiver<Brought>) -> Trouble {
    match timeout(REASON_TIME, brought.recv()).await {
        Ok(word) => ended_by(word),
        Err(_) => Failure::Unfit.into(),
    }
}

/// Writes what `stream` brings behind the first `from` bytes at `path`, up
/// to `size`, and checks all of it against the hash that follows. What is
/// written stays when the line breaks.
async fn receive(
    path: &Path,
    size: u64,
    from: u64,
    mut stream: RecvStream,
    brought: &mut Receiver<Brought>,
    moved: &mut impl FnMut(u64),
    unwritten: impl Fn(io::Error) -> Failure,
) -> Result<Received, Trouble> {
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .open(path)
        .map_err(&unwritten)?;
    let mut reckoned = Sha256::new();
    let hashed = async {
        file.seek(SeekFrom::Start(0))?;
        hash_on(&mut file, from, &mut reckoned).await
    };
    tokio::select! {
        biased;
        word = brought.recv() => return Err(ended_by(word)),
        hashed = hashed => hashed.map_err(&unwritten)?,
    }
    let mut buffer = vec![0; PIECE];
    let mut at = from;
    while at < size {
        // Never more than the file has: what follows is its hash.
        let most = usize::try_from(size - at).map_or(PIECE, |left| left.min(PIECE));
        let read = tokio::select! {
            biased;
            word = brought.recv() => return Err(ended_by(word)),
            read = stream.read(&mut buffer[..most]) => read,
        };
        let bytes = match read {
            Ok(Some(read)) => &buffer[..read],
            // Its device cut it short, and says why.
            Ok(None) | Err(ReadError::Reset(_)) => return Err(cut_short(brought).await),
            Err(_) => return Err(Trouble::Lost),
        };
        block_in_place(|| file.write_all(bytes)).map_err(&unwritten)?;
        reckoned.update(bytes);
        at += bytes.len() as u64;
        moved(at);
    }
    let mut hash = [0; 32];
    let read = tokio::select! {
        biased;
        word = brought.recv() => return Err(ended_by(word)),
        read = stream.read_exact(&mut hash) => read,
    };
    match read {
        Ok(()) => {}
        Err(
            ReadExactError::FinishedEarly(_) | ReadExactError::ReadError(ReadError::Reset(_)),
        ) => return Err(cut_short(brought).await),
        Err(_) => return Err(Trouble::Lost),
    }
    if <[u8; 32]>::from(reckoned.finalize()) != hash {
        return Ok(Received::Mixed);
    }
    block_in_place(|| file.sync_all()).map_err(&unwritten)?;
    Ok(Received::Whole)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_file_that_arrives_is_held_by_one_at_a_time() {
        let shelf = Arc::new(Shelf::new("arriving".into(), None, Arc::new(|_| Ok(0))));
        let within = Arc::new(AtomicU32::new(0));
        for _ in 0..3_000 {
            let start = Arc::new(tokio::sync::Barrier::new(2));
            let both = [0, 1].map(|_| {
                let (shelf, within, start) = (Arc::clone(&shelf), Arc::clone(&within), Arc::clone(&start));
                tokio::spawn(async move {
                    start.wait().await;
                    let held = tokio::time::timeout(Duration::from_micros(200), shelf.hold("one".into()));
                    let Ok(_held) = held.await else {
                        return 0;
                    };
                    let others = within.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_micros(50));
                    within.fetch_sub(1, Ordering::SeqCst);
                    others
                })
            });
            for one in both {
                assert_eq!(one.await.unwrap(), 0, "two hold one file");
            }
        }
    }

    #[tokio::test]
    async fn the_room_a_file_takes_is_counted_once() {
        use std::sync::atomic::AtomicU64;

        let folder = tempfile::tempdir().unwrap();
        let free = Arc::new(AtomicU64::new(KEEP_FREE + 100));
        let told = Arc::clone(&free);
        let told: Free = Arc::new(move |_| Ok(told.load(Ordering::SeqCst)));
        let shelf = Shelf::new(folder.path().to_path_buf(), None, told);
        let spot = Spot::of(folder.path(), &["One.mp3".to_owned()]).unwrap();
        let one = shelf.hold(folder.path().join("one")).await;
        let other = shelf.hold(folder.path().join("other")).await;
        let has_room = |holding: &Holding<'_>, left| {
            shelf.has_room(holding, &spot, folder.path(), left, left).unwrap()
        };
        assert!(has_room(&one, 80));
        // What the first is yet to write is its own.
        assert!(!has_room(&other, 30) && has_room(&other, 20));
        // What it wrote is gone from the disk, and from what is kept for it.
        one.wrote(60);
        free.fetch_sub(60, Ordering::SeqCst);
        assert!(has_room(&other, 20) && !has_room(&other, 21));
        drop(one);
        assert!(has_room(&other, 40));
    }
}
