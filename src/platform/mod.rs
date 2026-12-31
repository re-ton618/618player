//! What differs between the systems the app is built for: where it keeps
//! its files, where the music is, and what it must be allowed first. Chosen
//! when the app is built, one module a system; how the app is laid out is
//! [`crate::app::Layout`]'s, chosen when it starts.

#[cfg(target_os = "android")]
mod android;
#[cfg(not(target_os = "android"))]
mod desktop;

#[cfg(target_os = "android")]
use android as system;
#[cfg(not(target_os = "android"))]
use desktop as system;

/// The system's media controls (macOS has none yet).
pub(crate) use system::media;
/// A sync while nobody looks at the app.
#[cfg(target_os = "android")]
pub(crate) use system::sync_shade;
/// A room while nobody looks at the app.
#[cfg(target_os = "android")]
pub(crate) use system::room_shade;
/// The folder the user picks, and whether music can be read by its files.
#[cfg(target_os = "android")]
pub(crate) use system::{holds_audio_access, pick_folder, reads_files};
/// Whether a link is one the app was only reopened with.
#[cfg(target_os = "android")]
pub(crate) use system::is_replayed;
/// Leaves the screen to what was there before the app, which goes on.
#[cfg(target_os = "android")]
pub(crate) use system::leave_screen;
/// Discord's Rich Presence, and VRChat's chatbox and avatars.
#[cfg(not(target_os = "android"))]
pub(crate) use system::{presence, vrchat};
pub(crate) use system::{
    audio_dir, cache_dir, config_dir, data_local_dir, device_name, export_dir, give_memory_back,
    index, init, may_analyse, music_access_name,
    report_error, request_audio_access, takes_songs,
};

/// The app's own updates: on a phone, the app downloads the release's APK
/// and hands it to the system's installer.
pub(crate) mod updates;

/// Questions to services on the web.
pub(crate) mod web;

/// Which folder of the storage the one picked in Android's dialog is.
#[cfg(any(target_os = "android", test))]
mod picked_folder;

/// Discord shows no phone's music.
#[cfg(target_os = "android")]
pub(crate) mod presence {
    pub(crate) fn choose(_preferences: crate::status::discord::Preferences) {}
}

/// Nor does VRChat.
#[cfg(target_os = "android")]
pub(crate) mod vrchat {
    pub(crate) fn choose(_preferences: crate::status::vrchat::Preferences) {}
}

/// The Mornye that fetches music, which the app asks for a link or for
/// what a search found.
pub(crate) mod mornye;

/// The keys this install is known by, and keeps for good.
pub(crate) mod keys;

/// The key two devices agree on over a code one shows and the other is
/// typed.
pub(crate) mod pake;

/// The room friends are let into, and the invite to it.
pub(crate) mod room;

/// Another device of the user's own, on the same network, that songs go to
/// and come from.
pub(crate) mod sync;

/// What came of asking for the device's music.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "the desktop never asks")
)]
pub(crate) enum AudioAccess {
    /// The app had it already: what was scanned is all there is.
    Held,
    /// The user allowed it just now: what was scanned without it is to be
    /// scanned again.
    Granted,
    /// The user said no.
    Refused,
    /// Nobody was asked (the app was not in front): ask again once it is.
    Unasked,
}
