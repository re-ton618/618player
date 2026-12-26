//! How large the mini player's window is, and how high it floats: what the
//! user's choices make of it ([`Frame`]), and the window that is held to it
//! ([`hold`]). Its place, its width and its height are NSH's to keep
//! (`restore_bounds`), but not the height it has with the list, which it is
//! to have again once a list that was hidden shows.

#[cfg(target_os = "linux")]
use std::time::Duration;

use nsh_core::desktop::{WindowAttributes, WindowFrame, WindowLevel};
use nsh_core::element::desktop::current_window;
#[cfg(target_os = "linux")]
use nsh_core::element::desktop::WindowRef;
use nsh_core::prelude::*;
use nsh_core::storage::Storage;

use super::list::least_width;
use super::top::{head_height, row};
use crate::app::dates;
use crate::app::lists::Density;
use crate::app::mini::Preferences;
use crate::app::store::Store;
use crate::app::view::track_rows::row_height;
use crate::settings;

/// The rows of the list that show at least.
const LEAST_ROWS: f32 = 3.0;
/// Where the height with the list is kept, beside NSH's own bounds.
const LISTED_HEIGHT: &str = "mini.listed-height";
/// How long a window can have no other size than the app gives it ([`fix`]):
/// a few frames, for the desktop to take it.
#[cfg(target_os = "linux")]
const FIXED: Duration = Duration::from_millis(200);

/// What the mini player's window is to be.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    /// The least it is wide and tall.
    least: Size<Points>,
    /// It has the list, and is as tall as the user likes. Without, it is no
    /// taller than the least.
    listed: bool,
    /// It is asked something, which it may have grown for.
    asks: bool,
    level: WindowLevel,
}

impl Frame {
    /// `asked` is how tall the window has to be for what the user is asked
    /// in it, 0 while that is nothing.
    fn of(preferences: &Preferences, dates: dates::Format, asked: f32) -> Self {
        let head = head_height(preferences.text);
        let rows = LEAST_ROWS * row_height(Density::Detailed);
        let shown = if preferences.list { head + rows } else { head };
        // Linux has no way for a window to ask for it.
        let floats = cfg!(target_os = "windows") && preferences.on_top;
        Self {
            least: size(px(least_width(preferences, dates)), px(shown.max(asked).ceil())),
            listed: preferences.list,
            asks: asked > 0.0,
            level: if floats { WindowLevel::Floating } else { WindowLevel::Normal },
        }
    }

    /// How tall the window is to be, whose user has it `listed` tall with
    /// the list.
    fn height(self, listed: Points) -> Points {
        if self.listed { listed.max(self.least.height) } else { self.least.height }
    }

    /// How tall a window that was held to `before` and is `now` tall is to
    /// be made. None where it is so already, and where it is not as tall as
    /// it was to be: a desktop that tiles it decides that, or its user did.
    fn change(self, before: Self, now: Points, listed: Points) -> Option<Points> {
        let height = self.height(listed);
        (same(now, before.height(listed)) && !same(now, height)).then_some(height)
    }

    /// The least that Linux is told of a window that is `now` as large: none
    /// of a side that is no larger than its least. A tile may be smaller
    /// than that, and the window would tell its least all the same, and be
    /// cut off; so it is as small as the tile, and lays itself out for it.
    #[cfg(target_os = "linux")]
    fn loosened(self, now: Size<Points>) -> Size<Points> {
        let side = |now: Points, least| if now > least { least } else { px(1.0) };
        size(side(now.width, self.least.width), side(now.height, self.least.height))
    }

    /// Whether a window that is `now` tall is so by its user's wish, for the
    /// list.
    fn is_wish(self, now: Points) -> bool {
        self.listed && !self.asks && now >= self.least.height
    }
}

/// Whether the two are one height: a display's scale rounds what a window
/// tells of itself.
fn same(one: Points, other: Points) -> bool {
    (one.0 - other.0).abs() < 1.0
}

fn frame(store: Store) -> Memo<Frame> {
    store.select(|model| Frame::of(&model.mini.preferences, model.dates, 0.0))
}

/// The window's attributes, as the user's choices change them.
pub(crate) fn attributes(store: Store) -> impl Fn() -> WindowAttributes + 'static {
    let frame = frame(store);
    let bar = store.select(|model| row(model.mini.preferences.text));
    move || {
        let Frame { least, listed, level, .. } = frame.get();
        settings::mini_attributes(least, (!listed).then_some(least.height), level, bar.get())
    }
}

/// Holds the window, whose content calls this as it opens, to the height the
/// user's choices make it, and keeps the one it has with the list.
pub(super) fn hold(store: Store) {
    let window = current_window();
    let kept = Storage::get_item(LISTED_HEIGHT).and_then(|height| height.parse().ok());
    let listed = stored(kept.map_or(settings::mini_default_size().height, px));
    let frame = frame(store);
    let held = stored(frame.get_untracked());
    // NSH opens it as tall as it was left, with the list or without.
    window.set_bounds(WindowFrame {
        height: Some(held.get().height(listed.get())),
        ..WindowFrame::default()
    });
    let size = computed({
        let window = window.clone();
        move || window.state().map(|state| state.placement.bounds.size)
    });
    #[cfg(target_os = "linux")]
    let owner = Owner::current();
    effect(move || {
        let (frame, Some(size)) = (frame.get(), size.get()) else { return };
        let before = held.replace(frame);
        #[cfg(target_os = "linux")]
        if before == frame {
            window.set(least_size(frame.loosened(size)));
        }
        if let Some(height) = frame.change(before, size.height, listed.get()) {
            #[cfg(target_os = "linux")]
            owner.run(|| fix(&window));
            window.set_bounds(WindowFrame {
                width: Some(size.width),
                height: Some(height),
                ..WindowFrame::default()
            });
        } else if frame.is_wish(size.height) && listed.replace(size.height) != size.height {
            let _ = Storage::set_item(LISTED_HEIGHT, size.height.0.to_string());
        }
    });
}

