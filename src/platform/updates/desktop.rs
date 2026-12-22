//! The desktop's updates, by nsh's updater: it checks, downloads the
//! release's archive, replaces the installed app and starts it again. Its
//! prompt is the app's: the window nsh would open is replaced by
//! [`present`], which hands the update to [`super::State`].

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};

use nsh_core::prelude::Spawned;
use nsh_core::runtime::{
    UpdatePrompt, UpdatePromptOptions, prompt_for_update, set_update_presenter,
};

use super::{Feed, Found, Origin, Release, Step};

pub(crate) const INSTALLS_ON_QUIT: bool = true;
pub(crate) const LATER: &str = "Restart later";
pub(crate) const INSTALL_HINT: Option<&str> = None;
/// What nsh names the directory a process unpacks an update into, beside the
/// app's, before the process' id and a dot (`nsh_updater::install`).
const STAGED: &str = ".nsh-updater-staged-";

thread_local! {
    /// The update nsh found, to download and install.
    static PROMPT: RefCell<Option<UpdatePrompt>> = const { RefCell::new(None) };
    /// Who asked for the check nsh is making.
    static ORIGIN: Cell<Origin> = const { Cell::new(Origin::Background) };
    /// The download, then the unpacking, on their way: Ignore ends them.
    static WORK: RefCell<Option<Spawned<()>>> = const { RefCell::new(None) };
}

/// The app's prompt in place of nsh's window.
pub(super) fn install() {
    set_update_presenter(present);
    ask_first();
}

/// Where nsh keeps the ignored version and its own automatic installs.
fn choices_file() -> Option<PathBuf> {
    Some(nsh_core::element::data_dir()?.join("updates/prompt.json"))
}

/// Turns off nsh's own automatic installs, a box in the window the app
/// showed until 0.1.14: with them on, a check of the app's installs what it
/// finds and presents nothing. The app's own ([`super::State::automatic`])
/// show the prompt all the same.
fn ask_first() {
    let Some(file) = choices_file() else {
        return;
    };
    let Some(asking) = fs::read(&file).ok().and_then(|kept| asking(&kept)) else {
        return;
    };
    if let Err(error) = fs::write(&file, asking) {
        super::note(&format!("updater: nsh's automatic installs stay on: {error}"));
    }
}

/// The version the user ignored.
fn ignored() -> Option<String> {
    let kept = fs::read(choices_file()?).ok()?;
    let choices: serde_json::Value = serde_json::from_slice(&kept).ok()?;
    Some(choices.get("skipped")?.as_str()?.to_owned())
}

/// nsh's `kept` choices with automatic installs off; `None` where they are.
fn asking(kept: &[u8]) -> Option<Vec<u8>> {
    let mut choices: serde_json::Value = serde_json::from_slice(kept).ok()?;
    let automatic = choices.get_mut("automatic")?;
    if *automatic != true {
        return None;
    }
    *automatic = false.into();
    serde_json::to_vec(&choices).ok()
}

/// Takes the update nsh found: the app's prompt shows it.
fn present(prompt: &UpdatePrompt) -> bool {
    PROMPT.with(|kept| *kept.borrow_mut() = Some(prompt.clone()));
    let release = Release {
        name: prompt.app_name.clone(),
        current: prompt.current_version.clone(),
        version: prompt.version.clone(),
        notes: prompt.notes.clone(),
        installable: prompt.can_install,
        ignored: ignored().is_some_and(|version| version == prompt.version),
    };
    super::found(release, ORIGIN.get(), false);
    true
}

