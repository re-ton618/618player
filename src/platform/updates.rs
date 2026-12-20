//! The app's own updates: a check asks the source in `nsh.json`'s
//! `"updater"` (the `latest.json` of the newest GitHub Release, signed with
//! the update key) for a newer version.
//!
//! Where a check comes from decides what the user sees ([`Origin`]). One the
//! app makes (at launch, then as often as Settings > About says) shows
//! nothing unless it finds a version the user did not ignore, which the
//! app's prompt offers (`app::view::update_prompt`). One the user asks for
//! shows what it found on the version's row in Settings > About, and the
//! row's cells take it on: Download, Download & restart, Ignore.
//!
//! What a check found and how far its update is lives in [`State`], the same
//! on every system. How an update arrives does not: on the desktop nsh's
//! updater downloads it, replaces the installed app and starts it again
//! (`desktop`); a phone's app cannot replace itself, so on Android the app
//! downloads the release's APK and hands it to the system's installer
//! (`android::updates`).
//!
//! Only a packaged app updates (`nsh package`, the installer's, the zip's or
//! the APK's): `cargo run` and `nsh run` carry no update configuration, so
//! nothing is checked there.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nsh_core::platform::{HttpCache, HttpRequest};
use nsh_core::prelude::*;

#[cfg(target_os = "android")]
use super::system::updates as backend;
#[cfg(not(target_os = "android"))]
mod desktop;
#[cfg(not(target_os = "android"))]
use desktop as backend;

/// What finishes an update once it is downloaded, the cell that downloads
/// and then does that, and what the user is told first (Android's
/// installer asks to be let in).
pub(crate) use backend::{DOWNLOAD_AND_RELAUNCH, INSTALL_HINT, RELAUNCH};

/// How often the schedule looks whether a check is due.
const TICK: Duration = Duration::from_secs(60);
/// How long a download's speed is measured over.
const RATE_WINDOW: Duration = Duration::from_millis(500);
/// The most a manifest or its signature may be.
const SMALL_FILE: usize = 1 << 20;
const HEADER: &str = "618player-updates-v1";

/// Who asked for a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The app, at launch or on the schedule: nothing shows unless it finds
    /// a version the user did not ignore, which the prompt offers.
    Background,
    /// The user, in Settings > About: what it finds shows on the version's
    /// row, and nothing over the app.
    User,
}

/// How far an update is.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) enum Step {
    /// Nothing checked yet, or what was found was ignored.
    #[default]
    Idle,
    Checking,
    /// The app is the newest version.
    Newest,
    /// The app does not update (a development run).
    Unavailable,
    /// A check, a download or an install failed: why.
    Failed(String),
    /// [`State::release`] is offered, not downloading.
    Found,
    Downloading {
        received: u64,
        total: Option<u64>,
        /// Bytes a second, once measured; `0` until then.
        rate: u64,
    },
    /// Downloaded and checked: [`RELAUNCH`] finishes it.
    Ready,
    /// Being installed; the app starts again once it is. (Android's
    /// installer is the system's: the app stays ready behind it.)
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "the system installs")
    )]
    Installing,
}

/// A newer version a check found.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Release {
    /// The app's name, as it was packaged.
    pub(crate) name: String,
    /// The version that runs.
    pub(crate) current: String,
    pub(crate) version: String,
    /// What changed, as Markdown.
    pub(crate) notes: Option<String>,
    /// Whether the app installs it itself; else Download opens its page.
    pub(crate) installable: bool,
}

/// How often the app checks by itself, as the user chose in Settings >
/// About: at launch and then every so many hours, or never.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Interval {
    Off,
    #[default]
    Hourly,
    SixHours,
    TwelveHours,
    Daily,
}

