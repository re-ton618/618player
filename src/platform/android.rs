//! Android: the app's own directory, which only the engine knows, the
//! shared Music folder, the user's leave to read it, and the system's media
//! controls ([`media`]).

pub(crate) mod media;

use std::path::PathBuf;
use std::sync::OnceLock;

use super::AudioAccess;

/// The app's own directory (`Context.getFilesDir`), for the threads that
/// cannot ask the engine (the library's).
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
/// The app's directory Android never backs up
/// (`Context.getNoBackupFilesDir`): the library's database, whose folders
/// are this device's and which a backup taken mid-write restores broken.
static NO_BACKUP_DIR: OnceLock<PathBuf> = OnceLock::new();

/// The library's directory under either.
const LIBRARY_DIR: &str = "618player";
/// The database and its write-ahead log.
const DATABASE_FILES: [&str; 3] = [
    "library.sqlite3",
    "library.sqlite3-wal",
    "library.sqlite3-shm",
];

/// Tells the log what failed: Android drops stderr.
pub(crate) fn report_error(said: &str) {
    log::error!("{said}");
}

/// Called by the root on the engine thread, before anything is read.
pub(crate) fn init() {
    if let Some(directory) = nsh_core::element::data_dir() {
        let _ = DATA_DIR.set(directory);
    }
    match no_backup_dir() {
        Ok(directory) => {
            move_database(DATA_DIR.get(), &directory);
            let _ = NO_BACKUP_DIR.set(directory);
        }
        Err(error) => log::warn!("No no-backup directory: {error}"),
    }
}

fn no_backup_dir() -> nsh_android::jni::errors::Result<PathBuf> {
    use nsh_android::jni::objects::{JObject, JString};
    use nsh_android::jni::sys::jobject;

    nsh_android::with_env(|env| {
        // SAFETY: nsh sets it before the app's code runs, to a global
        // reference that is never deleted (`nsh_android::context`).
        let context =
            unsafe { JObject::from_raw(ndk_context::android_context().context() as jobject) };
        let directory = env
            .call_method(&context, "getNoBackupFilesDir", "()Ljava/io/File;", &[])?
            .l()?;
        let path = env
            .call_method(&directory, "getAbsolutePath", "()Ljava/lang/String;", &[])?
            .l()?;
        let path: String = env.get_string(&JString::from(path))?.into();
        Ok(PathBuf::from(path))
    })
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

/// The shared Music folder, the library's first.
pub(crate) fn audio_dir() -> Option<PathBuf> {
    Some(PathBuf::from("/storage/emulated/0/Music"))
}

/// Where what the user exports is written: the shared Download folder.
pub(crate) fn export_dir() -> Option<PathBuf> {
    Some(PathBuf::from("/storage/emulated/0/Download"))
}

/// Asks for the device's music: `READ_MEDIA_AUDIO` from Android 13,
/// `READ_EXTERNAL_STORAGE` before it (both declared in `nsh.json`).
/// Android shows the prompt only while the app is in front. Then, the
/// leave to show notifications (Android 13+), for the playback
/// notification ([`media`]).
pub(crate) async fn request_audio_access() -> AudioAccess {
    use nsh_android::permissions::{self, Permission};
    const WANTED: [&str; 2] = [
        "android.permission.READ_MEDIA_AUDIO",
        "android.permission.READ_EXTERNAL_STORAGE",
    ];
    let access = if permissions::states(&WANTED)
        .is_ok_and(|states| states.contains(&Permission::Granted))
    {
        AudioAccess::Held
    } else {
        match permissions::request(&WANTED).await {
            Ok(answers) if answers.contains(&Permission::Granted) => AudioAccess::Granted,
            Ok(_) => AudioAccess::Refused,
            Err(error) => {
                log::warn!("Music access request failed: {error}");
                return AudioAccess::Unasked;
            }
        }
    };
    request_notifications().await;
    access
}

/// Asks to show notifications, once: Android 13+ hides the playback
/// notification of an app without it on some systems (ColorOS), though
/// media notifications are meant to be exempt.
async fn request_notifications() {
    use nsh_android::permissions::{self, Permission};
    const WANTED: [&str; 1] = ["android.permission.POST_NOTIFICATIONS"];
    if permissions::states(&WANTED).is_ok_and(|states| states.first() != Some(&Permission::Default)) {
        // Granted, refused for good, or not a permission on this system.
        return;
    }
    if let Err(error) = permissions::request(&WANTED).await {
        log::warn!("Notification permission request failed: {error}");
    }
}
