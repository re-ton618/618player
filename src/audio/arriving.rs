//! A file that is still arriving: a room's host sends a track's own file,
//! and its guest plays what has come of it so far. What writes the file
//! ([`Arriving::write`]) knows nothing of playback and what reads it
//! ([`Reader`]) nothing of the network: a read of what has not arrived
//! fails at once, never waits, and tells what it lacked
//! ([`Arriving::on_lack`]), so that whoever sends the file sends that next.
//!
//! The file is another player's word. It is no longer than it was said to
//! be, nothing is written past that, and only what was written is read.

use std::fmt;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// What lies this close behind the last bytes written comes by itself, as
/// the file is sent on: it is not asked for.
const NEAR: u64 = 512 * 1024;
/// Unless nothing was written for this long: then what is lacked is asked
/// for wherever it lies.
const STALL: Duration = Duration::from_millis(300);
/// How long the same lack is not asked for again.
const AGAIN: Duration = Duration::from_secs(1);

/// Spans of a file, in order, none touching the next.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Spans(Vec<(u64, u64)>);

impl Spans {
    /// Takes in the bytes from `from` up to `to`.
    pub(crate) fn add(&mut self, from: u64, to: u64) {
        if from >= to {
            return;
        }
        let first = self.0.partition_point(|&(_, end)| end < from);
        let (mut from, mut to) = (from, to);
        let mut last = first;
        while let Some(&(start, end)) = self.0.get(last).filter(|&&(start, _)| start <= to) {
            from = from.min(start);
            to = to.max(end);
            last += 1;
        }
        self.0.splice(first..last, [(from, to)]);
    }

    /// How many bytes follow `from` with none missing.
    pub(crate) fn ahead(&self, from: u64) -> u64 {
        let index = self.0.partition_point(|&(_, end)| end <= from);
        match self.0.get(index) {
            Some(&(start, end)) if start <= from => end - from,
            _ => 0,
        }
    }

    /// The first bytes missing at or after `from` of a file of `size`:
    /// where they start and end.
    pub(crate) fn gap(&self, from: u64, size: u64) -> Option<(u64, u64)> {
        let start = from + self.ahead(from);
        if start >= size {
            return None;
        }
        let index = self.0.partition_point(|&(begin, _)| begin <= start);
        let end = self.0.get(index).map_or(size, |&(begin, _)| begin.min(size));
        Some((start, end))
    }

    /// The bytes of all the spans.
    pub(crate) fn total(&self) -> u64 {
        self.0.iter().map(|(from, to)| to - from).sum()
    }
}

/// The handle of a file that is arriving: whoever receives it writes with
/// one, and the engine reads with another.
#[derive(Clone)]
pub(crate) struct Arriving(Arc<Shared>);

struct Shared {
    path: PathBuf,
    size: u64,
    /// It was here before it was asked for ([`Arriving::whole_if`]).
    was_here: bool,
    /// Counts what happened to the file: a reader that lacked something
    /// tries again only once this moved.
    version: AtomicU64,
    state: Mutex<State>,
}

struct State {
    /// What writes the file, until it is whole or withdrawn, and not
    /// while it rests ([`Arriving::rest`]).
    file: Option<File>,
    have: Spans,
    /// The file is not coming any more.
    gone: bool,
    /// Where the last bytes written ended, and when they were.
    end: u64,
    written: Instant,
    /// What was last asked for, and when.
    asked: Option<(u64, Instant)>,
    ask: Option<Box<dyn Fn(u64) + Send>>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A reader lacked the byte at `offset`: it is asked for, unless it
    /// comes by itself or was just asked for.
    fn lack(&self, offset: u64) {
        let now = Instant::now();
        let mut state = self.state();
        if state.gone || offset >= self.size {
            return;
        }
        let coming = (state.end..state.end.saturating_add(NEAR)).contains(&offset)
            && now.duration_since(state.written) < STALL;
        let asked = state
            .asked
            .is_some_and(|(asked, at)| asked == offset && now.duration_since(at) < AGAIN);
        if coming || asked {
            return;
        }
        state.asked = Some((offset, now));
        if let Some(ask) = &state.ask {
            ask(offset);
        }
    }
}

