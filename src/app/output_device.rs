//! The output device what plays is heard on (a computer's; a phone's system
//! switches its own): the system's default, or one the user chose. The
//! choice is kept beside the workspace as a few lines of text, with the
//! name the device had, as one that is not connected can not be asked. It
//! is this computer's alone: backups and shared preferences leave it out.

use std::fs;
use std::path::{Path, PathBuf};

use super::{Effect, Model};
use crate::audio::{self, Device, Opened};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-output-device-v1";
const UNTOLD: &str = "The outputs of this computer could not be read, so some may be missing here.";
/// What the system's default is called.
pub(super) const SYSTEM_DEFAULT: &str = "System default";

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    /// The devices there were when they were last looked for: none before.
    devices: Option<Vec<Device>>,
    /// They could not be told when they were last looked for.
    untold: bool,
    /// The one the user chose: none for the system's default.
    chosen: Option<Device>,
    /// The output that plays, once the player told of one.
    opened: Option<Opened>,
    /// Another was chosen since, and the player is yet to tell where that
    /// went: until then it plays on the one it told of.
    asked: bool,
}

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// The devices are about to be shown.
    Look,
    /// The devices there are, or none when they could not be told.
    Listed(Option<Vec<Device>>),
    /// The device of this id was chosen, or the system's default.
    Chosen(Option<String>),
}

impl State {
    /// As the last run left it.
    pub(super) fn restored() -> Self {
        Self {
            chosen: saved(),
            ..Self::default()
        }
    }

    pub(super) fn chosen(&self) -> Option<&Device> {
        self.chosen.as_ref()
    }

    /// The id of the chosen device, as the player takes it.
    pub(super) fn chosen_id(&self) -> Option<String> {
        self.chosen.as_ref().map(|device| device.id.clone())
    }

    /// The output that plays, once the player told of one.
    pub(super) fn opened(&self) -> Option<&Opened> {
        self.opened.as_ref()
    }

    /// What the output that plays is called: as the list has it.
    pub(super) fn called(&self) -> &str {
        let Some(opened) = &self.opened else {
            return SYSTEM_DEFAULT;
        };
        match (&opened.chosen, &self.chosen) {
            (None, _) => SYSTEM_DEFAULT,
            (Some(id), Some(chosen)) if *id == chosen.id => &chosen.name,
            (Some(id), _) => opened.device.as_deref().unwrap_or(id),
        }
    }

    /// The devices to choose from: the ones there are, and the chosen one
    /// also while it is not there.
    pub(super) fn offered(&self) -> Vec<Device> {
        let missing = self
            .chosen
            .iter()
            .filter(|chosen| self.device(&chosen.id).is_none());
        self.devices.iter().flatten().chain(missing).cloned().collect()
    }

    fn device(&self, id: &str) -> Option<&Device> {
        self.devices.iter().flatten().find(|device| device.id == id)
    }

    /// What is to be said of the list when it does not have the devices, or
    /// of the chosen device while it is not what plays.
    pub(super) fn note(&self) -> Option<&'static str> {
        if self.untold {
            return Some(UNTOLD);
        }
        let chosen = self.chosen.as_ref()?;
        let elsewhere = self
            .opened
            .as_ref()
            .is_some_and(|opened| opened.chosen.is_none() && !self.asked);
        if self.devices.is_some() && self.device(&chosen.id).is_none() {
            Some("Not connected. The system default is used until it is back.")
        } else if elsewhere {
            Some("The system default is used until the next track or Play.")
        } else {
            None
        }
    }
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let state = &mut model.output_device;
    match message {
        Message::Look => vec![Effect::ListOutputDevices],
        Message::Listed(devices) => {
            state.untold = devices.is_none();
            if state.untold {
                return Vec::new();
            }
            state.devices = devices;
            // The device may have been given another name since.
            let renamed = state.chosen.as_ref().and_then(|chosen| {
                let device = state.device(&chosen.id)?;
                (device.name != chosen.name).then(|| device.clone())
            });
            if renamed.is_none() {
                return Vec::new();
            }
            state.chosen.clone_from(&renamed);
            vec![Effect::SaveOutputDevice(renamed)]
        }
        Message::Chosen(id) => {
            if state.chosen_id() == id {
                return Vec::new();
            }
            let chosen = match &id {
                Some(id) => {
                    let Some(device) = state.device(id) else {
                        return Vec::new();
                    };
                    Some(device.clone())
                }
                None => None,
            };
            state.chosen.clone_from(&chosen);
            state.asked = true;
            vec![
                Effect::Player(audio::Command::Output(id)),
                Effect::SaveOutputDevice(chosen),
            ]
        }
    }
}

