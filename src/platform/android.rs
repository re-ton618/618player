//! Android: the app's own directory, which only the engine knows, the
//! shared Music folder, the user's leave to read it, the system's media
//! controls ([`media`]), what keeps a room ([`room_shade`]) and a sync
//! ([`sync_shade`]) going in the background, the folder dialog
//! ([`folder_dialog`]), the leave to look for other devices ([`multicast`])
//! and the app's own updates ([`updates`]).

mod folder_dialog;
pub(crate) mod media;
pub(super) mod multicast;
pub(crate) mod room_shade;
pub(crate) mod sync_shade;
pub(super) mod updates;

pub(crate) use folder_dialog::pick_folder;
pub(crate) use sync_shade::index;

use std::path::PathBuf;
use std::sync::OnceLock;

use nsh_android::jni::errors::Result as JniResult;
use nsh_android::jni::objects::{GlobalRef, JClass, JObject, JValue};
use nsh_android::jni::sys::jobject;
use nsh_android::jni::{JNIEnv, NativeMethod};

use super::AudioAccess;

/// The app's own directory (`Context.getFilesDir`), for the threads that
/// cannot ask the engine (the library's).
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
/// The app's directory Android never backs up
/// (`Context.getNoBackupFilesDir`): the library's database, whose folders
/// are this device's and which a backup taken mid-write restores broken.
static NO_BACKUP_DIR: OnceLock<PathBuf> = OnceLock::new();
/// The app's directory for what it can make again (`Context.getCacheDir`),
/// which Android empties when the device runs short: the files a room
/// sends, while this player is in it.
static CACHE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// The library's directory under either.
const LIBRARY_DIR: &str = "618player";
/// The database and its write-ahead log.
const DATABASE_FILES: [&str; 3] = [
    "library.sqlite3",
    "library.sqlite3-wal",
    "library.sqlite3-shm",
];

/// Tells the log what failed (Android drops stderr), and the report the
/// user may copy ([`crate::diagnostics`]).
pub(crate) fn report_error(said: &str) {
    log::error!("{said}");
    crate::diagnostics::note(said);
}

/// Called by the root on the engine thread, before anything is read.
pub(crate) fn init() {
    if let Some(directory) = nsh_core::element::data_dir() {
        let _ = DATA_DIR.set(directory);
    }
    match app_dir("getNoBackupFilesDir") {
        Ok(directory) => {
            move_database(DATA_DIR.get(), &directory);
            let _ = NO_BACKUP_DIR.set(directory);
        }
        Err(error) => log::warn!("No no-backup directory: {error}"),
    }
    match app_dir("getCacheDir") {
        Ok(directory) => drop(CACHE_DIR.set(directory)),
        Err(error) => log::warn!("No cache directory: {error}"),
    }
}

/// Android's allocator gives back what is freed by itself.
pub(crate) fn give_memory_back() {}

/// One of the app's own directories: the one the `Context`'s `method`
/// gives.
fn app_dir(method: &str) -> JniResult<PathBuf> {
    use nsh_android::jni::objects::JString;

    nsh_android::with_env(|env| {
        let context = context();
        let directory = env
            .call_method(&context, method, "()Ljava/io/File;", &[])?
            .l()?;
        let path = env
            .call_method(&directory, "getAbsolutePath", "()Ljava/lang/String;", &[])?
            .l()?;
        let path: String = env.get_string(&JString::from(path))?.into();
        Ok(PathBuf::from(path))
    })
}

/// The application's `Context`.
fn context<'local>() -> JObject<'local> {
    // SAFETY: nsh sets it before the app's code runs, to a global reference
    // that is never deleted (`nsh_android::context`).
    unsafe { JObject::from_raw(ndk_context::android_context().context() as jobject) }
}

