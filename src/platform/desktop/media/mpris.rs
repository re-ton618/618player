//! Linux's media controls: an MPRIS player (`org.mpris.MediaPlayer2`) on the
//! session bus. What reads it: the keyboard's media keys (through
//! `playerctl`, as Omarchy, Hyprland and Sway bind them), the desktop's own
//! controls (GNOME's and KDE's), status bars (Waybar's `mpris`), and
//! notification centres. Spoken to through GIO's D-Bus, which GTK brings.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use gio::glib::{self, Variant, variant::ObjectPath};
use gio::prelude::*;
use gio::{BusNameOwnerFlags, BusType, DBusConnection, DBusMethodInvocation, DBusNodeInfo};

use super::{NowPlaying, Remote};
use crate::library::values;

/// The player's name on the bus: a name's parts may not start with a digit.
const BUS_NAME: &str = "org.mpris.MediaPlayer2.player618";
const OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
/// Where a track's id is: MPRIS names tracks by object paths.
const TRACK_PATH: &str = "/com/player618/track";
/// A seek the system did not reckon: so far from where it thought.
const SEEKED_MS: u64 = 1_000;

const INTROSPECTION: &str = r#"
<node>
  <interface name="org.mpris.MediaPlayer2">
    <method name="Raise"/>
    <method name="Quit"/>
    <property name="CanQuit" type="b" access="read"/>
    <property name="CanRaise" type="b" access="read"/>
    <property name="HasTrackList" type="b" access="read"/>
    <property name="Identity" type="s" access="read"/>
    <property name="DesktopEntry" type="s" access="read"/>
    <property name="SupportedUriSchemes" type="as" access="read"/>
    <property name="SupportedMimeTypes" type="as" access="read"/>
  </interface>
  <interface name="org.mpris.MediaPlayer2.Player">
    <method name="Next"/>
    <method name="Previous"/>
    <method name="Pause"/>
    <method name="PlayPause"/>
    <method name="Stop"/>
    <method name="Play"/>
    <method name="Seek"><arg direction="in" name="Offset" type="x"/></method>
    <method name="SetPosition">
      <arg direction="in" name="TrackId" type="o"/>
      <arg direction="in" name="Position" type="x"/>
    </method>
    <method name="OpenUri"><arg direction="in" name="Uri" type="s"/></method>
    <signal name="Seeked"><arg name="Position" type="x"/></signal>
    <property name="PlaybackStatus" type="s" access="read"/>
    <property name="Rate" type="d" access="readwrite"/>
    <property name="Metadata" type="a{sv}" access="read"/>
    <property name="Volume" type="d" access="readwrite"/>
    <property name="Position" type="x" access="read"/>
    <property name="MinimumRate" type="d" access="read"/>
    <property name="MaximumRate" type="d" access="read"/>
    <property name="CanGoNext" type="b" access="read"/>
    <property name="CanGoPrevious" type="b" access="read"/>
    <property name="CanPlay" type="b" access="read"/>
    <property name="CanPause" type="b" access="read"/>
    <property name="CanSeek" type="b" access="read"/>
    <property name="CanControl" type="b" access="read"/>
  </interface>
</node>
"#;

type Listener = Box<dyn Fn(Remote) + Send + Sync>;

/// Who hears the controls: the running app's store.
static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);

/// The session bus the player is on; `None` when there is none (a session
/// without D-Bus), so that it is tried once.
static BUS: OnceLock<Option<DBusConnection>> = OnceLock::new();

/// What the player shows.
static SHOWN: Mutex<Shown> = Mutex::new(Shown {
    now: None,
    at: None,
    track: 0,
    art: None,
    art_read: 0,
});

struct Shown {
    now: Option<NowPlaying>,
    /// When `now.position_ms` was where it says.
    at: Option<Instant>,
    /// The number in the playing track's id; a new one for every file.
    track: u64,
    /// The file whose artwork shows, and the artwork's `file://` URL once it
    /// is written (none while it is, or when the file has none).
    art: Option<(PathBuf, Option<String>)>,
    /// The number in the artwork's file name; a new one for every read,
    /// so that a file written while it plays shows the cover it has now.
    art_read: u64,
}