/// The player opened this output.
pub(super) fn opened(model: &mut Model, opened: Opened) -> Vec<Effect> {
    let state = &mut model.output_device;
    // What was listed before the chosen device came back is out of date.
    if opened.chosen.is_some() && state.chosen_id() == opened.chosen {
        let missing = state.device(opened.chosen.as_deref().unwrap_or_default()).is_none();
        if missing && let Some(devices) = &mut state.devices {
            devices.extend(state.chosen.clone());
        }
    }
    state.opened = Some(opened);
    state.asked = false;
    // A device came or went: a list that is shown says so.
    if state.chosen.is_some() {
        vec![Effect::ListOutputDevices]
    } else {
        Vec::new()
    }
}

/// The device the user chose last, or none.
fn saved() -> Option<Device> {
    match load_from(&choice_path()) {
        Ok(device) => device,
        Err(error) => {
            eprintln!("Output device restore failed: {error}");
            None
        }
    }
}

/// Keeps `device` for the next launch.
pub(super) fn save(device: Option<&Device>) {
    if let Err(error) = save_to(&choice_path(), device) {
        eprintln!("Output device save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/output-device-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<Device>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents)
}

fn parse(contents: &str) -> StoreResult<Option<Device>> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown output device header".into());
    }
    let (mut id, mut name) = (None, None);
    for line in lines {
        match line.split_once('=') {
            Some(("id", value)) if !value.is_empty() => id = Some(value.to_owned()),
            Some(("name", value)) => name = Some(value.to_owned()),
            _ => {}
        }
    }
    Ok(id.map(|id| Device {
        name: name.unwrap_or_else(|| id.clone()),
        id,
    }))
}

fn text(device: Option<&Device>) -> String {
    match device {
        // A name is the system's: a line break in it would be a line here.
        Some(Device { id, name }) => {
            let name = name.replace(['\r', '\n'], " ");
            format!("{HEADER}\nid={id}\nname={name}\n")
        }
        None => format!("{HEADER}\n"),
    }
}

