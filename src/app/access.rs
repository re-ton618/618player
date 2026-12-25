//! What a phone lets the app read: whether it may read the music at all, and
//! what became of a folder the user picked for the library. A computer lets
//! it read whatever its user may.
//!
//! Before the app asked only which folder was picked
//! ([`crate::platform::picked_folder`]), adding one copied it whole into the
//! app's cache. Songs kept from rooms and synced ones may have gone into
//! such a copy since, and the folder it was made of may be gone: its files
//! are the user's, and go only when they say so. No new song is put in one.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

use super::{Effect, Model};
use crate::library::{Folder, LibraryCommand};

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
    /// The user was asked, and wants the files of this copy gone, which they
    /// took out of the library.
    CopyDeletionConfirmed(PathBuf),
    /// Files of it are still there, and why.
    CopyNotDeleted(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct State {
    music: Music,
    /// Why the folder that was picked last was not added, or the files of a
    /// copy not deleted.
    unread: Option<String>,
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
        Message::CopyNotDeleted(why) => {
            model.access.unread = Some(format!("Not all files of the copy were deleted: {why}"));
        }
        Message::CopyDeletionConfirmed(copy) => {
            let is_used = |folder: &Folder| folder.path.starts_with(&copy) || copy.starts_with(&folder.path);
            if !is_copy(&copy) || model.folders.iter().any(is_used) {
                model.access.unread =
                    Some("The copy is still in the library, so its files were kept.".to_owned());
                return Vec::new();
            }
            return vec![Effect::DeleteCopy(copy)];
        }
    }
    Vec::new()
}

/// Whether the folder is a copy of one, in the app's cache.
pub(super) fn is_copy(folder: &Path) -> bool {
    // Nearly every folder is told by its name alone.
    let is_named = |part: Component<'_>| part.as_os_str().to_str().is_some_and(|name| name.starts_with(COPIES));
    folder.components().any(is_named)
        && crate::platform::cache_dir().is_some_and(|cache| copy_under(&cache, folder).is_some())
}

/// What a copy is called in place of its path, which is the app's own and
/// says nothing to the user; none for any other folder.
pub(super) fn copy_name(folder: &Path) -> Option<String> {
    is_copy(folder).then(|| {
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        format!("{name} (a copy in the app)")
    })
}

/// The library is to be without this folder of it: of a copy, the user is
/// asked what is to become of the files.
pub(super) fn folder_removed(model: &Model, id: i64) -> Option<Effect> {
    let folder = model.folders.iter().find(|folder| folder.id == id)?;
    is_copy(&folder.path).then(|| Effect::ConfirmCopyDeletion(folder.path.clone()))
}

/// Those of `folders` new songs may be put in: any but copies. Where only
/// copies are left, the device's Music folder, as on the first start.
pub(super) fn homes<'a>(folders: impl Iterator<Item = &'a Folder>) -> Vec<PathBuf> {
    let (copies, own): (Vec<_>, Vec<_>) = folders.partition(|folder| is_copy(&folder.path));
    if own.is_empty() && !copies.is_empty() {
        return crate::platform::audio_dir().into_iter().collect();
    }
    own.into_iter().map(|folder| folder.path.clone()).collect()
}

/// The one of the [`homes`] new songs are put in: the `chosen` one, else the
/// first.
pub(super) fn home<'a>(
    folders: impl Iterator<Item = &'a Folder>,
    chosen: Option<&Path>,
) -> Option<Cow<'a, Path>> {
    let (mut first, mut has_copy) = (None, false);
    for folder in folders {
        if is_copy(&folder.path) {
            has_copy = true;
        } else if Some(folder.path.as_path()) == chosen {
            return Some(Cow::Borrowed(&folder.path));
        } else if first.is_none() {
            first = Some(Cow::Borrowed(folder.path.as_path()));
        }
    }
    first.or_else(|| crate::platform::audio_dir().filter(|_| has_copy).map(Cow::Owned))
}

