//! The desktop's updates, by nsh's updater: it checks, downloads the
//! release's archive, replaces the installed app and starts it again. Its
//! prompt is the app's: the window nsh would open is replaced by
//! [`present`], which hands the update to [`super::State`].

use std::cell::{Cell, RefCell};

use nsh_core::runtime::{
    UpdatePrompt, UpdatePromptOptions, prompt_for_update, set_update_presenter,
};

use super::{Feed, Found, Origin, Release, Step};

pub(crate) const RELAUNCH: &str = "Restart";
pub(crate) const DOWNLOAD_AND_RELAUNCH: &str = "Download & restart";
pub(crate) const INSTALL_HINT: Option<&str> = None;

thread_local! {
    /// The update nsh found, to download and install.
    static PROMPT: RefCell<Option<UpdatePrompt>> = const { RefCell::new(None) };
    /// Who asked for the check nsh is making.
    static ORIGIN: Cell<Origin> = const { Cell::new(Origin::Background) };
}

/// The app's prompt in place of nsh's window.
pub(super) fn install() {
    set_update_presenter(present);
}

/// Takes the update nsh found: the app shows it, in its prompt or in About.
fn present(prompt: &UpdatePrompt) -> bool {
    PROMPT.with(|kept| *kept.borrow_mut() = Some(prompt.clone()));
    let release = Release {
        name: prompt.app_name.clone(),
        current: prompt.current_version.clone(),
        version: prompt.version.clone(),
        notes: prompt.notes.clone(),
        installable: prompt.can_install,
    };
    super::found(release, ORIGIN.get(), false);
    true
}

/// The app checks first, so that it can tell what came of it (nsh's own
/// check says nothing, or says it in the system's alert); a newer version
/// is then nsh's to find again, which also keeps the user's skipped version
/// and their choice of updates that install as the app quits.
pub(super) fn check(origin: Origin) {
    super::run(async move {
        match super::find().await {
            Ok(Found::Newer(_)) => {
                ORIGIN.set(origin);
                let quiet = origin == Origin::Background;
                prompt_for_update(UpdatePromptOptions::default().quiet(quiet)).await;
                // Not presented: the version was skipped, or it installs as
                // the app quits; nothing to show.
                if Feed::App
                    .state()
                    .with_untracked(|state| state.step == Step::Checking)
                {
                    super::settle(Step::Idle);
                }
            }
            Ok(Found::Newest) => super::settle(Step::Newest),
            Ok(Found::Unconfigured) => super::settle(Step::Unavailable),
            Err(error) => super::failed(format!("the check failed: {error}")),
        }
    });
}

fn kept() -> Option<UpdatePrompt> {
    PROMPT.with(|kept| kept.borrow().clone())
}

/// Downloads the archive, how far it is in the state; or, where the app
/// cannot replace itself (a system package), opens the update's page.
pub(super) fn download() {
    let Some(prompt) = kept() else {
        return;
    };
    if !prompt.can_install {
        super::run(async move {
            prompt.open_url().await;
        });
        return;
    }
    super::progress(0, None);
    let done = prompt.download(super::progress);
    super::run(async move {
        match done.await {
            Ok(()) => super::downloaded(),
            Err(error) => super::failed(format!("the download failed: {error}")),
        }
    });
}

/// Installs the archive; the app quits as the user's quit does and starts
/// again in the new version.
pub(super) fn relaunch() {
    let Some(prompt) = kept() else {
        return;
    };
    super::settle(Step::Installing);
    let done = prompt.install_and_restart();
    super::run(async move {
        if let Err(error) = done.await {
            super::failed(format!("the install failed: {error}"));
        }
    });
}

pub(super) fn skip(_version: &str) {
    if let Some(prompt) = kept() {
        prompt.skip();
    }
    PROMPT.with(|kept| kept.borrow_mut().take());
}