fn save_to(path: &Path, device: Option<&Device>) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text(device))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::app::{Message as AppMessage, update as app_update};

    fn device(id: &str, name: &str) -> Device {
        Device {
            id: id.to_owned(),
            name: name.to_owned(),
        }
    }

    fn told(chosen: Option<&str>) -> AppMessage {
        AppMessage::Player(audio::Event::Output(Opened {
            device: chosen.map(|_| "whatever it is called".to_owned()),
            chosen: chosen.map(str::to_owned),
            rate: 48_000,
            channels: 2,
            sample: cpal::SampleFormat::F32,
        }))
    }

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        app_update(app, AppMessage::OutputDevice(message))
    }

    #[test]
    fn a_chosen_device_goes_to_the_player_and_is_kept() {
        let mut app = Model::default();
        let headphones = device("pulseaudio:usb", "Headphones");
        assert_eq!(send(&mut app, Message::Look), [Effect::ListOutputDevices]);
        assert_eq!(
            send(&mut app, Message::Listed(Some(vec![headphones.clone()]))),
            []
        );

        let id = Some(headphones.id.clone());
        assert_eq!(
            send(&mut app, Message::Chosen(id.clone())),
            [
                Effect::Player(audio::Command::Output(id.clone())),
                Effect::SaveOutputDevice(Some(headphones.clone())),
            ]
        );
        assert_eq!(app.output_device.chosen(), Some(&headphones));
        // Chosen again, nothing is to be done.
        assert_eq!(send(&mut app, Message::Chosen(id)), []);

        assert_eq!(
            send(&mut app, Message::Chosen(None)),
            [
                Effect::Player(audio::Command::Output(None)),
                Effect::SaveOutputDevice(None),
            ]
        );
        assert_eq!(app.output_device.chosen(), None);
    }

    #[test]
    fn a_chosen_device_that_is_gone_stays_chosen_and_is_said_to_be_missing() {
        let missing = Some("Not connected. The system default is used until it is back.");
        let mut app = Model::default();
        let (speakers, headphones) = (device("a", "Speakers"), device("b", "Headphones"));
        let both = vec![speakers.clone(), headphones.clone()];
        let _ = send(&mut app, Message::Listed(Some(both.clone())));
        let _ = app_update(&mut app, told(None));
        assert_eq!(app.output_device.note(), None);
        let _ = send(&mut app, Message::Chosen(Some("b".to_owned())));
        // Not said before the player told where it went, which may be once
        // two songs no longer overlap: it plays on where it was until then.
        assert_eq!(app.output_device.note(), None);
        assert!(app.output_device.opened().is_some_and(|opened| opened.chosen.is_none()));
        assert_eq!(app.output_device.called(), SYSTEM_DEFAULT);
        let _ = app_update(&mut app, told(Some("b")));
        assert_eq!(app.output_device.note(), None);
        assert_eq!(app.output_device.called(), "Headphones");

        // Gone in a pause, of which the player tells nothing.
        assert_eq!(send(&mut app, Message::Listed(Some(vec![speakers]))), []);
        assert_eq!(app.output_device.note(), missing);
        assert_eq!(app.output_device.chosen(), Some(&headphones));
        assert_eq!(app.output_device.offered(), both);
        assert_eq!(
            app_update(&mut app, told(None)),
            [Effect::ListOutputDevices]
        );
        assert_eq!(app.output_device.note(), missing);
        assert_eq!(app.output_device.called(), SYSTEM_DEFAULT);

        // Back, it plays from the next track or Play on.
        let _ = send(&mut app, Message::Listed(Some(both.clone())));
        assert_eq!(
            app.output_device.note(),
            Some("The system default is used until the next track or Play.")
        );
        let _ = app_update(&mut app, told(Some("b")));
        assert_eq!(app.output_device.note(), None);
    }

    #[test]
    fn a_chosen_device_that_plays_is_not_said_to_be_missing_by_an_older_list() {
        let mut app = Model::default();
        let headphones = device("b", "Headphones");
        app.output_device.chosen = Some(headphones.clone());
        // As at a launch, before anything was listed or opened.
        assert_eq!(app.output_device.note(), None);
        assert_eq!(app.output_device.offered().first(), Some(&headphones));
        let _ = send(&mut app, Message::Listed(Some(Vec::new())));
        assert!(app.output_device.note().is_some());
        let _ = app_update(&mut app, told(Some("b")));
        assert_eq!(app.output_device.note(), None);
        assert_eq!(app.output_device.offered(), [headphones]);
    }

    #[test]
    fn devices_that_could_not_be_read_are_not_shown_as_none() {
        let mut app = Model::default();
        // A computer with no other output says nothing.
        let _ = send(&mut app, Message::Listed(Some(Vec::new())));
        assert_eq!(app.output_device.note(), None);
        let speakers = device("a", "Speakers");
        let _ = send(&mut app, Message::Listed(Some(vec![speakers.clone()])));

        assert_eq!(send(&mut app, Message::Listed(None)), []);
        assert_eq!(app.output_device.note(), Some(UNTOLD));
        // The ones that were there can still be chosen.
        assert_eq!(app.output_device.offered(), [speakers]);
        let _ = send(&mut app, Message::Listed(Some(Vec::new())));
        assert_eq!(app.output_device.note(), None);
    }

    #[test]
    fn a_chosen_device_with_another_name_is_shown_and_kept_by_that() {
        let mut app = Model::default();
        let _ = send(&mut app, Message::Listed(Some(vec![device("a", "USB Audio")])));
        let _ = send(&mut app, Message::Chosen(Some("a".to_owned())));
        let renamed = device("a", "Desk speakers");
        assert_eq!(
            send(&mut app, Message::Listed(Some(vec![renamed.clone()]))),
            [Effect::SaveOutputDevice(Some(renamed.clone()))]
        );
        assert_eq!(app.output_device.chosen(), Some(&renamed));
    }

    #[test]
    fn the_choice_round_trips_and_none_is_the_systems_default() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/output-device.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        for chosen in [
            Some(device("wasapi:{0.0.0.00000000}.{1f=2}", "Speakers (2= USB)")),
            Some(device("pulseaudio:bluez_output.AC_12.1", "WH-1000XM4")),
            None,
        ] {
            save_to(&path, chosen.as_ref()).unwrap();
            assert_eq!(load_from(&path).unwrap(), chosen);
        }
    }

    #[test]
    fn unknown_lines_are_passed_over_and_a_name_adds_none() {
        let broken = device("a", "two\nid=b");
        assert_eq!(
            parse(&text(Some(&broken))).unwrap(),
            Some(device("a", "two id=b"))
        );
        assert_eq!(
            parse(&format!("{HEADER}\nlater=thing\nid=a\n")).unwrap(),
            Some(device("a", "a"))
        );
        assert!(parse("618player-output-device-v9\nid=a\n").is_err());
    }
}
