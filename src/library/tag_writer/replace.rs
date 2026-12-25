//! The copy a file is written into with its new tags, and the step that
//! puts it in the file's place: a rename within the file's own folder,
//! which the file system does whole or not at all.
//!
//! The copy is another file than the one it replaces, and has of it what
//! is given to it here: its permissions and, on Unix, its owner and
//! group, as far as the system lets this user give them. Not kept are its
//! extended attributes, its access control list (on Windows too), the
//! other names of a file that has several (hard links, which go on
//! naming the file as it was) and, on Windows, the time it was made.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use lofty::io::{Length, Truncate};

/// What a copy's name ends with: no kind of file the library takes for a
/// track, so that one a crash left is nobody's.
pub(super) const SCRATCH_EXTENSION: &str = "618tag";
/// The bytes of a file's own name that a copy's name keeps, at most.
const MOST_KEPT: usize = 120;
/// How long a copy of another process's making is left alone: whoever
/// makes one writes it and puts it in its file's place well within this,
/// so one not written for as long is one a crash left.
const ABANDONED_AFTER: Duration = Duration::from_secs(15 * 60);

static MADE: AtomicU64 = AtomicU64::new(0);

/// A name for a copy of `target` beside it that nothing else has: hidden
/// where a leading dot hides.
fn beside(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    // A name is 255 bytes at most where it is short: the file's own gives
    // way to what makes this one's unique.
    let mut kept = name.as_str();
    while kept.len() > MOST_KEPT {
        let mut end = kept.len() - 1;
        while !kept.is_char_boundary(end) {
            end -= 1;
        }
        kept = &kept[..end];
    }
    let count = MADE.fetch_add(1, Ordering::Relaxed);
    target.with_file_name(format!(
        ".{kept}.{}-{count}.{SCRATCH_EXTENSION}",
        std::process::id()
    ))
}

/// The process that made the copy named `name`, when `name` is one
/// [`beside`] gives; none of any other name, however close.
pub(super) fn maker(name: &str) -> Option<u32> {
    let rest = name
        .strip_prefix('.')?
        .strip_suffix(SCRATCH_EXTENSION)?
        .strip_suffix('.')?;
    let (kept, made) = rest.rsplit_once('.')?;
    let (process, count) = made.split_once('-')?;
    // A number as it is written out: digits, with no zero before them.
    let written = |number: &str| {
        number.bytes().all(|byte| byte.is_ascii_digit())
            && (number.len() == 1 || !number.starts_with('0'))
    };
    if kept.len() > MOST_KEPT || !written(process) || !written(count) {
        return None;
    }
    count.parse::<u64>().ok()?;
    process.parse().ok()
}

/// Takes the file at `path` away when it is a copy a crash left beside a
/// file: named as only [`beside`] names, by another process than this
/// one, and not written since longer than a copy in the making ever is.
/// Nothing else is taken away, and a copy that does not go stays.
pub(crate) fn remove_abandoned_copy(path: &Path) {
    let made_elsewhere = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(maker)
        .is_some_and(|maker| maker != std::process::id());
    if !made_elsewhere {
        return;
    }
    // A time yet to come is no age: such a copy stays.
    let abandoned = fs::symlink_metadata(path)
        .ok()
        .filter(Metadata::is_file)
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|written| written.elapsed().ok())
        .is_some_and(|age| age > ABANDONED_AFTER);
    if abandoned {
        let _ = fs::remove_file(path);
    }
}

/// Why the file at `path` cannot be replaced, when the file says so
/// itself: it is read-only, or no file at all.
pub(super) fn unwritable(path: &Path) -> Option<String> {
    if cfg!(target_os = "android") {
        return Some("This player cannot write to a phone's music.".to_owned());
    }
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => return Some(format!("The file cannot be read: {error}")),
    };
    if !metadata.is_file() {
        return Some("It is not a file.".to_owned());
    }
    if metadata.permissions().readonly() {
        return Some("The file is read-only.".to_owned());
    }
    None
}

/// Why no copy can be made beside the file at `path`, when none can: its
/// folder takes no new file (a read-only mount, a folder of another
/// user's). Only making a file there tells, so one is made and taken
/// away again.
pub(super) fn folder_unwritable(path: &Path) -> Option<String> {
    let probe = beside(path);
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            None
        }
        Err(error) => Some(folder_said(&error)),
    }
}

/// Whether someone has the file at `path` open, so that no other can take
/// its place: only Windows holds a file for that.
#[cfg(target_os = "windows")]
pub(super) fn held(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;

    /// `ERROR_SHARING_VIOLATION`.
    const SHARED: i32 = 32;
    // Opened to be shared with nobody, it opens only when nobody has it.
    let opened = OpenOptions::new().read(true).share_mode(0).open(path);
    opened.is_err_and(|error| error.raw_os_error() == Some(SHARED))
}

#[cfg(not(target_os = "windows"))]
pub(super) fn held(_: &Path) -> bool {
    false
}

/// Why a copy was not made, when the folder it was to be in is why: what
/// [`folder_unwritable`] says of that folder, had it been asked.
pub(super) fn refused_by_folder(error: &io::Error) -> Option<String> {
    matches!(
        error.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
    )
    .then(|| folder_said(error))
}

fn folder_said(error: &io::Error) -> String {
    format!("Its folder cannot be written to: {error}")
}

/// A copy of a file beside it, which goes when this does unless it was
/// put in the file's place.
pub(super) struct Scratch {
    path: PathBuf,
    file: Option<File>,
}