/// Whether the system opened the app with `link` only as it reopened it from
/// Recents, with what it was started with once: the user followed no link
/// then. True once for each time it is reopened, as one they follow after
/// that is theirs.
pub(crate) async fn is_replayed(link: String) -> bool {
    /// `Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY`.
    const FROM_HISTORY: i32 = 0x0010_0000;
    let asked = nsh_core::element::run_on_main_thread(move || {
        nsh_android::with_env(|env| -> JniResult<bool> {
            use nsh_android::jni::objects::JString;

            let Some(activity) = nsh_android::presenting_activity(env)? else {
                return Ok(false);
            };
            let intent = env
                .call_method(activity.as_obj(), "getIntent", "()Landroid/content/Intent;", &[])?
                .l()?;
            if intent.is_null() {
                return Ok(false);
            }
            let flags = env.call_method(&intent, "getFlags", "()I", &[])?.i()?;
            let data = env
                .call_method(&intent, "getDataString", "()Ljava/lang/String;", &[])?
                .l()?;
            if flags & FROM_HISTORY == 0 || data.is_null() {
                return Ok(false);
            }
            let started_with: String = env.get_string(&JString::from(data))?.into();
            if started_with != link {
                return Ok(false);
            }
            let flags = JValue::Int(flags & !FROM_HISTORY);
            env.call_method(&intent, "setFlags", "(I)Landroid/content/Intent;", &[flags])?;
            Ok(true)
        })
    });
    match asked.await {
        Ok(Ok(replayed)) => replayed,
        Ok(Err(error)) => {
            log::warn!("What the app was opened with is not known: {error}");
            false
        }
        Err(_) => false,
    }
}

/// Leaves the screen to what was there before the app, as Home does: the
/// app stays as it is, whatever started it. Android would end it instead
/// on Back, and the music and the room with it: always before Android 12,
/// and since then where a link opened it.
pub(crate) fn leave_screen() {
    let left = nsh_core::element::run_on_main_thread(|| {
        nsh_android::with_env(|env| -> JniResult<()> {
            if let Some(activity) = nsh_android::presenting_activity(env)? {
                // Also when it is not the first of its task (`nonRoot`).
                let any = [JValue::Bool(1)];
                env.call_method(activity.as_obj(), "moveTaskToBack", "(Z)Z", &any)?;
            }
            Ok(())
        })
    });
    nsh_core::element::spawn(async move {
        if let Ok(Err(error)) = left.await {
            report_error(&format!("The app stayed on the screen: {error}"));
        }
    });
}

