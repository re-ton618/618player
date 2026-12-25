//! Which folder of a phone's storage the one picked in Android's dialog is.
//! The dialog answers with a document: whose it is, and a name that says
//! something only to that provider. The two that show the storage name a
//! folder by where it is on it, and the app reads that; any other's (a cloud
//! drive's, another app's) is no folder the app could read.

use std::path::{Component, Path, PathBuf};

/// Android's own provider of the storage and SD cards, and of downloads.
const STORAGE: &str = "com.android.externalstorage.documents";
const DOWNLOADS: &str = "com.android.providers.downloads.documents";

const ELSEWHERE: &str = "Only folders on this phone or its SD card can be added. Nothing was added.";
const CLOSED: &str = "Android does not let the app read that folder. Nothing was added.";

/// A storage of the phone: what documents on it call it, and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Volume {
    pub(crate) name: String,
    pub(crate) folder: PathBuf,
}

/// The folder `document` of the provider `authority` is, which the app can
/// read; or why there is none, in a sentence.
pub(crate) fn readable(authority: &str, document: &str, volumes: &[Volume]) -> Result<PathBuf, String> {
    let folder = located(authority, document, volumes).ok_or_else(|| ELSEWHERE.to_owned())?;
    match std::fs::read_dir(&folder) {
        Ok(_) => Ok(folder),
        Err(error) => {
            crate::platform::report_error(&format!("A picked folder cannot be read: {error}"));
            Err(CLOSED.to_owned())
        }
    }
}

fn located(authority: &str, document: &str, volumes: &[Volume]) -> Option<PathBuf> {
    let volume = |name: &str| {
        let found = volumes.iter().find(|volume| volume.name.eq_ignore_ascii_case(name));
        found.map(|volume| volume.folder.clone())
    };
    match authority {
        STORAGE => {
            let (name, within) = document.split_once(':')?;
            // Some phones have the user's documents as a storage of their own.
            let root = match name {
                "home" => volume("primary")?.join("Documents"),
                name => volume(name)?,
            };
            under(root, within)
        }
        DOWNLOADS if document == "downloads" => Some(volume("primary")?.join("Download")),
        DOWNLOADS => {
            let path = Path::new(document.strip_prefix("raw:")?);
            let root = volumes.iter().find(|volume| path.starts_with(&volume.folder))?;
            under(root.folder.clone(), path.strip_prefix(&root.folder).ok()?.to_str()?)
        }
        _ => None,
    }
}

/// `within` under `root`, unless it leads out of it.
fn under(root: PathBuf, within: &str) -> Option<PathBuf> {
    let within = Path::new(within);
    if !within.components().all(|part| matches!(part, Component::Normal(_))) {
        return None;
    }
    // Without a slash at its end when it is the storage itself.
    Some(if within.as_os_str().is_empty() { root } else { root.join(within) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volumes() -> Vec<Volume> {
        let volume = |name: &str, folder: &str| Volume {
            name: name.to_owned(),
            folder: PathBuf::from(folder),
        };
        vec![
            volume("primary", "/storage/emulated/0"),
            volume("1A2B-3C4D", "/storage/1A2B-3C4D"),
        ]
    }

    #[test]
    fn a_folder_of_the_storage_is_found_where_it_really_is() {
        let found = |authority, document| {
            let found = located(authority, document, &volumes())?;
            Some(found.to_str().unwrap().to_owned())
        };
        let on_storage = [
            ("primary:Music/Björk: Live", "/storage/emulated/0/Music/Björk: Live"),
            ("primary:", "/storage/emulated/0"),
            ("1A2B-3C4D:Music", "/storage/1A2B-3C4D/Music"),
            ("1a2b-3c4d:", "/storage/1A2B-3C4D"),
            ("home:Tapes", "/storage/emulated/0/Documents/Tapes"),
        ];
        for (document, folder) in on_storage {
            assert_eq!(found(STORAGE, document).as_deref(), Some(folder));
        }
        let downloads = "/storage/emulated/0/Download";
        assert_eq!(found(DOWNLOADS, "downloads").as_deref(), Some(downloads));
        let raw = format!("raw:{downloads}/Album");
        assert_eq!(found(DOWNLOADS, &raw), Some(format!("{downloads}/Album")));
    }

    #[test]
    fn a_folder_that_is_nowhere_on_the_storage_is_none() {
        let refused = [
            ("com.google.android.apps.docs.storage", "acc=1;doc=encoded"),
            (STORAGE, "9999-0000:Music"),
            (STORAGE, "no-volume"),
            (STORAGE, "primary:../../data"),
            (STORAGE, "primary:/data/data"),
            (DOWNLOADS, "msd:42"),
            (DOWNLOADS, "raw:/data/data/com.player618.app"),
            (DOWNLOADS, "raw:/storage/emulated/0/../../data"),
        ];
        for (authority, document) in refused {
            assert_eq!(located(authority, document, &volumes()), None, "{document}");
        }
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_said_and_not_given() {
        let storage = tempfile::tempdir().unwrap();
        std::fs::create_dir(storage.path().join("Music")).unwrap();
        let volumes = [Volume {
            name: "primary".to_owned(),
            folder: storage.path().to_path_buf(),
        }];
        let music = readable(STORAGE, "primary:Music", &volumes);
        assert_eq!(music, Ok(storage.path().join("Music")));
        assert_eq!(readable(STORAGE, "primary:Gone", &volumes), Err(CLOSED.to_owned()));
        assert_eq!(readable("cloud", "Music", &volumes), Err(ELSEWHERE.to_owned()));
    }
}
