//! The keys that work the workspace and the playback: what each does, the
//! presets they come in, and what the user changed of them, kept beside the
//! workspace as a few lines of text. A key of an action this version does
//! not know is passed over.
//!
//! A preset names its keys by layer, as window managers do by `$mod`: the
//! main layer is the user's choice ([`Base`]), so that no key is one the
//! window manager around the app takes.

use std::fs;
use std::path::{Path, PathBuf};

use nsh_core::keymap::Keystroke;
use nsh_core::platform::Os;

use super::{Effect, Model};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-keybinds-v1";
const FILE: &str = "618player/keybinds-v1.txt";

/// Shortcuts follow Apple's conventions here: `mod` is Command.
pub(super) const APPLE: bool = cfg!(target_vendor = "apple");
/// The system that keeps some keystrokes for itself.
pub(super) const OS: Os = if cfg!(target_os = "windows") {
    Os::Windows
} else if cfg!(target_os = "macos") {
    Os::MacOs
} else if cfg!(target_os = "android") {
    Os::Android
} else {
    Os::Linux
};

/// How far a press of a resizing key goes, in percent of the workspace.
pub(super) const STEPS: [u8; 3] = [2, 5, 10];
const DEFAULT_STEP: u8 = 5;

/// What the page of the keys lists an action under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Panes,
    Sizes,
    Tabs,
    Playback,
}

impl Section {
    pub(super) const ALL: [Self; 4] = [Self::Panes, Self::Sizes, Self::Tabs, Self::Playback];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Panes => "Panes",
            Self::Sizes => "Pane size",
            Self::Tabs => "Tabs",
            Self::Playback => "Playback",
        }
    }
}

struct Entry {
    slug: &'static str,
    label: &'static str,
    section: Section,
    /// Its keys in each preset, in the order of [`Preset::ALL`].
    keys: [&'static str; 3],
}

macro_rules! actions {
    ($($action:ident $slug:literal $label:literal $section:ident [$($keys:literal),+];)+) => {
        /// What a key does.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(super) enum Action {
            $($action,)+
        }

        impl Action {
            /// Every action, in the order the page of the keys lists them.
            pub(super) const ALL: &[Self] = &[$(Self::$action,)+];

            const fn entry(self) -> Entry {
                match self {
                    $(Self::$action => Entry {
                        slug: $slug,
                        label: $label,
                        section: Section::$section,
                        keys: [$($keys),+],
                    },)+
                }
            }
        }
    };
}

