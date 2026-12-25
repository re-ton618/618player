//! What a phone lets the app read: whether it may read the music at all, and
//! what became of a folder the user picked for the library. A computer lets
//! it read whatever its user may.
//!
//! Before the app asked only which folder was picked
//! ([`crate::platform::picked_folder`]), adding one copied it whole into the
//! app's cache. A copy that is a folder of the library stays for as long as
//! it is one, as its songs are what playlists and plays are of; any other is
//! of no use to anybody, and goes.

use std::path::{Path, PathBuf};

use super::{Effect, Model};
use crate::library::Folder;

/// What the engine calls the folders of the cache it copies what is picked
/// into.
const COPIES: &str = "nsh-picked-";

/// Whether the phone's music can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Music {
    #[default]
    Readable,
    /// The user has not let the app read it.
    Refused,
    /// This Android lets the app read no music by its files (Android 10).
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Message {
    Music(Music),
    /// The folder that was picked cannot be added, and why.
    FolderUnread(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct State {
    music: Music,
    /// Why the folder picked last was not added.
    unread: Option<String>,
    /// The library's folders that are copies; none known before it told its
    /// folders.
    copies: Option<Vec<PathBuf>>,
}

impl State {
    pub(super) fn music(&self) -> Music {
        self.music
    }

    pub(super) fn unread(&self) -> Option<&str> {
        self.unread.as_deref()
    }

    /// Another folder was asked for, or was added.
    pub(super) fn forget_unread(&mut self) {
        self.unread = None;
    }
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::Music(music) => model.access.music = music,
        Message::FolderUnread(why) => model.access.unread = Some(why),
    }
    Vec::new()
}

/// Whether the folder is a copy of one, in the app's cache.
pub(super) fn is_copy(folder: &Path) -> bool {
    crate::platform::cache_dir().is_some_and(|cache| copy_under(&cache, folder).is_some())
}

/// The library told its folders: the copies that are none of them go, at
/// first those of runs before and then one the user takes out. Not at any
/// other time, when one may just be made: of a cover the user picks, say.
pub(super) fn folders_told(model: &mut Model, folders: &[Folder]) -> Vec<Effect> {
    let copies: Vec<PathBuf> =
        folders.iter().map(|folder| &folder.path).filter(|path| is_copy(path)).cloned().collect();
    let before = model.access.copies.replace(copies.clone());
    let taken_out = |before: Vec<PathBuf>| before.iter().any(|copy| !copies.contains(copy));
    if before.is_none_or(taken_out) {
        vec![Effect::SweepCopies { keep: copies }]
    } else {
        Vec::new()
    }
}

/// Removes the copies in the app's cache but those in or around `keep`.
pub(super) fn sweep(keep: &[PathBuf]) {
    if let Some(cache) = crate::platform::cache_dir() {
        sweep_under(&cache, keep);
    }
}

fn sweep_under(cache: &Path, keep: &[PathBuf]) {
    let kept: Vec<PathBuf> = keep.iter().filter_map(|folder| copy_under(cache, folder)).collect();
    let Ok(entries) = std::fs::read_dir(cache) else {
        return;
    };
    for copy in entries.flatten().map(|entry| entry.path()) {
        if copy_under(cache, &copy).is_some()
            && !kept.contains(&copy)
            && let Err(error) = std::fs::remove_dir_all(&copy)
        {
            crate::platform::report_error(&format!("A copy of a folder is still there: {error}"));
        }
    }
}

/// The folder of the cache that holds the copy `folder` is of or in.
fn copy_under(cache: &Path, folder: &Path) -> Option<PathBuf> {
    let name = folder.strip_prefix(cache).ok()?.components().next()?;
    let name = name.as_os_str().to_str()?;
    name.starts_with(COPIES).then(|| cache.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_go_but_those_the_library_has_and_nothing_else_does() {
        let cache = tempfile::tempdir().unwrap();
        let made = |path: &str| {
            let folder = cache.path().join(path);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("song.flac"), "song").unwrap();
            folder
        };
        let (used, left) = (made("nsh-picked-1/0/Music"), made("nsh-picked-2/0/Music"));
        let other = made("618player/room/1");
        let elsewhere = PathBuf::from("/storage/emulated/0/nsh-picked-2");

        sweep_under(cache.path(), &[used.clone(), elsewhere]);

        assert!(used.join("song.flac").exists());
        assert!(!cache.path().join("nsh-picked-2").exists() && !left.exists());
        assert!(other.join("song.flac").exists());
    }

    #[test]
    fn copies_are_looked_for_as_the_library_first_tells_its_folders_and_as_one_is_taken_out() {
        let Some(cache) = crate::platform::cache_dir() else {
            return;
        };
        let folder = |id, path: PathBuf| Folder { id, path, available: true };
        let copy = folder(2, cache.join("nsh-picked-7/0/Music"));
        assert!(is_copy(&copy.path));
        assert!(!is_copy(Path::new("/music/nsh-picked-7")));
        let own = folder(1, PathBuf::from("/music"));

        let mut app = Model::default();
        let both = [own.clone(), copy.clone()];
        let sweeps = |keep: &[&Folder]| {
            let keep = keep.iter().map(|folder| folder.path.clone()).collect();
            vec![Effect::SweepCopies { keep }]
        };
        assert_eq!(folders_told(&mut app, &both), sweeps(&[&copy]));
        // Told again, and another added: nothing is looked for.
        assert_eq!(folders_told(&mut app, &both), []);
        let more = [own.clone(), copy.clone(), folder(3, PathBuf::from("/more"))];
        assert_eq!(folders_told(&mut app, &more), []);
        assert_eq!(folders_told(&mut app, std::slice::from_ref(&own)), sweeps(&[]));
        assert_eq!(folders_told(&mut app, &[own]), []);
    }

    #[test]
    fn why_a_folder_was_not_added_is_said_until_one_is_picked_again() {
        let mut app = Model::default();
        let why = Message::FolderUnread("Not that one.".to_owned());
        let _ = super::super::update(&mut app, super::super::Message::Access(why));
        assert_eq!(app.access.unread(), Some("Not that one."));
        let _ = super::super::update(&mut app, super::super::Message::AddFolderPressed);
        assert_eq!(app.access.unread(), None);
    }
}
