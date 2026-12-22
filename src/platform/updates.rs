//! The app's own updates: a check asks the source in `nsh.json`'s
//! `"updater"` (the `latest.json` of the newest GitHub Release, signed with
//! the update key) for a newer version.
//!
//! A version found is offered in the app's prompt, with what changed
//! (`app::view::update_prompt`): Ignore, Restart later, Install now. A check
//! of the app's (at launch, then as often as Settings > About says) offers
//! it once a run and not once ignored; one the user asks for always does
//! ([`Origin`]).
//!
//! With automatic installs on ([`State::automatic`], the default) a version
//! found also downloads and installs as the app quits, whatever the prompt
//! is answered but Ignore, which drops it again. With them off nothing
//! downloads before a press, and a version left unanswered is offered again
//! at the next launch.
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

/// Whether an update can install as the app quits, the prompt's cell that
/// puts it off, and what the user is told before it installs (Android's
/// installer asks to be let in).
pub(crate) use backend::{INSTALL_HINT, INSTALLS_ON_QUIT, LATER};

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
    /// The app, at launch or on the schedule: the prompt offers a version
    /// the user did not ignore, once a run.
    Background,
    /// The user, in Settings > About: the prompt offers what it finds, and
    /// the version's row says it when there is nothing.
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
    /// Downloaded and checked; on the desktop unpacked too, and installed as
    /// the app quits ([`Then::OnQuit`]).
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
    /// Whether the app installs it itself; else its page opens.
    pub(crate) installable: bool,
    /// Whether the user ignored it before: only their own check finds it
    /// then, and it does not install by itself.
    pub(crate) ignored: bool,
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

/// What follows a download.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Then {
    /// Nothing: the user is asked.
    #[default]
    Wait,
    /// The update installs at once (Install now).
    Relaunch,
    /// The update installs as the app quits (Restart later, or by itself),
    /// where it can ([`INSTALLS_ON_QUIT`]).
    OnQuit,
}

/// An update, as the views show it ([`Feed::state`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct State {
    pub(crate) step: Step,
    /// The version found, while there is one.
    pub(crate) release: Option<Release>,
    /// Whether the prompt shows over the app.
    pub(crate) prompt: bool,
    /// What follows the download.
    pub(crate) then: Then,
    /// How often the app checks (the app's feed only).
    pub(crate) interval: Interval,
    /// Whether a version found downloads, and installs as the app quits,
    /// unless the user ignores it.
    pub(crate) automatic: bool,
    /// Where the download's speed was last measured from.
    mark: Option<(Instant, u64)>,
}

impl State {
    /// A check found `release`: the prompt offers it, but to a check of the
    /// app's only once a run. `ready`: it is downloaded already.
    fn found(&mut self, release: Release, origin: Origin, ready: bool) {
        let told = self
            .release
            .as_ref()
            .is_some_and(|known| known.version == release.version);
        self.release = Some(release);
        self.step = if ready { Step::Ready } else { Step::Found };
        if origin == Origin::User || !told {
            self.prompt = true;
        }
    }

    /// Whether the version found installs without a press.
    fn installs_itself(&self) -> bool {
        INSTALLS_ON_QUIT
            && self.automatic
            && self.step == Step::Found
            && self
                .release
                .as_ref()
                .is_some_and(|release| release.installable && !release.ignored)
    }

    /// A check ended at `step` without a version to offer: one an earlier
    /// check found is still offered.
    fn unfound(&mut self, step: Step) {
        self.step = if self.release.is_some() {
            Step::Found
        } else {
            step
        };
    }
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
    /// way stands, and so does the prompt while it is open: the schedule
    /// checks once it is closed.
    pub(crate) fn check(self, origin: Origin) {
        let (step, asking) = self
            .state()
            .with_untracked(|state| (state.step.clone(), state.prompt));
        if asking && origin == Origin::Background {
            return;
        }
        match step {
            Step::Checking | Step::Installing | Step::Downloading { .. } | Step::Ready => return,
            Step::Found if origin == Origin::User => return,
            Step::Found | Step::Idle | Step::Newest | Step::Unavailable | Step::Failed(_) => {}
        }
        LAST.set(Some(Instant::now()));
        self.state().update(|state| {
            state.step = Step::Checking;
            state.then = Then::Wait;
        });
        backend::check(origin);
    }

    /// Opens the prompt for the version found.
    pub(crate) fn show(self) {
        self.state()
            .update(|state| state.prompt = state.release.is_some());
    }

