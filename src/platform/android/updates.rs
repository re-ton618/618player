//! The app's own updates on Android, in the app: the check finds a newer
//! version in the release's signed manifest (`nsh.json`'s `"updater"`), the
//! alert offers to download its APK, which arrives with its progress in the
//! notification and Settings > About, and once it is checked the app asks to
//! install it. The system's installer then asks the user to confirm (the
//! first time, to let the app install apps), replaces the app and offers to
//! open the new version.
//!
//! The manifest is nsh's ([`nsh_updater`]): it is trusted once its signature
//! matches the app's `publicKey`, and the APK once its size and SHA-256 match
//! the manifest's. The Java side (`android/java/com/player618/update`, in
//! `android/media.jar`) downloads, keeps and installs it. A manifest whose
//! `android` entry has no SHA-256 (a page) is opened in the browser.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use nsh_android::jni::errors::Result as JniResult;
use nsh_android::jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use nsh_android::jni::sys::jlong;
use nsh_android::jni::{JNIEnv, NativeMethod};
use nsh_base::alert_dialog;
use nsh_core::platform::{HttpCache, HttpRequest, Lifecycle};
use nsh_core::prelude::*;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// `Updater`, as its class loader names it.
const CLASS: &str = "com.player618.update.Updater";
const DOWNLOAD: &str = "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;J\
                        Ljava/lang/String;)Ljava/lang/String;";
const WITH_SHA256: &str = "(Landroid/content/Context;Ljava/lang/String;)";
/// The most of the notes the alert shows: an alert does not scroll everywhere.
const ALERT_NOTES: usize = 600;
/// The most a manifest or its signature may be.
const SMALL_FILE: usize = 1 << 20;
/// How often a finished download looks whether the app is in front, to say so.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// A newer version the manifest offers.
#[derive(Debug, Clone, PartialEq)]
struct Update {
    /// The app's name, as it was packaged.
    name: String,
    /// The version that runs.
    current: String,
    version: String,
    /// What changed.
    notes: Option<String>,
    /// The APK, or with no [`Apk`] a page to open.
    url: String,
    apk: Option<Apk>,
}

/// What the manifest says of the APK, under its signature.
#[derive(Debug, Clone, PartialEq)]
struct Apk {
    /// Lower-case hex.
    sha256: String,
    size: Option<u64>,
}

/// What a check found.
enum Found {
    /// A development run, or an app without `"updater"` in `nsh.json`.
    Unconfigured,
    /// The app is up to date: its name and version.
    Newest { name: String, current: String },
    Newer(Update),
}

/// How far the update this run found is.
#[derive(Debug, Clone, Default, PartialEq)]
enum Status {
    #[default]
    Idle,
    /// Arriving: the bytes so far, and all of them when known.
    Downloading {
        version: String,
        received: u64,
        total: Option<u64>,
    },
    /// Downloaded and checked, for the installer.
    Ready { version: String },
}

/// What the download's thread tells the engine's.
enum Event {
    Progress(u64, Option<u64>),
    Done(Result<(), String>),
}

/// Where `Updater.progress` goes: the latest download's channel. Each
/// download's thread sends its end on its own sender.
static EVENTS: Mutex<Option<UnboundedSender<Event>>> = Mutex::new(None);

/// Checks for a newer version and offers it. `quiet` is a check the user did
/// not ask for (at launch): it shows nothing when the app is up to date, the
/// check fails or the user skipped that version. Otherwise every outcome
/// shows.
pub(crate) fn check(quiet: bool) {
    spawn(async move {
        if let Status::Downloading {
            version,
            received,
            total,
        } = global::<Status>().get_untracked()
        {
            if !quiet {
                let so_far = percent(received, total)
                    .map_or_else(String::new, |percent| format!("{percent}% so far. "));
                say(
                    format!("Downloading version {version}"),
                    format!("{so_far}The app asks to install it once it has arrived."),
                )
                .await;
            }
            return;
        }
        match find().await {
            Ok(Found::Newer(update)) => {
                clean(update.apk.as_ref().map(|apk| apk.sha256.as_str()));
                if quiet && skipped().as_deref() == Some(update.version.as_str()) {
                    return;
                }
                offer(update).await;
            }
            Ok(Found::Newest { name, current }) => {
                // What an update that is now installed left.
                clean(None);
                if !quiet {
                    say(
                        "You're up to date!".into(),
                        format!("{name} {current} is currently the newest version available."),
                    )
                    .await;
                }
            }
            Ok(Found::Unconfigured) => {
                log::info!("updater: the app does not update here: nothing checked");
            }
            Err(error) => {
                log::warn!("updater: check: {error}");
                if !quiet {
                    say(
                        "Update Error!".into(),
                        format!(
                            "An error occurred in retrieving update information. Please try \
                             again later.\n\n{error}"
                        ),
                    )
                    .await;
                }
            }
        }
    });
}