// `main`, `second` and `third` are the layers ([`written`]). The keys of a
// preset differ from the others' only where its namesake's do.
actions! {
    FocusLeft "focus-left" "Focus left" Panes ["main+left", "main+left", "main+h"];
    FocusDown "focus-down" "Focus down" Panes ["main+down", "main+down", "main+j"];
    FocusUp "focus-up" "Focus up" Panes ["main+up", "main+up", "main+k"];
    FocusRight "focus-right" "Focus right" Panes ["main+right", "main+right", "main+l"];
    SplitRight "split-right" "Split right" Panes ["main+enter", "main+h", "main+v"];
    SplitDown "split-down" "Split down" Panes ["second+enter", "main+v", "main+s"];
    SwapLeft "swap-left" "Swap pane left" Panes ["second+left", "second+left", "second+h"];
    SwapDown "swap-down" "Swap pane down" Panes ["second+down", "second+down", "second+j"];
    SwapUp "swap-up" "Swap pane up" Panes ["second+up", "second+up", "second+k"];
    SwapRight "swap-right" "Swap pane right" Panes ["second+right", "second+right", "second+l"];
    Turn "turn" "Side by side or stacked" Panes ["main+j", "main+e", "main+e"];
    Zoom "zoom" "Fill the workspace" Panes ["main+f", "main+f", "main+f"];
    Wider "wider" "Wider" Sizes ["main+=", "main+=", "main+="];
    Narrower "narrower" "Narrower" Sizes ["main+-", "main+-", "main+-"];
    Taller "taller" "Taller" Sizes ["second+=", "second+=", "second+="];
    Shorter "shorter" "Shorter" Sizes ["second+-", "second+-", "second+-"];
    CycleWidth "cycle-width" "A third, a half, two thirds" Sizes ["main+r", "main+r", "main+r"];
    Equalize "equalize" "All panes equal" Sizes ["main+b", "main+b", "main+b"];
    OpenView "open-view" "Open a view" Tabs ["main+t", "main+d", "main+t"];
    NextTab "next-tab" "Next tab" Tabs ["ctrl+tab", "ctrl+tab", "ctrl+tab"];
    PreviousTab "previous-tab" "Previous tab" Tabs
        ["ctrl+shift+tab", "ctrl+shift+tab", "ctrl+shift+tab"];
    CloseTab "close-tab" "Close tab" Tabs ["main+w", "second+q", "main+w"];
    TabLeft "tab-left" "Move tab left" Tabs ["third+left", "third+left", "third+h"];
    TabDown "tab-down" "Move tab down" Tabs ["third+down", "third+down", "third+j"];
    TabUp "tab-up" "Move tab up" Tabs ["third+up", "third+up", "third+k"];
    TabRight "tab-right" "Move tab right" Tabs ["third+right", "third+right", "third+l"];
    Search "search" "Search the library" Tabs ["mod+f", "mod+f", "mod+f"];
    PlayPause "play-pause" "Play or pause" Playback ["space", "space", "space"];
    NextTrack "next-track" "Next track" Playback ["mod+right", "mod+right", "mod+right"];
    PreviousTrack "previous-track" "Previous track" Playback ["mod+left", "mod+left", "mod+left"];
    SeekForward "seek-forward" "Forward 5 seconds" Playback
        ["shift+right", "shift+right", "shift+right"];
    SeekBackward "seek-backward" "Back 5 seconds" Playback
        ["shift+left", "shift+left", "shift+left"];
    VolumeUp "volume-up" "Volume up" Playback ["mod+up", "mod+up", "mod+up"];
    VolumeDown "volume-down" "Volume down" Playback ["mod+down", "mod+down", "mod+down"];
    Shuffle "shuffle" "Shuffle" Playback ["mod+s", "mod+s", "mod+s"];
    Repeat "repeat" "Repeat" Playback ["mod+r", "mod+r", "mod+r"];
    ShowPlaying "show-playing" "Show the playing song" Playback ["mod+l", "mod+l", "mod+l"];
    // Not `mod`: a Mac minimizes its windows with Command+M.
    MiniPlayer "mini-player" "Mini player" Playback ["ctrl+m", "ctrl+m", "ctrl+m"];
}

impl Action {
    pub(super) const fn label(self) -> &'static str {
        self.entry().label
    }

    pub(super) const fn section(self) -> Section {
        self.entry().section
    }

    pub(super) fn of(section: Section) -> impl Iterator<Item = Self> {
        Self::ALL
            .iter()
            .copied()
            .filter(move |action| action.section() == section)
    }

    fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|action| action.entry().slug == slug)
    }

    /// Whether a held key goes on doing it.
    pub(super) const fn repeats(self) -> bool {
        matches!(
            self,
            Self::Wider
                | Self::Narrower
                | Self::Taller
                | Self::Shorter
                | Self::SeekForward
                | Self::SeekBackward
                | Self::VolumeUp
                | Self::VolumeDown
        )
    }
}

/// The keys to start from: those of what the user tiles windows with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Preset {
    /// Omarchy's Hyprland: the arrows, J to turn a split.
    #[default]
    Omarchy,
    /// i3's: the arrows, H and V to split, E to turn a split, D to open.
    I3,
    /// Vim's directions, and its S and V to split.
    Vim,
}

impl Preset {
    pub(super) const ALL: [Self; 3] = [Self::Omarchy, Self::I3, Self::Vim];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Omarchy => "Omarchy",
            Self::I3 => "i3",
            Self::Vim => "Vim",
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Omarchy => "omarchy",
            Self::I3 => "i3",
            Self::Vim => "vim",
        }
    }
}

/// What is held for the main layer of a preset's keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Base {
    /// What a tiling window manager leaves to the apps.
    CtrlShift,
    /// One key less, where nothing around the app takes it.
    Alt,
}

impl Default for Base {
    /// Windows tiles with the Windows key alone, so Alt is free there.
    fn default() -> Self {
        if cfg!(target_os = "windows") {
            Self::Alt
        } else {
            Self::CtrlShift
        }
    }
}