    /// Downloads the update found (or opens its page where the app does
    /// not install it), again after a download failed; [`State::then`]
    /// follows.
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

    /// Installs the update as soon as it is downloaded, now if it is: on
    /// the desktop the app quits and starts again in it; on Android the
    /// system's installer asks.
    pub(crate) fn install_now(self) {
        self.state().update(|state| state.then = Then::Relaunch);
        if self
            .state()
            .with_untracked(|state| state.step == Step::Ready)
        {
            backend::relaunch();
        } else {
            self.download();
        }
    }

    /// Ignores the version offered: checks of the app's no longer offer it,
    /// and what is downloaded of it does not install.
    pub(crate) fn skip(self) {
        if let Some(release) = self.state().with_untracked(|state| state.release.clone()) {
            backend::skip(&release.version);
        }
        self.state().update(|state| {
            state.prompt = false;
            state.release = None;
            state.then = Then::Wait;
            state.step = Step::Idle;
        });
    }

    /// Closes the prompt, answering nothing: the version's row opens it
    /// again.
    pub(crate) fn dismiss(self) {
        self.state().update(|state| state.prompt = false);
    }

    /// Closes the prompt and has the update install as the app quits,
    /// downloading it first; where the app does not install it itself, only
    /// closes the prompt.
    pub(crate) fn later(self) {
        self.dismiss();
        let installable = self
            .state()
            .with_untracked(|state| state.release.as_ref().is_some_and(|r| r.installable));
        if INSTALLS_ON_QUIT && installable {
            self.state().update(|state| state.then = Then::OnQuit);
            self.download();
        }
    }

    // What the backends tell.