/// The app's class `name` (`android/media.jar`), `natives` bound to it.
/// Found by the application's class loader: a thread Rust started finds
/// only the system's classes by name.
fn app_class(env: &mut JNIEnv<'_>, name: &str, natives: &[NativeMethod]) -> JniResult<GlobalRef> {
    let context = context();
    let loader = env
        .call_method(&context, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?
        .l()?;
    let name = JObject::from(env.new_string(name)?);
    let class = JClass::from(
        env.call_method(
            &loader,
            "loadClass",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            &[JValue::Object(&name)],
        )?
        .l()?,
    );
    env.register_native_methods(&class, natives)?;
    env.new_global_ref(class)
}

/// Moves the database the app kept in its backed-up directory to `to`,
/// once: none is there yet.
fn move_database(from: Option<&PathBuf>, to: &std::path::Path) {
    let Some(from) = from.map(|from| from.join(LIBRARY_DIR)) else {
        return;
    };
    let to = to.join(LIBRARY_DIR);
    if !from.join(DATABASE_FILES[0]).is_file() || to.join(DATABASE_FILES[0]).exists() {
        return;
    }
    if let Err(error) = std::fs::create_dir_all(&to) {
        log::warn!("Library database not moved: {error}");
        return;
    }
    for file in DATABASE_FILES {
        let source = from.join(file);
        if source.exists()
            && let Err(error) = std::fs::rename(&source, to.join(file))
        {
            log::warn!("Library database not moved: {file}: {error}");
        }
    }
}

/// Where the settings and the session are kept (`618player/` under it).
pub(crate) fn config_dir() -> Option<PathBuf> {
    DATA_DIR.get().cloned()
}

/// Where the library's database is kept (`618player/` under it): where
/// Android never backs it up.
pub(crate) fn data_local_dir() -> Option<PathBuf> {
    NO_BACKUP_DIR.get().or(DATA_DIR.get()).cloned()
}

/// Where what the app can make again is kept (`618player/` under it).
pub(crate) fn cache_dir() -> Option<PathBuf> {
    CACHE_DIR.get().cloned()
}

/// Whether the library's tracks may be analysed now: only while the
/// phone charges. Decoding forty seconds of every track is minutes of a
/// core at work for a large library, which a phone on its battery should
/// not be made to spend unasked; and Android stops an app's threads soon
/// after it leaves the screen unless it plays, so the analysis could not
/// be promised to finish in the background anyway. It goes on while the
/// app is open, or plays, on the charger; the Mixes tab says so and lets
/// the user start it regardless.
///
/// `BatteryManager.isCharging` (Android 6); "no" where it cannot be
/// asked.
pub(crate) fn may_analyse() -> bool {
    let charging = nsh_android::with_env(|env| {
        let context = context();
        let service = JObject::from(env.new_string("batterymanager")?);
        let manager = env
            .call_method(
                &context,
                "getSystemService",
                "(Ljava/lang/String;)Ljava/lang/Object;",
                &[JValue::Object(&service)],
            )?
            .l()?;
        if manager.is_null() {
            return Ok(false);
        }
        env.call_method(&manager, "isCharging", "()Z", &[])?.z()
    });
    charging.unwrap_or(false)
}

/// What this phone is called, as its user's other devices are told: the name
/// they gave it, else its model.
pub(crate) fn device_name() -> String {
    use nsh_android::jni::objects::JString;

    static NAME: OnceLock<String> = OnceLock::new();
    let named = || {
        nsh_android::with_env(|env| -> JniResult<Option<String>> {
            let context = context();
            let resolver = env
                .call_method(&context, "getContentResolver", "()Landroid/content/ContentResolver;", &[])?
                .l()?;
            let key = JObject::from(env.new_string("device_name")?);
            let given = env
                .call_static_method(
                    "android/provider/Settings$Global",
                    "getString",
                    "(Landroid/content/ContentResolver;Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(&resolver), JValue::Object(&key)],
                )?
                .l()?;
            let name = if given.is_null() {
                env.get_static_field("android/os/Build", "MODEL", "Ljava/lang/String;")?.l()?
            } else {
                given
            };
            if name.is_null() {
                return Ok(None);
            }
            let name: String = env.get_string(&JString::from(name))?.into();
            Ok(Some(name).filter(|name| !name.trim().is_empty()))
        })
    };
    let name = NAME.get_or_init(|| {
        let name = named().unwrap_or_else(|error| {
            log::warn!("The phone's name is not known: {error}");
            None
        });
        name.unwrap_or_else(|| "Phone".to_owned())
    });
    name.clone()
}

/// Whether songs may be put in the shared Music folder: from Android 11 on,
/// by their paths as anywhere else.
pub(crate) fn takes_songs() -> bool {
    /// `Build.VERSION_CODES.R`, Android 11.
    const ANDROID_11: i32 = 30;
    version().is_some_and(|version| version >= ANDROID_11)
}

/// `Build.VERSION_CODES.Q`, Android 10.
const ANDROID_10: i32 = 29;

/// `Build.VERSION.SDK_INT`; none where it cannot be asked.
fn version() -> Option<i32> {
    static VERSION: OnceLock<Option<i32>> = OnceLock::new();
    *VERSION.get_or_init(|| {
        let version = nsh_android::with_env(|env| -> JniResult<i32> {
            env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?.i()
        });
        version.ok()
    })
}

/// Whether the shared music can be read by its files, once the user lets the
/// app: on every Android but 10, which keeps them to itself unless the
/// manifest asks for the storage as it was before
/// (`requestLegacyExternalStorage`).
pub(crate) fn reads_files() -> bool {
    if version() != Some(ANDROID_10) {
        return true;
    }
    let legacy = nsh_android::with_env(|env| -> JniResult<bool> {
        env.call_static_method("android/os/Environment", "isExternalStorageLegacy", "()Z", &[])?.z()
    });
    legacy.unwrap_or(true)
}

/// What lets the app read the music: [`request_audio_access`] asks for it.
const MUSIC_PERMISSIONS: [&str; 2] = [
    "android.permission.READ_MEDIA_AUDIO",
    "android.permission.READ_EXTERNAL_STORAGE",
];

/// Whether the user lets the app read the music by now, asking nobody: they
/// may have said so in Android's settings.
pub(crate) fn holds_audio_access() -> bool {
    use nsh_android::permissions::{self, Permission};

    permissions::states(&MUSIC_PERMISSIONS).is_ok_and(|states| states.contains(&Permission::Granted))
}

/// What Android's settings call the switch that lets the app read the music.
pub(crate) fn music_access_name() -> &'static str {
    match version() {
        Some(..=ANDROID_10) => "Storage",
        // Android 11, 12 and 12L.
        Some(30..=32) => "Files and media",
        _ => "Music and audio",
    }
}

