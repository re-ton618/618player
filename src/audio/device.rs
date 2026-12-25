//! The output devices: which there are, by the names their users know, and
//! how the chosen one is found again, by an id that stays its own.
//!
//! The system's default is CPAL's: ALSA's `default` on Linux, which the
//! desktop's sound server stands behind, and follows the system's choice by
//! itself. The devices to choose from are the sound server's on Linux
//! ([`super::pulse`]), as ALSA knows cards and not what the desktop plays
//! on; elsewhere they are the same host's.

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::HostId;

/// The host of the system's default output, named: which one CPAL takes for
/// the default is up to what it is built with.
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

/// A device of CPAL's that is there, and what it is best opened with.
pub(super) struct Found {
    pub(super) device: cpal::Device,
    /// What it calls itself, when it could be asked. The system's default is
    /// not: it goes wherever the system has it go.
    pub(super) name: Option<String>,
    pub(super) config: cpal::StreamConfig,
    pub(super) sample_format: cpal::SampleFormat,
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
    let device = host(id.host())?
        .device_by_id(&id)
        .ok_or_else(|| "the audio output device is not connected".to_owned())?;
    let name = name_of(|| device.description());
    Found::of(device, name)
}

fn host(id: HostId) -> Result<cpal::Host, String> {
    cpal::host_from_id(id).map_err(|error| format!("audio output: {error}"))
}

/// The devices there are now; none when they cannot be told. This asks the
/// system, which may take a moment: not on the UI's thread.
pub(crate) fn list() -> Option<Vec<Device>> {
    #[cfg(target_os = "linux")]
    let listed = super::pulse::list();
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
        Ok(devices) => Some(told_apart(devices)),
        Err(error) => {
            crate::platform::report_error(&format!("Output devices not listed: {error}"));
            None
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

/// What one look for a chosen device finds. Only Linux's sound servers move
/// a stream without a word: elsewhere it breaks, and none is looked for.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "a stream is told that its device goes")
)]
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
