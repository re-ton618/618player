//! A room while nobody looks at the app: the foreground service that keeps
//! it going, and its notification. They are Java
//! (`android/java/com/player618/room`, built into `android/media.jar` by
//! `android/build-media.cmd`); this is the bridge to them.

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock, PoisonError};

use nsh_android::jni::errors::Result;
use nsh_android::jni::objects::{GlobalRef, JClass, JObject, JValue};
use nsh_android::jni::sys::{jboolean, jint, jlong};
use nsh_android::jni::{JNIEnv, NativeMethod};

/// `Room`, as its class loader names it.
const CLASS: &str = "com.player618.room.Room";

/// What the system says of the room (`Room`'s codes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Said {
    /// The notification's button was pressed.
    Leave,
    /// The app's activity went for good: the room goes with it.
    Gone,
    /// What was asked of the room `session` as `who` was answered.
    Answered { session: u64, who: u64, yes: bool },
}

type Listener = Box<dyn Fn(Said) + Send + Sync>;

/// Who hears it: the running app's store. A new activity's app takes it over
/// from the last one's.
static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);

/// Has `listener` hear what is said of the room, on the main thread.
pub(crate) fn listen(listener: impl Fn(Said) + Send + Sync + 'static) {
    *LISTENER.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(listener));
}

/// Shows that this player is in a room and keeps it there; `leave` is what
/// the button that leaves it says. The phone stays awake for one that is
/// `busy`: somebody else is in it, or something plays.
pub(crate) fn show(title: &str, text: &str, leave: &str, busy: bool) {
    call(|env, class, context| {
        let title = JObject::from(env.new_string(title)?);
        let text = JObject::from(env.new_string(text)?);
        let leave = JObject::from(env.new_string(leave)?);
        env.call_static_method(
            class,
            "update",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Z)V",
            &[
                JValue::Object(&context),
                JValue::Object(&title),
                JValue::Object(&text),
                JValue::Object(&leave),
                JValue::Bool(busy.into()),
            ],
        )
        .map(drop)
    });
}

/// Asks the user, who does not look at the app, `title` in a notification
/// that pops up, with buttons that say `yes` and `no`. What was asked before
/// is taken back; the same of `(session, who)` again is not heard twice.
pub(crate) fn ask((session, who): (u64, u64), title: &str, text: &str, yes: &str, no: &str) {
    call(|env, class, context| {
        let [title, text, yes, no] = [
            JObject::from(env.new_string(title)?),
            JObject::from(env.new_string(text)?),
            JObject::from(env.new_string(yes)?),
            JObject::from(env.new_string(no)?),
        ];
        env.call_static_method(
            class,
            "ask",
            "(Landroid/content/Context;JJLjava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(&context),
                JValue::Long(session.cast_signed()),
                JValue::Long(who.cast_signed()),
                JValue::Object(&title),
                JValue::Object(&text),
                JValue::Object(&yes),
                JValue::Object(&no),
            ],
        )
        .map(drop)
    });
}

/// It is answered, or not asked any more.
pub(crate) fn unask() {
    call(|env, class, _| env.call_static_method(class, "unask", "()V", &[]).map(drop));
}

/// Says that the room was closed by itself, to a user who does not look at
/// the app.
pub(crate) fn over(title: &str, text: &str) {
    call(|env, class, context| {
        let title = JObject::from(env.new_string(title)?);
        let text = JObject::from(env.new_string(text)?);
        env.call_static_method(
            class,
            "over",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)V",
            &[JValue::Object(&context), JValue::Object(&title), JValue::Object(&text)],
        )
        .map(drop)
    });
}

/// It is in no room any more.
pub(crate) fn clear() {
    call(|env, class, context| {
        env.call_static_method(class, "clear", "(Landroid/content/Context;)V", &[JValue::Object(&context)])
            .map(drop)
    });
}

/// Calls into `Room`, its `command` and `answer` bound to
/// [`command`] and [`answer`] the first time.
fn call(with: impl FnOnce(&mut JNIEnv<'_>, &GlobalRef, JObject<'_>) -> Result<()>) {
    static ROOM: OnceLock<GlobalRef> = OnceLock::new();
    let called = nsh_android::with_env(|env| {
        let class = match ROOM.get() {
            Some(class) => class,
            None => {
                let natives = [
                    NativeMethod {
                        name: "command".into(),
                        sig: "(I)V".into(),
                        fn_ptr: command as *mut c_void,
                    },
                    NativeMethod {
                        name: "answer".into(),
                        sig: "(JJZ)V".into(),
                        fn_ptr: answer as *mut c_void,
                    },
                ];
                let class = super::app_class(env, CLASS, &natives)?;
                ROOM.get_or_init(|| class)
            }
        };
        with(env, class, super::context())
    });
    if let Err(error) = called {
        super::report_error(&format!("A room in the background: {error}"));
    }
}

/// `Room.command`, on the main thread.
extern "system" fn command(_: JNIEnv<'_>, _: JClass<'_>, code: jint) {
    let said = match code {
        1 => Said::Leave,
        2 => Said::Gone,
        _ => return,
    };
    say(said);
}

/// `Room.answer`, on the main thread.
extern "system" fn answer(_: JNIEnv<'_>, _: JClass<'_>, session: jlong, who: jlong, yes: jboolean) {
    say(Said::Answered {
        session: session.cast_unsigned(),
        who: who.cast_unsigned(),
        yes: yes != 0,
    });
}

fn say(said: Said) {
    if let Some(listener) = LISTENER.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        listener(said);
    }
}