/// Lets `window` have no size for a moment but the one it asks for next:
/// Hyprland makes a floating window as large as it says it has to be, and
/// not as it asks to be.
#[cfg(target_os = "linux")]
fn fix(window: &WindowRef) {
    let resizable = |resizable| {
        let mut attributes = WindowAttributes::default();
        attributes.resizable = Some(resizable);
        attributes
    };
    window.set(resizable(false));
    let window = window.clone();
    set_timeout(FIXED, move || window.set(resizable(true)));
}

#[cfg(target_os = "linux")]
fn least_size(least: Size<Points>) -> WindowAttributes {
    let mut attributes = WindowAttributes::default();
    attributes.min_size = Some(Some(least));
    attributes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::mini::TextSize;

    const WITH_LIST: Points = px(480.0);

    fn of(preferences: &Preferences, asked: f32) -> Frame {
        Frame::of(preferences, dates::Format::default(), asked)
    }

    fn without_list() -> Preferences {
        Preferences { list: false, ..Preferences::default() }
    }

    #[test]
    fn the_least_width_is_what_the_columns_need_with_each_of_them_on_and_off() {
        let dates = dates::Format::default();
        for chosen in 0..1_u32 << Preferences::OFFERED.len() {
            for covers in [false, true] {
                let columns = Preferences::OFFERED.into_iter().enumerate();
                let preferences = Preferences {
                    columns: columns.filter(|(at, _)| chosen >> at & 1 == 1).map(|(_, column)| column).collect(),
                    covers,
                    ..Preferences::default()
                };
                let least = of(&preferences, 0.0).least;
                assert_eq!(least.width, px(least_width(&preferences, dates)));
                assert_eq!(least.height, of(&Preferences::default(), 0.0).least.height);
            }
        }
    }

    #[test]
    fn a_window_without_the_list_is_as_tall_as_its_head_and_no_taller() {
        for text in [TextSize::Small, TextSize::Normal] {
            let head = px(head_height(text));
            let alone = of(&Preferences { text, ..without_list() }, 0.0);
            assert_eq!(alone.height(WITH_LIST), head);
            assert!(!alone.is_wish(WITH_LIST));

            let listed = of(&Preferences { text, ..Preferences::default() }, 0.0);
            assert!(listed.least.height > head);
            assert_eq!(listed.height(WITH_LIST), WITH_LIST);
            assert_eq!(listed.height(head), listed.least.height);
        }
    }

    #[test]
    fn a_window_whose_list_goes_and_comes_back_is_as_tall_as_it_was() {
        let (listed, alone) = (of(&Preferences::default(), 0.0), of(&without_list(), 0.0));
        assert_eq!(alone.change(listed, WITH_LIST, WITH_LIST), Some(alone.least.height));
        // It has yet to grow: that is not what its user wants it to be.
        assert!(!listed.is_wish(alone.least.height));
        assert_eq!(listed.change(alone, alone.least.height, WITH_LIST), Some(WITH_LIST));
        assert_eq!(listed.change(listed, WITH_LIST, WITH_LIST), None);
    }

    #[test]
    fn a_window_that_grew_for_a_question_shrinks_after_it() {
        let asked = 600.0;
        for preferences in [Preferences::default(), without_list()] {
            let (quiet, asks) = (of(&preferences, 0.0), of(&preferences, asked));
            let height = quiet.height(WITH_LIST);
            assert_eq!(asks.change(quiet, height, WITH_LIST), Some(px(asked)));
            assert!(!asks.is_wish(px(asked)));
            assert_eq!(quiet.change(asks, px(asked), WITH_LIST), Some(height));
        }
    }

    #[test]
    fn a_window_the_desktop_made_taller_is_left_so() {
        let tile = px(1000.0);
        let (quiet, asks) = (of(&without_list(), 0.0), of(&without_list(), 300.0));
        assert_eq!(asks.change(quiet, tile, WITH_LIST), None);
        assert_eq!(quiet.change(asks, tile, WITH_LIST), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_window_at_its_least_may_follow_a_tile_below_it() {
        let frame = of(&Preferences::default(), 0.0);
        let Size { width, height } = frame.least;
        let larger = size(width + px(1.0), height + px(1.0));
        assert_eq!(frame.loosened(larger), frame.least);
        assert_eq!(frame.loosened(size(width, larger.height)), size(px(1.0), height));
        assert_eq!(frame.loosened(size(larger.width, height)), size(width, px(1.0)));
    }

    #[test]
    fn it_floats_over_the_others_on_windows_alone_and_only_while_chosen() {
        let level = |on_top| of(&Preferences { on_top, ..Preferences::default() }, 0.0).level;
        assert_eq!(level(true) == WindowLevel::Floating, cfg!(target_os = "windows"));
        assert_eq!(level(false), WindowLevel::Normal);
    }
}
