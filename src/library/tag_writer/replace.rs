//! The copy a file's new tags are written into, and the step that puts it
//! in the file's place: a rename within the file's own folder, which the
//! file system does whole or not at all.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// What a copy's name ends with: no kind of file the library takes for a
/// track, so that one a crash left is nobody's.
pub(super) const SCRATCH_EXTENSION: &str = "618tag";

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
    while kept.len() > 120 {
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

/// Why the file at `path` cannot be replaced, when that can be told
/// without replacing it: the file says it is read-only, or its folder
/// takes no new file (a read-only mount, a folder of another user's).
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
    // Only making a file there tells whether one can be made.
    let probe = beside(path);
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            None
        }
        Err(error) => Some(format!("Its folder cannot be written to: {error}")),
    }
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