impl Interval {
    pub(crate) const ALL: [Self; 5] = [
        Self::Off,
        Self::Hourly,
        Self::SixHours,
        Self::TwelveHours,
        Self::Daily,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Hourly => "1 h",
            Self::SixHours => "6 h",
            Self::TwelveHours => "12 h",
            Self::Daily => "24 h",
        }
    }

    const fn hours(self) -> u64 {
        match self {
            Self::Off => 0,
            Self::Hourly => 1,
            Self::SixHours => 6,
            Self::TwelveHours => 12,
            Self::Daily => 24,
        }
    }

    /// The time between two checks; `None` when the app does not check.
    pub(crate) const fn every(self) -> Option<Duration> {
        match self.hours() {
            0 => None,
            hours => Some(Duration::from_secs(hours * 3600)),
        }
    }

    fn from_hours(hours: u64) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|interval| interval.hours() == hours)
    }
}

/// An update, as the views show it ([`Feed::state`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct State {
    pub(crate) step: Step,
    /// The version found, while there is one.
    pub(crate) release: Option<Release>,
    /// Whether the prompt shows over the app.
    pub(crate) prompt: bool,
    /// Whether the update finishes as soon as it is downloaded
    /// ([`DOWNLOAD_AND_RELAUNCH`]).
    pub(crate) then_relaunch: bool,
    /// How often the app checks (the app's feed only).
    pub(crate) interval: Interval,
    /// Where the download's speed was last measured from.
    mark: Option<(Instant, u64)>,
}

/// Whose update a view shows and its cells act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Feed {
    /// The app's own.
    App,
}

thread_local! {
    /// The store's owner: a task the updates start outlives the view that
    /// asked for it (a press in About, then another page).
    static OWNER: Cell<Option<Owner>> = const { Cell::new(None) };
    /// When the app's last check started, for the schedule.
    static LAST: Cell<Option<Instant>> = const { Cell::new(None) };
}

impl Feed {
    /// Its update; every write notifies.
    pub(crate) fn state(self) -> Signal<State> {
        match self {
            Self::App => global::<State>(),
        }
    }

    /// Checks for a newer version, as [`Origin`] says. An update on its
    /// way stands; one offered and put off is offered again by the app's
    /// next check.
    pub(crate) fn check(self, origin: Origin) {
        let step = self.state().with_untracked(|state| state.step.clone());
        match step {
            Step::Checking | Step::Installing | Step::Downloading { .. } | Step::Ready => return,
            Step::Found if origin == Origin::User => return,
            Step::Found | Step::Idle | Step::Newest | Step::Unavailable | Step::Failed(_) => {}
        }
        LAST.set(Some(Instant::now()));
        self.state().update(|state| {
            state.step = Step::Checking;
            state.then_relaunch = false;
        });
        backend::check(origin);
    }

    /// Downloads the update found (or opens its page where the app does
    /// not install it), again after a download failed.
    pub(crate) fn download(self) {
        let offered = self.state().with_untracked(|state| {
            state.release.is_some() && matches!(state.step, Step::Found | Step::Failed(_))
        });
        if !offered {
            return;
        }
        self.state().update(|state| state.mark = None);
        backend::download();
    }

    /// Downloads the update found, then finishes it at once.
    pub(crate) fn download_and_relaunch(self) {
        self.state().update(|state| state.then_relaunch = true);
        self.download();
    }

    /// Finishes the downloaded update: on the desktop the app quits and
    /// starts again in it; on Android the system's installer asks.
    pub(crate) fn relaunch(self) {
        if self
            .state()
            .with_untracked(|state| state.step != Step::Ready)
        {
            return;
        }
        backend::relaunch();
    }

    /// Ignores the version offered: checks of the app's no longer offer it.
    pub(crate) fn skip(self) {
        if let Some(release) = self.state().with_untracked(|state| state.release.clone()) {
            backend::skip(&release.version);
        }
        self.state().update(|state| {
            state.prompt = false;
            state.release = None;
            state.then_relaunch = false;
            state.step = Step::Idle;
        });
    }

    /// Closes the prompt; what it offered stays on the version's row.
    pub(crate) fn later(self) {
        self.state().update(|state| state.prompt = false);
    }

    // What the backends tell.

    /// A check, a download or an install ended at `step`.
    fn settle(self, step: Step) {
        self.state().update(|state| state.step = step);
    }

