//! The app's own updates on Android, in the app: the check finds a newer
//! version in the release's signed manifest (`nsh.json`'s `"updater"`,
//! [`super::super::updates`]), the app downloads its APK, its progress in the
//! notification and the app's state, and once it is checked
//! [`relaunch`] hands it to the system's installer. The installer asks the
//! user to confirm (the first time, to let the app install apps), replaces
//! the app and offers to open the new version.
//!
//! The APK is trusted once its size and SHA-256 match the manifest's. The
//! Java side (`android/java/com/player618/update`, in `android/media.jar`)
//! downloads, keeps and installs it. A manifest whose `android` entry has no
//! SHA-256 (a page) is opened in the browser.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use nsh_android::jni::errors::Result as JniResult;
use nsh_android::jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use nsh_android::jni::sys::jlong;
use nsh_android::jni::{JNIEnv, NativeMethod};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::platform::updates::{self as shared, Available, Found, Origin, Release, Step};

/// The system installs, and only once the user confirms.
pub(crate) const INSTALLS_ON_QUIT: bool = false;
pub(crate) const LATER: &str = "Later";
pub(crate) const INSTALL_HINT: Option<&str> = Some(
    "Android asks you to confirm the update. The first time, it asks to let the app install \
     apps: turn on \u{201c}Allow from this source\u{201d}, then go back. The app closes while \
     it installs, and what plays stops.",
);

/// `Updater`, as its class loader names it.
const CLASS: &str = "com.player618.update.Updater";
const DOWNLOAD: &str = "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;J\
                        Ljava/lang/String;)Ljava/lang/String;";
const WITH_SHA256: &str = "(Landroid/content/Context;Ljava/lang/String;)";

/// A newer version the manifest offers.
#[derive(Debug, Clone, PartialEq)]
struct Update {
    title: String,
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

/// What the download's thread tells the engine's.
enum Event {
    Progress(u64, Option<u64>),
    Done(Result<(), String>),
}

/// Where `Updater.progress` goes: the latest download's channel. Each
/// download's thread sends its end on its own sender.
static EVENTS: Mutex<Option<UnboundedSender<Event>>> = Mutex::new(None);

thread_local! {
    /// The update the last check found.
    static FOUND: std::cell::RefCell<Option<Update>> = const { std::cell::RefCell::new(None) };
}

pub(in crate::platform) fn install() {}

/// Checks for a newer version: one the user skipped is not offered to a
/// check of the app's.
pub(in crate::platform) fn check(origin: Origin) {
    shared::run(async move {
        match shared::find().await {
            Ok(Found::Newer(available)) => {
                let update = update(&available);
                clean(update.apk.as_ref().map(|apk| apk.sha256.as_str()));
                let skipped = skipped().as_deref() == Some(&available.version);
                if origin == Origin::Background && skipped {
                    shared::settle(Step::Idle);
                    return;
                }
                let ready = update
                    .apk
                    .as_ref()
                    .is_some_and(|apk| downloaded(&apk.sha256));
                let release = Release {
                    name: available.name,
                    current: available.current,
                    version: available.version,
                    notes: available.notes,
                    // A page opens; the app installs only an APK it checked.
                    installable: update.apk.is_some(),
                    ignored: skipped,
                };
                FOUND.with(|found| *found.borrow_mut() = Some(update));
                shared::found(release, origin, ready);
            }
            Ok(Found::Newest) => {
                // What an update that is now installed left.
                clean(None);
                shared::settle(Step::Newest);
            }
            Ok(Found::Unconfigured) => shared::settle(Step::Unavailable),
            Err(error) => shared::check_failed(&error),
        }
    });
}

fn update(available: &Available) -> Update {
    let apk = available
        .sha256
        .as_ref()
        .map(|sha256| sha256.to_ascii_lowercase())
        .filter(|sha256| sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|sha256| Apk {
            sha256,
            size: available.size,
        });
    Update {
        title: format!("{} {}", available.name, available.version),
        url: available.url.clone(),
        apk,
    }
}

fn kept() -> Option<Update> {
    FOUND.with(|found| found.borrow().clone())
}

/// Downloads the APK on a thread of its own, how far it is in the state;
/// or, with no APK, opens the update's page.
pub(in crate::platform) fn download() {
    let Some(update) = kept() else {
        return;
    };
    let Some(apk) = update.apk.clone() else {
        shared::run(async move {
            nsh_core::element::open_url(update.url).await;
        });
        return;
    };
    let (events, mut heard) = unbounded_channel();
    *EVENTS.lock().unwrap_or_else(PoisonError::into_inner) = Some(events.clone());
    shared::progress(0, apk.size);
    let (url, sha256, size, title) = (update.url, apk.sha256, apk.size, update.title);
    let started = std::thread::Builder::new()
        .name("618player-update".into())
        .spawn(move || {
            events
                .send(Event::Done(download_apk(&url, &sha256, size, &title)))
                .ok();
        });
    if let Err(error) = started {
        EVENTS.lock().unwrap_or_else(PoisonError::into_inner).take();
        shared::failed(format!("the download did not start: {error}"));
        return;
    }
    shared::run(async move {
        while let Some(event) = heard.recv().await {
            match event {
                Event::Progress(received, total) => shared::progress(received, total.or(size)),
                Event::Done(Ok(())) => return shared::ready(),
                Event::Done(Err(error)) => {
                    return shared::failed(format!(
                        "the download failed: {error}. Downloading again goes on from where it stopped."
                    ));
                }
            }
        }
    });
}

/// Hands the downloaded APK to the system's installer; the update stays
/// ready should the user leave it.
pub(in crate::platform) fn relaunch() {
    let Some(apk) = kept().and_then(|update| update.apk) else {
        return;
    };
    if let Err(error) = open_installer(&apk.sha256) {
        shared::failed(format!(
            "the APK cannot be installed: {error}. Download it again."
        ));
    }
}

/// Where the version the user skipped is kept.
fn skipped_file() -> Option<PathBuf> {
    Some(super::config_dir()?.join("updates").join("skipped"))
}

/// The version Skip This Version skipped: checks of the app's do not offer it.
fn skipped() -> Option<String> {
    let text = std::fs::read_to_string(skipped_file()?).ok()?;
    Some(text.trim().to_owned())
}

pub(in crate::platform) fn skip(version: &str) {
    FOUND.with(|found| found.borrow_mut().take());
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
    let class = super::app_class(
        env,
        CLASS,
        &[NativeMethod {
            name: "progress".into(),
            sig: "(JJ)V".into(),
            fn_ptr: progress as *mut c_void,
        }],
    )?;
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
            .call_static_method(
                class,
                "download",
                DOWNLOAD,
                &[
                    JValue::Object(&context),
                    JValue::Object(&url),
                    JValue::Object(&sha256),
                    JValue::Long(size),
                    JValue::Object(&title),
                ],
            )?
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
        env.call_static_method(
            class,
            "downloaded",
            format!("{WITH_SHA256}Z"),
            &[JValue::Object(&context), JValue::Object(&sha256)],
        )?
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
            .call_static_method(
                class,
                "install",
                format!("{WITH_SHA256}Ljava/lang/String;"),
                &[JValue::Object(&context), JValue::Object(&sha256)],
            )?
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
        env.call_static_method(
            class,
            "clean",
            format!("{WITH_SHA256}V"),
            &[JValue::Object(&context), JValue::Object(&keep)],
        )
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
    if let Some(events) = EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        let received = u64::try_from(received).unwrap_or(0);
        events
            .send(Event::Progress(received, u64::try_from(total).ok()))
            .ok();
    }
}
