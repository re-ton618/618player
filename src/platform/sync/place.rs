//! Where a file from another device goes in this one's library, and the
//! step that puts it there. The other device says what the file and its
//! folders are called there; each part is made a name here by itself
//! ([`crate::names`]), so that nothing it says leaves the library's folder.
//!
//! What is there stays: a file goes under a name nothing has, with a number
//! behind it where it must, and it is there whole or not at all. Until then
//! it has no name a library would take, wherever it is written.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use crate::library::is_supported_audio;
use crate::names;

/// What a file is called that has no name of its own left.
const NAMELESS: &str = "Track";
/// How many files of one name are kept apart by a number.
const MOST_ALIKE: u32 = 99;
/// What the name of a copy ends with while it is written: no kind of file
/// a library takes.
const COPY: &str = "618part";
/// What the note of where a copy is written ends with, beside what arrived.
pub(super) const COPYING: &str = "copying";
/// And that of a name an empty file has taken for one that arrived.
pub(super) const NAMING: &str = "naming";

/// A place in the library: a folder and a name nothing may have yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Spot {
    /// The library's own folder.
    into: PathBuf,
    folder: PathBuf,
    stem: String,
    extension: String,
}

impl Spot {
    /// The place in `into` of what another device calls `name`, its folders
    /// first; none for what is no song by its kind.
    pub(super) fn of(into: &Path, name: &[String]) -> Option<Self> {
        let (file, folders) = name.split_last()?;
        let (stem, extension) = file.rsplit_once('.')?;
        // The kind is one the library knows, letter for letter, and so has
        // nothing in it that parts a path.
        let known = extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
            && is_supported_audio(Path::new(&format!("_.{extension}")));
        let folders = folders
            .iter()
            .map(|part| names::file_name(&names::clean(part)))
            .filter(|part| !part.is_empty());
        let stem = names::file_name(&names::clean(stem));
        known.then(|| Self {
            into: into.to_path_buf(),
            folder: folders.fold(into.to_path_buf(), |folder, part| folder.join(part)),
            stem: if stem.is_empty() { NAMELESS.to_owned() } else { stem },
            extension: extension.to_owned(),
        })
    }

    /// What the file is called there, when nothing else is.
    pub(super) fn name(&self) -> String {
        format!("{}.{}", self.stem, self.extension)
    }

    /// The names it may go under, the first that is free.
    fn paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        (1..=MOST_ALIKE).map(|number| match number {
            1 => self.folder.join(self.name()),
            _ => self.folder.join(format!("{} ({number}).{}", self.stem, self.extension)),
        })
    }

    /// The files that are there under this name and are as large as the one
    /// that is to come: each may be that one.
    pub(super) fn alike(&self, size: u64) -> Vec<PathBuf> {
        let is_alike = |path: &PathBuf| {
            fs::metadata(path).is_ok_and(|there| there.is_file() && there.len() == size)
        };
        self.paths()
            .take_while(|path| fs::symlink_metadata(path).is_ok())
            .filter(is_alike)
            .collect()
    }

    /// Whether the file has to be written once more to come here from
    /// `partial`: the two are on different file systems.
    pub(super) fn is_apart(&self, partial: &Path) -> bool {
        !are_together(partial, &self.into)
    }

    /// Puts the whole file at `partial`, which is on disk, in its place:
    /// where it is then. It is gone from `partial` once it is there, and
    /// still there when it is not.
    pub(super) fn put(&self, partial: &Path) -> io::Result<PathBuf> {
        // A library on a drive that is not there is not made anew.
        if !self.into.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "the library's folder is gone"));
        }
        fs::create_dir_all(&self.folder)?;
        let mut copy = match self.is_apart(partial) {
            true => Some(Copy::of(partial, &self.folder)?),
            false => None,
        };
        let mut paths = self.paths();
        let mut path = paths.next();
        while let Some(to) = path {
            let from = copy.as_ref().map_or(partial, |copy| &copy.path);
            match name_anew(from, &to, &partial.with_extension(NAMING)) {
                Ok(()) => {
                    settle(&self.folder);
                    let _ = fs::remove_file(partial);
                    return Ok(to);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => path = paths.next(),
                // Two parts of one disk that say they are the same and yet
                // are not.
                Err(error) if copy.is_none() && error.kind() == io::ErrorKind::CrossesDevices => {
                    copy = Some(Copy::of(partial, &self.folder)?);
                    path = Some(to);
                }
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other("too many files of that name are there"))
    }
}

/// Gives the file at `from` the name `to`, when nothing has it: in one step
/// where a file may have two names, as nothing is ever written over then.
/// Elsewhere (a FAT drive, a phone's shared folders) an empty file takes the
/// name first, and `from` then the place of that one ([`take_name`]).
fn name_anew(from: &Path, to: &Path, note: &Path) -> io::Result<()> {
    match fs::hard_link(from, to) {
        Ok(()) => return fs::remove_file(from),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::CrossesDevices
            ) =>
        {
            return Err(error);
        }
        Err(_) => take_name(from, to, note),
    }
}

