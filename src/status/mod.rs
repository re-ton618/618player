//! What other apps show of what plays: what the user chose of each
//! (Settings > Status), kept in a file of its own, and what is made of a
//! song by it. Nothing here speaks to any of them: that is
//! `platform::desktop`'s (`presence`, `vrchat`), and only while the user
//! has it on.

/// Declares what can be chosen of one thing: a line for each choice, in the
/// order Settings offers them, of its variant, its label and the slug the
/// file has for it.
macro_rules! choice {
    (
        $(#[$of:meta])*
        $name:ident {
            $( $(#[$one:meta])* $variant:ident: $label:literal, $slug:literal; )+
        }
    ) => {
        $(#[$of])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum $name {
            $( $(#[$one])* $variant, )+
        }

        impl $name {
            /// Every choice, in the order Settings offers them.
            pub(crate) const ALL: [Self; [$( $slug ),+].len()] = [$( Self::$variant, )+];

            #[cfg_attr(target_os = "android", allow(dead_code, reason = "no app shows a phone's music"))]
            pub(crate) const fn label(self) -> &'static str {
                match self {
                    $( Self::$variant => $label, )+
                }
            }

            const fn slug(self) -> &'static str {
                match self {
                    $( Self::$variant => $slug, )+
                }
            }

            fn from_slug(slug: &str) -> Option<Self> {
                Self::ALL.into_iter().find(|one| one.slug() == slug)
            }
        }
    };
}

#[cfg_attr(target_os = "android", allow(dead_code, reason = "Discord shows no phone's music"))]
pub(crate) mod discord;
#[cfg_attr(target_os = "android", allow(dead_code, reason = "VRChat shows no phone's music"))]
pub(crate) mod vrchat;

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::Duration;

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

choice! {
    /// How long a pause goes on being shown.
    Paused {
        /// Taken down at once.
        Hidden: "Hidden", "hidden";
        Briefly: "For 30 seconds", "briefly";
        /// Until something plays again.
        Kept: "Shown", "kept";
    }
}

impl Paused {
    /// How long a pause shows; none for as long as it lasts.
    #[cfg_attr(target_os = "android", allow(dead_code, reason = "no app shows a phone's music"))]
    pub(crate) const fn shows_for(self) -> Option<Duration> {
        match self {
            Self::Hidden => Some(Duration::ZERO),
            Self::Briefly => Some(Duration::from_secs(30)),
            Self::Kept => None,
        }
    }
}

/// What of a song only VRChat is told: gathered while that is on alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Credits {
    pub(crate) album_artist: Option<String>,
    pub(crate) genre: Option<String>,
    pub(crate) track_number: Option<u32>,
}

/// The file `name` of the app's settings.
fn choice_path(name: &str) -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player")
        .join(name)
}

/// What the user chose last of `app`, as `parse` reads it from the file
/// `name`, or the defaults.
fn saved<T: Default>(app: &str, name: &str, parse: impl FnOnce(&str) -> StoreResult<T>) -> T {
    let read = match fs::read_to_string(choice_path(name)) {
        Ok(contents) => parse(&contents),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error.into()),
    };
    read.unwrap_or_else(|error| {
        eprintln!("{app} preferences restore failed: {error}");
        T::default()
    })
}

/// Keeps `contents` in the file `name` for the next launch.
fn save(app: &str, name: &str, contents: &str) {
    let path = choice_path(name);
    let folder = path.parent().map_or(Ok(()), fs::create_dir_all);
    if let Err(error) = folder.and_then(|()| fs::write(&path, contents)) {
        eprintln!("{app} preferences save failed: {error}");
    }
}

/// The `key=value` lines of `contents`, whose first line is to be `header`.
fn choices<'t>(contents: &'t str, header: &str) -> StoreResult<impl Iterator<Item = (&'t str, &'t str)>> {
    let mut lines = contents.lines();
    if lines.next() != Some(header) {
        return Err(format!("no {header} file").into());
    }
    Ok(lines.filter_map(|line| line.split_once('=')))
}

/// Takes up what a line of a file says; the choice stays as it is when
/// that is nothing this version knows.
fn take_up<T>(choice: &mut T, read: Option<T>) {
    if let Some(read) = read {
        *choice = read;
    }
}

fn yes_or_no(value: &str) -> Option<bool> {
    value.parse().ok()
}