impl Base {
    pub(super) const ALL: [Self; 2] = [Self::CtrlShift, Self::Alt];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::CtrlShift => "Ctrl+Shift",
            Self::Alt if APPLE => "Option",
            Self::Alt => "Alt",
        }
    }

    const fn keys(self) -> &'static str {
        match self {
            Self::CtrlShift => "ctrl+shift",
            Self::Alt => "alt",
        }
    }
}

/// The keystroke a preset names `keys` with `base` for its main layer.
fn written(keys: &str, base: Base) -> String {
    match keys.split_once('+') {
        Some(("main", key)) => format!("{}+{key}", base.keys()),
        Some(("second", key)) => format!("alt+shift+{key}"),
        Some(("third", key)) => format!("ctrl+alt+shift+{key}"),
        _ => keys.to_owned(),
    }
}

/// The user's keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Keybinds {
    pub(super) preset: Preset,
    pub(super) base: Base,
    /// How far a press of a resizing key goes, in percent.
    pub(super) step: u8,
    /// The actions whose keys the user changed, and to what: to none, for
    /// one that was turned off. No keystroke is there twice.
    changed: Vec<(Action, Option<Keystroke>)>,
}

impl Default for Keybinds {
    fn default() -> Self {
        Self {
            preset: Preset::default(),
            base: Base::default(),
            step: DEFAULT_STEP,
            changed: Vec::new(),
        }
    }
}

impl Keybinds {
    fn preset_keystroke(&self, action: Action) -> Option<Keystroke> {
        let keys = action.entry().keys[self.preset as usize];
        Keystroke::parse_with(&written(keys, self.base), APPLE).ok()
    }

    /// The keystroke of `action`: the user's, else the preset's unless the
    /// user gave that one to another action. None the system keeps for
    /// itself, which cannot be bound: another system's settings may have it.
    pub(super) fn keystroke(&self, action: Action) -> Option<Keystroke> {
        let changed = self.changed.iter().find(|(of, _)| *of == action);
        let keystroke = match changed {
            Some(&(_, keystroke)) => keystroke,
            None => self
                .preset_keystroke(action)
                .filter(|&preset| !self.changed.iter().any(|(_, own)| *own == Some(preset))),
        };
        keystroke.filter(|keystroke| keystroke.reserved(OS).is_none())
    }

    pub(super) fn is_changed(&self, action: Action) -> bool {
        self.changed.iter().any(|(of, _)| *of == action)
    }

    pub(super) fn any_changed(&self) -> bool {
        !self.changed.is_empty()
    }

    /// Gives `action` the keystroke, taking it from the action that has it,
    /// or turns it off.
    pub(super) fn bind(&mut self, action: Action, keystroke: Option<Keystroke>) {
        self.changed
            .retain(|(of, own)| *of != action && (own.is_none() || *own != keystroke));
        if keystroke.is_none() || keystroke != self.preset_keystroke(action) {
            self.changed.push((action, keystroke));
        }
    }

    fn text(&self) -> String {
        let mut text = format!(
            "{HEADER}\npreset={}\nmodifier={}\nstep={}\n",
            self.preset.slug(),
            self.base.keys(),
            self.step
        );
        for (action, keystroke) in &self.changed {
            let keys = keystroke.map_or_else(|| "none".to_owned(), |keys| keys.to_string());
            text.push_str(&format!("key={} {keys}\n", action.entry().slug));
        }
        text
    }

    fn parse(contents: &str) -> StoreResult<Self> {
        let mut lines = contents.lines();
        if lines.next() != Some(HEADER) {
            return Err("unknown keybinds header".into());
        }
        let mut keybinds = Self::default();
        let mut keys = Vec::new();
        for line in lines {
            match line.split_once('=') {
                Some(("preset", slug)) => {
                    keybinds.preset = Preset::ALL
                        .into_iter()
                        .find(|preset| preset.slug() == slug)
                        .ok_or("unknown preset")?;
                }
                Some(("modifier", held)) => {
                    keybinds.base = Base::ALL
                        .into_iter()
                        .find(|base| base.keys() == held)
                        .ok_or("unknown modifier")?;
                }
                Some(("step", percent)) => {
                    keybinds.step = percent
                        .parse()
                        .ok()
                        .filter(|step| STEPS.contains(step))
                        .ok_or("unknown step")?;
                }
                Some(("key", key)) => {
                    let (slug, keystroke) = key.split_once(' ').ok_or("a key without keys")?;
                    let keystroke = match keystroke {
                        "none" => None,
                        keys => Some(Keystroke::parse_with(keys, APPLE)?),
                    };
                    if let Some(action) = Action::from_slug(slug) {
                        keys.push((action, keystroke));
                    }
                }
                _ => {}
            }
        }
        // Once the preset is known, which some of them may be of.
        for (action, keystroke) in keys {
            keybinds.bind(action, keystroke);
        }
        Ok(keybinds)
    }
}

