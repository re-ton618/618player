//! The system's folder dialog. The engine's own copies what is picked into
//! the app's cache, a whole library at times; this one asks only which
//! folder it is (`android/java/com/player618/files`), and the app reads the
//! real one.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use nsh_android::jni::errors::Result as JniResult;
use nsh_android::jni::objects::{GlobalRef, JClass, JObject, JObjectArray, JString, JValue};
use nsh_android::jni::{JNIEnv, NativeMethod};
use tokio::sync::oneshot;

use crate::platform::picked_folder::{self, Volume};

/// `Folders`, as its class loader names it.
const CLASS: &str = "com.player618.files.Folders";
const NO_DIALOG: &str = "Android has no folder dialog to show.";

/// What the dialog answered: whose document, and what it is called there.
/// None when the user picked none.
type Answer = Option<(String, Option<String>)>;

/// Who waits for the dialog. Asking again lets go of who asked before.
static WAITS: Mutex<Option<oneshot::Sender<Answer>>> = Mutex::new(None);

/// Asks the user for a folder: where it really is. None when they picked
/// none; else why the one they picked cannot be read, in a sentence.
pub(crate) async fn pick_folder() -> Result<Option<PathBuf>, String> {
    let (sender, answered) = oneshot::channel();
    *WAITS.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender);
    let shown = nsh_core::element::run_on_main_thread(|| {
        nsh_android::with_env(|env| -> JniResult<bool> {
            let Some(activity) = nsh_android::presenting_activity(env)? else {
                return Ok(false);
            };
            let class = class(env)?;
            let activity = JValue::Object(activity.as_obj());
            env.call_static_method(class, "pick", "(Landroid/app/Activity;)V", &[activity])?;
            Ok(true)
        })
    });
    match shown.await {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) | Err(_) => return Err(NO_DIALOG.to_owned()),
        Ok(Err(error)) => {
            super::report_error(&format!("Folder dialog failed: {error}"));
            return Err(NO_DIALOG.to_owned());
        }
    }
    let Ok(Some((authority, document))) = answered.await else {
        return Ok(None);
    };
    let Some(document) = document else {
        return Err(NO_DIALOG.to_owned());
    };
    let volumes = volumes().unwrap_or_else(|error| {
        super::report_error(&format!("The storages are not known: {error}"));
        Vec::new()
    });
    picked_folder::readable(&authority, &document, &volumes).map(Some)
}

fn volumes() -> JniResult<Vec<Volume>> {
    nsh_android::with_env(|env| {
        let class = class(env)?;
        let context = super::context();
        let told = env
            .call_static_method(
                class,
                "volumes",
                "(Landroid/content/Context;)[Ljava/lang/String;",
                &[JValue::Object(&context)],
            )?
            .l()?;
        let told = JObjectArray::from(told);
        let mut volumes = Vec::new();
        for at in 0..env.get_array_length(&told)? {
            let line = JString::from(env.get_object_array_element(&told, at)?);
            let line: String = env.get_string(&line)?.into();
            if let Some((name, folder)) = line.split_once('\n') {
                volumes.push(Volume {
                    name: name.to_owned(),
                    folder: PathBuf::from(folder),
                });
            }
        }
        Ok(volumes)
    })
}

/// `Folders`, its `picked` bound to [`picked`] the first time.
fn class(env: &mut JNIEnv<'_>) -> JniResult<&'static GlobalRef> {
    static FOLDERS: OnceLock<GlobalRef> = OnceLock::new();
    if let Some(class) = FOLDERS.get() {
        return Ok(class);
    }
    let class = super::app_class(env, CLASS, &[NativeMethod {
        name: "picked".into(),
        sig: "(Ljava/lang/String;Ljava/lang/String;)V".into(),
        fn_ptr: picked as *mut c_void,
    }])?;
    Ok(FOLDERS.get_or_init(|| class))
}

/// `Folders.picked`, on the main thread.
extern "system" fn picked(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    authority: JString<'_>,
    document: JString<'_>,
) {
    let mut read = |text: &JString<'_>| -> Option<String> {
        let text: &JObject<'_> = text;
        if text.is_null() {
            return None;
        }
        env.get_string(text.into()).ok().map(Into::into)
    };
    let answer = read(&authority).map(|authority| (authority, read(&document)));
    let waits = WAITS.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(waits) = waits {
        let _ = waits.send(answer);
    }
}
