//! The system's media controls: the media session (lock screen, headset
//! buttons, the shade's player with its progress bar), its notification and
//! the foreground service that keeps playing in the background. They are
//! Java (`android/java/com/player618/media`, built into `android/media.jar`
//! by `android/build-media.cmd`); this is the bridge to them.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use nsh_android::jni::errors::Result;
use nsh_android::jni::objects::{GlobalRef, JClass, JObject, JValue};
use nsh_android::jni::sys::{jint, jlong};
use nsh_android::jni::{JNIEnv, NativeMethod};

/// `Playback`, as its class loader names it.
const CLASS: &str = "com.player618.media.Playback";
const UPDATE: &str = "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;\
                      Ljava/lang/String;Ljava/lang/String;JJZZ)V";

/// What the system shows as playing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NowPlaying {
    pub(crate) title: String,
    pub(crate) artist: Option<String>,
    pub(crate) album: Option<String>,
    /// The file, whose embedded artwork the notification shows.
    pub(crate) path: PathBuf,
    /// When the file was last changed, as the library has it. Nothing
    /// here reads it: the notification is told the file each time.
    #[allow(dead_code)]
    pub(crate) modified_ns: i64,
    pub(crate) duration_ms: Option<u64>,
    /// Where it is now: the system moves on from here while it plays.
    pub(crate) position_ms: u64,
    pub(crate) playing: bool,
    /// It is paused only until an interruption is over: the foreground
    /// service and the claim to the sound are kept for it.
    pub(crate) waiting: bool,
    /// What more VRChat may show of it: never there on a phone.
    #[allow(dead_code, reason = "a phone shows nothing in VRChat")]
    pub(crate) credits: Option<Box<crate::status::Credits>>,
}

/// What the user asked of the system's controls, and what became of the
/// sound from outside the app (`Playback`'s codes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Remote {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    /// To this many milliseconds.
    Seek(u64),
    /// The app's activity went for good (swiped away from the recent apps):
    /// playback stops with it.
    Stop,
    /// The headphones went, or another app took the sound for good.
    Lost,
    /// A call or another app has the sound for a while.
    Interrupted,
    /// Something short is said over the music, a direction or a
    /// notification.
    Lowered,
    /// The sound is the app's again, after either of the two.
    Restored,
}

impl Remote {
    fn of(code: jint, value: jlong) -> Option<Self> {
        Some(match code {
            1 => Self::Play,
            2 => Self::Pause,
            3 => Self::Toggle,
            4 => Self::Next,
            5 => Self::Previous,
            6 => Self::Seek(u64::try_from(value).unwrap_or(0)),
            7 => Self::Stop,
            8 => Self::Lost,
            9 => Self::Interrupted,
            10 => Self::Lowered,
            11 => Self::Restored,
            _ => return None,
        })
    }
}

type Listener = Box<dyn Fn(Remote) + Send + Sync>;

/// Who hears the controls: the running app's store. A new activity's app
/// takes it over from the last one's.
static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);

/// Has `listener` hear what the user asks of the system's controls and what
/// becomes of the sound, on the main thread.
pub(crate) fn listen(listener: impl Fn(Remote) + Send + Sync + 'static) {
    *LISTENER.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(listener));
}

/// Shows `now` as playing, or nothing.
pub(crate) fn show(now: Option<&NowPlaying>) {
    let result = nsh_android::with_env(|env| {
        let (class, context) = bound(env)?;
        let Some(now) = now else {
            return env
                .call_static_method(class, "clear", "(Landroid/content/Context;)V", &[
                    JValue::Object(&context),
                ])
                .map(drop);
        };
        let title = JObject::from(env.new_string(&now.title)?);
        let artist = text(env, now.artist.as_deref())?;
        let album = text(env, now.album.as_deref())?;
        let path = text(env, now.path.to_str())?;
        let millis = |ms: u64| i64::try_from(ms).unwrap_or(i64::MAX);
        env.call_static_method(class, "update", UPDATE, &[
            JValue::Object(&context),
            JValue::Object(&title),
            JValue::Object(&artist),
            JValue::Object(&album),
            JValue::Object(&path),
            JValue::Long(now.duration_ms.map_or(0, millis)),
            JValue::Long(millis(now.position_ms)),
            JValue::Bool(u8::from(now.playing)),
            JValue::Bool(u8::from(now.waiting)),
        ])
        .map(drop)
    });
    if let Err(error) = result {
        log::warn!("Media controls: {error}");
    }
}

/// `Playback`, its `command` bound to [`command`] the first time, and the
/// application's `Context`.
fn bound<'local>(env: &mut JNIEnv<'local>) -> Result<(&'static GlobalRef, JObject<'local>)> {
    static PLAYBACK: OnceLock<GlobalRef> = OnceLock::new();
    let context = super::context();
    if let Some(class) = PLAYBACK.get() {
        return Ok((class, context));
    }
    let class = super::app_class(env, CLASS, &[NativeMethod {
        name: "command".into(),
        sig: "(IJ)V".into(),
        fn_ptr: command as *mut c_void,
    }])?;
    Ok((PLAYBACK.get_or_init(|| class), context))
}

fn text<'local>(env: &mut JNIEnv<'local>, value: Option<&str>) -> Result<JObject<'local>> {
    match value {
        Some(value) => Ok(env.new_string(value)?.into()),
        None => Ok(JObject::null()),
    }
}

/// `Playback.command`: what the user asked or the system said, on the main
/// thread.
extern "system" fn command(_: JNIEnv<'_>, _: JClass<'_>, code: jint, value: jlong) {
    let Some(remote) = Remote::of(code, value) else {
        return;
    };
    if let Some(listener) = LISTENER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        listener(remote);
    }
}
