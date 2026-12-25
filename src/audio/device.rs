//! The output devices: which there are, by the names their users know, and
//! how the chosen one is found again, by an id that stays its own.
//!
//! The system's default is CPAL's: ALSA's `default` on Linux, which the
//! desktop's sound server stands behind, and follows the system's choice by
//! itself. The devices to choose from are the sound server's on Linux
//! (PulseAudio, or PipeWire in its place), as ALSA knows cards and not what
//! the desktop plays on; elsewhere they are the same host's.

use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::HostId;

/// The host of the system's default output, named: `cpal::default_host` is
/// another one on Linux, as the devices to choose from are PulseAudio's.
#[cfg(target_os = "linux")]
const SYSTEM: HostId = HostId::Alsa;
#[cfg(target_os = "windows")]
const SYSTEM: HostId = HostId::Wasapi;
#[cfg(target_os = "macos")]
const SYSTEM: HostId = HostId::CoreAudio;
#[cfg(target_os = "android")]
const SYSTEM: HostId = HostId::AAudio;

/// An output device the user may choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Device {
    /// What it is found by, in this run and the ones to come.
    pub(crate) id: String,
    /// What the system calls it.
    pub(crate) name: String,
}

/// A device that is there, and what it is best opened with.
pub(super) struct Found {
    pub(super) device: cpal::Device,
    /// What it calls itself, when it could be asked. The system's default is
    /// not: it goes wherever the system has it go.
    pub(super) name: Option<String>,
    pub(super) config: cpal::StreamConfig,
    pub(super) sample_format: cpal::SampleFormat,
    /// How long opening it may take, where that has to be bounded.
    pub(super) patience: Option<Duration>,
    /// Where it is, when a stream on it is not told that it goes.
    pub(super) place: Option<Place>,
}

impl Found {
    fn of(device: cpal::Device, name: Option<String>) -> Result<Self, String> {
        let supported = device
            .default_output_config()
            .map_err(|error| format!("audio output: {error}"))?;
        Ok(Self {
            name,
            sample_format: supported.sample_format(),
            config: supported.into(),
            device,
            patience: None,
            place: None,
        })
    }
}

/// What a device calls itself, as `described`. One that goes as it is asked
/// panics in CPAL on Windows, which would end the thread that plays.
fn name_of(
    described: impl FnOnce() -> Result<cpal::DeviceDescription, cpal::Error>,
) -> Option<String> {
    let described = std::panic::catch_unwind(std::panic::AssertUnwindSafe(described));
    Some(described.ok()?.ok()?.name().to_owned())
}

/// The device of the id `chosen` or, with none, the system's default.
pub(super) fn find(chosen: Option<&str>) -> Result<Found, String> {
    let Some(id) = chosen else {
        let device = host(SYSTEM)?
            .default_output_device()
            .ok_or_else(|| "no audio output device".to_owned())?;
        return Found::of(device, None);
    };
    let id: cpal::DeviceId = id.parse().map_err(|error| format!("audio output: {error}"))?;
    #[cfg(target_os = "linux")]
    if id.host() == HostId::PulseAudio {
        return server::find(&id);
    }
    by_id(&id)
}

fn by_id(id: &cpal::DeviceId) -> Result<Found, String> {
    let device = host(id.host())?
        .device_by_id(id)
        .ok_or_else(|| "the audio output device is not connected".to_owned())?;
    let name = name_of(|| device.description());
    Found::of(device, name)
}

fn host(id: HostId) -> Result<cpal::Host, String> {
    cpal::host_from_id(id).map_err(|error| format!("audio output: {error}"))
}

/// The devices there are now. This asks the system, which may take a
/// moment: not on the UI's thread.
pub(crate) fn list() -> Vec<Device> {
    #[cfg(target_os = "linux")]
    let listed = server::list();
    #[cfg(not(target_os = "linux"))]
    let listed = host(SYSTEM).and_then(|host| {
        let devices = host
            .output_devices()
            .map_err(|error| format!("audio output: {error}"))?;
        Ok(devices
            .filter_map(|device| {
                Some(Device {
                    id: device.id().ok()?.to_string(),
                    name: name_of(|| device.description())?,
                })
            })
            .collect())
    });
    match listed {
        Ok(devices) => told_apart(devices),
        Err(error) => {
            eprintln!("Output devices not listed: {error}");
            Vec::new()
        }
    }
}

/// The devices with the names several share numbered, but for the first of
/// each: "USB Audio", "USB Audio (2)".
fn told_apart(mut devices: Vec<Device>) -> Vec<Device> {
    let mut seen = std::collections::HashMap::<String, u32>::new();
    for device in &mut devices {
        let times = seen.entry(device.name.clone()).or_default();
        *times += 1;
        if *times > 1 {
            device.name = format!("{} ({times})", device.name);
        }
    }
    devices
}

