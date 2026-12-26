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
/// a few frames for the desktop to take it, and until it told of it.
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
        let density = if preferences.covers { Density::Detailed } else { Density::Compact };
        let rows = LEAST_ROWS * row_height(density);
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

    /// The least that Linux is told of a window that is `now` as large: none
    /// of a side that is no larger than its least. A tile may be smaller
    /// than that, and the window would tell its least all the same, and be
    /// cut off; so it is as small as the tile, and lays itself out for it.
    /// The price: a floating window that once stood at its least can be
    /// pulled below it, as the app is not told which of the two it is.
    #[cfg(target_os = "linux")]
    fn loosened(self, now: Size<Points>) -> Size<Points> {
        let side = |now: Points, least| if now > least { least } else { px(1.0) };
        size(side(now.width, self.least.width), side(now.height, self.least.height))
    }
}

/// The window, as it was last asked to be or told it is.
struct Held {
    frame: Frame,
    /// How tall it is: what it was last asked to be, until it tells better.
    /// It tells a while after it changed, and the frame may have changed
    /// again by then.
    tall: Points,
    /// How tall its user has it with the list.
    listed: Points,
}

impl Held {
    /// A window that opens, as tall as it is to be.
    fn new(frame: Frame, listed: Points) -> Self {
        Self { frame, tall: frame.height(listed), listed }
    }

    /// Holds the window to `frame` from now on, and gives how tall it is to
    /// be asked to be. None where it is so already, and where it is not as
    /// tall as it was to be: a desktop that tiles it decides that, or its
    /// user did.
    fn turn(&mut self, frame: Frame) -> Option<Points> {
        let before = std::mem::replace(&mut self.frame, frame).height(self.listed);
        let height = frame.height(self.listed);
        let asked = same(self.tall, before) && !same(self.tall, height);
        asked.then(|| {
            self.tall = height;
            height
        })
    }

    /// Takes the height it has for its user's wish, where it is one for the
    /// list, and gives it if it is another than before.
    fn wish(&mut self) -> Option<Points> {
        let Frame { least, listed, asks, .. } = self.frame;
        let wished = listed && !asks && (self.tall >= least.height || same(self.tall, least.height));
        (wished && self.listed != self.tall).then(|| {
            self.listed = self.tall;
            self.tall
        })
    }
}

/// Whether the two are one height: a display's scale rounds what a window
/// tells of itself.
fn same(one: Points, other: Points) -> bool {
    (one.0 - other.0).abs() < 1.0
}

fn frame(store: Store) -> Memo<Frame> {
    let asks = crate::ui::asked_height();
    store.select(move |model| Frame::of(&model.mini.preferences, model.dates, asks.get()))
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
    let listed = kept.map_or(settings::mini_default_size().height, px);
    let frame = frame(store);
    let held = Held::new(frame.get_untracked(), listed);
    // NSH opens it as tall as it was left, with the list or without.
    window.set_bounds(WindowFrame { height: Some(held.tall), ..WindowFrame::default() });
    let held = stored(held);
    let size = computed({
        let window = window.clone();
        move || window.state().map(|state| state.placement.bounds.size)
    });
    let keep_wish = move || {
        if let Some(height) = held.with(Held::wish) {
            let _ = Storage::set_item(LISTED_HEIGHT, height.0.to_string());
        }
    };
    let told = {
        #[cfg(target_os = "linux")]
        let window = window.clone();
        move |size: Size<Points>| {
            // Not as the frame changes: a new least has to reach the window
            // first, which grows by it.
            #[cfg(target_os = "linux")]
            window.set(least_size(held.with(|held| held.frame.loosened(size))));
            held.with(|held| held.tall = size.height);
            keep_wish();
        }
    };
    #[cfg(target_os = "linux")]
    let (owner, fixed) = (Owner::current(), stored(None::<Spawned<()>>));
    effect({
        #[cfg(target_os = "linux")]
        let told = told.clone();
        move || {
            let turned = held.with(|held| held.turn(frame.get()));
            let Some(height) = turned else { return keep_wish() };
            let now = size.get_untracked();
            #[cfg(target_os = "linux")]
            if now.is_some() {
                let told = told.clone();
                let ended = move || {
                    fixed.replace(None);
                    if let Some(size) = size.get_untracked() {
                        told(size);
                    }
                };
                let release = owner.run(|| fix(&window, ended));
                if let Some(earlier) = fixed.replace(Some(release)) {
                    earlier.cancel();
                }
            }
            window.set_bounds(WindowFrame {
                width: now.map(|size| size.width),
                height: Some(height),
                ..WindowFrame::default()
            });
        }
    });
    effect(move || {
        let Some(size) = size.get() else { return };
        // What it tells meanwhile is from before it was fixed, and another
        // least would have NSH fix it to that.
        #[cfg(target_os = "linux")]
        if fixed.with(|fixed| fixed.is_some()) {
            return;
        }
        told(size);
    });
}

