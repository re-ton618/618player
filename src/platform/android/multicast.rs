//! The leave to hear what is said to everyone on the Wi-Fi: a phone's radio
//! drops it unless an app asks for it, as listening costs battery. Asked
//! for only while other devices are looked for ([`crate::platform::sync`]).

use nsh_android::jni::errors::{Error, Result};
use nsh_android::jni::objects::{GlobalRef, JObject, JValue};

use super::context;

/// `WifiManager.MulticastLock`, held until this is dropped.
pub(crate) struct MulticastLock(GlobalRef);

impl MulticastLock {
    /// Asks for it (`CHANGE_WIFI_MULTICAST_STATE`, which nobody is asked
    /// about).
    pub(crate) fn hold() -> Result<Self> {
        nsh_android::with_env(|env| {
            let context = context();
            let service = JObject::from(env.new_string("wifi")?);
            let manager = env
                .call_method(
                    &context,
                    "getSystemService",
                    "(Ljava/lang/String;)Ljava/lang/Object;",
                    &[JValue::Object(&service)],
                )?
                .l()?;
            if manager.is_null() {
                return Err(Error::NullPtr("the device has no Wi-Fi"));
            }
            let tag = JObject::from(env.new_string("618player:sync")?);
            let lock = env
                .call_method(
                    &manager,
                    "createMulticastLock",
                    "(Ljava/lang/String;)Landroid/net/wifi/WifiManager$MulticastLock;",
                    &[JValue::Object(&tag)],
                )?
                .l()?;
            env.call_method(&lock, "setReferenceCounted", "(Z)V", &[JValue::Bool(0)])?;
            env.call_method(&lock, "acquire", "()V", &[])?;
            env.new_global_ref(lock).map(Self)
        })
    }
}

impl Drop for MulticastLock {
    fn drop(&mut self) {
        let released = nsh_android::with_env(|env| {
            env.call_method(&self.0, "release", "()V", &[]).map(drop)
        });
        if let Err(error) = released {
            log::warn!("The multicast lock was not released: {error}");
        }
    }
}
