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

use std::collections::{HashMap, HashSet};
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use super::formats::{Before, Said};
use super::{
    Edit, Folders, Hooks, Outcome, Patience, Tags, WriteError, hindrance, take_back, write,
};

/// Everything the tags of a file say, as a number that no other tags give.
pub(super) type Whole = [u8; 32];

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
    /// Those that could not be taken back now, and may be another time: the
    /// last that was written first.
    later: Vec<(i64, Kept)>,
    /// Every file that was written is among them.
    complete: bool,
    /// The tracks whose files were written.
    written: HashSet<i64>,
    /// The album each was of, where what albums are told by was written.
    albums: HashMap<i64, String>,
}

impl Undo {
    /// Nothing to take back yet. The pictures that come are kept in
    /// `folder`.
    pub(crate) fn new(folder: PathBuf) -> Self {
        Self {
            shelf: Shelf::new(folder),
            files: Vec::new(),
            later: Vec::new(),
            complete: true,
            written: HashSet::new(),
            albums: HashMap::new(),
        }
    }

    /// Writes `edit` into the file at `path`, that of `track`, and keeps
    /// what takes it back. Not into a file that does not say any more what
    /// is `expected` of it, unless this wrote it before.
    pub(crate) fn write(
        &mut self,
        track: i64,
        path: &Path,
        edit: &Edit,
        expected: Option<&Tags>,
    ) -> Result<Outcome, WriteError> {
        let expected = expected.filter(|_| !self.written.contains(&track));
        let shelf = self.complete.then_some(&mut self.shelf);
        let done = write(path, edit, expected, shelf, &Hooks::default());
        // It may have been cleared for this file, whatever became of the
        // write then: the files before it have their pictures no more.
        if self.shelf.cleared {
            self.give_up();
        }
        let (outcome, kept) = done?;
        if outcome == Outcome::Written {
            self.written.insert(track);
        }
        match kept {
            Some(kept) => self.files.push((track, kept)),
            None if outcome == Outcome::Unchanged => {}
            None => self.give_up(),
        }
        Ok(outcome)
    }

    /// Something could not be kept, for want of room on the disk. Half of
    /// a batch is not taken back as if it were all of it: nothing of it is
    /// kept any more, and the room is left to the files.
    fn give_up(&mut self) {
        self.complete = false;
        self.shelf.clear();
        self.files = Vec::new();
    }

    /// Whether there is anything to take back, and all of it can be.
    pub(crate) fn is_offered(&self) -> bool {
        self.complete && !self.files.is_empty()
    }

    /// Leaves the files of these tracks for another time, and with them the
    /// others of their albums, where what those are told by would go back
    /// into some of their files only: also for a file that cannot be written
    /// now, as far as it is told before any is. Gives those that were not
    /// among `tracks`, and why. One that is gone holds back no other; one
    /// that changed since does this once, and is not asked for again.
    /// `path` is where the file of a track is, or why it is nowhere.
    pub(crate) fn leave(
        &mut self,
        tracks: &[i64],
        path: impl Fn(i64) -> Result<PathBuf, WriteError>,
    ) -> Vec<(i64, WriteError)> {
        let mut told = Vec::new();
        let (mut stays, mut changed) = (HashSet::new(), HashSet::new());
        let mut held_back = HashSet::new();
        let of_several = self.of_several();
        let mut asked = HashSet::new();
        let (mut folders, mut patience) = (Folders::new(), Patience::default());
        // One that was written twice is as the last write left it.
        for (track, kept) in self.files.iter().rev().filter(|(track, _)| asked.insert(*track)) {
            let left = tracks.contains(track);
            if left {
                stays.insert(*track);
            }
            let Some(album) = self.albums.get(track).filter(|album| of_several.contains(*album))
            else {
                continue;
            };
            let why = match path(*track) {
                Ok(path) if left && path.exists() => Some(WriteError::Together),
                Ok(path) => hindrance(&path, kept, &mut folders, &mut patience),
                Err(why) => Some(why),
            };
            let Some(why) = why.filter(|why| *why != WriteError::Gone) else {
                continue;
            };
            held_back.insert(album.clone());
            if !left {
                match why {
                    WriteError::Changed => changed.insert(*track),
                    _ => stays.insert(*track),
                };
                told.push((*track, why));
            }
        }
        let known: HashSet<i64> = tracks.iter().copied().chain(told.iter().map(|(track, _)| *track)).collect();
        for (track, _) in &self.files {
            let held = self.albums.get(track).is_some_and(|album| held_back.contains(album));
            if held && !known.contains(track) && stays.insert(*track) {
                told.push((*track, WriteError::Together));
            }
        }
        self.files.retain(|(track, _)| !changed.contains(track));
        let (left, files) =
            std::mem::take(&mut self.files).into_iter().partition(|(track, _)| stays.contains(track));
        self.files = files;
        self.later = left;
        self.later.reverse();
        told
    }

    /// The albums that more than one of the files is of.
    fn of_several(&self) -> HashSet<String> {
        let mut first: HashMap<&str, i64> = HashMap::new();
        let mut several = HashSet::new();
        for (track, _) in &self.files {
            if let Some(album) = self.albums.get(track)
                && *first.entry(album).or_insert(*track) != *track
            {
                several.insert(album.clone());
            }
        }
        several
    }

    /// `track`, into whose file something was written that albums are told
    /// by, was of this one before.
    pub(crate) fn note_album(&mut self, track: i64, album: &str) {
        if !album.is_empty() && self.written.contains(&track) {
            self.albums.entry(track).or_insert_with(|| album.to_owned());
        }
    }