/// [`name_anew`], where a file has one name only. A run that ends between
/// the two steps leaves an empty file there: which one is said in `note`
/// first, for the next run to take away ([`clear_name`]).
fn take_name(from: &Path, to: &Path, note: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    write_note(note, to)?;
    let made = OpenOptions::new().write(true).create_new(true).open(to);
    let named = made.and_then(|_| {
        fs::rename(from, to).inspect_err(|_| drop(fs::remove_file(to)))
    });
    let _ = fs::remove_file(note);
    named
}

/// Says in `note` that something of this run's is at `path`.
fn write_note(note: &Path, path: &Path) -> io::Result<()> {
    fs::write(note, path.as_os_str().as_encoded_bytes())
}

/// What a note says, which was written here, by this system's own rule for
/// paths.
fn read_note(note: &Path) -> Option<PathBuf> {
    let path = fs::read(note).ok()?;
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStringExt as _;

        std::ffi::OsString::from_vec(path)
    };
    #[cfg(not(unix))]
    let path = String::from_utf8(path).ok()?;
    Some(path.into())
}

/// Has the folder's own word of a new name reach the disk, where a folder
/// can be asked.
fn settle(folder: &Path) {
    #[cfg(unix)]
    if let Ok(folder) = File::open(folder) {
        let _ = folder.sync_all();
    }
    #[cfg(not(unix))]
    let _ = folder;
}

/// A copy of what arrived on the library's own file system, which goes when
/// this does unless it was given its name. A note beside what arrived says
/// where it is, for a run that ends before either ([`clear_copy`]).
struct Copy {
    path: PathBuf,
    note: PathBuf,
}

impl Copy {
    fn of(partial: &Path, folder: &Path) -> io::Result<Self> {
        let copy = Self {
            path: copy_path(partial, folder),
            note: partial.with_extension(COPYING),
        };
        write_note(&copy.note, &copy.path)?;
        let _ = fs::remove_file(&copy.path);
        let mut to = OpenOptions::new().write(true).create_new(true).open(&copy.path)?;
        io::copy(&mut File::open(partial)?, &mut to)?;
        to.sync_all()?;
        Ok(copy)
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_file(&self.note);
    }
}

/// Where the copy of what arrived at `partial` is written: hidden, in the
/// folder it goes to. A phone's Music folder takes nothing but music by its
/// kind, and its Download folder anything: there it is written on Android,
/// on the same volume.
fn copy_path(partial: &Path, folder: &Path) -> PathBuf {
    let mark = partial.file_stem().and_then(OsStr::to_str).unwrap_or_default();
    match volume(folder) {
        Some(volume) if cfg!(target_os = "android") => {
            volume.join("Download").join(format!("618 Player {mark}.{COPY}"))
        }
        _ => folder.join(format!(".{mark}.{COPY}")),
    }
}

/// The volume of a phone's shared storage `folder` is on: the phone's own
/// (`/storage/emulated/0`) or a card's (`/storage/1A2B-3C4D`).
fn volume(folder: &Path) -> Option<PathBuf> {
    let name = folder.strip_prefix("/storage").ok()?.components().next()?;
    let depth = if name.as_os_str() == "emulated" { 4 } else { 3 };
    let volume: PathBuf = folder.components().take(depth).collect();
    (volume.components().count() == depth).then_some(volume)
}

/// Takes away the copy a run that ended left, which `note` is of, and the
/// note: only a file named as [`copy_path`] names one.
pub(super) fn clear_copy(note: &Path) {
    let mark = note.file_stem().and_then(OsStr::to_str).unwrap_or_default();
    if let Some(path) = read_note(note) {
        let name = path.file_name().and_then(OsStr::to_str).unwrap_or_default();
        if !mark.is_empty() && name.ends_with(&format!("{mark}.{COPY}")) {
            let _ = fs::remove_file(&path);
        }
    }
    let _ = fs::remove_file(note);
}

/// Takes away the empty file a run that ended left under a name it was
/// giving, which `note` is of, and the note: only one with nothing in it.
pub(super) fn clear_name(note: &Path) {
    if let Some(path) = read_note(note)
        && is_supported_audio(&path)
        && fs::symlink_metadata(&path).is_ok_and(|there| there.is_file() && there.len() == 0)
    {
        let _ = fs::remove_file(&path);
    }
    let _ = fs::remove_file(note);
}

/// Whether a file may go from one path to the other by its name alone.
#[cfg(unix)]
fn are_together(one: &Path, other: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    let device = |path: &Path| fs::metadata(path).map(|metadata| metadata.dev()).ok();
    device(one).is_some_and(|one| Some(one) == device(other))
}