/// What the page of the keys asks for.
#[derive(Debug, Clone, Copy)]
pub(super) enum Message {
    PresetChosen(Preset),
    BaseChosen(Base),
    StepChosen(u8),
    /// The next keystroke is to be the action's.
    RebindPressed(Action),
    /// The action whose keystroke was waited for keeps the one it has.
    RebindCancelled,
    /// The action gets this keystroke, or none.
    Bound(Action, Option<Keystroke>),
    /// The action gets the preset's keystroke again.
    Reset(Action),
    AllReset,
}

pub(super) fn handle(model: &mut Model, message: Message) -> Vec<Effect> {
    let mut keybinds = model.keybinds.clone();
    model.rebinding = None;
    match message {
        Message::PresetChosen(preset) => keybinds.preset = preset,
        Message::BaseChosen(base) => keybinds.base = base,
        Message::StepChosen(step) => keybinds.step = step,
        Message::RebindPressed(action) => model.rebinding = Some(action),
        Message::RebindCancelled => {}
        Message::Bound(action, keystroke) => keybinds.bind(action, keystroke),
        Message::Reset(action) => keybinds.bind(action, keybinds.preset_keystroke(action)),
        Message::AllReset => keybinds.changed.clear(),
    }
    if keybinds == model.keybinds {
        return Vec::new();
    }
    model.keybinds = keybinds.clone();
    vec![Effect::SaveKeybinds(keybinds)]
}

/// The user's keys as they were kept, or the default ones.
pub(super) fn saved() -> Keybinds {
    match load_from(&choice_path()) {
        Ok(keybinds) => keybinds.unwrap_or_default(),
        Err(error) => {
            eprintln!("Keybinds restore failed: {error}");
            Keybinds::default()
        }
    }
}