    /// A check found `release`: the prompt offers it to a check of the
    /// app's, the version's row to the user's. `ready`: it is downloaded
    /// already.
    fn found(self, release: Release, origin: Origin, ready: bool) {
        self.state().update(|state| {
            state.release = Some(release);
            state.step = if ready { Step::Ready } else { Step::Found };
            if origin == Origin::Background {
                state.prompt = true;
            }
        });
    }

    /// How far the download is; its speed measured over [`RATE_WINDOW`].
    fn progress(self, received: u64, total: Option<u64>) {
        let now = Instant::now();
        self.state().update(|state| {
            let before = match state.step {
                Step::Downloading { rate, .. } => rate,
                _ => 0,
            };
            let rate = match state.mark {
                Some((at, from)) if now.duration_since(at) >= RATE_WINDOW => {
                    let fresh =
                        received.saturating_sub(from) as f64 / now.duration_since(at).as_secs_f64();
                    state.mark = Some((now, received));
                    if before == 0 {
                        fresh as u64
                    } else {
                        (before as f64 * 0.7 + fresh * 0.3) as u64
                    }
                }
                Some(_) => before,
                None => {
                    state.mark = Some((now, received));
                    0
                }
            };
            state.step = Step::Downloading {
                received,
                total,
                rate,
            };
        });
    }

    /// The download is here and checked: it finishes now when the user
    /// asked for that.
    fn downloaded(self) {
        self.settle(Step::Ready);
        if self.state().with_untracked(|state| state.then_relaunch) {
            self.relaunch();
        }
    }

    fn failed(self, error: String) {
        note(&format!("updater: {error}"));
        self.state().update(|state| {
            state.step = Step::Failed(error);
            state.then_relaunch = false;
        });
    }
}

/// Starts the app's updates once, from the store: the prompt, a check at
/// launch unless the user turned checks off, and the schedule.
pub(crate) fn start() {
    OWNER.set(Some(Owner::current()));
    backend::install();
    let interval = saved();
    let app = Feed::App;
    app.state().update(|state| state.interval = interval);
    if interval != Interval::Off {
        app.check(Origin::Background);
    }
    run(async move {
        loop {
            timer(TICK).await;
            let every = app.state().with_untracked(|state| state.interval.every());
            let due =
                every.is_some_and(|every| LAST.get().is_none_or(|last| last.elapsed() >= every));
            if due {
                app.check(Origin::Background);
            }
        }
    });
}

/// Takes up how often the app checks as its file says, once settings
/// were imported over it.
pub(crate) fn reload() {
    let interval = saved();
    Feed::App.state().update(|state| state.interval = interval);
}

/// Keeps how often the app checks; a check that is now due starts at the
/// schedule's next look.
pub(crate) fn choose(interval: Interval) {
    Feed::App.state().update(|state| state.interval = interval);
    save(interval);
}

/// Runs `task` under the store's owner.
pub(super) fn run(task: impl Future<Output = ()> + 'static) {
    match OWNER.get() {
        Some(owner) => owner.run(move || drop(spawn(task))),
        None => drop(spawn(task)),
    }
}

/// What the app's backend tells.
pub(super) fn settle(step: Step) {
    Feed::App.settle(step);
}

pub(super) fn found(release: Release, origin: Origin, ready: bool) {
    Feed::App.found(release, origin, ready);
}

pub(super) fn progress(received: u64, total: Option<u64>) {
    Feed::App.progress(received, total);
}

pub(super) fn downloaded() {
    Feed::App.downloaded();
}

pub(super) fn failed(error: String) {
    Feed::App.failed(error);
}

fn note(said: &str) {
    #[cfg(target_os = "android")]
    log::warn!("{said}");
    #[cfg(not(target_os = "android"))]
    eprintln!("{said}");
}

// The check, as nsh's updater makes it.

/// What a check found.
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "on the desktop nsh's updater finds it again")
)]
pub(super) enum Found {
    /// A development run, or an app without `"updater"` in `nsh.json`.
    Unconfigured,
    Newest,
    Newer(Available),
}