impl Arriving {
    /// A new file at `path`, of which nothing has arrived, that is to be
    /// `size` bytes. One that is there already is not written over.
    pub(crate) fn create(path: PathBuf, size: u64) -> io::Result<Self> {
        let file = OpenOptions::new().write(true).create_new(true).open(&path)?;
        Ok(Self(Arc::new(Shared {
            path,
            size,
            was_here: false,
            version: AtomicU64::new(0),
            state: Mutex::new(State {
                file: Some(file),
                have: Spans::default(),
                gone: false,
                end: 0,
                written: Instant::now(),
                asked: None,
                ask: None,
            }),
        })))
    }

    /// [`Self::whole_if`], whatever the file is: what a test plays.
    #[cfg(test)]
    pub(crate) fn whole(path: PathBuf) -> io::Result<Self> {
        Self::whole_if(path, |_| Ok(()))
    }

    /// The file at `path` as it is now, every byte of it here: one this
    /// player had all along, read as an arriving one is. It lacks nothing,
    /// and nothing is written to it. What the file tells of itself as it
    /// is opened is `is`'s to refuse, when it is not the file meant.
    pub(crate) fn whole_if(
        path: PathBuf,
        is: impl FnOnce(&Metadata) -> io::Result<()>,
    ) -> io::Result<Self> {
        let metadata = File::open(&path)?.metadata()?;
        is(&metadata)?;
        let size = metadata.len();
        let mut have = Spans::default();
        have.add(0, size);
        Ok(Self(Arc::new(Shared {
            path,
            size,
            was_here: true,
            version: AtomicU64::new(0),
            state: Mutex::new(State {
                file: None,
                have,
                gone: false,
                end: size,
                written: Instant::now(),
                asked: None,
                ask: None,
            }),
        })))
    }

    /// Has `ask` called with the place of a byte that was read for and has
    /// not arrived, when it is not about to come by itself.
    pub(crate) fn on_lack(&self, ask: impl Fn(u64) + Send + 'static) {
        self.0.state().ask = Some(Box::new(ask));
    }

