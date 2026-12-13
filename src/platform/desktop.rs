//! macOS, Windows and Linux: the user's own folders, music any program may
//! read, the system's media controls ([`media`]), Discord's Rich Presence
//! ([`presence`]) and the Mornye that fetches music ([`mornye`]).

pub(crate) mod media;
pub(crate) mod mornye;
pub(crate) mod presence;

use std::path::PathBuf;

use super::AudioAccess;

pub(crate) fn init() {}

/// Where the settings and the session are kept (`618player/` under it).
pub(crate) fn config_dir() -> Option<PathBuf> {
    dirs::config_dir()
}

/// Where the library's database is kept (`618player/` under it).
pub(crate) fn data_local_dir() -> Option<PathBuf> {
    dirs::data_local_dir()
}

/// The user's Music folder, the library's first.
pub(crate) fn audio_dir() -> Option<PathBuf> {
    dirs::audio_dir()
}

/// Where what the user exports is written: their Downloads folder.
pub(crate) fn export_dir() -> Option<PathBuf> {
    dirs::download_dir()
        .or_else(dirs::document_dir)
        .or_else(dirs::home_dir)
}

/// Tells stderr what failed.
pub(crate) fn report_error(said: &str) {
    eprintln!("{said}");
}

/// Nothing to ask: the desktop lets the app read the user's files.
pub(crate) async fn request_audio_access() -> AudioAccess {
    AudioAccess::Held
}