/// A newer version, as the release's signed manifest says it.
#[cfg_attr(
    not(target_os = "android"),
    allow(dead_code, reason = "on the desktop nsh's updater finds it again")
)]
pub(super) struct Available {
    pub(super) name: String,
    pub(super) current: String,
    pub(super) version: String,
    pub(super) notes: Option<String>,
    /// The archive, the APK or a page.
    pub(super) url: String,
    pub(super) sha256: Option<String>,
    pub(super) size: Option<u64>,
}

/// Asks the release's manifest for a newer version, as nsh's updater does:
/// its configuration is the one `nsh package` put among the app's assets,
/// and the manifest is trusted once its signature matches its `publicKey`.
pub(super) async fn find() -> Result<Found, String> {
    let Some(config) = shipped().await else {
        return Ok(Found::Unconfigured);
    };
    let config = nsh_updater::Config::parse(&config).map_err(|e| e.to_string())?;
    if !config.has_source() {
        return Ok(Found::Unconfigured);
    }
    let manifest = get(config.manifest_url()).await?;
    let signature = match config.signature_url() {
        Some(url) => Some(get(url).await?),
        None => None,
    };
    let available = config
        .check(&manifest, signature.as_deref(), &nsh_updater::platform())
        .map_err(|e| e.to_string())?;
    let Some(available) = available else {
        return Ok(Found::Newest);
    };
    Ok(Found::Newer(Available {
        name: config
            .name
            .clone()
            .unwrap_or_else(|| crate::TITLE.to_owned()),
        current: config.version,
        version: available.version,
        notes: available.notes,
        url: available.url,
        sha256: available.sha256,
        size: available.size,
    }))
}

/// The update configuration among the app's assets; `None` where there is
/// none (a development run).
async fn shipped() -> Option<Vec<u8>> {
    match fetch("asset:/nsh-updater.json").await {
        Ok(response) if response.ok() => Some(response.body),
        Ok(_) | Err(_) => None,
    }
}

/// A small file (the manifest, its signature), whole and fresh.
async fn get(url: String) -> Result<Vec<u8>, String> {
    let response = fetch(HttpRequest::get(url.as_str()).cache(HttpCache::NoStore))
        .await
        .map_err(|error| format!("{url}: {error}"))?;
    if !response.ok() {
        return Err(format!("{url}: HTTP {}", response.status()));
    }
    if response.body.len() > SMALL_FILE {
        return Err(format!("{url}: over 1 MiB"));
    }
    Ok(response.body)
}

// How often the app checks, kept beside the workspace.

fn saved() -> Interval {
    match fs::read_to_string(choice_path()) {
        Ok(contents) => parse(&contents).unwrap_or_default(),
        Err(_) => Interval::default(),
    }
}

fn save(interval: Interval) {
    if let Err(error) = save_to(&choice_path(), interval) {
        note(&format!("updater: how often to check is not kept: {error}"));
    }
}

fn choice_path() -> PathBuf {
    super::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/updates-v1.txt")
}

fn parse(contents: &str) -> Option<Interval> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return None;
    }
    let hours = lines.next()?.strip_prefix("every=")?.parse().ok()?;
    Interval::from_hours(hours)
}

fn save_to(path: &Path, interval: Interval) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{HEADER}\nevery={}\n", interval.hours()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_often_to_check_round_trips_and_an_unknown_one_is_the_default() {
        let directory = std::env::temp_dir().join(format!("618-updates-{}", std::process::id()));
        let path = directory.join("nested/updates.txt");
        for interval in Interval::ALL {
            save_to(&path, interval).unwrap();
            assert_eq!(parse(&fs::read_to_string(&path).unwrap()), Some(interval));
        }
        assert_eq!(parse(&format!("{HEADER}\nevery=5\n")), None);
        assert_eq!(parse("618player-updates-v9\nevery=6\n"), None);
        assert_eq!(Interval::Off.every(), None);
        assert_eq!(Interval::Daily.every(), Some(Duration::from_secs(86_400)));
        let _ = fs::remove_dir_all(directory);
    }
}