    /// Writes `bytes` at `offset`: what arrived of the file. Nothing is
    /// written past the length the file was said to have.
    pub(crate) fn write(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        let end = offset
            .checked_add(bytes.len() as u64)
            .filter(|&end| end <= self.0.size)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "past the file's end"))?;
        let mut state = self.0.state();
        let Some(file) = &mut state.file else {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "the file is closed"));
        };
        file.seek(SeekFrom::Start(offset))?;
        file.write_all(bytes)?;
        state.have.add(offset, end);
        state.end = end;
        state.written = Instant::now();
        if state.have.ahead(0) >= self.0.size {
            // Whole: nothing more is written.
            state.file = None;
        }
        drop(state);
        self.0.version.fetch_add(1, Ordering::Release);
        Ok(())
    }

    /// The file is not coming any more: what reads it fails from now on.
    pub(crate) fn withdraw(&self) {
        let mut state = self.0.state();
        state.gone = true;
        state.file = None;
        drop(state);
        self.0.version.fetch_add(1, Ordering::Release);
    }

    /// Closes the file to what writes it, while nothing of it is wanted:
    /// what arrived of it stays, and nothing more is written until it
    /// is wanted again ([`Self::resume`]).
    pub(crate) fn rest(&self) {
        self.0.state().file = None;
    }

    /// Opens a file that rested to be written again, when bytes of it are
    /// still to come.
    pub(crate) fn resume(&self) -> io::Result<()> {
        let mut state = self.0.state();
        if state.file.is_none() && !state.gone && state.have.ahead(0) < self.0.size {
            state.file = Some(OpenOptions::new().write(true).open(&self.0.path)?);
        }
        Ok(())
    }

    /// Whether it is a file this player had all along
    /// ([`Self::whole_if`]), not one that arrived.
    pub(crate) fn was_here(&self) -> bool {
        self.0.was_here
    }

    pub(crate) fn is_gone(&self) -> bool {
        self.0.state().gone
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0.path
    }

    /// The bytes the file is to have.
    pub(crate) fn size(&self) -> u64 {
        self.0.size
    }

    /// The bytes that have arrived.
    pub(crate) fn have(&self) -> u64 {
        self.0.state().have.total()
    }

    /// How many bytes follow `from` with none missing.
    pub(crate) fn ahead(&self, from: u64) -> u64 {
        self.0.state().have.ahead(from)
    }

    /// The first bytes missing at or after `from`: where they start and
    /// end.
    pub(crate) fn gap(&self, from: u64) -> Option<(u64, u64)> {
        self.0.state().have.gap(from, self.0.size)
    }

    /// How long ago the last bytes arrived.
    pub(crate) fn idle(&self) -> Duration {
        self.0.state().written.elapsed()
    }

    /// Every byte has arrived.
    pub(crate) fn is_whole(&self) -> bool {
        self.ahead(0) >= self.0.size
    }

    /// Moves whenever more arrived or the file was withdrawn.
    pub(crate) fn version(&self) -> u64 {
        self.0.version.load(Ordering::Acquire)
    }

    /// Asks for the byte at `offset` as a reader that lacked it would.
    pub(crate) fn lack(&self, offset: u64) {
        self.0.lack(offset);
    }

    /// Reads what has arrived, from the file's start.
    pub(crate) fn reader(&self) -> io::Result<Reader> {
        Ok(Reader {
            file: File::open(&self.0.path)?,
            shared: Arc::clone(&self.0),
            at: 0,
            file_at: 0,
            reading: Arc::new(Reading::default()),
        })
    }
}

/// Two handles are the same when they are of the same file.
impl PartialEq for Arriving {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Arriving {}

/// A host named none of it: the place is this player's own.
impl fmt::Debug for Arriving {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Arriving({:?}, {} bytes)", self.0.path, self.0.size)
    }
}

/// What a reader tells whoever gave it away to a decoder.
#[derive(Default)]
pub(crate) struct Reading {
    /// Where it reads next.
    at: AtomicU64,
    /// It was asked for bytes that have not arrived.
    lacked: AtomicBool,
}

impl Reading {
    pub(crate) fn at(&self) -> u64 {
        self.at.load(Ordering::Relaxed)
    }

    /// Whether the reader lacked bytes since this was last asked.
    pub(crate) fn take_lacked(&self) -> bool {
        self.lacked.swap(false, Ordering::Relaxed)
    }
}

/// Reads an arriving file as far as it has arrived. A read of what has not
/// fails ([`io::ErrorKind::WouldBlock`]) and asks for it.
pub(crate) struct Reader {
    file: File,
    shared: Arc<Shared>,
    at: u64,
    /// Where the file itself is, which a seek does not move.
    file_at: u64,
    reading: Arc<Reading>,
}

impl Reader {
    pub(crate) fn reading(&self) -> Arc<Reading> {
        Arc::clone(&self.reading)
    }

    /// The bytes the file is to have.
    pub(crate) fn size(&self) -> u64 {
        self.shared.size
    }
}