/// Lets `window` have no size for a moment but the one it asks for next, and
/// calls `ended` after it: Hyprland makes a floating window as large as it
/// says it has to be, and not as it asks to be.
#[cfg(target_os = "linux")]
fn fix(window: &WindowRef, ended: impl FnOnce() + 'static) -> Spawned<()> {
    let resizable = |resizable| {
        let mut attributes = WindowAttributes::default();
        attributes.resizable = Some(resizable);
        attributes
    };
    window.set(resizable(false));
    let window = window.clone();
    set_timeout(FIXED, move || {
        window.set(resizable(true));
        ended();
    })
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
    fn a_window_without_the_list_is_as_tall_as_its_head_and_no_taller() {
        for text in [TextSize::Small, TextSize::Normal] {
            let head = px(head_height(text));
            let alone = of(&Preferences { text, ..without_list() }, 0.0);
            assert_eq!(alone.height(WITH_LIST), head);

            let listed = of(&Preferences { text, ..Preferences::default() }, 0.0);
            assert!(listed.least.height > head);
            assert_eq!(listed.height(WITH_LIST), WITH_LIST);
            assert_eq!(listed.height(head), listed.least.height);
        }
    }

    #[test]
    fn a_window_whose_list_goes_and_comes_back_is_as_tall_as_it_was() {
        let (listed, alone) = (of(&Preferences::default(), 0.0), of(&without_list(), 0.0));
        let mut held = Held::new(listed, WITH_LIST);
        assert_eq!(held.turn(alone), Some(alone.least.height));
        assert_eq!(held.wish(), None);
        assert_eq!(held.turn(listed), Some(WITH_LIST));
        assert_eq!(held.turn(listed), None);
    }

    #[test]
    fn a_window_shrinks_after_a_question_though_it_has_yet_to_tell_that_it_grew() {
        let asked = px(600.0);
        for preferences in [Preferences::default(), without_list()] {
            let (quiet, asks) = (of(&preferences, 0.0), of(&preferences, asked.0));
            let height = quiet.height(WITH_LIST);
            for tells in [false, true] {
                let mut held = Held::new(quiet, WITH_LIST);
                assert_eq!(held.turn(asks), Some(asked));
                if tells {
                    held.tall = asked;
                    assert_eq!(held.wish(), None);
                }
                assert_eq!(held.turn(quiet), Some(height));
                assert_eq!((held.wish(), held.listed), (None, WITH_LIST));
            }
        }
    }

    #[test]
    fn a_window_the_desktop_made_taller_is_left_so() {
        let (quiet, asks) = (of(&without_list(), 0.0), of(&without_list(), 300.0));
        let mut held = Held::new(quiet, WITH_LIST);
        held.tall = px(1000.0);
        assert_eq!(held.turn(asks), None);
        assert_eq!(held.turn(quiet), None);
        assert_eq!(held.listed, WITH_LIST);
    }

    #[test]
    fn the_least_height_is_a_wish_too_as_a_display_rounds_it() {
        let quiet = of(&Preferences::default(), 0.0);
        let rounded = quiet.least.height - px(0.2);
        let mut held = Held::new(quiet, WITH_LIST);
        held.tall = rounded;
        assert_eq!(held.wish(), Some(rounded));
        assert_eq!(held.turn(of(&Preferences::default(), 600.0)), Some(px(600.0)));
        assert_eq!(held.turn(quiet), Some(quiet.least.height));

        held.tall = quiet.least.height - px(1.0);
        assert_eq!(held.wish(), None);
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