/// Whether the user refused `permission` the one time they were asked:
/// Android would show its prompt once more.
async fn refused_once(permission: &'static str) -> bool {
    let refused = nsh_core::element::run_on_main_thread(move || {
        nsh_android::with_env(|env| -> JniResult<bool> {
            let Some(activity) = nsh_android::presenting_activity(env)? else {
                return Ok(false);
            };
            let name = JObject::from(env.new_string(permission)?);
            env.call_method(
                activity.as_obj(),
                "shouldShowRequestPermissionRationale",
                "(Ljava/lang/String;)Z",
                &[JValue::Object(&name)],
            )?
            .z()
        })
    });
    matches!(refused.await, Ok(Ok(true)))
}

/// The shared Music folder, the library's first.
pub(crate) fn audio_dir() -> Option<PathBuf> {
    Some(PathBuf::from("/storage/emulated/0/Music"))
}

/// Where what the user exports is written: the shared Download folder.
pub(crate) fn export_dir() -> Option<PathBuf> {
    Some(PathBuf::from("/storage/emulated/0/Download"))
}

/// Asks for the device's music: `READ_MEDIA_AUDIO` from Android 13,
/// `READ_EXTERNAL_STORAGE` before it (both declared in `nsh.json`), and
/// for the leave to show notifications (Android 13+): some systems
/// (ColorOS) hide the playback notification ([`media`]) of an app without
/// it, though media notifications are meant to be exempt. And up to Android
/// 10 for writing to the shared storage, where what is exported goes: it is
/// let or refused together with reading, in one prompt. Notifications that
/// were refused are not asked for again.
///
/// One request, which Android shows as one prompt after the other. Android
/// shows the prompts only while the app is in front.
pub(crate) async fn request_audio_access() -> AudioAccess {
    use nsh_android::permissions::{self, Permission};
    const MUSIC: usize = MUSIC_PERMISSIONS.len();
    const NOTIFICATIONS: &str = "android.permission.POST_NOTIFICATIONS";
    // The music's first.
    let mut wanted = MUSIC_PERMISSIONS.to_vec();
    if !refused_once(NOTIFICATIONS).await {
        wanted.push(NOTIFICATIONS);
    }
    if version().is_some_and(|version| version <= ANDROID_10) {
        wanted.push("android.permission.WRITE_EXTERNAL_STORAGE");
    }
    let states = permissions::states(&wanted);
    let held = states
        .as_ref()
        .is_ok_and(|states| states[..MUSIC].contains(&Permission::Granted));
    // The others granted, refused for good, or not a permission on this
    // system: nothing is left to ask.
    if held && states.is_ok_and(|states| !states[MUSIC..].contains(&Permission::Default)) {
        return AudioAccess::Held;
    }
    let answers = permissions::request(&wanted).await;
    if let Err(error) = &answers {
        log::warn!("Permission request failed: {error}");
    }
    match answers {
        _ if held => AudioAccess::Held,
        Ok(answers) if answers[..MUSIC].contains(&Permission::Granted) => AudioAccess::Granted,
        Ok(_) => AudioAccess::Refused,
        Err(_) => AudioAccess::Unasked,
    }
}