/// Has the library take in `home`, which songs are put in, unless it is or
/// is in a folder of it.
pub(super) fn adopt(model: &Model, home: &Path) -> Option<Effect> {
    let has = model.folders.iter().any(|folder| home.starts_with(&folder.path));
    (!has).then(|| Effect::Library(LibraryCommand::AddFolder(home.to_owned())))
}

/// How much space the files in `folder` take; none when it is not there.
pub(super) fn size_of(folder: &Path) -> Option<u64> {
    let entries = std::fs::read_dir(folder).ok()?;
    let sizes = entries.flatten().map(|entry| match entry.metadata() {
        Ok(metadata) if metadata.is_dir() => size_of(&entry.path()).unwrap_or_default(),
        Ok(metadata) => metadata.len(),
        Err(_) => 0,
    });
    Some(sizes.sum())
}

/// Deletes a copy, which the user wants gone.
pub(super) fn delete_copy(copy: &Path) -> Result<(), String> {
    let cache = crate::platform::cache_dir().ok_or("the app's cache is not known")?;
    delete_under(&cache, copy)
}

fn delete_under(cache: &Path, copy: &Path) -> Result<(), String> {
    let made = copy_under(cache, copy).ok_or("it is no copy the app made")?;
    std::fs::remove_dir_all(copy).map_err(|error| error.to_string())?;
    // What held only it: a folder that still has something in it stays.
    for folder in copy.ancestors().skip(1).take_while(|folder| folder.starts_with(&made)) {
        if std::fs::remove_dir(folder).is_err() {
            break;
        }
    }
    Ok(())
}

/// The folder of the cache that holds the copy `folder` is of or in.
fn copy_under(cache: &Path, folder: &Path) -> Option<PathBuf> {
    let mut parts = folder.strip_prefix(cache).ok()?.components();
    let name = parts.next()?.as_os_str().to_str()?;
    let is_plain = parts.all(|part| matches!(part, Component::Normal(_)));
    (is_plain && name.starts_with(COPIES)).then(|| cache.join(name))
}

#[cfg(test)]
mod tests {
    use super::super::{update as update_app, Message as App};
    use super::*;
    use crate::library::LibraryEvent;

    fn folder(id: i64, path: impl Into<PathBuf>) -> Folder {
        Folder { id, path: path.into(), available: true }
    }

    /// A copy as an older version made one; nothing of it is on the disk.
    fn copy(id: i64) -> Folder {
        let cache = crate::platform::cache_dir().unwrap_or_else(|| "/no-cache".into());
        folder(id, cache.join(format!("nsh-picked-{id}/0/Tapes")))
    }

    #[test]
    fn a_copy_that_is_taken_out_keeps_the_song_kept_in_it_until_the_user_wants_its_files_gone() {
        let cache = tempfile::tempdir().unwrap();
        let made = |path: &str| {
            let song = cache.path().join(path);
            std::fs::create_dir_all(song.parent().unwrap()).unwrap();
            std::fs::write(&song, "song").unwrap();
            song
        };
        let kept = made("nsh-picked-1/0/Tapes/Listen Together/Someone - One.flac");
        let beside = made("nsh-picked-1/1/Other/Two.flac");
        let other = made("nsh-picked-2/0/Tapes/Three.flac");
        let copy = cache.path().join("nsh-picked-1/0/Tapes");
        assert_eq!(size_of(&copy), Some(4));

        delete_under(cache.path(), &copy).unwrap();
        assert!(!kept.exists() && !cache.path().join("nsh-picked-1/0").exists());
        // Nothing but what was asked about.
        assert!(beside.exists() && other.exists());
        assert_eq!(size_of(&copy), None);

        // Nor is anything else the app deletes so.
        let room = made("618player/room/1/4");
        for no_copy in ["618player/room/1", "nsh-picked-2/../618player", ""] {
            assert!(delete_under(cache.path(), &cache.path().join(no_copy)).is_err(), "{no_copy}");
        }
        assert!(delete_under(cache.path(), Path::new("/music/nsh-picked-2")).is_err());
        assert!(room.exists() && other.exists());
    }

