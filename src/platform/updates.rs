//! The app's own updates: a check asks the source in `nsh.json`'s
//! `"updater"` (the `latest.json` of the newest GitHub Release, signed with
//! the update key) for a newer version and offers it.
//!
//! On the desktop nsh's prompt downloads the update, replaces the installed
//! app and starts it again. A phone's app cannot replace itself: on Android
//! the app downloads the release's APK and hands it to the system's
//! installer, which installs it over this one (signed with the same release
//! key) once the user confirms (`android::updates`).
//!
//! Only a packaged app updates (`nsh package`, the installer's, the zip's or
//! the APK's): `cargo run` and `nsh run` carry no update configuration, so
//! nothing is checked there.

#[cfg(target_os = "android")]
pub(crate) use super::system::updates::{check, status};

/// Checks for a newer version. `quiet` is a check the user did not ask for
/// (at launch): it shows nothing when the app is up to date, the check
/// fails or the user skipped that version. Otherwise every outcome shows.
#[cfg(not(target_os = "android"))]
pub(crate) fn check(quiet: bool) {
    use nsh_core::prelude::spawn;
    use nsh_core::runtime::{UpdatePromptOptions, prompt_for_update};

    spawn(prompt_for_update(UpdatePromptOptions::default().quiet(quiet)));
}

/// How far an update is, for Settings > About: nothing on the desktop, whose
/// prompt shows it.
#[cfg(not(target_os = "android"))]
pub(crate) fn status() -> Option<nsh_core::prelude::SharedString> {
    None
}
