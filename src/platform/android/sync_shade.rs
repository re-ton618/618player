//! A sync with another device while nobody looks at the app: the foreground
//! service that keeps it going with the screen off, its notification, and
//! the word to Android about the songs that came. They are Java
//! (`android/java/com/player618/sync`, built into `android/media.jar` by
//! `android/build-media.cmd`); this is the bridge to them.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use nsh_android::jni::errors::Result;
use nsh_android::jni::objects::{GlobalRef, JClass, JObject, JValue};
use nsh_android::jni::{JNIEnv, NativeMethod};

/// `Sync`, as its class loader names it.
const CLASS: &str = "com.player618.sync.Sync";

type Listener = Box<dyn Fn() + Send + Sync>;

/// Who hears the notification's Stop: the running app's store. A new
/// activity's app takes it over from the last one's.
static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);

/// Has `listener` hear, on the main thread, that the user stops the sync.
pub(crate) fn listen(listener: impl Fn() + Send + Sync + 'static) {
    *LISTENER.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(listener));
}

/// Shows that a sync is under way and keeps it going: `share` of it is done,
/// where that is known.
pub(crate) fn show(title: &str, text: &str, share: Option<f32>) {
    let permille = share.map_or(-1, |share| (share.clamp(0.0, 1.0) * 1_000.0) as i32);
    call(|env, class, context| {
        let (title, text) = (JObject::from(env.new_string(title)?), JObject::from(env.new_string(text)?));
        env.call_static_method(
            class,
            "update",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;I)V",
            &[
                JValue::Object(&context),
                JValue::Object(&title),
                JValue::Object(&text),
                JValue::Int(permille),
            ],
        )
        .map(drop)
    });
}

/// There is no sync any more.
pub(crate) fn clear() {
    call(|env, class, context| {
        env.call_static_method(class, "clear", "(Landroid/content/Context;)V", &[JValue::Object(&context)])
            .map(drop)
    });
}

/// Shows what came of a sync, for a user who is not looking at the app.
pub(crate) fn done(title: &str, text: &str) {
    call(|env, class, context| {
        let (title, text) = (JObject::from(env.new_string(title)?), JObject::from(env.new_string(text)?));
        env.call_static_method(
            class,
            "done",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)V",
            &[JValue::Object(&context), JValue::Object(&title), JValue::Object(&text)],
        )
        .map(drop)
    });
}

/// The user looks at the app, which shows what came of the last sync.
pub(crate) fn seen() {
    call(|env, class, context| {
        env.call_static_method(class, "seen", "(Landroid/content/Context;)V", &[JValue::Object(&context)])
            .map(drop)
    });
}

/// Has Android take these new files into its index of the device's music.
pub(crate) fn index(files: &[PathBuf]) {
    let files: Vec<&str> = files.iter().filter_map(|file| file.to_str()).collect();
    if files.is_empty() {
        return;
    }
    call(|env, class, context| {
        let size = i32::try_from(files.len()).unwrap_or(i32::MAX);
        let paths = env.new_object_array(size, "java/lang/String", JObject::null())?;
        for (at, file) in (0..size).zip(&files) {
            let file = env.new_string(file)?;
            env.set_object_array_element(&paths, at, &file)?;
            env.delete_local_ref(file)?;
        }
        env.call_static_method(
            class,
            "index",
            "(Landroid/content/Context;[Ljava/lang/String;)V",
            &[JValue::Object(&context), JValue::Object(&paths)],
        )
        .map(drop)
    });
}

/// Calls into `Sync`, its `stop` and `leave` bound to [`stop`] and [`leave`]
/// the first time.
fn call(with: impl FnOnce(&mut JNIEnv<'_>, &GlobalRef, JObject<'_>) -> Result<()>) {
    static SYNC: OnceLock<GlobalRef> = OnceLock::new();
    let called = nsh_android::with_env(|env| {
        let class = match SYNC.get() {
            Some(class) => class,
            None => {
                let native = |name: &str, called: *mut c_void| NativeMethod {
                    name: name.into(),
                    sig: "()V".into(),
                    fn_ptr: called,
                };
                let natives = [native("stop", stop as *mut c_void), native("leave", leave as *mut c_void)];
                let class = super::app_class(env, CLASS, &natives)?;
                SYNC.get_or_init(|| class)
            }
        };
        with(env, class, super::context())
    });
    if let Err(error) = called {
        super::report_error(&format!("Sync in the background: {error}"));
    }
}

/// `Sync.leave`: the app was closed in the middle of a sync, and its process
/// goes right after. On the main thread.
extern "system" fn leave(_: JNIEnv<'_>, _: JClass<'_>) {
    crate::platform::sync::leave();
}

/// `Sync.stop`: the notification's Stop, on the main thread.
extern "system" fn stop(_: JNIEnv<'_>, _: JClass<'_>) {
    if let Some(listener) = LISTENER.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        listener();
    }
}