impl Shown {
    /// Where playback is now, in milliseconds: the system's clock moves it
    /// on while it plays.
    fn position_ms(&self) -> u64 {
        let Some(now) = &self.now else { return 0 };
        let mut position = now.position_ms;
        if now.playing
            && let Some(at) = self.at
        {
            position = position
                .saturating_add(u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX));
        }
        match now.duration_ms {
            Some(end) if end > 0 => position.min(end),
            _ => position,
        }
    }

    fn track_id(&self) -> String {
        format!("{TRACK_PATH}/{}", self.track)
    }

    fn status(&self) -> &'static str {
        match &self.now {
            None => "Stopped",
            Some(now) if now.playing => "Playing",
            Some(_) => "Paused",
        }
    }

    fn metadata(&self) -> Variant {
        let mut map: HashMap<&str, Variant> = HashMap::new();
        let Some(now) = &self.now else {
            map.insert(
                "mpris:trackid",
                object_path("/org/mpris/MediaPlayer2/TrackList/NoTrack"),
            );
            return map.to_variant();
        };
        map.insert("mpris:trackid", object_path(&self.track_id()));
        map.insert("xesam:title", now.title.to_variant());
        if let Some(artist) = &now.artist {
            let artists: Vec<&str> = values::split(artist).collect();
            map.insert("xesam:artist", artists.to_variant());
        }
        if let Some(album) = &now.album {
            map.insert("xesam:album", album.to_variant());
        }
        if let Some(duration) = now.duration_ms {
            map.insert("mpris:length", micros(duration).to_variant());
        }
        map.insert("xesam:url", gio::File::for_path(&now.path).uri().to_variant());
        if let Some((_, Some(url))) = &self.art {
            map.insert("mpris:artUrl", url.to_variant());
        }
        map.to_variant()
    }

    /// The `Player` property named `name`.
    fn property(&self, name: &str) -> Variant {
        let loaded = self.now.is_some();
        match name {
            "PlaybackStatus" => self.status().to_variant(),
            "Metadata" => self.metadata(),
            "Position" => micros(self.position_ms()).to_variant(),
            "Rate" | "MinimumRate" | "MaximumRate" | "Volume" => 1.0_f64.to_variant(),
            "CanGoNext" | "CanGoPrevious" => loaded.to_variant(),
            "CanSeek" => self
                .now
                .as_ref()
                .is_some_and(|now| now.duration_ms.is_some_and(|end| end > 0))
                .to_variant(),
            "CanPlay" | "CanPause" | "CanControl" => true.to_variant(),
            _ => ().to_variant(),
        }
    }
}

/// Has `listener` hear what the user asks of the system's controls, and puts
/// the player on the bus. That is done on GTK's thread, whose main context
/// answers the bus's calls: the app's code may run on another.
pub(crate) fn listen(listener: impl Fn(Remote) + Send + Sync + 'static) {
    *LISTENER.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(listener));
    glib::MainContext::default().invoke(|| {
        bus();
    });
}

/// Shows `now` as playing, or nothing.
pub(crate) fn show(now: Option<&NowPlaying>) {
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut changed = vec!["PlaybackStatus", "CanGoNext", "CanGoPrevious", "CanSeek"];
    let Some(now) = now else {
        if shown.now.take().is_some() {
            shown.art = None;
            changed.push("Metadata");
            properties_changed(&shown, &changed);
        }
        return;
    };
    let new_file = shown.art.as_ref().is_none_or(|(path, _)| *path != now.path);
    let reckoned = shown.position_ms();
    let seeked = !new_file && reckoned.abs_diff(now.position_ms) > SEEKED_MS;
    // The same file, written since: it is the track it was, and its
    // cover may be another.
    let rewritten = !new_file
        && shown
            .now
            .as_ref()
            .is_some_and(|last| last.modified_ns != now.modified_ns);
    if new_file {
        shown.track += 1;
    }
    if new_file || rewritten {
        shown.art_read += 1;
        shown.art = Some((now.path.clone(), None));
        write_artwork(now.path.clone(), shown.art_read);
    }
    let retold = shown.now.as_ref().is_none_or(|last| {
        new_file
            || rewritten
            || last.title != now.title
            || last.artist != now.artist
            || last.album != now.album
            || last.duration_ms != now.duration_ms
    });
    if retold {
        changed.push("Metadata");
    }
    shown.now = Some(now.clone());
    shown.at = Some(Instant::now());
    properties_changed(&shown, &changed);
    if seeked && let Some(Some(bus)) = BUS.get() {
        let sent = bus.emit_signal(
            None,
            OBJECT_PATH,
            PLAYER,
            "Seeked",
            Some(&(micros(now.position_ms),).to_variant()),
        );
        if let Err(error) = sent {
            log_error("Seeked", &error);
        }
    }
}

