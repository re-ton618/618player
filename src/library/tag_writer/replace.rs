//! The copy a file's new tags are written into, and the step that puts it
//! in the file's place: a rename within the file's own folder, which the
//! file system does whole or not at all.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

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
    /// Copies `target` beside itself.
    pub(super) fn copy_of(target: &Path) -> io::Result<Self> {
        let path = beside(target);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        // From here on the copy is taken away again, whatever fails.
        let mut scratch = Self {
            path,
            file: Some(file),
        };
        let mut from = File::open(target)?;
        io::copy(&mut from, scratch.file())?;
        io::Seek::rewind(scratch.file())?;
        Ok(scratch)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn file(&mut self) -> &mut File {
        self.file.as_mut().expect("the copy is open until it is settled")
    }

    /// Has the copy's bytes reach the disk, and closes it.
    pub(super) fn settle(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.take() {
            file.sync_all()?;
        }
        Ok(())
    }

    /// Puts the copy in the place of `target`, which `was` describes: with
    /// its permissions, and in one step (`put`, a rename).
    pub(super) fn replace(
        mut self,
        target: &Path,
        was: &Metadata,
        put: impl FnOnce(&Path, &Path) -> io::Result<()>,
    ) -> io::Result<()> {
        self.settle()?;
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

impl Drop for Scratch {
    fn drop(&mut self) {
        self.file = None;
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.path);
        }
    }
}