    #[test]
    fn the_files_of_a_copy_go_only_by_the_answer_to_the_one_question() {
        let deletes = |effects: &[Effect]| effects.iter().any(|effect| matches!(effect, Effect::DeleteCopy(_)));
        let (own, copy) = (folder(1, "/music"), copy(2));
        let mut app = Model::default();
        // As the app starts, with a copy that is a folder of the library, or
        // with none: what is in the cache stays as it is.
        for folders in [vec![own.clone(), copy.clone()], vec![own.clone()], vec![own.clone(), copy.clone()]] {
            assert!(!deletes(&update_app(&mut app, App::LibraryEvent(LibraryEvent::Folders(folders)))));
        }

        let removes = |id| Effect::Library(LibraryCommand::RemoveFolder(id));
        assert_eq!(update_app(&mut app, App::RemoveFolderPressed(1)), [removes(1)]);
        let asked = [removes(2), Effect::ConfirmCopyDeletion(copy.path.clone())];
        assert_eq!(update_app(&mut app, App::RemoveFolderPressed(2)), asked);

        // The library has it yet: a yes takes nothing from under it.
        let yes = || App::Access(Message::CopyDeletionConfirmed(copy.path.clone()));
        assert!(!deletes(&update_app(&mut app, yes())));
        assert!(app.access.unread().is_some());
        let _ = update_app(&mut app, App::LibraryEvent(LibraryEvent::Folders(vec![own])));
        assert_eq!(update_app(&mut app, yes()), [Effect::DeleteCopy(copy.path.clone())]);
    }

    #[test]
    fn new_songs_go_in_no_copy_and_in_the_music_folder_where_there_is_nothing_else() {
        let (copy, own, more) = (copy(1), folder(2, "/music"), folder(3, "/more"));
        assert!(is_copy(&copy.path) && !is_copy(Path::new("/music/nsh-picked-1")));
        assert_eq!(copy_name(&copy.path).as_deref(), Some("Tapes (a copy in the app)"));
        assert_eq!(copy_name(&own.path), None);
        let found = |folders: &[&Folder], chosen: Option<&Folder>| {
            let folders = || folders.iter().copied();
            let home = home(folders(), chosen.map(|folder| folder.path.as_path())).map(Cow::into_owned);
            assert_eq!(home.is_some(), !homes(folders()).is_empty());
            home
        };
        assert_eq!(found(&[&copy, &own, &more], None), Some(own.path.clone()));
        assert_eq!(found(&[&copy, &own, &more], Some(&more)), Some(more.path.clone()));
        assert_eq!(found(&[&copy, &own], Some(&copy)), Some(own.path.clone()));
        assert_eq!(homes([&copy, &own, &more].into_iter()), [own.path.clone(), more.path]);
        assert_eq!(found(&[&copy], Some(&copy)), crate::platform::audio_dir());
        assert_eq!(found(&[], None), None);

        // The library takes that folder in as something is put there.
        let app = Model { folders: vec![copy], ..Model::default() };
        let music = Path::new("/storage/Music");
        assert_eq!(
            adopt(&app, music),
            Some(Effect::Library(LibraryCommand::AddFolder(music.to_owned())))
        );
        let app = Model { folders: vec![folder(1, "/storage")], ..app };
        assert_eq!(adopt(&app, music), None);
    }

    #[test]
    fn why_a_folder_was_not_added_is_said_until_one_is_picked_again() {
        let mut app = Model::default();
        let why = Message::FolderUnread("Not that one.".to_owned());
        let _ = update_app(&mut app, App::Access(why));
        assert_eq!(app.access.unread(), Some("Not that one."));
        let _ = update_app(&mut app, App::AddFolderPressed);
        assert_eq!(app.access.unread(), None);
    }
}
