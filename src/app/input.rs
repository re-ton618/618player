//! The keyboard: binds the user's keys ([`super::keybinds`]), carries out
//! what they do, and tells which keystroke a key pressed on the page that
//! changes them is.

use nsh_core::element::Placement;
use nsh_core::geometry::{Axis, Points, Size};
use nsh_core::keymap::{Key, Keystroke, Modifiers, OverFocused, When};
use nsh_core::prelude::*;

use super::keybinds::{Action, APPLE, Section};
use super::store::Store;
use super::tabs::{Direction, Message as TabMessage, Tile};
use super::{Effect, Layout, Message, Model, mini};
use crate::ui::dialog_open;

/// How far a seeking key goes.
const SEEK_MS: u64 = 5_000;
/// How far a volume key goes, in percent.
const VOLUME_STEP: u8 = 5;

/// Where the view picked from the list a key opens goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Spot {
    /// The focused pane, as a tab.
    Tab,
    /// A pane of its own, the half on this side of the focused one.
    Aside(Placement),
}

/// Binds the user's keys for as long as the calling owner lives, again when
/// they change, and while they are heard ([`bound`]), those that do
/// something there ([`works`]).
pub(super) fn bind(store: Store) {
    let dialog = dialog_open();
    let phone = Layout::current() == Layout::Mobile;
    let keys = store.select(move |model| {
        (bound(model, dialog()), model.mini.shows(), model.keybinds.clone())
    });
    effect(move || {
        let (bound, mini, keybinds) = keys.get();
        if !bound {
            return;
        }
        for &action in Action::ALL {
            if !works(action, mini, phone) {
                continue;
            }
            let Some(keystroke) = keybinds.keystroke(action) else {
                continue;
            };
            let options = KeyOptions {
                when: when(keystroke),
                repeat: action.repeats(),
                // Space plays after a click on a row or a button too; one
                // the keyboard focused still takes it.
                over_focused: OverFocused::Pointer,
                ..KeyOptions::default()
            };
            on_key_with(&keystroke.to_string(), options, move |_| store.press(action));
        }
    });
}

/// Whether a key of `action` does anything: a phone has no mini player, and
/// in the mini player what the keys but the playback's work is out of sight.
fn works(action: Action, mini: bool, phone: bool) -> bool {
    if phone {
        action != Action::MiniPlayer
    } else {
        !mini || action.section() == Section::Playback
    }
}

/// Whether the user's keys do what they are for: not while the next
/// keystroke is to be one of them, nor while a `dialog` is open, which has
/// the keyboard to itself. An album or another list over the window is none.
fn bound(model: &Model, dialog: bool) -> bool {
    !dialog && model.rebinding().is_none()
}

/// Whether a text field that is typed in leaves the keystroke to the app.
/// What moves the caret, selects or types stays the field's; nsh counts
/// Ctrl+Tab and Alt with an arrow among those, which do nothing there (but
/// Option with one does on a Mac).
fn when(keystroke: Keystroke) -> When {
    let Modifiers { ctrl, alt, .. } = keystroke.modifiers;
    if (ctrl && keystroke.key == Key::Tab) || (alt && !APPLE) {
        When::Always
    } else {
        When::Auto
    }
}

/// The keystroke `event` is, as a binding of it would match: by the
/// character the key types without Shift. None for a modifier alone and
/// for a key no binding can name.
pub(super) fn heard(event: &KeyEvent) -> Option<Keystroke> {
    let modifiers = Modifiers {
        alt_graph: false,
        ..event.modifiers
    };
    // What Shift, Option or AltGr types is another character than the key's.
    let plain = !(modifiers.shift || modifiers.alt || event.modifiers.alt_graph);
    let mut typed = event.key.chars();
    let key = match (typed.next(), typed.next()) {
        (Some(' '), None) => "space".to_owned(),
        (Some(c), None) if c.is_ascii_alphabetic() || (plain && c.is_ascii_graphic()) => {
            c.to_string()
        }
        (Some(_), None) => key_of_code(&event.code)?,
        _ => event.key.to_string(),
    };
    let key = Keystroke::parse_with(&key, APPLE).ok()?.key;
    Some(Keystroke { modifiers, key })
}