/// The app checks first, so that it can tell what came of it (nsh's own
/// check says nothing, or says it in the system's alert); a newer version
/// is then nsh's to find again, which also keeps the user's skipped version.
pub(super) fn check(origin: Origin) {
    super::run(async move {
        match super::find().await {
            Ok(Found::Newer(_)) => {
                ORIGIN.set(origin);
                let quiet = origin == Origin::Background;
                prompt_for_update(UpdatePromptOptions::default().quiet(quiet)).await;
                // Not presented: the version was skipped, or nsh's own
                // check failed.
                if Feed::App
                    .state()
                    .with_untracked(|state| state.step == Step::Checking)
                {
                    super::unfound(Step::Idle);
                }
            }
            Ok(Found::Newest) => super::settle(Step::Newest),
            Ok(Found::Unconfigured) => super::settle(Step::Unavailable),
            Err(error) => super::check_failed(&error),
        }
    });
}

fn kept() -> Option<UpdatePrompt> {
    PROMPT.with(|kept| kept.borrow().clone())
}

/// Downloads the archive, how far it is in the state, and has it install as
/// the app quits; or, where the app cannot replace itself (a system package), opens the update's page.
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
    let work = super::run(async move {
        if let Err(error) = prompt.download(super::progress).await {
            return super::failed(format!("the download failed: {error}"));
        }
        // Unpacked beside the app now, so that quitting only renames it.
        match prompt.install_on_quit().await {
            Ok(()) => super::ready(),
            Err(error) => super::failed(format!("the install failed: {error}")),
        }
    });
    WORK.set(Some(work));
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

/// Ignores the version found, and drops what is here of it.
pub(super) fn skip(_version: &str) {
    if let Some(work) = WORK.take() {
        work.cancel();
    }
    if let Some(prompt) = kept() {
        prompt.skip();
    }
    PROMPT.with(|kept| kept.borrow_mut().take());
    if let Ok(executable) = std::env::current_exe() {
        unstage(&executable);
    }
}

/// Removes what this process unpacked to install as it quits. nsh has no
/// call that takes such an install back; without what it unpacked it fails,
/// which leaves the app as it was (`Staged::finish`).
fn unstage(executable: &Path) {
    let mine = format!("{STAGED}{}.", std::process::id());
    // Beside the app's directory, or on macOS its `.app`.
    for beside in executable.ancestors().skip(2).take(3) {
        for entry in fs::read_dir(beside).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with(&mine)
                && let Err(error) = fs::remove_dir_all(entry.path())
            {
                super::note(&format!("updater: the ignored version stays: {error}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_installs_go_off_and_the_ignored_version_stays() {
        let kept = asking(br#"{"skipped":"0.1.15","automatic":true}"#).unwrap();
        let kept: serde_json::Value = serde_json::from_slice(&kept).unwrap();
        assert_eq!(
            kept,
            serde_json::json!({ "skipped": "0.1.15", "automatic": false })
        );
        for untouched in [r#"{"automatic":false}"#, "{}", "not json"] {
            assert_eq!(asking(untouched.as_bytes()), None);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_ignored_update_that_was_unpacked_leaves_the_app_as_it_was() {
        use std::os::unix::fs::PermissionsExt as _;

        let directory = tempfile::tempdir().unwrap();
        let app = |parent: &str, says: &str| {
            let root = directory.path().join(parent).join("app");
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("player"), says).unwrap();
            fs::set_permissions(root.join("player"), fs::Permissions::from_mode(0o755)).unwrap();
            root
        };
        let installed = app("opt", "old");
        app("new", "new");
        let archive = directory.path().join("new.tar.gz");
        let packed = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(directory.path().join("new"))
            .arg("app")
            .status()
            .unwrap();
        assert!(packed.success());

        let executable = installed.join("player");
        let installation =
            nsh_updater::install::Installation::directory(&installed, &executable).unwrap();
        let staged = installation.stage(&archive).unwrap();
        unstage(&executable);
        assert!(staged.finish().is_err());
        assert_eq!(fs::read_to_string(&executable).unwrap(), "old");
        let beside = fs::read_dir(directory.path().join("opt")).unwrap();
        assert_eq!(beside.count(), 1, "nothing is left beside the app");

        // Unpacked and not ignored, it installs.
        installation.stage(&archive).unwrap().finish().unwrap();
        assert_eq!(fs::read_to_string(&executable).unwrap(), "new");
    }
}