/// Tries `play` on the chosen device and, when that comes to nothing, on
/// the system's default.
pub(super) fn or_default<T>(
    chosen: Option<&str>,
    mut play: impl FnMut(Option<&str>) -> Result<T, String>,
) -> Result<T, String> {
    match play(chosen) {
        Err(_) if chosen.is_some() => play(None),
        played => played,
    }
}

/// What one look for a chosen device finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    There,
    /// It went and came back, and is another one to the system: what
    /// played on it does not any more.
    Back,
    /// Not there now. A headset that changes its profile is gone for a
    /// moment too.
    Gone,
}

/// Only Linux's sound servers move a stream without a word.
#[cfg(not(target_os = "linux"))]
pub(super) enum Place {}

#[cfg(not(target_os = "linux"))]
impl Place {
    pub(super) fn look(&self) -> Look {
        match *self {}
    }
}

#[cfg(target_os = "linux")]
pub(super) use server::Place;

/// The desktop's sound server, asked over a connection of the app's own,
/// which is made with the first question: one who plays on the system's
/// default and never opens the list has none.
#[cfg(target_os = "linux")]
mod server {
    use std::ffi::CString;
    use std::pin::pin;
    use std::sync::{Arc, Mutex, PoisonError, mpsc};
    use std::task::{Context, Poll, Wake, Waker};
    use std::thread::Thread;
    use std::time::{Duration, Instant};

    use pulseaudio::{Client, ClientError, protocol::PulseError};

    use super::{Device, Found, Look};

    /// How long the server may take to answer, and to take a stream.
    const PATIENCE: Duration = Duration::from_secs(2);
    /// The parts of a second the server asks for at a time. It would else
    /// hold two seconds of sound, and a pause or a new volume would be heard
    /// that much later; it holds two to three of these, about what the
    /// system's default does.
    const PERIODS_PER_SECOND: u32 = 40;
    /// The sink a server makes up while it has none.
    const NO_SINK: &str = "auto_null";

    static CLIENT: Mutex<Option<Client>> = Mutex::new(None);

    /// A sink as it was found: one that goes and comes back has the same
    /// name and another index.
    pub(in crate::audio) struct Place {
        name: CString,
        index: u32,
    }

    impl Place {
        /// The server moves the streams of a sink that goes to another one,
        /// and CPAL passes over its word on that. A server that does not
        /// answer tells nothing: the stream itself breaks then.
        pub(in crate::audio) fn look(&self) -> Look {
            self.found(&index_of(&self.name))
        }

        fn found(&self, index: &Result<u32, ClientError>) -> Look {
            match index {
                Ok(index) if *index != self.index => Look::Back,
                Err(error) if is_missing(error) => Look::Gone,
                _ => Look::There,
            }
        }
    }

    fn is_missing(error: &ClientError) -> bool {
        matches!(error, ClientError::ServerError(PulseError::NoEntity))
    }

    fn index_of(name: &CString) -> Result<u32, ClientError> {
        ask(|client| {
            let name = name.clone();
            async move { client.lookup_sink_by_name(name).await }
        })
    }

    pub(super) fn list() -> Result<Vec<Device>, String> {
        let sinks = ask(|client| async move { client.list_sinks().await })
            .map_err(|error| error.to_string())?;
        Ok(sinks
            .into_iter()
            .filter(|sink| sink.name.as_bytes() != NO_SINK.as_bytes())
            .map(|sink| {
                let called = sink.description.as_ref().unwrap_or(&sink.name);
                let id = cpal::DeviceId::new(
                    cpal::HostId::PulseAudio,
                    sink.name.to_string_lossy(),
                );
                Device {
                    id: id.to_string(),
                    name: called.to_string_lossy().into_owned(),
                }
            })
            .collect())
    }

    pub(super) fn find(id: &cpal::DeviceId) -> Result<Found, String> {
        let name = CString::new(id.id()).map_err(|error| error.to_string())?;
        // Before CPAL is asked, which connects anew each time.
        let index = index_of(&name).map_err(|error| {
            if is_missing(&error) {
                "the audio output device is not connected".to_owned()
            } else {
                format!("audio output: {error}")
            }
        })?;
        let mut found = super::by_id(id)?;
        let period = (found.config.sample_rate / PERIODS_PER_SECOND).max(1);
        found.config.buffer_size = cpal::BufferSize::Fixed(period);
        found.patience = Some(PATIENCE);
        found.place = Some(Place { name, index });
        Ok(found)
    }