#[cfg(windows)]
fn are_together(one: &Path, other: &Path) -> bool {
    let volume = |path: &Path| {
        let handle = winapi_util::Handle::from_path_any(path).ok()?;
        let information = winapi_util::file::information(&handle).ok()?;
        Some(information.volume_serial_number())
    };
    volume(one).is_some_and(|one| Some(one) == volume(other))
}

/// The bytes this user may still write where `path` is, a folder that is
/// there.
#[cfg(unix)]
pub(super) fn free(path: &Path) -> io::Result<u64> {
    use std::ffi::CString;
    use std::mem::MaybeUninit;
    use std::os::unix::ffi::OsStrExt as _;

    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut told = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` ends with a zero byte, and `told` is room for what is
    // written, which all of is once the call succeeds.
    let told = unsafe {
        if libc::statvfs(path.as_ptr(), told.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        told.assume_init()
    };
    // How wide either is differs from system to system.
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
    Ok((told.f_bavail as u64).saturating_mul(told.f_frsize as u64))
}

#[cfg(windows)]
pub(super) fn free(path: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt as _;

    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::PCWSTR;

    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: `path` ends with a zero and outlives the call, as `free` does.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut free), None, None) }?;
    Ok(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_owned()).collect()
    }

    #[test]
    fn a_file_goes_under_the_librarys_folder_whatever_it_is_called() {
        let into = Path::new("Music");
        let at = |parts: &[&str]| Spot::of(into, &name(parts)).map(|spot| spot.paths().next().unwrap());
        let under = |parts: &[&str]| Some(parts.iter().fold(into.to_path_buf(), |path, part| path.join(part)));
        assert_eq!(at(&["Someone", "Songs", "1. One.flac"]), under(&["Someone", "Songs", "1. One.flac"]));
        assert_eq!(at(&["One.MP3"]), under(&["One.MP3"]));

        // Each part is one part of a path, and none climbs out.
        assert_eq!(at(&["..", "..", "etc", "passwd.mp3"]), under(&["etc", "passwd.mp3"]));
        assert_eq!(at(&["../..", "a/b", "c\\d.mp3"]), under(&["a b", "c d.mp3"]));
        assert_eq!(at(&["/", "C:", "C:\\Windows", "x.mp3"]), under(&["C", "C Windows", "x.mp3"]));
        assert_eq!(at(&[".", "", " ", ".ssh", "x.mp3"]), under(&["ssh", "x.mp3"]));
        assert_eq!(at(&["a\0b", "x\ny.mp3"]), under(&["a b", "x y.mp3"]));
        assert_eq!(at(&["CON", "nul.x.mp3"]), under(&["_CON", "_nul.x.mp3"]));
        assert_eq!(at(&["Ends. . .", "..mp3"]), under(&["Ends", "Track.mp3"]));
        assert_eq!(at(&["3pm.\u{202e}cod.mp3"]), under(&["3pm. cod.mp3"]));
        let long = at(&[&"\u{e9}".repeat(400), &format!("{}.mp3", "x".repeat(400))]).unwrap();
        assert!(long.components().all(|part| part.as_os_str().len() <= 124));

        // What is no song by its kind has no place, however it says so.
        for file in ["run.sh", "x", "mp3", "x.mp3/", "x.mp3/..", "x.mp3 ", "x.mp3\0", "x.", "x.mp3.exe", "x.m\u{fc}"] {
            assert_eq!(at(&["a", file]), None, "{file:?}");
        }
        assert_eq!(at(&[]), None);
    }

    #[test]
    fn a_file_takes_a_name_nothing_has_and_leaves_what_is_there() {
        let folder = tempfile::tempdir().unwrap();
        let into = folder.path().join("Music");
        let partial = folder.path().join("arriving");
        fs::create_dir_all(into.join("A")).unwrap();
        fs::write(into.join("A/One.mp3"), b"mine").unwrap();
        // A link to nowhere is there too, and is not written through.
        #[cfg(unix)]
        std::os::unix::fs::symlink(folder.path().join("nowhere"), into.join("A/One (2).mp3")).unwrap();
        #[cfg(not(unix))]
        fs::write(into.join("A/One (2).mp3"), b"mine as well").unwrap();
        let spot = Spot::of(&into, &name(&["A", "One.mp3"])).unwrap();

        fs::write(&partial, b"sent").unwrap();
        assert_eq!(spot.put(&partial).unwrap(), into.join("A/One (3).mp3"));
        assert!(!partial.exists() && !folder.path().join("nowhere").exists());
        assert_eq!(fs::read(into.join("A/One.mp3")).unwrap(), b"mine");
        assert_eq!(fs::read(into.join("A/One (3).mp3")).unwrap(), b"sent");
        assert_eq!(spot.alike(4), [into.join("A/One.mp3"), into.join("A/One (3).mp3")]);
        assert_eq!(spot.alike(5), <[PathBuf; 0]>::default());

        // A folder that is not there is not made up, and nothing is lost.
        fs::write(&partial, b"more").unwrap();
        let gone = Spot::of(&folder.path().join("Unplugged"), &name(&["One.mp3"])).unwrap();
        assert!(gone.put(&partial).is_err());
        assert!(partial.exists() && !folder.path().join("Unplugged").exists());
        // Nor when a file is where a folder is to be.
        let blocked = Spot::of(&into, &name(&["A", "One.mp3", "Two.mp3"])).unwrap();
        assert!(blocked.put(&partial).is_err());
        assert!(partial.exists());
    }

    /// A step that names a file by a link, or where there are none by an
    /// empty file it takes the place of, leaves the same behind.
    #[test]
    fn a_copy_is_no_track_until_it_has_its_name_and_goes_when_it_gets_none() {
        let folder = tempfile::tempdir().unwrap();
        let partial = folder.path().join("ab-cd.part");
        let library = folder.path().join("Music");
        fs::create_dir(&library).unwrap();
        fs::write(&partial, b"sent").unwrap();

        let copy = Copy::of(&partial, &library).unwrap();
        assert_eq!(fs::read(&copy.path).unwrap(), b"sent");
        assert!(copy.path.starts_with(&library) && !is_supported_audio(&copy.path));
        let note = copy.note.clone();
        let path = copy.path.clone();
        let naming = partial.with_extension(NAMING);
        name_anew(&copy.path, &library.join("One.mp3"), &naming).unwrap();
        assert!(name_anew(&partial, &library.join("One.mp3"), &naming).is_err());
        drop(copy);
        assert!(!note.exists() && !path.exists() && partial.exists());

        // A run that ended while it wrote leaves both; the next clears them,
        // and nothing else a note may say.
        std::mem::forget(Copy::of(&partial, &library).unwrap());
        assert!(note.exists() && path.exists());
        clear_copy(&note);
        assert!(!note.exists() && !path.exists());
        fs::write(&note, library.join("One.mp3").as_os_str().as_encoded_bytes()).unwrap();
        clear_copy(&note);
        assert!(!note.exists() && library.join("One.mp3").exists());
    }

    #[test]
    fn where_files_have_one_name_only_no_empty_song_is_left_behind() {
        let folder = tempfile::tempdir().unwrap();
        let (partial, song) = (folder.path().join("ab-cd.part"), folder.path().join("One.mp3"));
        let note = partial.with_extension(NAMING);
        fs::write(&partial, b"sent").unwrap();
        take_name(&partial, &song, &note).unwrap();
        assert_eq!(fs::read(&song).unwrap(), b"sent");
        assert!(!partial.exists() && !note.exists());
        // One that is there stays, and so does an empty one of the user's.
        let empty = folder.path().join("Two.mp3");
        fs::write(&empty, b"").unwrap();
        fs::write(&partial, b"sent").unwrap();
        for there in [&song, &empty] {
            let error = take_name(&partial, there, &note).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            assert!(!note.exists() && partial.exists());
        }
        // Nor is one left where the last step fails.
        let gone = folder.path().join("Three.mp3");
        assert!(take_name(&folder.path().join("none"), &gone, &note).is_err());
        assert!(!gone.exists() && !note.exists());
        // And nothing is begun that could not be told of first.
        assert!(take_name(&partial, &gone, &folder.path().join("none/note")).is_err());
        assert!(!gone.exists() && partial.exists());

        // The run ended before that step: the next takes the empty one away.
        // It ended after it: the song is whole, and stays.
        write_note(&note, &empty).unwrap();
        clear_name(&note);
        assert!(!empty.exists() && !note.exists());
        write_note(&note, &song).unwrap();
        clear_name(&note);
        assert!(song.exists() && !note.exists());
    }

    #[test]
    fn a_volume_is_the_phones_own_or_a_cards() {
        let volume = |path: &str| volume(Path::new(path));
        assert_eq!(volume("/storage/emulated/0/Music/A"), Some("/storage/emulated/0".into()));
        assert_eq!(volume("/storage/1A2B-3C4D/Music"), Some("/storage/1A2B-3C4D".into()));
        assert_eq!(volume("/storage/emulated"), None);
        assert_eq!(volume("/home/me/Music"), None);
    }

    #[test]
    fn how_much_is_free_is_told_of_a_folder_that_is_there() {
        let folder = tempfile::tempdir().unwrap();
        assert!(free(folder.path()).unwrap() > 0);
        assert!(free(&folder.path().join("none")).is_err());
    }
}