    /// A check, a download or an install ended at `step`.
    fn settle(self, step: Step) {
        self.state().update(|state| {
            if step == Step::Newest {
                state.release = None;
            }
            state.step = step;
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

    /// The update is ready: it installs now if the user asked for that.
    fn ready(self) {
        self.settle(Step::Ready);
        if self
            .state()
            .with_untracked(|state| state.then == Then::Relaunch)
        {
            backend::relaunch();
        }
    }

    fn failed(self, error: String) {
        note(&format!("updater: {error}"));
        self.settle(Step::Failed(error));
    }
}

/// Starts the app's updates once, from the store: the prompt, a check at
/// launch unless the user turned checks off, and the schedule.
pub(crate) fn start() {
    OWNER.set(Some(Owner::current()));
    backend::install();
    reload();
    let app = Feed::App;
    if app
        .state()
        .with_untracked(|state| state.interval != Interval::Off)
    {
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

/// Takes up the user's choices as their file says them, at launch and once
/// settings were imported over it.
pub(crate) fn reload() {
    let choices = saved();
    Feed::App.state().update(|state| {
        state.interval = choices.interval;
        state.automatic = choices.automatic;
    });
}

/// Keeps how often the app checks; a check that is now due starts at the
/// schedule's next look.
pub(crate) fn choose(interval: Interval) {
    Feed::App.state().update(|state| state.interval = interval);
    save();
}

/// Keeps whether updates install by themselves, from the next one found.
pub(crate) fn choose_automatic(automatic: bool) {
    Feed::App
        .state()
        .update(|state| state.automatic = automatic);
    save();
}

/// Runs `task` under the store's owner.
pub(super) fn run(task: impl Future<Output = ()> + 'static) -> Spawned<()> {
    match OWNER.get() {
        Some(owner) => owner.run(move || spawn(task)),
        None => spawn(task),
    }
}

/// What the app's backend tells.
pub(super) fn settle(step: Step) {
    Feed::App.settle(step);
}

pub(super) fn found(release: Release, origin: Origin, ready: bool) {
    let app = Feed::App;
    app.state()
        .update(|state| state.found(release, origin, ready));
    if app.state().with_untracked(State::installs_itself) {
        app.state().update(|state| state.then = Then::OnQuit);
        app.download();
    }
}

pub(super) fn unfound(step: Step) {
    Feed::App.state().update(|state| state.unfound(step));
}

pub(super) fn check_failed(error: &str) {
    let error = format!("the check failed: {error}");
    note(&format!("updater: {error}"));
    unfound(Step::Failed(error));
}

pub(super) fn progress(received: u64, total: Option<u64>) {
    Feed::App.progress(received, total);
}

pub(super) fn ready() {
    Feed::App.ready();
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

// What the user chose, kept beside the workspace.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Choices {
    interval: Interval,
    automatic: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            interval: Interval::default(),
            automatic: true,
        }
    }
}

fn saved() -> Choices {
    match fs::read_to_string(choice_path()) {
        Ok(contents) => parse(&contents).unwrap_or_default(),
        Err(_) => Choices::default(),
    }
}

fn save() {
    let choices = Feed::App.state().with_untracked(|state| Choices {
        interval: state.interval,
        automatic: state.automatic,
    });
    if let Err(error) = save_to(&choice_path(), choices) {
        note(&format!("updater: the choices are not kept: {error}"));
    }
}

fn choice_path() -> PathBuf {
    super::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/updates-v1.txt")
}

/// Files written until 0.1.16 have no `automatic` line: it is on.
fn parse(contents: &str) -> Option<Choices> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return None;
    }
    let hours = lines.next()?.strip_prefix("every=")?.parse().ok()?;
    Some(Choices {
        interval: Interval::from_hours(hours)?,
        automatic: lines.next() != Some("automatic=off"),
    })
}

fn save_to(path: &Path, choices: Choices) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let hours = choices.interval.hours();
    let automatic = if choices.automatic { "on" } else { "off" };
    fs::write(
        path,
        format!("{HEADER}\nevery={hours}\nautomatic={automatic}\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(version: &str) -> Release {
        Release {
            version: version.to_owned(),
            installable: true,
            ..Release::default()
        }
    }

    #[test]
    fn the_prompt_offers_a_version_once_a_run_and_a_different_one_again() {
        let mut state = State::default();
        state.found(release("1.1.0"), Origin::Background, false);
        assert!(state.prompt, "the app's check at launch");
        state.prompt = false;
        state.found(release("1.1.0"), Origin::Background, false);
        assert!(!state.prompt, "closed, and the same version again");
        assert_eq!(state.step, Step::Found, "About still opens it");
        state.found(release("1.2.0"), Origin::Background, false);
        assert!(state.prompt, "a newer one");
    }

    #[test]
    fn the_users_check_always_opens_the_prompt() {
        let mut state = State::default();
        for _ in 0..2 {
            state.found(release("1.1.0"), Origin::User, false);
            assert!(state.prompt);
            state.prompt = false;
        }
        state.found(release("1.1.0"), Origin::Background, false);
        assert!(!state.prompt, "the user was told of it");
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn a_version_installs_itself_unless_turned_off_ignored_or_not_the_apps_to_install() {
        let found = |automatic, change: fn(&mut Release)| {
            let mut state = State {
                automatic,
                ..State::default()
            };
            let mut release = release("1.1.0");
            change(&mut release);
            state.found(release, Origin::User, false);
            state.installs_itself()
        };
        assert!(found(true, |_| {}));
        assert!(!found(false, |_| {}));
        assert!(!found(true, |release| release.ignored = true));
        assert!(!found(true, |release| release.installable = false));
    }

    #[test]
    fn a_check_that_fails_keeps_what_an_earlier_one_found() {
        let failed = || Step::Failed("offline".to_owned());
        let mut state = State::default();
        state.unfound(failed());
        assert_eq!(state.step, failed());
        state.found(release("1.1.0"), Origin::Background, false);
        state.unfound(failed());
        assert_eq!(state.step, Step::Found);
    }

    #[test]
    fn the_choices_round_trip_and_an_older_file_installs_automatically() {
        let directory = std::env::temp_dir().join(format!("618-updates-{}", std::process::id()));
        let path = directory.join("nested/updates.txt");
        for interval in Interval::ALL {
            for automatic in [true, false] {
                let choices = Choices {
                    interval,
                    automatic,
                };
                save_to(&path, choices).unwrap();
                assert_eq!(parse(&fs::read_to_string(&path).unwrap()), Some(choices));
            }
        }
        assert_eq!(
            parse(&format!("{HEADER}\nevery=6\n")),
            Some(Choices {
                interval: Interval::SixHours,
                automatic: true,
            })
        );
        assert_eq!(parse(&format!("{HEADER}\nevery=5\n")), None);
        assert_eq!(parse("618player-updates-v9\nevery=6\n"), None);
        assert_eq!(Interval::Off.every(), None);
        assert_eq!(Interval::Daily.every(), Some(Duration::from_secs(86_400)));
        let _ = fs::remove_dir_all(directory);
    }
}
