//! The system's media controls. On Windows they are its media transport
//! controls ([`smtc`]): the volume flyout's player, the lock screen, the
//! keyboard's media keys, and whatever else reads them (Discord Music
//! Presence among others). On Linux they are an MPRIS player ([`mpris`]):
//! the media keys (`playerctl`), the desktop's controls and status bars.
//! macOS has none yet.

#[cfg(target_os = "linux")]
mod mpris;
#[cfg(target_os = "windows")]
mod smtc;

use std::path::PathBuf;

#[cfg(target_os = "linux")]
pub(crate) use mpris::listen;
#[cfg(target_os = "windows")]
pub(crate) use smtc::listen;

/// What the system shows as playing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NowPlaying {
    pub(crate) title: String,
    pub(crate) artist: Option<String>,
    pub(crate) album: Option<String>,
    /// The file, whose embedded artwork the controls show.
    pub(crate) path: PathBuf,
    /// When the file was last changed, as the library has it: the artwork
    /// is read again when the file is written while it plays.
    pub(crate) modified_ns: i64,
    pub(crate) duration_ms: Option<u64>,
    /// Where it is now: the system moves on from here while it plays.
    pub(crate) position_ms: u64,
    pub(crate) playing: bool,
    /// It is paused, but not by the user, and plays on by itself: a guest's
    /// room whose host paused it (and on a phone, an interruption).
    pub(crate) waiting: bool,
    /// What more VRChat may show of it: there only while that is on.
    pub(crate) credits: Option<Box<crate::status::Credits>>,
}

/// What the user asked of the system's controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Remote {
    Play,
    Pause,
    /// Android's and Linux's (MPRIS' `PlayPause`): Windows asks for play
    /// or pause, as playback is.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(dead_code, reason = "Android's and Linux's controls toggle")
    )]
    Toggle,
    Next,
    Previous,
    /// To this many milliseconds.
    Seek(u64),
    /// The app went for good while it played on (Android's): a desktop
    /// app's playback goes with its window.
    #[allow(dead_code, reason = "Android's activity alone outlives its UI")]
    Stop,
    /// The headphones went, or another app took the sound for good.
    #[allow(dead_code, reason = "a phone's sound alone is taken")]
    Lost,
    /// A call or another app has the sound for a while.
    #[allow(dead_code, reason = "a phone's sound alone is taken")]
    Interrupted,
    /// Something short is said over the music, a direction or a
    /// notification.
    #[allow(dead_code, reason = "a phone's sound alone is taken")]
    Lowered,
    /// The sound is the app's again, after either of the two.
    #[allow(dead_code, reason = "a phone's sound alone is taken")]
    Restored,
}

/// No controls to hear on this system.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub(crate) fn listen(_listener: impl Fn(Remote) + Send + Sync + 'static) {}

/// Shows `now` as playing, or nothing: in the system's controls (Windows'
/// and Linux's), on Discord and in VRChat.
pub(crate) fn show(now: Option<&NowPlaying>) {
    #[cfg(target_os = "linux")]
    mpris::show(now);
    #[cfg(target_os = "windows")]
    smtc::show(now);
    super::presence::show(now);
    super::vrchat::show(now);
}
