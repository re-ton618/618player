//! The keys this install keeps for good: one for each thing it is known to
//! others by, so that who knows it for one learns nothing of the other. A
//! key is made the first time it is asked for and never leaves this device:
//! it is kept with the library's database, where Android backs nothing up
//! (`data_local_dir`), and is no part of the settings that are backed up or
//! shared. A device that starts anew is another device to everyone.
//!
//! Whoever uses a key holds it ([`Held`]): two endpoints under one key
//! would be taken for each other, so a second player on this computer is
//! told that the key is taken.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use iroh::SecretKey;

use super::room::unhex;
use crate::hex;

const HEADER: &str = "618player-key-v1";

/// What a key is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// Syncing with the user's own other devices ([`super::sync`]).
    #[cfg_attr(not(test), allow(dead_code, reason = "nothing syncs yet"))]
    Sync,
    /// Being known again by trusted friends ([`super::room::friends`]).
    Friends,
}

impl Purpose {
    /// What its key's file is called.
    const fn name(self) -> &'static str {
        match self {
            Self::Sync => "sync",
            Self::Friends => "friends",
        }
    }
}

/// A key while it is in use: no other player on this computer gets it
/// before this is dropped.
pub(crate) struct Held {
    key: SecretKey,
    /// None on a file system that locks nothing.
    lock: Option<File>,
}

/// Said, and not left to the file's closing: a process that is started at
/// that very moment has the file open too until it runs its own program.
impl Drop for Held {
    fn drop(&mut self) {
        if let Some(lock) = &self.lock {
            let _ = lock.unlock();
        }
    }
}

impl Held {
    pub(crate) fn key(&self) -> &SecretKey {
        &self.key
    }
}

/// Why a key is not held.
#[derive(Debug)]
pub(crate) enum Unheld {
    /// Another player on this computer uses it.
    Taken,
    Failed(io::Error),
}

impl From<io::Error> for Unheld {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

/// Holds the key for `purpose` that is kept in `folder`, made now when there
/// is none yet. One that cannot be read as a key is replaced: whoever knew
/// this device by it no longer does, and is told so by its silence. A file
/// that says it is something else is left as it is.
pub(crate) fn hold(folder: &Path, purpose: Purpose) -> Result<Held, Unheld> {
    make_private(folder)?;
    let lock = File::create(folder.join(purpose.name()).with_extension("lock"))?;
    let lock = match lock.try_lock() {
        Ok(()) => Some(lock),
        Err(TryLockError::WouldBlock) => return Err(Unheld::Taken),
        Err(TryLockError::Error(_)) => None,
    };
    let path = folder.join(format!("{}-v1.txt", purpose.name()));
    let kept = match fs::read_to_string(&path) {
        // A later version's, which that one goes on using.
        Ok(contents) if !contents.is_empty() && contents.lines().next() != Some(HEADER) => {
            return Err(io::Error::other("the key is kept as no version known here does").into());
        }
        Ok(contents) => parse(&contents),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        // It may be there and whole, or be a later version's that is no
        // text: it is not written over.
        Err(error) => return Err(error.into()),
    };
    let key = match kept {
        Some(key) => key,
        None => {
            let mut bytes = [0; 32];
            getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
            write_private(&path, &format!("{HEADER}\nkey={}\n", hex(&bytes)))?;
            bytes
        }
    };
    Ok(Held {
        key: SecretKey::from_bytes(&key),
        lock,
    })
}

fn parse(contents: &str) -> Option<[u8; 32]> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return None;
    }
    unhex(lines.next()?.strip_prefix("key=")?)
}

/// Makes `folder`, which only its user opens where a folder says who may.
pub(super) fn make_private(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Writes a file only its user reads: whole and on disk beside the one
/// there was before it takes its place, so that what fails halfway leaves
/// that one.
pub(super) fn write_private(path: &Path, contents: &str) -> io::Result<()> {
    let scratch: PathBuf = path.with_extension("tmp");
    let remove = |path: &Path| match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    let mut options = OpenOptions::new();
    // Made anew each time: one that is there keeps the permissions it has.
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;

        options.mode(0o600);
    }
    let written = remove(&scratch)
        .and_then(|()| options.open(&scratch))
        .and_then(|mut file| {
            file.write_all(contents.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&scratch, path));
    if written.is_err() {
        // Nothing private is left lying about.
        let _ = remove(&scratch);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_made_once_and_is_the_same_from_then_on() {
        let folder = tempfile::tempdir().unwrap();
        let keys = folder.path().join("keys");
        let first = hold(&keys, Purpose::Sync).unwrap().key().to_bytes();
        let again = hold(&keys, Purpose::Sync).unwrap().key().to_bytes();
        assert_eq!(first, again);
        // Another install's is another.
        let other = hold(&folder.path().join("other"), Purpose::Sync).unwrap();
        assert_ne!(other.key().to_bytes(), first);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&keys), 0o700);
            assert_eq!(mode(&keys.join("sync-v1.txt")), 0o600);
        }
    }

    #[test]
    fn a_key_in_use_is_nobody_elses() {
        let folder = tempfile::tempdir().unwrap();
        let held = hold(folder.path(), Purpose::Sync).unwrap();
        assert!(matches!(hold(folder.path(), Purpose::Sync), Err(Unheld::Taken)));
        drop(held);
        assert!(hold(folder.path(), Purpose::Sync).is_ok());
    }

    #[test]
    fn a_key_that_does_not_read_is_replaced_by_one_that_does() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("sync-v1.txt");
        for broken in ["", "618player-key-v1\n", "618player-key-v1\nkey=ab\n"] {
            fs::write(&path, broken).unwrap();
            let made = hold(folder.path(), Purpose::Sync).unwrap().key().to_bytes();
            let again = hold(folder.path(), Purpose::Sync).unwrap().key().to_bytes();
            assert_eq!(made, again, "{broken:?}");
        }
    }

    #[test]
    fn a_key_a_later_version_keeps_is_not_written_over() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("sync-v1.txt");
        for later in ["618player-key-v2\nkey=ab\n", "something else"] {
            fs::write(&path, later).unwrap();
            assert!(matches!(hold(folder.path(), Purpose::Sync), Err(Unheld::Failed(_))));
            assert_eq!(fs::read_to_string(&path).unwrap(), later);
        }
        fs::write(&path, b"\xff\xfe key").unwrap();
        assert!(matches!(hold(folder.path(), Purpose::Sync), Err(Unheld::Failed(_))));
        assert_eq!(fs::read(&path).unwrap(), b"\xff\xfe key");
    }
}
