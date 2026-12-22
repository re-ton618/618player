//! macOS, Windows and Linux: the user's own folders, music any program may
//! read, the system's media controls ([`media`]), Discord's Rich Presence
//! ([`presence`]) and the Mornye that fetches music ([`mornye`]).

pub(crate) mod media;
pub(crate) mod mornye;
pub(crate) mod presence;

use std::path::PathBuf;

use super::AudioAccess;

pub(crate) fn init() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    give_back_large_allocations();
}

/// Has glibc hand every large allocation back to the system as it is freed.
/// Left alone it takes the size of the first large one freed as what is
/// large from then on, up to 32 MB: the pictures covers are decoded to, a
/// few megabytes each, then come from the heaps of the threads that decode
/// them, which keep that memory for good.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn give_back_large_allocations() {
    const LARGE: libc::c_int = 1024 * 1024;

    // SAFETY: `mallopt` sets a parameter of the allocator under its lock.
    if unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, LARGE) } == 0 {
        report_error("The allocator refused its threshold");
    }
}

/// Where the settings and the session are kept (`618player/` under it).
pub(crate) fn config_dir() -> Option<PathBuf> {
    dirs::config_dir()
}

/// Where the library's database is kept (`618player/` under it).
pub(crate) fn data_local_dir() -> Option<PathBuf> {
    dirs::data_local_dir()
}

/// Where what the app can make again is kept (`618player/` under it): the
/// files a room sends, while this player is in it.
pub(crate) fn cache_dir() -> Option<PathBuf> {
    dirs::cache_dir()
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

/// Tells stderr what failed, and the report the user may copy
/// ([`crate::diagnostics`]).
pub(crate) fn report_error(said: &str) {
    eprintln!("{said}");
    crate::diagnostics::note(said);
}

/// Whether the library's tracks may be analysed now: always, on a
/// computer. The analysis keeps itself to half of one core.
pub(crate) fn may_analyse() -> bool {
    true
}

/// Nothing to ask: the desktop lets the app read the user's files.
pub(crate) async fn request_audio_access() -> AudioAccess {
    AudioAccess::Held
}
