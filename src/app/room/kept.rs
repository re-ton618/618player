//! Keeping a track a room sent: its file, which goes with the room unless
//! the guest keeps it, is copied into the library under a name made here.
//! The host named nothing: the name is what the file's own tags call the
//! track, cleaned of all that is no part of a file's name on any system,
//! and the file never takes the place of one that is there.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::names::{self, clean};

/// The folder kept tracks go in, in the library's first folder.
pub(super) const FOLDER: &str = "Listen Together";
/// What a track that says no name of its own is kept as.
const NAMELESS: &str = "Track";
/// How many files of one name are kept apart by a number.
const MOST_ALIKE: u32 = 99;

/// What a track by `artist` called `title` is kept as, before its kind:
/// `Artist - Title`, or the title alone when nobody is named.
pub(in crate::app) fn file_name(artist: &str, title: &str) -> String {
    let (artist, title) = (clean(artist), clean(title));
    let name = match (artist.is_empty(), title.is_empty()) {
        (_, true) => artist,
        (true, false) => title,
        (false, false) => format!("{artist} - {title}"),
    };
    match names::file_name(&name) {
        name if name.is_empty() => NAMELESS.to_owned(),
        name => name,
    }
}

/// A track that is kept: where, and whether it was there already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Kept {
    pub(crate) path: PathBuf,
    pub(crate) already: bool,
}

/// Copies the file at `from` into `folder` as `name` and its kind
/// (`extension`). Where a file of that name is there, the same bytes are
/// kept already and other ones are kept beside it, under a number.
pub(crate) fn keep(from: &Path, folder: &Path, name: &str, extension: &str) -> Result<Kept, String> {
    let said = |error: io::Error| error.to_string();
    fs::create_dir_all(folder).map_err(said)?;
    let size = fs::metadata(from).map_err(said)?.len();
    for number in 1..=MOST_ALIKE {
        let file = match number {
            1 => format!("{name}.{extension}"),
            _ => format!("{name} ({number}).{extension}"),
        };
        let path = folder.join(file);
        // Made here or not at all: nothing that is there is written over.
        let made = OpenOptions::new().write(true).create_new(true).open(&path);
        let mut to = match made {
            Ok(to) => to,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if same(from, &path).map_err(said)? {
                    return Ok(Kept {
                        path,
                        already: true,
                    });
                }
                continue;
            }
            Err(error) => return Err(said(error)),
        };
        let copied = File::open(from)
            .and_then(|mut from| io::copy(&mut from, &mut to))
            .and_then(|copied| to.sync_all().map(|()| copied));
        return match copied {
            Ok(copied) if copied == size => Ok(Kept {
                path,
                already: false,
            }),
            // Half a file is no file.
            Ok(_) => {
                let _ = fs::remove_file(&path);
                Err("the track's file changed as it was kept".to_owned())
            }
            Err(error) => {
                let _ = fs::remove_file(&path);
                Err(said(error))
            }
        };
    }
    Err("too many files of that name are kept".to_owned())
}

/// Whether two files hold the same bytes.
fn same(one: &Path, other: &Path) -> io::Result<bool> {
    if fs::metadata(one)?.len() != fs::metadata(other)?.len() {
        return Ok(false);
    }
    let (mut one, mut other) = (File::open(one)?, File::open(other)?);
    let (mut left, mut right) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    loop {
        let read = one.read(&mut left)?;
        if read == 0 {
            return Ok(true);
        }
        other.read_exact(&mut right[..read])?;
        if left[..read] != right[..read] {
            return Ok(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_file_is_named_by_its_tags_and_by_nothing_that_parts_a_path() {
        assert_eq!(file_name("Someone", "One"), "Someone - One");
        assert_eq!(file_name("", "One"), "One");
        assert_eq!(file_name("Someone", ""), "Someone");
        assert_eq!(file_name("", ""), NAMELESS);
        assert_eq!(file_name(" \n", "\t"), NAMELESS);

        // A name that would leave its folder, or be none on Windows.
        assert_eq!(file_name("../../etc", "passwd"), "etc - passwd");
        assert_eq!(file_name("..", ".."), NAMELESS);
        assert_eq!(file_name("CON", "../../tmp/evil\nname: <x>?*|"), "CON - tmp evil name x");
        assert_eq!(file_name("", "/"), NAMELESS);
        assert_eq!(file_name("C:\\Users\\Ada", "a\0b\nc"), "C Users Ada - a b c");
        assert_eq!(file_name("AC/DC", "Who? <Me> \"You\" |*"), "AC DC - Who Me You");
        assert_eq!(file_name("", ".hidden"), "hidden");
        assert_eq!(file_name("", "Ends with dots. . ."), "Ends with dots");
        assert_eq!(file_name("", "con"), "_con");
        assert_eq!(file_name("", "NUL.flac"), "_NUL.flac");
        assert_eq!(file_name("Lpt1", "Song"), "Lpt1 - Song");
        assert_eq!(file_name("", "com\u{b2}"), "_com\u{b2}");
        // Nor one that reads as a file of another kind than it is.
        assert_eq!(file_name("", "Song\u{202e}cod.exe"), "Song cod.exe");

        // No longer than a name may be, cut between two characters.
        let long = file_name(&"\u{e9}".repeat(100), &"x".repeat(300));
        assert!(long.len() <= 120 && long.starts_with('\u{e9}'));
        assert!(long.chars().all(|c| c == '\u{e9}'));
    }

    #[test]
    fn a_track_is_kept_once_and_never_in_the_place_of_another() {
        let folder = tempfile::tempdir().unwrap();
        let from = folder.path().join("1");
        fs::write(&from, b"a track").unwrap();
        let library = folder.path().join("Music").join(FOLDER);

        let kept = keep(&from, &library, "Someone - One", "flac").unwrap();
        assert_eq!(kept.path, library.join("Someone - One.flac"));
        assert!(!kept.already);
        assert_eq!(fs::read(&kept.path).unwrap(), b"a track");
        // The room's file stays where it was: it goes with the room.
        assert!(from.exists());

        // The same bytes again: kept already.
        let again = keep(&from, &library, "Someone - One", "flac").unwrap();
        assert_eq!(again, Kept { already: true, ..kept.clone() });

        // Another track of the same name goes beside it.
        let other = folder.path().join("2");
        fs::write(&other, b"another").unwrap();
        let beside = keep(&other, &library, "Someone - One", "flac").unwrap();
        assert_eq!(beside.path, library.join("Someone - One (2).flac"));
        assert_eq!(fs::read(&kept.path).unwrap(), b"a track");
        assert_eq!(fs::read(&beside.path).unwrap(), b"another");
        let again = keep(&other, &library, "Someone - One", "flac").unwrap();
        assert_eq!(again, Kept { already: true, ..beside });

        // A file that is not there is not kept, and leaves nothing.
        assert!(keep(&folder.path().join("3"), &library, "None", "flac").is_err());
        assert!(!library.join("None.flac").exists());
    }
}