/// How far the update this run found is, for Settings > About; `None`
/// until one downloads.
pub(crate) fn status() -> Option<SharedString> {
    global::<Status>()
        .with(|status| match status {
            Status::Idle => None,
            Status::Downloading {
                version,
                received,
                total,
            } => Some(match percent(*received, *total) {
                Some(percent) => format!("downloading {version}: {percent}%"),
                None => format!("downloading {version}\u{2026}"),
            }),
            Status::Ready { version } => Some(format!("{version} is ready to install")),
        })
        .map(SharedString::from)
}

/// Whole percent of `total`, when it is known.
fn percent(received: u64, total: Option<u64>) -> Option<u64> {
    total
        .filter(|&total| total > 0)
        .map(|total| received.min(total) * 100 / total)
}

/// Asks the release's manifest for a newer version, as nsh's updater does:
/// its configuration is the one `nsh package` put among the app's assets.
async fn find() -> Result<Found, String> {
    let Some(config) = shipped().await else {
        return Ok(Found::Unconfigured);
    };
    let config = nsh_updater::Config::parse(&config).map_err(|e| e.to_string())?;
    if !config.has_source() {
        return Ok(Found::Unconfigured);
    }
    let name = config
        .name
        .clone()
        .unwrap_or_else(|| crate::TITLE.to_owned());
    let manifest = get(config.manifest_url()).await?;
    let signature = match config.signature_url() {
        Some(url) => Some(get(url).await?),
        None => None,
    };
    let available = config
        .check(&manifest, signature.as_deref(), &nsh_updater::platform())
        .map_err(|e| e.to_string())?;
    let Some(available) = available else {
        return Ok(Found::Newest {
            name,
            current: config.version,
        });
    };
    let apk = available
        .sha256
        .map(|sha256| sha256.to_ascii_lowercase())
        .filter(|sha256| sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|sha256| Apk {
            sha256,
            size: available.size,
        });
    Ok(Found::Newer(Update {
        name,
        current: config.version,
        version: available.version,
        notes: available.notes,
        url: available.url,
        apk,
    }))
}