    pub(crate) fn album(&self, track: i64) -> Option<&str> {
        self.albums.get(&track).map(String::as_str)
    }

    /// Leaves a file that [`Self::next`] gave for another time.
    pub(crate) fn put_off(&mut self, track: i64, kept: Kept) {
        self.later.push((track, kept));
    }

    /// Has what was left for another time be what there is to take back.
    pub(crate) fn again(mut self) -> Self {
        self.files = std::mem::take(&mut self.later);
        self.files.reverse();
        self
    }

    /// Whether a file of it is there and cannot be taken back now, as far as
    /// that is told before any is; `path` is where that of a track is, or
    /// why it is nowhere.
    pub(crate) fn is_hindered(&self, path: impl Fn(i64) -> Result<PathBuf, WriteError>) -> bool {
        let (mut folders, mut patience) = (Folders::new(), Patience::default());
        let mut asked = HashSet::new();
        // One that was written twice is as the last write left it.
        let mut files = self.files.iter().rev().filter(|(track, _)| asked.insert(*track));
        files.any(|(track, kept)| {
            let why = match path(*track) {
                Ok(path) => hindrance(&path, kept, &mut folders, &mut patience),
                Err(why) => Some(why),
            };
            why.is_some_and(|why| why != WriteError::Gone)
        })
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
    /// What was kept was let go of: nothing that was told where it is
    /// finds it.
    cleared: bool,
}

impl Shelf {
    pub(super) fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            file: None,
            end: 0,
            known: HashMap::new(),
            cleared: false,
        }
    }

    /// Lets go of all that is kept, and of the room it takes.
    pub(super) fn clear(&mut self) {
        self.file = None;
        self.end = 0;
        self.known.clear();
        self.cleared = true;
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

    #[test]
    fn what_cannot_be_kept_leaves_its_room_to_the_files_and_no_more_is_kept() {
        use crate::library::tag_writer::{Change, Cover};

        let folder = tempfile::tempdir().unwrap();
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/library/tag_writer/fixtures");
        let cover = |name: &str| Edit {
            cover: Change::Set(Cover::read(&fixtures.join(name)).unwrap()),
            ..Edit::default()
        };
        let paths: Vec<PathBuf> = (0..3)
            .map(|index| {
                let path = folder.path().join(format!("{index}.flac"));
                std::fs::copy(fixtures.join("tagged.flac"), &path).unwrap();
                Undo::new(folder.path().to_owned()).write(0, &path, &cover("cover.jpg"), None).unwrap();
                path
            })
            .collect();
        let new = Cover::read(&fixtures.join("cover.png")).unwrap();
        let mut undo = Undo::new(folder.path().to_owned());
        assert_eq!(undo.write(0, &paths[0], &cover("cover.png"), None), Ok(Outcome::Written));
        assert!(undo.is_offered() && undo.shelf.file.is_some());

        // No byte more goes on the shelf, as on a disk that is full.
        undo.shelf.known.clear();
        undo.shelf.file = Some(File::open(&paths[0]).unwrap());
        for (track, path) in paths.iter().enumerate().skip(1) {
            assert_eq!(undo.write(track as i64, path, &cover("cover.png"), None), Ok(Outcome::Written));
            assert!(undo.shelf.file.is_none() && undo.files.is_empty(), "{track}");
        }
        assert!(!undo.is_offered());
        for path in &paths {
            let shown = crate::library::artwork::load_embedded_picture(path).unwrap();
            assert_eq!(shown.as_deref(), Some(new.data()));
        }
    }

    #[test]
    fn nothing_is_offered_once_the_covers_are_gone_whatever_the_write_after_them_did() {
        use crate::library::tag_writer::{Change, Cover};

        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/library/tag_writer/fixtures");
        let cover = |name: &str| Edit {
            cover: Change::Set(Cover::read(&fixtures.join(name)).unwrap()),
            ..Edit::default()
        };
        for fails in [true, false] {
            let folder = tempfile::tempdir().unwrap();
            let [first, second] = ["1.flac", "2.flac"].map(|name| {
                let path = folder.path().join(name);
                std::fs::copy(fixtures.join("tagged.flac"), &path).unwrap();
                Undo::new(folder.path().to_owned()).write(0, &path, &cover("cover.jpg"), None).unwrap();
                path
            });
            let mut undo = Undo::new(folder.path().to_owned());
            assert_eq!(undo.write(1, &first, &cover("cover.png"), None), Ok(Outcome::Written));
            assert!(undo.is_offered());

            // The next cover finds no room, and its file is not written:
            // it cannot be, or it has that cover already.
            undo.shelf.known.clear();
            undo.shelf.file = Some(File::open(&first).unwrap());
            if fails {
                let mut permissions = std::fs::metadata(&second).unwrap().permissions();
                permissions.set_readonly(true);
                std::fs::set_permissions(&second, permissions).unwrap();
                let done = undo.write(2, &second, &cover("cover.png"), None);
                assert!(matches!(done, Err(WriteError::Unwritable(_))), "{done:?}");
            } else {
                let done = undo.write(2, &second, &cover("cover.jpg"), None);
                assert_eq!(done, Ok(Outcome::Unchanged));
            }
            assert!(!undo.is_offered(), "fails: {fails}");
            assert!(undo.files.is_empty() && undo.shelf.file.is_none(), "fails: {fails}");
        }
    }
}