/// What the key the DOM calls `code` types on the US layout.
fn key_of_code(code: &str) -> Option<String> {
    if let Some(key) = code
        .strip_prefix("Key")
        .or_else(|| code.strip_prefix("Digit"))
    {
        return Some(key.to_owned());
    }
    let key = match code {
        "Minus" => "-",
        "Equal" => "=",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Backslash" => "\\",
        "Semicolon" => ";",
        "Quote" => "'",
        "Backquote" => "`",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        _ => return None,
    };
    Some(key.to_owned())
}

/// What a key of `action` asks for: another message, or a tiling of the
/// panes.
enum Asked {
    Message(Message),
    Tabs(TabMessage),
    Tile(Tile),
    Pick(Spot),
    Search,
    Playing,
}

impl Model {
    /// What a key of `action` does, the workspace laid out as large as
    /// `area`.
    pub(super) fn key_pressed(&mut self, action: Action, area: Size<Points>) -> Vec<Effect> {
        use Placement::{Bottom, Left, Right, Top};

        let step = f32::from(self.keybinds.step) / 100.0;
        let resize = |axis, by| Asked::Tile(Tile::Resize { axis, by });
        let position = self.playback.position_ms();
        let volume = self.playback.volume();
        let asked = match action {
            Action::FocusLeft => Asked::Tile(Tile::Focus(Left)),
            Action::FocusDown => Asked::Tile(Tile::Focus(Bottom)),
            Action::FocusUp => Asked::Tile(Tile::Focus(Top)),
            Action::FocusRight => Asked::Tile(Tile::Focus(Right)),
            Action::SplitRight => Asked::Pick(Spot::Aside(Right)),
            Action::SplitDown => Asked::Pick(Spot::Aside(Bottom)),
            Action::SwapLeft => Asked::Tile(Tile::Swap(Left)),
            Action::SwapDown => Asked::Tile(Tile::Swap(Bottom)),
            Action::SwapUp => Asked::Tile(Tile::Swap(Top)),
            Action::SwapRight => Asked::Tile(Tile::Swap(Right)),
            Action::Turn => Asked::Tile(Tile::Turn),
            Action::Zoom => Asked::Tile(Tile::Zoom),
            Action::Wider => resize(Axis::Horizontal, step),
            Action::Narrower => resize(Axis::Horizontal, -step),
            Action::Taller => resize(Axis::Vertical, step),
            Action::Shorter => resize(Axis::Vertical, -step),
            Action::CycleWidth => Asked::Tile(Tile::CycleWidth),
            Action::Equalize => Asked::Tile(Tile::Equalize),
            Action::OpenView => Asked::Pick(Spot::Tab),
            Action::NextTab => Asked::Tabs(TabMessage::Cycle(Direction::Forward)),
            Action::PreviousTab => Asked::Tabs(TabMessage::Cycle(Direction::Backward)),
            Action::CloseTab => Asked::Tabs(TabMessage::CloseActive),
            Action::TabLeft => Asked::Tile(Tile::MoveTab(Left)),
            Action::TabDown => Asked::Tile(Tile::MoveTab(Bottom)),
            Action::TabUp => Asked::Tile(Tile::MoveTab(Top)),
            Action::TabRight => Asked::Tile(Tile::MoveTab(Right)),
            Action::PlayPause => Asked::Message(Message::PlayPausePressed),
            Action::NextTrack => Asked::Message(Message::NextPressed),
            Action::PreviousTrack => Asked::Message(Message::PreviousPressed),
            Action::SeekForward => Asked::Message(Message::PositionChanged(position + SEEK_MS)),
            Action::SeekBackward => {
                Asked::Message(Message::PositionChanged(position.saturating_sub(SEEK_MS)))
            }
            Action::VolumeUp => {
                Asked::Message(Message::VolumeChanged((volume + VOLUME_STEP).min(100)))
            }
            Action::VolumeDown => {
                Asked::Message(Message::VolumeChanged(volume.saturating_sub(VOLUME_STEP)))
            }
            Action::Shuffle => Asked::Message(Message::ShufflePressed),
            Action::Repeat => Asked::Message(Message::RepeatPressed),
            Action::MiniPlayer => Asked::Message(Message::Mini(mini::Message::Toggled)),
            Action::Search => Asked::Search,
            Action::ShowPlaying => Asked::Playing,
        };
        match asked {
            Asked::Message(message) => self.handle(message),
            Asked::Tabs(message) => self.arranged_by_key(message),
            Asked::Tile(tile) => self.arranged_by_key(TabMessage::Tile { tile, area }),
            Asked::Pick(spot) => {
                self.opening = Some(spot);
                Vec::new()
            }
            Asked::Search => vec![Effect::FocusSearch],
            Asked::Playing => super::jump::to_playing(self),
        }
    }