/// The update configuration among the app's assets; `None` where there is
/// none (a development run).
async fn shipped() -> Option<Vec<u8>> {
    match fetch("asset:/nsh-updater.json").await {
        Ok(response) if response.ok() => Some(response.body),
        Ok(response) => {
            log::info!("updater: no update configuration (HTTP {})", response.status());
            None
        }
        Err(error) => {
            log::info!("updater: no update configuration: {error}");
            None
        }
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

/// The alert that offers `update`: Download (Install once it is here, or
/// Update to open its page), Skip This Version or Remind Me Later.
async fn offer(update: Update) {
    let ready = update
        .apk
        .as_ref()
        .is_some_and(|apk| downloaded(&apk.sha256));
    let mut message = format!(
        "{} {} is now available\u{2014}you have {}.",
        update.name, update.version, update.current
    );
    if ready {
        message.push_str(" It is downloaded and ready to install.");
    }
    if let Some(notes) = update
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|notes| !notes.is_empty())
    {
        message.push_str("\n\n");
        let mut chars = notes.chars();
        message.extend(chars.by_ref().take(ALERT_NOTES));
        if chars.next().is_some() {
            message.push('\u{2026}');
        }
    }
    let go = match (&update.apk, ready) {
        (None, _) => "Update",
        (Some(_), false) => "Download",
        (Some(_), true) => "Install",
    };
    let answer = alert_dialog()
        .title(format!("A new version of {} is available!", update.name))
        .description(message)
        .action("go", go)
        .action("skip", "Skip This Version")
        .cancel("later", "Remind Me Later")
        .show()
        .await;
    match answer.ok().and_then(|answer| answer.action).as_deref() {
        Some("go") => match update.apk.clone() {
            None => {
                nsh_core::element::open_url(update.url).await;
            }
            Some(apk) if ready => install(&update, &apk).await,
            Some(apk) => download(update, apk),
        },
        Some("skip") => skip(&update.version),
        _ => {}
    }
}

/// Downloads the APK on a thread of its own, how far it is in [`Status`];
/// then asks to install it.
fn download(update: Update, apk: Apk) {
    let status = global::<Status>();
    let (events, mut heard) = unbounded_channel();
    *EVENTS.lock().unwrap_or_else(PoisonError::into_inner) = Some(events.clone());
    status.set(Status::Downloading {
        version: update.version.clone(),
        received: 0,
        total: apk.size,
    });
    let title = format!("{} {}", update.name, update.version);
    let (url, sha256, size) = (update.url.clone(), apk.sha256.clone(), apk.size);
    let started = std::thread::Builder::new()
        .name("618player-update".into())
        .spawn(move || {
            events.send(Event::Done(download_apk(&url, &sha256, size, &title))).ok();
        });
    if let Err(error) = started {
        EVENTS.lock().unwrap_or_else(PoisonError::into_inner).take();
        status.set(Status::Idle);
        spawn(say(
            "Update Error!".into(),
            format!("The download did not start: {error}"),
        ));
        return;
    }
    spawn(async move {
        while let Some(event) = heard.recv().await {
            match event {
                Event::Progress(received, total) => status.set(Status::Downloading {
                    version: update.version.clone(),
                    received,
                    total: total.or(apk.size),
                }),
                Event::Done(Ok(())) => {
                    status.set(Status::Ready {
                        version: update.version.clone(),
                    });
                    ask_to_install(update, apk).await;
                    return;
                }
                Event::Done(Err(error)) => {
                    log::warn!("updater: download: {error}");
                    status.set(Status::Idle);
                    in_front().await;
                    say(
                        "Update Error!".into(),
                        format!(
                            "{} {} was not downloaded: {error}\n\nTry again in Settings > \
                             About: it goes on from where it stopped.",
                            update.name, update.version
                        ),
                    )
                    .await;
                    return;
                }
            }
        }
    });
}

/// Once the app is in front, the alert that asks to install the downloaded
/// update.
async fn ask_to_install(update: Update, apk: Apk) {
    in_front().await;
    let answer = alert_dialog()
        .title(format!("{} {} is ready to install", update.name, update.version))
        .description(format!(
            "Android asks you to confirm the update. The first time, it asks to let {} \
             install apps: turn on \u{201c}Allow from this source\u{201d}, then go back.\n\n\
             The app closes while it installs, and what plays stops; the installer then \
             offers to open the new version.",
            update.name
        ))
        .action("install", "Install")
        .cancel("later", "Later")
        .show()
        .await;
    if answer.is_ok_and(|answer| answer.action.as_deref() == Some("install")) {
        install(&update, &apk).await;
    }
}

/// Hands the downloaded APK to the system's installer.
async fn install(update: &Update, apk: &Apk) {
    if let Err(error) = open_installer(&apk.sha256) {
        log::warn!("updater: install: {error}");
        global::<Status>().set(Status::Idle);
        say(
            "Update Error!".into(),
            format!(
                "{} {} cannot be installed: {error}\n\nDownload it again in Settings > About.",
                update.name, update.version
            ),
        )
        .await;
    }
}

/// Waits until the app is in front: an alert shows only there.
async fn in_front() {
    while lifecycle() != Lifecycle::Active {
        timer(LOOK_AGAIN).await;
    }
}

/// An alert with an OK button.
async fn say(title: String, message: String) {
    let _ = alert_dialog()
        .title(title)
        .description(message)
        .action("ok", "OK")
        .close_on_escape(true)
        .show()
        .await;
}

/// Where the version the user skipped is kept.
fn skipped_file() -> Option<PathBuf> {
    Some(super::config_dir()?.join("updates").join("skipped"))
}

/// The version Skip This Version skipped: quiet checks do not offer it.
fn skipped() -> Option<String> {
    let text = std::fs::read_to_string(skipped_file()?).ok()?;
    Some(text.trim().to_owned())
}

fn skip(version: &str) {
    let Some(file) = skipped_file() else {
        return;
    };
    let written = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&file, version));
    if let Err(error) = written {
        log::warn!("updater: the skipped version is not kept: {error}");
    }
}

