//! The devices this one is paired with: the key of each and the name it
//! last called itself by, kept with this device's own key, which they are
//! worth nothing without.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::{DeviceId, MOST_NAME};
use crate::names;
use crate::platform::keys::{make_private, write_private};

const HEADER: &str = "618player-paired-v1";

pub(super) struct Paired {
    path: PathBuf,
    devices: Vec<(DeviceId, String)>,
}

impl Paired {
    /// Those kept in `folder`. That they cannot be read is an error, as
    /// each would otherwise be told that it is not known here; so is a file
    /// of a later version, which is not to be written over. A line that is
    /// no device is passed over.
    pub(super) fn load(folder: &Path) -> io::Result<Self> {
        let path = folder.join("paired-v1.txt");
        let contents = match fs::read(&path) {
            Ok(contents) => String::from_utf8_lossy(&contents).into_owned(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        };
        let mut lines = contents.lines();
        let devices = match lines.next() {
            Some(HEADER) => lines.filter_map(parse).collect(),
            None => Vec::new(),
            Some(_) => {
                return Err(io::Error::other("they are kept as no version known here does"));
            }
        };
        Ok(Self { path, devices })
    }

    pub(super) fn all(&self) -> &[(DeviceId, String)] {
        &self.devices
    }

    pub(super) fn has(&self, device: DeviceId) -> bool {
        self.devices.iter().any(|(id, _)| *id == device)
    }

    /// Pairs with `device`, or has it go by another name. As it is only once
    /// that is kept.
    pub(super) fn keep(&mut self, device: DeviceId, name: &str) -> io::Result<()> {
        let name = names::called(name, MOST_NAME);
        let mut devices = self.devices.clone();
        match devices.iter_mut().find(|(id, _)| *id == device) {
            Some((_, kept)) if *kept == name => return Ok(()),
            Some((_, kept)) => *kept = name,
            None => devices.push((device, name)),
        }
        self.save(devices)
    }

    pub(super) fn forget(&mut self, device: DeviceId) -> io::Result<()> {
        let mut devices = self.devices.clone();
        devices.retain(|(id, _)| *id != device);
        self.save(devices)
    }

    fn save(&mut self, devices: Vec<(DeviceId, String)>) -> io::Result<()> {
        if let Some(folder) = self.path.parent() {
            make_private(folder)?;
        }
        let mut contents = format!("{HEADER}\n");
        for (device, name) in &devices {
            contents.push_str(&format!("{device} {name}\n"));
        }
        write_private(&self.path, &contents)?;
        self.devices = devices;
        Ok(())
    }
}

fn parse(line: &str) -> Option<(DeviceId, String)> {
    let (device, name) = line.split_once(' ')?;
    Some((DeviceId::read(device)?, names::called(name, MOST_NAME)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(seed: u8) -> DeviceId {
        iroh::SecretKey::from_bytes(&[seed; 32]).public().into()
    }

    #[test]
    fn who_is_paired_is_known_again_until_it_is_forgotten() {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().join("sync");
        let mut paired = Paired::load(&home).unwrap();
        assert!(paired.all().is_empty());
        paired.keep(device(1), "Phone").unwrap();
        // A name that would be a line of its own is none.
        paired.keep(device(2), &format!("A\n{} B\u{202e}", device(3))).unwrap();
        paired.keep(device(1), "").unwrap();

        let mut again = Paired::load(&home).unwrap();
        assert_eq!(again.all(), paired.all());
        assert!(again.has(device(1)) && again.has(device(2)) && !again.has(device(3)));
        assert_eq!(again.all()[0], (device(1), String::new()));
        assert!(!again.all()[1].1.contains('\u{202e}'));
        again.forget(device(1)).unwrap();
        assert!(!Paired::load(&home).unwrap().has(device(1)));
    }

    #[test]
    fn those_a_later_version_keeps_are_not_written_over() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("paired-v1.txt");
        fs::write(&path, "618player-paired-v2\n").unwrap();
        assert!(Paired::load(folder.path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"618player-paired-v2\n");
        // One that was cut off before anything was in it is none.
        fs::write(&path, "").unwrap();
        assert!(Paired::load(folder.path()).unwrap().all().is_empty());
    }

    #[test]
    fn a_pairing_that_is_not_kept_is_none() {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().join("sync");
        let mut paired = Paired::load(&home).unwrap();
        // A file is where its folder is to be.
        fs::write(&home, b"").unwrap();
        assert!(paired.keep(device(1), "Phone").is_err());
        assert!(!paired.has(device(1)));
    }
}
