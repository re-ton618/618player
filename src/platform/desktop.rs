//! macOS, Windows and Linux: the user's own folders, music any program may
//! read, the system's media controls ([`media`]), Discord's Rich Presence
//! ([`presence`]), VRChat's chatbox and avatars ([`vrchat`]) and the Mornye
//! that fetches music ([`mornye`]).

pub(crate) mod media;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod memory;
pub(crate) mod mornye;
pub(crate) mod presence;
pub(crate) mod vrchat;

use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::AudioAccess;

pub(crate) fn init() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    memory::settle();
}

/// Has the system take back what a thread that held much has freed.
pub(crate) fn give_memory_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    memory::give_back();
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

/// What a phone's settings call the switch that lets the app read the music:
/// a computer has none.
pub(crate) fn music_access_name() -> &'static str {
    "Music and audio"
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

/// `curl`, which Windows 10, macOS and Linux all have, to be given what to
/// fetch and at most `seconds` for it. It says nothing on failure.
fn curl(seconds: u8) -> Command {
    let mut curl = Command::new("curl");
    curl.args(["--silent", "--fail", "--location", "--max-time"])
        .arg(seconds.to_string())
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// No console flashes up for it.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        curl.creation_flags(CREATE_NO_WINDOW);
    }
    curl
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

/// What this computer is called, as its user's other devices are told.
pub(crate) fn device_name() -> String {
    #[cfg(unix)]
    let name = {
        let mut name = [0u8; 256];
        // SAFETY: `name` is as long as is said, and all of it is there. Where
        // the call fails it stays empty.
        unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len() - 1) };
        let end = name.iter().position(|&byte| byte == 0).unwrap_or(0);
        String::from_utf8_lossy(&name[..end]).into_owned()
    };
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    // Without the network it is on, as macOS tells it.
    match name.split('.').next() {
        Some(name) if !name.is_empty() && name != "localhost" => name.to_owned(),
        _ => "Computer".to_owned(),
    }
}

/// Nothing to tell: a computer keeps no index of music for its apps.
pub(crate) fn index(_files: &[PathBuf]) {}

/// Whether songs may be put in the library's folders.
pub(crate) fn takes_songs() -> bool {
    true
}

/// Nothing to ask: the desktop lets the app read the user's files.
pub(crate) async fn request_audio_access() -> AudioAccess {
    AudioAccess::Held
}