/// `Updater`, its `progress` bound to [`progress`] the first time.
fn class(env: &mut JNIEnv<'_>) -> JniResult<&'static GlobalRef> {
    static UPDATER: OnceLock<GlobalRef> = OnceLock::new();
    if let Some(class) = UPDATER.get() {
        return Ok(class);
    }
    let class = super::app_class(env, CLASS, &[NativeMethod {
        name: "progress".into(),
        sig: "(JJ)V".into(),
        fn_ptr: progress as *mut c_void,
    }])?;
    Ok(UPDATER.get_or_init(|| class))
}

/// `Updater.download`, blocking until the APK is here and checked; why not.
fn download_apk(url: &str, sha256: &str, size: Option<u64>, title: &str) -> Result<(), String> {
    let refused = nsh_android::with_env(|env| {
        let class = class(env)?;
        let context = super::context();
        let url = JObject::from(env.new_string(url)?);
        let sha256 = JObject::from(env.new_string(sha256)?);
        let title = JObject::from(env.new_string(title)?);
        let size = size.and_then(|size| i64::try_from(size).ok()).unwrap_or(-1);
        let refused = env
            .call_static_method(class, "download", DOWNLOAD, &[
                JValue::Object(&context),
                JValue::Object(&url),
                JValue::Object(&sha256),
                JValue::Long(size),
                JValue::Object(&title),
            ])?
            .l()?;
        text(env, refused)
    })
    .map_err(|error| error.to_string())?;
    refused.map_or(Ok(()), Err)
}

/// `Updater.downloaded`: whether the APK with this SHA-256 is here, checked.
fn downloaded(sha256: &str) -> bool {
    nsh_android::with_env(|env| {
        let class = class(env)?;
        let context = super::context();
        let sha256 = JObject::from(env.new_string(sha256)?);
        env.call_static_method(class, "downloaded", format!("{WITH_SHA256}Z"), &[
            JValue::Object(&context),
            JValue::Object(&sha256),
        ])?
        .z()
    })
    .unwrap_or_else(|error| {
        log::warn!("updater: {error}");
        false
    })
}

/// `Updater.install`: the system's installer shows the APK with this
/// SHA-256, or why not.
fn open_installer(sha256: &str) -> Result<(), String> {
    let refused = nsh_android::with_env(|env| {
        let class = class(env)?;
        let context = super::context();
        let sha256 = JObject::from(env.new_string(sha256)?);
        let refused = env
            .call_static_method(class, "install", format!("{WITH_SHA256}Ljava/lang/String;"), &[
                JValue::Object(&context),
                JValue::Object(&sha256),
            ])?
            .l()?;
        text(env, refused)
    })
    .map_err(|error| error.to_string())?;
    refused.map_or(Ok(()), Err)
}

/// `Updater.clean`: removes every download but `keep`'s (`None`: all).
fn clean(keep: Option<&str>) {
    let cleaned = nsh_android::with_env(|env| {
        let class = class(env)?;
        let context = super::context();
        let keep = match keep {
            Some(keep) => JObject::from(env.new_string(keep)?),
            None => JObject::null(),
        };
        env.call_static_method(class, "clean", format!("{WITH_SHA256}V"), &[
            JValue::Object(&context),
            JValue::Object(&keep),
        ])
        .map(drop)
    });
    if let Err(error) = cleaned {
        log::warn!("updater: {error}");
    }
}

/// A Java string, or `None` for `null`.
fn text(env: &mut JNIEnv<'_>, object: JObject<'_>) -> JniResult<Option<String>> {
    if object.is_null() {
        return Ok(None);
    }
    Ok(Some(env.get_string(&JString::from(object))?.into()))
}

/// `Updater.progress`: how far the download is, from its thread.
extern "system" fn progress(_: JNIEnv<'_>, _: JClass<'_>, received: jlong, total: jlong) {
    if let Some(events) = EVENTS.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        let received = u64::try_from(received).unwrap_or(0);
        events.send(Event::Progress(received, u64::try_from(total).ok())).ok();
    }
}