/// The bus, the player put on it the first time (on GTK's thread).
fn bus() -> Option<&'static DBusConnection> {
    BUS.get_or_init(|| match register() {
        Ok(bus) => Some(bus),
        Err(error) => {
            eprintln!("Media controls unavailable: {error}");
            None
        }
    })
    .as_ref()
}

fn register() -> Result<DBusConnection, glib::Error> {
    let bus = gio::bus_get_sync(BusType::Session, None::<&gio::Cancellable>)?;
    let node = DBusNodeInfo::for_xml(INTROSPECTION)?;
    for name in [ROOT, PLAYER] {
        let interface = node
            .lookup_interface(name)
            .expect("the introspection names both interfaces");
        // Kept for the process's life: the player goes with it.
        let _id = bus
            .register_object(OBJECT_PATH, &interface)
            .method_call(|_, _, _, interface, method, parameters, invocation| {
                call(interface.unwrap_or_default(), method, &parameters, invocation);
            })
            .property(|_, _, _, interface, name| {
                if interface == ROOT {
                    root_property(name)
                } else {
                    SHOWN
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .property(name)
                }
            })
            // Rate and Volume are writable by the specification; neither
            // changes here.
            .set_property(|_, _, _, _, _, _| true)
            .build()?;
    }
    own_name(&bus, BUS_NAME.to_owned());
    Ok(bus)
}

/// Owns `name`, or one of this process's own once another player holds it
/// (a second copy of the app).
fn own_name(bus: &DBusConnection, name: String) {
    let first = name == BUS_NAME;
    // Kept for the process's life: the name goes with it.
    let _owner = gio::bus_own_name_on_connection(
        bus,
        &name,
        BusNameOwnerFlags::DO_NOT_QUEUE,
        |_, _| {},
        move |bus, lost| {
            if first {
                own_name(&bus, format!("{lost}.instance{}", std::process::id()));
            } else {
                eprintln!("Media controls: the bus name {lost} is taken");
            }
        },
    );
}

fn root_property(name: &str) -> Variant {
    match name {
        "CanQuit" | "CanRaise" | "HasTrackList" => false.to_variant(),
        "Identity" => crate::settings::TITLE.to_variant(),
        // The desktop entry `nsh package` writes, `<id>.desktop`.
        "DesktopEntry" => crate::settings::APP_ID.to_variant(),
        "SupportedUriSchemes" | "SupportedMimeTypes" => Vec::<String>::new().to_variant(),
        _ => ().to_variant(),
    }
}

/// Answers the method `method` of `interface`.
fn call(interface: &str, method: &str, parameters: &Variant, invocation: DBusMethodInvocation) {
    let remote = if interface == PLAYER {
        match method {
            "Play" => Some(Remote::Play),
            "Pause" | "Stop" => Some(Remote::Pause),
            "PlayPause" => Some(Remote::Toggle),
            "Next" => Some(Remote::Next),
            "Previous" => Some(Remote::Previous),
            "Seek" => parameters.get::<(i64,)>().and_then(|(offset,)| seek_by(offset)),
            "SetPosition" => parameters
                .get::<(ObjectPath, i64)>()
                .and_then(|(track, position)| set_position(track.as_str(), position)),
            // OpenUri: the library plays its own files only; Raise and Quit
            // say they cannot (`CanRaise`, `CanQuit`).
            _ => None,
        }
    } else {
        None
    };
    if let Some(remote) = remote {
        heard(remote);
    }
    invocation.return_value(None);
}

/// A seek `offset` microseconds from where playback is; past the end is the
/// next track, as the specification says.
fn seek_by(offset: i64) -> Option<Remote> {
    let shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let now = shown.now.as_ref()?;
    let target = i64::try_from(shown.position_ms())
        .unwrap_or(i64::MAX)
        .saturating_add(offset / 1_000)
        .max(0);
    let target = u64::try_from(target).unwrap_or(0);
    match now.duration_ms {
        Some(end) if end > 0 && target >= end => Some(Remote::Next),
        _ => Some(Remote::Seek(target)),
    }
}

