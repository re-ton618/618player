//! Taking tags back that were just written. While a batch of files is
//! written, [`Undo`] keeps of each what its tags said in the fields its
//! edit names, in the form the file had them, and nothing else of it; from
//! that each file is given back the tags it had, by a write like any other
//! (`super`): a copy, read back and compared before it takes the file's
//! place.
//!
//! The pictures among them may come to gigabytes, a cover a song. They are
//! kept on disk, equal ones once ([`Shelf`]), in a file that has no name:
//! it goes with this, however the app ends.
//!
//! A file that is not as it was left is not touched: what was done to it
//! since is not this one's to take back.

use std::collections::HashMap;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use super::formats::{Before, Said};
use super::{Edit, Hooks, Outcome, WriteError, take_back, write};

/// Everything the tags of a file say, as a number that no other tags give.
type Whole = [u8; 32];

pub(super) fn whole(said: &[Said]) -> Whole {
    let mut hash = Sha256::new();
    for said in said {
        hash.update(said.to_string());
        hash.update([0]);
    }
    hash.finalize().into()
}

/// What takes the tags of one file back to what they were.
#[derive(Debug)]
pub(crate) struct Kept {
    /// What they said in the fields that were edited.
    pub(super) before: Before,
    /// What all of them said: what they are to say again.
    pub(super) said: Whole,
    /// When the file was last written before the edit: when it is again.
    pub(super) modified: Option<SystemTime>,
    /// The file as the edit left it.
    pub(super) left: Left,
}

impl Kept {
    /// Whether the cover is among what goes back.
    pub(crate) fn changes_cover(&self) -> bool {
        self.before.changes_cover()
    }
}

/// How a file was left.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Left {
    length: u64,
    modified: Option<SystemTime>,
    pub(super) said: Whole,
}

impl Left {
    pub(super) fn of(file: &Metadata, said: Whole) -> Self {
        Self {
            length: file.len(),
            modified: file.modified().ok(),
            said,
        }
    }

    /// Whether the file is still as long and as old.
    pub(super) fn is(&self, file: &Metadata) -> bool {
        self.length == file.len() && self.modified == file.modified().ok()
    }
}

/// What takes back a batch of edits, each file on its own.
#[derive(Debug)]
pub(crate) struct Undo {
    shelf: Shelf,
    /// By track, in the order they were written.
    files: Vec<(i64, Kept)>,
    /// Every file that was written is among them.
    complete: bool,
}

impl Undo {
    /// Nothing to take back yet. The pictures that come are kept in
    /// `folder`.
    pub(crate) fn new(folder: PathBuf) -> Self {
        Self {
            shelf: Shelf::new(folder),
            files: Vec::new(),
            complete: true,
        }
    }

    /// Writes `edit` into the file at `path`, that of `track`, and keeps
    /// what takes it back.
    pub(crate) fn write(
        &mut self,
        track: i64,
        path: &Path,
        edit: &Edit,
    ) -> Result<Outcome, WriteError> {
        let (outcome, kept) = write(path, edit, Some(&mut self.shelf), &Hooks::default())?;
        match kept {
            Some(kept) => self.files.push((track, kept)),
            // It could not be kept, for want of room on the disk: that is
            // no reason not to write, but half of a batch is not taken
            // back as if it were all of it.
            None => self.complete &= outcome == Outcome::Unchanged,
        }
        Ok(outcome)
    }

    /// Whether there is anything to take back, and all of it can be.
    pub(crate) fn is_offered(&self) -> bool {
        self.complete && !self.files.is_empty()
    }

    /// Leaves the files of these tracks as they are.
    pub(crate) fn leave(&mut self, tracks: &[i64]) {
        self.files.retain(|(track, _)| !tracks.contains(track));
    }

    /// How many files are left to take back.
    pub(crate) fn len(&self) -> usize {
        self.files.len()
    }

    /// The next file to take back, the last that was written first: a
    /// file written twice goes back the way it came.
    pub(crate) fn next(&mut self) -> Option<(i64, Kept)> {
        self.files.pop()
    }

    /// Gives the file at `path`, that of `track`, back the tags it had.
    pub(crate) fn take_back(
        &mut self,
        track: i64,
        path: &Path,
        kept: &Kept,
    ) -> Result<(), WriteError> {
        take_back(path, kept, &mut self.shelf, &Hooks::default())?;
        // Where the batch had written it before too, it is now as that
        // write left it, but for what room its tags take.
        if let Some((_, earlier)) = self.files.iter_mut().rfind(|(other, _)| *other == track)
            && let Ok(file) = std::fs::metadata(path)
        {
            earlier.left = Left::of(&file, earlier.left.said);
        }
        Ok(())
    }
}

/// Where on a [`Shelf`] some bytes are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shelved {
    at: u64,
    length: usize,
}

/// Bytes put aside on disk, equal ones once: in a file made with the
/// first of them, which no folder names once it is open.
#[derive(Debug)]
pub(super) struct Shelf {
    folder: PathBuf,
    file: Option<File>,
    end: u64,
    known: HashMap<Whole, Shelved>,
}

impl Shelf {
    pub(super) fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            file: None,
            end: 0,
            known: HashMap::new(),
        }
    }

    pub(super) fn keep(&mut self, bytes: &[u8]) -> io::Result<Shelved> {
        let hash: Whole = Sha256::digest(bytes).into();
        if let Some(&shelved) = self.known.get(&hash) {
            return Ok(shelved);
        }
        let file = match &mut self.file {
            Some(file) => file,
            none => none.insert(nameless(&self.folder)?),
        };
        file.seek(SeekFrom::Start(self.end))?;
        file.write_all(bytes)?;
        let shelved = Shelved {
            at: self.end,
            length: bytes.len(),
        };
        self.end += bytes.len() as u64;
        self.known.insert(hash, shelved);
        Ok(shelved)
    }

    pub(super) fn read(&mut self, shelved: Shelved) -> io::Result<Vec<u8>> {
        let file = self.file.as_mut().ok_or(io::ErrorKind::NotFound)?;
        file.seek(SeekFrom::Start(shelved.at))?;
        let mut bytes = vec![0; shelved.length];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

/// A new file in `folder` that is gone once it is closed, even by a crash:
/// on Unix its name is taken away at once, and Windows does the same when
/// the last who has it open lets go.
fn nameless(folder: &Path) -> io::Result<File> {
    static MADE: AtomicU64 = AtomicU64::new(0);
    let count = MADE.fetch_add(1, Ordering::Relaxed);
    let path = folder.join(format!("covers-{}-{count}.undo", std::process::id()));
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;

        const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x100;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        options
            .share_mode(0)
            .custom_flags(FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE);
    }
    let file = options.open(&path)?;
    #[cfg(not(windows))]
    std::fs::remove_file(&path)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shelf_keeps_equal_bytes_once_and_leaves_nothing_in_its_folder() {
        let folder = tempfile::tempdir().unwrap();
        let mut shelf = Shelf::new(folder.path().to_owned());
        let first = shelf.keep(b"a cover").unwrap();
        let second = shelf.keep(b"another").unwrap();
        assert_eq!(shelf.keep(b"a cover").unwrap(), first);
        assert_ne!(first, second);
        assert_eq!(shelf.end, 14);
        assert_eq!(shelf.read(first).unwrap(), b"a cover");
        assert_eq!(shelf.read(second).unwrap(), b"another");
        // Read between, what comes next still goes to the end.
        let third = shelf.keep(b"third").unwrap();
        assert_eq!(shelf.read(third).unwrap(), b"third");
        if cfg!(unix) {
            assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
        }
        drop(shelf);
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    }
}