/// Keeps `keybinds` for the next launch.
pub(super) fn save(keybinds: &Keybinds) {
    if let Err(error) = save_to(&choice_path(), keybinds) {
        eprintln!("Keybinds save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(FILE)
}

fn load_from(path: &Path) -> StoreResult<Option<Keybinds>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    Keybinds::parse(&contents).map(Some)
}

fn save_to(path: &Path, keybinds: &Keybinds) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, keybinds.text())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use tempfile::tempdir;

    use super::*;

    fn keys(text: &str) -> Option<Keystroke> {
        Some(Keystroke::parse_with(text, APPLE).unwrap())
    }

    #[test]
    fn every_preset_gives_each_action_a_key_of_its_own_no_system_keeps() {
        for (at, preset) in Preset::ALL.into_iter().enumerate() {
            assert_eq!(preset as usize, at);
            for base in Base::ALL {
                for apple in [false, true] {
                    let mut taken = HashSet::new();
                    for action in Action::ALL {
                        let keys = written(action.entry().keys[at], base);
                        let keystroke = Keystroke::parse_with(&keys, apple)
                            .unwrap_or_else(|error| panic!("{action:?}: {error}"));
                        for os in [Os::MacOs, Os::Windows, Os::Linux] {
                            let kept = keystroke.reserved(os);
                            assert!(kept.is_none(), "{keys} on {os:?}: {kept:?}");
                        }
                        assert!(taken.insert(keystroke), "{preset:?} has {keys} twice");
                    }
                }
            }
        }
    }

    #[test]
    fn slugs_name_one_action_each_and_every_one_is_listed() {
        let listed: Vec<_> = Section::ALL.into_iter().flat_map(Action::of).collect();
        assert_eq!(listed, Action::ALL);
        for &action in Action::ALL {
            assert_eq!(Action::from_slug(action.entry().slug), Some(action));
        }
    }

    #[test]
    fn a_keystroke_given_to_an_action_is_taken_from_the_one_that_had_it() {
        let mut keybinds = Keybinds {
            base: Base::CtrlShift,
            ..Keybinds::default()
        };
        let preset = keybinds.clone();
        assert_eq!(keybinds.keystroke(Action::Zoom), keys("ctrl+shift+f"));

        // From one that has it of the preset, which gets it back.
        keybinds.bind(Action::Turn, keys("ctrl+shift+f"));
        assert_eq!(keybinds.keystroke(Action::Turn), keys("ctrl+shift+f"));
        assert_eq!(keybinds.keystroke(Action::Zoom), None);
        assert!(!keybinds.is_changed(Action::Zoom));
        keybinds.bind(Action::Turn, keys("ctrl+shift+j"));
        assert_eq!(keybinds, preset);

        // From one the user gave it to.
        keybinds.bind(Action::Turn, keys("f6"));
        keybinds.bind(Action::Zoom, keys("f6"));
        assert_eq!(keybinds.keystroke(Action::Zoom), keys("f6"));
        assert_eq!(keybinds.keystroke(Action::Turn), keys("ctrl+shift+j"));

        // Two may be turned off at once, and the others change with the
        // preset and its modifier.
        keybinds.bind(Action::Wider, None);
        keybinds.bind(Action::Taller, None);
        keybinds.preset = Preset::Vim;
        keybinds.base = Base::Alt;
        assert_eq!(keybinds.keystroke(Action::Wider), None);
        assert_eq!(keybinds.keystroke(Action::Taller), None);
        assert_eq!(keybinds.keystroke(Action::Zoom), keys("f6"));
        assert_eq!(keybinds.keystroke(Action::FocusLeft), keys("alt+h"));
    }

    #[test]
    fn a_keystroke_the_system_keeps_binds_nothing() {
        let text = match OS {
            Os::MacOs => "cmd+q",
            _ => "alt+f4",
        };
        let file = format!("{HEADER}\nkey=zoom {text}\n");
        let keybinds = Keybinds::parse(&file).unwrap();
        assert_eq!(keybinds.keystroke(Action::Zoom), None);
    }

    #[test]
    fn a_rebind_is_waited_for_and_saved_once() {
        let mut model = Model::default();
        assert!(handle(&mut model, Message::RebindPressed(Action::Zoom)).is_empty());
        assert_eq!(model.rebinding, Some(Action::Zoom));
        assert!(handle(&mut model, Message::RebindCancelled).is_empty());
        assert_eq!(model.rebinding, None);

        handle(&mut model, Message::RebindPressed(Action::Zoom));
        let effects = handle(&mut model, Message::Bound(Action::Zoom, keys("f6")));
        assert_eq!(effects, [Effect::SaveKeybinds(model.keybinds.clone())]);
        assert_eq!(model.rebinding, None);
        assert!(handle(&mut model, Message::Bound(Action::Zoom, keys("f6"))).is_empty());

        handle(&mut model, Message::Reset(Action::Zoom));
        assert_eq!(model.keybinds, Keybinds::default());
    }

    #[test]
    fn the_keys_round_trip_and_a_new_file_is_the_default() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/keybinds.txt");
        assert_eq!(load_from(&path).unwrap(), None);

        let mut keybinds = Keybinds {
            preset: Preset::I3,
            base: Base::Alt,
            step: 10,
            ..Keybinds::default()
        };
        keybinds.bind(Action::PlayPause, keys("shift+space"));
        keybinds.bind(Action::Wider, keys("ctrl+alt+]"));
        keybinds.bind(Action::Narrower, None);
        save_to(&path, &keybinds).unwrap();
        assert_eq!(load_from(&path).unwrap(), Some(keybinds));
    }

    #[test]
    fn unknown_actions_are_passed_over_and_unknown_choices_are_not() {
        let parse = |line: &str| Keybinds::parse(&format!("{HEADER}\n{line}\n"));
        assert_eq!(parse("key=later-thing f6").unwrap(), Keybinds::default());
        assert_eq!(parse("later=thing").unwrap(), Keybinds::default());
        for bad in [
            "preset=emacs",
            "modifier=hyper",
            "step=0",
            "key=zoom",
            "key=zoom ctrl+nothing",
        ] {
            assert!(parse(bad).is_err(), "accepted {bad}");
        }
        assert!(Keybinds::parse("618player-keybinds-v9\n").is_err());
    }
}