impl Scratch {
    /// Makes the copy of `target` beside it, with nothing in it yet. From
    /// here on it is taken away again, whatever fails.
    pub(super) fn empty(target: &Path) -> io::Result<Self> {
        let path = beside(target);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self {
            path,
            file: Some(file),
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    fn file(&mut self) -> &mut File {
        self.file.as_mut().expect("the copy is open until it is settled")
    }

    /// The copy, still empty, as whoever writes tags into it is to find
    /// it: holding `original`, what its file holds.
    pub(super) fn holding<'a>(&'a mut self, original: &'a [u8]) -> Rewrite<'a> {
        Rewrite {
            original,
            at: 0,
            copy: self.file(),
            begun: false,
        }
    }

    /// Has the copy's bytes reach the disk, and closes it.
    pub(super) fn settle(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.take() {
            file.sync_all()?;
        }
        Ok(())
    }

    /// Puts the copy in the place of `target`, which `was` describes: with
    /// its owner and group where they can be given, with its permissions,
    /// and in one step (`put`, a rename). It was last written at
    /// `modified`, where that is given and the system lets it.
    pub(super) fn replace(
        mut self,
        target: &Path,
        was: &Metadata,
        modified: Option<SystemTime>,
        put: impl FnOnce(&Path, &Path) -> io::Result<()>,
    ) -> io::Result<()> {
        self.settle()?;
        if let Some(modified) = modified {
            let _ = OpenOptions::new()
                .write(true)
                .open(&self.path)
                .and_then(|copy| copy.set_modified(modified));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt as _, chown};

            // Only its owner's own groups are an unprivileged user's to
            // give: another user's file keeps its group at least, and
            // what is refused altogether stays this user's.
            if chown(&self.path, Some(was.uid()), Some(was.gid())).is_err() {
                let _ = chown(&self.path, None, Some(was.gid()));
            }
        }
        // After the owner, whose change takes the set-id bits away.
        fs::set_permissions(&self.path, was.permissions())?;
        put(&self.path, target)?;
        // Nothing of the copy is left to take away.
        self.path = PathBuf::new();
        // The folder's own word of the rename, where a folder can be asked.
        #[cfg(unix)]
        if let Some(folder) = target.parent()
            && let Ok(folder) = File::open(folder)
        {
            let _ = folder.sync_all();
        }
        Ok(())
    }
}

/// An empty copy that reads as the file it is a copy of, whose bytes are
/// in memory, until it is written to; only then is anything put in it,
/// and no more than is kept of the file as it was.
///
/// What writes tags (Lofty) reads a file whole, empties it or cuts it
/// down to its first bytes, and writes it anew. Given this in the place
/// of a copy made on disk beforehand, it writes the copy once, with its
/// new tags. Whatever else it did would still find a file here that
/// behaves as one: all that is at stake is how often the copy is written.
pub(super) struct Rewrite<'a> {
    original: &'a [u8],
    /// Where it is read, as long as the copy holds nothing.
    at: u64,
    copy: &'a mut File,
    /// The copy holds what this does, and is read and written itself.
    begun: bool,
}

impl<'a> Rewrite<'a> {
    /// What is left to read of the original.
    fn rest(&self) -> &'a [u8] {
        let original: &'a [u8] = self.original;
        usize::try_from(self.at)
            .ok()
            .and_then(|at| original.get(at..))
            .unwrap_or_default()
    }

    /// Has the copy hold the first `length` bytes of what this does, as
    /// a file cut down to them would, and be read and written from here.
    fn begin(&mut self, length: u64) -> io::Result<()> {
        let kept = usize::try_from(length)
            .ok()
            .and_then(|length| self.original.get(..length))
            .unwrap_or(self.original);
        self.copy.write_all(kept)?;
        if length > kept.len() as u64 {
            self.copy.set_len(length)?;
        }
        self.copy.seek(SeekFrom::Start(self.at))?;
        self.begun = true;
        Ok(())
    }

    /// Has the copy hold what this does even where nothing was written
    /// into it: a file left as it was is still a whole copy.
    pub(super) fn end(mut self) -> io::Result<()> {
        if self.begun {
            return Ok(());
        }
        self.begin(self.original.len() as u64)
    }
}

impl Read for Rewrite<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.begun {
            return self.copy.read(buffer);
        }
        let rest = self.rest();
        let count = rest.len().min(buffer.len());
        buffer[..count].copy_from_slice(&rest[..count]);
        self.at += count as u64;
        Ok(count)
    }

    /// In one step, and into no more room than what is left takes: the
    /// file is in memory twice while its tags are written, not more.
    fn read_to_end(&mut self, buffer: &mut Vec<u8>) -> io::Result<usize> {
        if self.begun {
            return self.copy.read_to_end(buffer);
        }
        let rest = self.rest();
        buffer
            .try_reserve_exact(rest.len())
            .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
        buffer.extend_from_slice(rest);
        self.at += rest.len() as u64;
        Ok(rest.len())
    }
}

impl Seek for Rewrite<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        if self.begun {
            return self.copy.seek(to);
        }
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => (self.original.len() as u64).checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

impl Write for Rewrite<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if !self.begun {
            self.begin(self.original.len() as u64)?;
        }
        self.copy.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.copy.flush()
    }
}

impl Truncate for Rewrite<'_> {
    type Error = io::Error;

    fn truncate(&mut self, length: u64) -> io::Result<()> {
        if self.begun {
            self.copy.set_len(length)
        } else {
            self.begin(length)
        }
    }
}

impl Length for Rewrite<'_> {
    type Error = io::Error;

    fn len(&self) -> io::Result<u64> {
        if self.begun {
            self.copy.metadata().map(|metadata| metadata.len())
        } else {
            Ok(self.original.len() as u64)
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        self.file = None;
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.path);
        }
    }
}