impl Read for Reader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() || self.at >= self.shared.size {
            return Ok(0);
        }
        let (ahead, gone) = {
            let state = self.shared.state();
            (state.have.ahead(self.at), state.gone)
        };
        if gone {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "the file was withdrawn"));
        }
        if ahead == 0 {
            self.reading.lacked.store(true, Ordering::Relaxed);
            self.shared.lack(self.at);
            return Err(io::Error::new(io::ErrorKind::WouldBlock, "not arrived yet"));
        }
        if self.file_at != self.at {
            self.file.seek(SeekFrom::Start(self.at))?;
            self.file_at = self.at;
        }
        let most = usize::try_from(ahead).map_or(buffer.len(), |ahead| ahead.min(buffer.len()));
        let read = self.file.read(&mut buffer[..most])?;
        if read == 0 {
            // Bytes that were here are not: the file was cut short under
            // its reader, which is not its end.
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the file is shorter than it was"));
        }
        self.at += read as u64;
        self.file_at = self.at;
        self.reading.at.store(self.at, Ordering::Relaxed);
        Ok(read)
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let moved = match to {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.shared.size.checked_add_signed(by),
        };
        self.at = moved
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "before the file's start"))?;
        self.reading.at.store(self.at, Ordering::Relaxed);
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn arriving(size: u64) -> (tempfile::TempDir, Arriving) {
        let folder = tempfile::tempdir().unwrap();
        let arriving = Arriving::create(folder.path().join("1"), size).unwrap();
        (folder, arriving)
    }

    #[test]
    fn a_file_that_was_here_all_along_is_read_whole_and_never_written() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("own.flac");
        std::fs::write(&path, b"all of it").unwrap();
        let own = Arriving::whole(path.clone()).unwrap();
        assert!(own.is_whole() && !own.is_gone());
        assert_eq!((own.size(), own.have(), own.gap(0)), (9, 9, None));
        let mut read = String::new();
        own.reader().unwrap().read_to_string(&mut read).unwrap();
        assert_eq!(read, "all of it");
        // Nothing arrives of it, and taking it back leaves the file.
        assert!(own.write(0, b"x").is_err());
        own.withdraw();
        assert!(own.reader().unwrap().read(&mut [0; 4]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"all of it");
        // One that is not there is no file.
        assert!(Arriving::whole(folder.path().join("none")).is_err());

        // Cut short under its reader, it fails: that is not its end.
        let own = Arriving::whole(path.clone()).unwrap();
        let mut reader = own.reader().unwrap();
        assert_eq!(reader.read(&mut [0; 4]).unwrap(), 4);
        File::create(&path).unwrap().write_all(b"all").unwrap();
        let cut = reader.read(&mut [0; 4]).unwrap_err();
        assert_eq!(cut.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn spans_join_what_touches_and_tell_what_is_missing() {
        let mut spans = Spans::default();
        spans.add(10, 20);
        spans.add(30, 40);
        assert_eq!(spans, Spans(vec![(10, 20), (30, 40)]));
        assert_eq!(spans.ahead(0), 0);
        assert_eq!(spans.ahead(12), 8);
        assert_eq!(spans.ahead(20), 0);
        assert_eq!(spans.gap(0, 50), Some((0, 10)));
        assert_eq!(spans.gap(10, 50), Some((20, 30)));
        assert_eq!(spans.gap(35, 50), Some((40, 50)));
        assert_eq!(spans.gap(35, 40), None);

        spans.add(20, 30);
        assert_eq!(spans, Spans(vec![(10, 40)]));
        spans.add(0, 5);
        spans.add(3, 12);
        spans.add(40, 50);
        spans.add(7, 7);
        assert_eq!(spans, Spans(vec![(0, 50)]));
        assert_eq!(spans.total(), 50);
        assert_eq!(spans.gap(0, 50), None);
    }

    #[test]
    fn a_reader_reads_what_arrived_and_asks_for_what_did_not() {
        let size = 4 * NEAR;
        let (_folder, arriving) = arriving(size);
        let (asked, asks) = mpsc::channel();
        arriving.on_lack(move |offset| asked.send(offset).unwrap());
        let mut reader = arriving.reader().unwrap();
        let reading = reader.reading();
        let mut buffer = [0; 8];

        // Nothing arrived: the read fails at once, and says what it lacks.
        let lacked = reader.read(&mut buffer).unwrap_err();
        assert_eq!(lacked.kind(), io::ErrorKind::WouldBlock);
        assert!(reading.take_lacked());
        // Its start is not asked for while the file has only just begun.
        assert!(asks.try_recv().is_err());

        arriving.write(0, b"abc").unwrap();
        assert_eq!(reader.read(&mut buffer).unwrap(), 3);
        assert_eq!(&buffer[..3], b"abc");
        assert_eq!(reading.at(), 3);
        assert!(!reading.take_lacked());

        // Its end is far from what is being written: that is asked for,
        // once.
        reader.seek(SeekFrom::End(-2)).unwrap();
        assert!(reader.read(&mut buffer).is_err());
        assert!(reader.read(&mut buffer).is_err());
        assert_eq!(asks.try_iter().collect::<Vec<_>>(), [size - 2]);

        arriving.write(size - 2, b"yz").unwrap();
        assert_eq!(reader.read(&mut buffer).unwrap(), 2);
        assert_eq!(&buffer[..2], b"yz");
        assert_eq!(reader.read(&mut buffer).unwrap(), 0);
        assert!(!arriving.is_whole());
        assert_eq!(arriving.have(), 5);

        let rest = vec![7; usize::try_from(size - 5).unwrap()];
        arriving.write(3, &rest).unwrap();
        assert!(arriving.is_whole());
        assert_eq!(arriving.have(), size);
        let written = std::fs::read(arriving.path()).unwrap();
        assert_eq!(written.len() as u64, size);
        assert_eq!((&written[..4], &written[written.len() - 3..]), (&b"abc\x07"[..], &b"\x07yz"[..]));
    }

    #[test]
    fn nothing_is_written_past_the_length_the_file_was_said_to_have() {
        let (_folder, arriving) = arriving(4);
        assert!(arriving.write(2, b"abc").is_err());
        assert!(arriving.write(u64::MAX, b"a").is_err());
        assert_eq!(arriving.have(), 0);
        arriving.write(0, b"abcd").unwrap();
        // Whole, it is closed.
        assert!(arriving.write(0, b"abcd").is_err());
    }

    #[test]
    fn a_file_that_rests_is_written_no_more_until_it_is_wanted_again() {
        let (_folder, arriving) = arriving(4);
        arriving.write(0, b"ab").unwrap();
        arriving.rest();
        let closed = arriving.write(2, b"cd").unwrap_err();
        assert_eq!(closed.kind(), io::ErrorKind::BrokenPipe);
        // What arrived of it stays, and is read.
        assert!(!arriving.is_gone() && !arriving.is_whole());
        assert_eq!((arriving.have(), arriving.gap(0)), (2, Some((2, 4))));
        let mut read = [0; 2];
        arriving.reader().unwrap().read_exact(&mut read).unwrap();
        assert_eq!(&read, b"ab");

        arriving.resume().unwrap();
        arriving.write(2, b"cd").unwrap();
        assert!(arriving.is_whole());
        assert_eq!(std::fs::read(arriving.path()).unwrap(), b"abcd");
        // Whole or withdrawn, it is not opened again.
        arriving.resume().unwrap();
        assert!(arriving.write(0, b"abcd").is_err());
        let (_folder, withdrawn) = self::arriving(4);
        withdrawn.withdraw();
        withdrawn.resume().unwrap();
        assert!(withdrawn.write(0, b"abcd").is_err());
        // One whose file is no more cannot be.
        let (folder, lost) = self::arriving(4);
        lost.rest();
        drop(folder);
        assert!(lost.resume().is_err());
    }

    #[test]
    fn a_withdrawn_file_is_read_no_more() {
        let (_folder, arriving) = arriving(4);
        arriving.write(0, b"abcd").unwrap();
        let version = arriving.version();
        let mut reader = arriving.reader().unwrap();
        arriving.withdraw();
        assert!(arriving.is_gone());
        assert_ne!(arriving.version(), version);
        let failed = reader.read(&mut [0; 4]).unwrap_err();
        assert_eq!(failed.kind(), io::ErrorKind::BrokenPipe);
    }
}