    /// The server's answer to `question`; asked again over a new connection
    /// when the kept one is dead, as after the server started anew.
    fn ask<T, F>(question: impl Fn(Client) -> F) -> Result<T, ClientError>
    where
        F: Future<Output = Result<T, ClientError>>,
    {
        let mut kept = CLIENT.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(client) = &*kept {
            match wait_for(question(client.clone())) {
                Err(error) if !matches!(error, ClientError::ServerError(_)) => *kept = None,
                answer => return answer,
            }
        }
        let client = connect()?;
        let answer = wait_for(question(client.clone()));
        *kept = Some(client);
        answer
    }

    /// Connects on a thread of its own: the server's greeting is waited for
    /// with no bound.
    fn connect() -> Result<Client, ClientError> {
        let (sender, connected) = mpsc::channel();
        std::thread::Builder::new()
            .name("sound-server".to_owned())
            .spawn(move || {
                let _ = sender.send(Client::from_env(c"618 Player"));
            })?;
        connected
            .recv_timeout(PATIENCE)
            .unwrap_or(Err(ClientError::ServerUnavailable))
    }

    struct Unpark(Thread);

    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    /// Waits for `answer` on this thread, at most [`PATIENCE`].
    fn wait_for<T>(
        answer: impl Future<Output = Result<T, ClientError>>,
    ) -> Result<T, ClientError> {
        let deadline = Instant::now() + PATIENCE;
        let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
        let mut context = Context::from_waker(&waker);
        let mut answer = pin!(answer);
        loop {
            if let Poll::Ready(answer) = answer.as_mut().poll(&mut context) {
                return answer;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ClientError::ServerUnavailable);
            }
            std::thread::park_timeout(left);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_look_tells_a_sink_that_is_gone_from_one_that_is_back_and_no_answer_from_both() {
            let place = Place {
                name: c"headset".to_owned(),
                index: 7,
            };
            assert_eq!(place.found(&Ok(7)), Look::There);
            assert_eq!(place.found(&Ok(9)), Look::Back);
            let missing = ClientError::ServerError(PulseError::NoEntity);
            assert_eq!(place.found(&Err(missing)), Look::Gone);
            assert_eq!(place.found(&Err(ClientError::Disconnected)), Look::There);
        }

        #[test]
        fn an_answer_from_another_thread_is_waited_for() {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            let asked = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                let _ = sender.send(7);
            });
            let answer = wait_for(async { receiver.await.map_err(|_| ClientError::Disconnected) });
            assert_eq!(answer.unwrap(), 7);
            asked.join().unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_of_one_name_are_told_apart() {
        let device = |id: &str, name: &str| Device {
            id: id.to_owned(),
            name: name.to_owned(),
        };
        let listed = told_apart(vec![
            device("a", "USB Audio"),
            device("b", "Headphones"),
            device("c", "USB Audio"),
        ]);
        let names: Vec<_> = listed.iter().map(|device| device.name.as_str()).collect();
        assert_eq!(names, ["USB Audio", "Headphones", "USB Audio (2)"]);
        assert_eq!(listed[2].id, "c");
    }

    #[test]
    fn a_device_that_panics_as_it_is_asked_its_name_has_none() {
        let named = cpal::DeviceDescriptionBuilder::new("Headphones").build();
        assert_eq!(name_of(|| Ok(named)).as_deref(), Some("Headphones"));
        assert_eq!(name_of(|| panic!("could not open property store")), None);
        let gone = cpal::ErrorKind::DeviceNotAvailable;
        assert_eq!(name_of(|| Err(gone.into())), None);
    }

    #[test]
    fn what_does_not_play_on_the_chosen_device_plays_on_the_default_once() {
        let mut tried = Vec::new();
        let mut play = |device: Option<&str>| {
            tried.push(device.map(str::to_owned));
            // There, and yet no stream opens on it.
            device.is_none().then_some(()).ok_or("busy".to_owned())
        };
        assert_eq!(or_default(Some("usb"), &mut play), Ok(()));
        assert_eq!(or_default(None, &mut play), Ok(()));
        assert_eq!(tried, [Some("usb".to_owned()), None, None]);
        assert_eq!(or_default(None, |_| Err::<(), _>("none".to_owned())), Err("none".to_owned()));
    }

    #[test]
    fn an_id_of_another_system_finds_nothing_and_does_not_panic() {
        assert!(find(Some("no such host:device")).is_err());
        assert!(find(Some("nonsense")).is_err());
        assert!(find(Some("")).is_err());
    }
}