/// A seek to `position` microseconds of the track `track`; the specification
/// ignores one for another track or past its end.
fn set_position(track: &str, position: i64) -> Option<Remote> {
    let shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let now = shown.now.as_ref()?;
    let position = u64::try_from(position).ok()? / 1_000;
    if track != shown.track_id() || now.duration_ms.is_some_and(|end| position > end) {
        return None;
    }
    Some(Remote::Seek(position))
}

/// What the user asked, to whoever listens.
fn heard(remote: Remote) {
    if let Some(listener) = LISTENER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        listener(remote);
    }
}

/// Tells whoever watches the player that `names` changed.
fn properties_changed(shown: &Shown, names: &[&str]) {
    let Some(Some(bus)) = BUS.get() else { return };
    let changed: HashMap<&str, Variant> = names
        .iter()
        .map(|name| (*name, shown.property(name)))
        .collect();
    let sent = bus.emit_signal(
        None,
        OBJECT_PATH,
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        Some(&(PLAYER, changed, Vec::<String>::new()).to_variant()),
    );
    if let Err(error) = sent {
        log_error("PropertiesChanged", &error);
    }
}

/// Writes the artwork embedded in `path` where the controls read it, off the
/// UI thread, and shows it if the file still plays by then.
fn write_artwork(path: PathBuf, read: u64) {
    let spawned = std::thread::Builder::new()
        .name("media-artwork".to_owned())
        .spawn(move || {
            let url = match artwork(&path, read) {
                Ok(Some(url)) => url,
                Ok(None) => return,
                Err(error) => {
                    eprintln!("Media controls artwork: {error}");
                    return;
                }
            };
            let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
            if shown.art_read != read {
                return;
            }
            let Some((_, slot)) = shown.art.as_mut() else {
                return;
            };
            *slot = Some(url);
            properties_changed(&shown, &["Metadata"]);
        });
    if let Err(error) = spawned {
        eprintln!("Media controls artwork thread failed to start: {error}");
    }
}

/// The embedded cover of `path`, written to the cache as a file of its own
/// (a name per read, so that nothing that reads it shows a cached one), as
/// a `file://` URL. This process's earlier ones go, and those of copies
/// that ended.
fn artwork(path: &Path, read: u64) -> Result<Option<String>, String> {
    let Some(bytes) =
        crate::library::load_embedded_picture(path).map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let extension = match image::guess_format(&bytes) {
        Ok(image::ImageFormat::Png) => "png",
        Ok(image::ImageFormat::WebP) => "webp",
        _ => "jpg",
    };
    let dir = dirs::cache_dir()
        .ok_or("no cache directory")?
        .join("618player")
        .join("media");
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let prefix = format!("cover-{}-", std::process::id());
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            // This process's, and those of copies no longer running.
            let gone = name
                .strip_prefix("cover-")
                .and_then(|rest| rest.split('-').next())
                .is_some_and(|pid| !Path::new("/proc").join(pid).exists());
            if name.starts_with(&prefix) || gone {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let file = dir.join(format!("{prefix}{read}.{extension}"));
    std::fs::write(&file, &bytes).map_err(|error| error.to_string())?;
    Ok(Some(gio::File::for_path(&file).uri().to_string()))
}

fn object_path(path: &str) -> Variant {
    ObjectPath::try_from(path.to_owned())
        .expect("a valid object path")
        .to_variant()
}

/// `ms` in the microseconds MPRIS counts in.
fn micros(ms: u64) -> i64 {
    i64::try_from(ms.saturating_mul(1_000)).unwrap_or(i64::MAX)
}

fn log_error(what: &str, error: &glib::Error) {
    eprintln!("Media controls {what}: {error}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_artists_are_told_as_a_list_of_them() {
        let artists = |artist: &str| -> Vec<String> {
            let shown = Shown {
                now: Some(NowPlaying {
                    title: "Song".to_owned(),
                    artist: Some(artist.to_owned()),
                    album: None,
                    path: PathBuf::from("/music/song.flac"),
                    modified_ns: 0,
                    duration_ms: None,
                    position_ms: 0,
                    playing: false,
                    waiting: false,
                    credits: None,
                }),
                at: None,
                track: 1,
                art: None,
                art_read: 0,
            };
            let told: HashMap<String, Variant> = shown.metadata().get().unwrap();
            told["xesam:artist"].get().unwrap()
        };
        assert_eq!(artists("Björk; Sigur Rós"), ["Björk", "Sigur Rós"]);
        assert_eq!(artists("AC/DC"), ["AC/DC"]);
    }
}