    /// Opens the view picked where the key that asked for it said.
    pub(super) fn view_picked(
        &mut self,
        kind: super::tabs::Kind,
        area: Size<Points>,
    ) -> Vec<Effect> {
        let message = match (self.opening.take(), self.tabs.focus()) {
            (Some(Spot::Aside(side)), _) => TabMessage::OpenAside { kind, side, area },
            (_, Some(beside)) => TabMessage::OpenBeside { kind, beside },
            (_, None) => TabMessage::Open(kind),
        };
        self.arranged_by_key(message)
    }

    /// Rearranges the workspace and gives the focused pane the keyboard: it
    /// may be in the search, or in a pane that is no longer the focused one.
    /// The pane shows that it is, unless it only went on to its next tab.
    pub(super) fn arranged_by_key(&mut self, message: TabMessage) -> Vec<Effect> {
        let within = matches!(message, TabMessage::Cycle(_));
        let mut effects = self.arrange(message);
        if let Some(kind) = self.tabs.focus() {
            effects.push(Effect::FocusPane(kind));
            if !within {
                effects.push(Effect::LightPane(kind));
            }
        }
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::super::tabs::Kind;
    use super::super::{tab_store, update};
    use super::*;
    use crate::library::{LibraryEvent, test_track};

    fn event(key: &str, code: &str, held: &str) -> KeyEvent {
        let mut event = KeyEvent::default();
        event.key = key.to_owned().into();
        event.code = code.to_owned().into();
        event.modifiers = Modifiers {
            ctrl: held.contains('c'),
            alt: held.contains('a'),
            shift: held.contains('s'),
            cmd: held.contains('m'),
            alt_graph: held.contains('g'),
        };
        event
    }

    #[test]
    fn a_pressed_key_is_the_keystroke_a_binding_matches() {
        for (key, code, held, keystroke) in [
            ("W", "KeyW", "cs", "ctrl+shift+w"),
            ("ArrowLeft", "ArrowLeft", "cas", "ctrl+alt+shift+left"),
            ("Enter", "NumpadEnter", "a", "alt+enter"),
            (" ", "Space", "", "space"),
            ("F6", "F6", "", "f6"),
            ("=", "Equal", "c", "ctrl+="),
            // What Shift and Option type is not what the key is.
            ("+", "Equal", "as", "alt+shift+="),
            ("\"", "Digit2", "s", "shift+2"),
            ("å", "KeyA", "a", "alt+a"),
            ("ф", "KeyA", "c", "ctrl+a"),
            // By what the layout types, not where the key is.
            ("z", "KeyY", "c", "ctrl+z"),
        ] {
            let expected = Keystroke::parse_with(keystroke, false).unwrap();
            assert_eq!(heard(&event(key, code, held)), Some(expected), "{keystroke}");
        }
        for (key, code) in [
            ("Shift", "ShiftLeft"),
            ("Control", "ControlLeft"),
            ("Dead", "Quote"),
            ("Unidentified", ""),
            ("é", ""),
        ] {
            assert_eq!(heard(&event(key, code, "s")), None, "{key}");
        }
    }

    #[test]
    fn a_text_field_keeps_what_moves_its_caret() {
        let fires = |keys: &str| when(Keystroke::parse_with(keys, false).unwrap());
        for own in ["ctrl+shift+left", "shift+right", "ctrl+left", "space"] {
            assert_eq!(fires(own), When::Auto, "{own}");
        }
        assert_eq!(fires("ctrl+tab"), When::Always);
        if !APPLE {
            assert_eq!(fires("alt+left"), When::Always);
        }
    }

    #[test]
    fn a_dialog_has_the_keyboard_to_itself_and_an_open_album_does_not() {
        let mut model = Model::default();
        let track = test_track(1, "/music/1.flac".into(), Some("Album"));
        let identity = track.album_identity().to_owned();
        let _ = update(&mut model, Message::LibraryEvent(LibraryEvent::Loaded(vec![track])));
        assert!(bound(&model, false));
        assert!(!bound(&model, true));

        let _ = update(&mut model, Message::AlbumPressed(identity.into()));
        assert!(model.albums.opened().is_some());
        assert!(bound(&model, false));
        // A dialog over that, as its songs' tag editor is.
        assert!(!bound(&model, true));
    }

    #[test]
    fn the_mini_player_has_the_playbacks_keys_and_the_way_back_and_a_phone_has_none_to_it() {
        for action in [Action::MiniPlayer, Action::PlayPause] {
            assert!(works(action, true, false) && works(action, false, false), "{action:?}");
        }
        for action in [Action::Search, Action::CloseTab] {
            assert!(!works(action, true, false) && works(action, false, false), "{action:?}");
            assert!(works(action, false, true), "{action:?}");
        }
        assert!(!works(Action::MiniPlayer, false, true));
    }

    fn pressed(model: &mut Model, action: Action) -> Vec<Effect> {
        let area = Size::new(px(1_000.0), px(800.0));
        update(model, Message::KeyPressed { action, area })
    }

    fn picked(model: &mut Model, kind: Kind) -> Vec<Effect> {
        let area = Size::new(px(1_000.0), px(800.0));
        update(model, Message::ViewPicked { kind, area })
    }

    #[test]
    fn a_split_asks_which_view_goes_in_it_and_the_view_gets_the_keyboard() {
        let mut model = Model::default();
        assert!(pressed(&mut model, Action::SplitDown).is_empty());
        assert_eq!(model.opening, Some(Spot::Aside(Placement::Bottom)));

        let effects = picked(&mut model, Kind::Queue);
        assert_eq!(model.opening, None);
        assert_eq!(model.tabs.focus(), Some(Kind::Queue));
        assert!(effects.contains(&Effect::FocusPane(Kind::Queue)));
        let layout = tab_store::text(&model.tabs);
        assert!(layout.contains("v(t(visualizer*),t(queue*))"), "{layout}");
        assert!(effects.contains(&Effect::SaveWorkspace(layout)));

        // As a tab, in the pane the keyboard is on.
        pressed(&mut model, Action::OpenView);
        picked(&mut model, Kind::Stats);
        let layout = tab_store::text(&model.tabs);
        assert!(layout.contains("t(queue,stats*)"), "{layout}");
    }

    #[test]
    fn a_resizing_key_goes_the_step_the_user_chose() {
        let mut model = Model::default();
        for (step, width) in [(5, 680), (10, 780), (2, 800)] {
            model.keybinds.step = step;
            pressed(&mut model, Action::Wider);
            let layout = tab_store::text(&model.tabs);
            assert!(layout.contains(&format!("t(visualizer*):{width},")), "{layout}");
        }
    }

    #[test]
    fn a_zoomed_pane_is_told_when_it_is_and_when_it_no_longer_is() {
        let zooms = |effects: Vec<Effect>| {
            effects.into_iter().find_map(|effect| match effect {
                Effect::ZoomPane(pane) => Some(pane),
                _ => None,
            })
        };
        let mut model = Model::default();
        assert!(matches!(zooms(pressed(&mut model, Action::Zoom)), Some(Some(_))));
        assert_eq!(zooms(pressed(&mut model, Action::FocusRight)), Some(None));
        assert_eq!(zooms(pressed(&mut model, Action::FocusLeft)), None);
    }

    #[test]
    fn only_a_key_that_works_the_panes_lights_one() {
        let lights = |model: &mut Model, message| {
            update(model, message)
                .iter()
                .any(|effect| matches!(effect, Effect::LightPane(_)))
        };
        let key = |action| Message::KeyPressed {
            action,
            area: Size::new(px(1_000.0), px(800.0)),
        };
        let mut model = Model::default();
        for action in [
            Action::FocusRight,
            Action::Wider,
            Action::SwapLeft,
            Action::Zoom,
            Action::CloseTab,
        ] {
            assert!(lights(&mut model, key(action)), "{action:?}");
        }
        for action in [Action::NextTab, Action::VolumeUp, Action::Shuffle, Action::Search] {
            assert!(!lights(&mut model, key(action)), "{action:?}");
        }
        // The pointer coming over a pane, or a press in it.
        let pointed = Message::Tabs(TabMessage::Focus(Kind::Visualizer));
        assert!(!lights(&mut model, pointed));
    }

    #[test]
    fn the_volume_keys_stop_at_the_ends() {
        let mut model = Model::default();
        for (from, action, to) in [
            (98, Action::VolumeUp, 100),
            (40, Action::VolumeUp, 45),
            (3, Action::VolumeDown, 0),
        ] {
            model.playback.set_volume(from);
            pressed(&mut model, action);
            assert_eq!(model.playback.volume(), to);
        }
    }
}
