//! A panel over the window: in its middle over a backdrop, clear of the
//! window's edges and of a phone's keyboard, closed by Escape and by a
//! press outside it.

use nsh_base::{button, dialog, theme};
use nsh_core::element::Dialog;
use nsh_core::prelude::*;

use super::{close_menu, tracked_dialog};

/// How far a panel stays from the window's edges; less in a window as
/// narrow as a phone's.
const PANEL_MARGIN: f32 = 32.0;
const NARROW_PANEL_MARGIN: f32 = 8.0;
const NARROW_WINDOW: f32 = 600.0;
/// A panel is no lower than this for a keyboard: in a phone held on its
/// side one leaves too little, and covers the end of the panel instead.
const LEAST_DOWN: f32 = 200.0;
/// What the window shows through the backdrop.
const BACKDROP_OPACITY: f32 = 0.6;

/// What the content of a [`window_panel`] is laid out by.
pub(crate) struct PanelFit {
    /// How wide the panel is and how tall it may be: the most it was
    /// given, or what the window has room for within its margins where
    /// that is less.
    pub(crate) width: Memo<f32>,
    pub(crate) height: Memo<f32>,
    /// The window is laid out, and as narrow as a phone's.
    pub(crate) narrow: Memo<bool>,
}

/// A dialog in the window's middle, over a backdrop. `content` makes it,
/// told the room it has: `most` (across, then down) or, once the window is
/// laid out, what that has room for where it is less. Escape and a press
/// outside it `close` it; `labels` name the dialog and what closes it.
pub(crate) fn window_panel(
    labels: (&'static str, &'static str),
    close: impl Fn() + Copy + 'static,
    most: (f32, f32),
    content: impl FnOnce(PanelFit) -> View,
) -> impl IntoElement {
    panel_in(tracked_dialog(), labels, close, close, most, content)
}

/// A [`window_panel`] that has a say in whether it closes: Escape, and a
/// phone's Back, `leave` it, and a press outside does `press_outside`.
pub(crate) fn kept_panel(
    labels: (&'static str, &'static str),
    leave: impl Fn() + Copy + 'static,
    press_outside: impl Fn() + Copy + 'static,
    most: (f32, f32),
    content: impl FnOnce(PanelFit) -> View,
) -> impl IntoElement {
    panel_in(tracked_dialog(), labels, leave, press_outside, most, content)
}

/// A list that opens as a [`window_panel`] does, but is browsed and no
/// dialog: the app's keys go on working. Escape, and a phone's Back, `leave` rather than
/// close it: there may be something in it to leave first.
pub(crate) fn window_view(
    labels: (&'static str, &'static str),
    leave: impl Fn() + Copy + 'static,
    close: impl Fn() + Copy + 'static,
    most: (f32, f32),
    content: impl FnOnce(PanelFit) -> View,
) -> impl IntoElement {
    panel_in(dialog(), labels, leave, close, most, content)
}

fn panel_in(
    dialog: Dialog,
    labels: (&'static str, &'static str),
    leave: impl Fn() + Copy + 'static,
    close: impl Fn() + Copy + 'static,
    most: (f32, f32),
    content: impl FnOnce(PanelFit) -> View,
) -> impl IntoElement {
    let (label, close_label) = labels;
    let (most_across, most_down) = most;
    // The room the window has, once it is laid out.
    let room = signal((0.0f32, 0.0f32));
    let width = computed(move || {
        let (across, _) = room.get();
        fit(across, across, most_across)
    });
    let lifted = computed(move || {
        let (across, down) = room.get();
        lift(keyboard_height().0, across, down)
    });
    let height = computed(move || {
        let (across, down) = room.get();
        fit(down - lifted.get(), across, most_down)
    });
    let narrow = computed(move || {
        let (across, _) = room.get();
        across > 0.0 && across < NARROW_WINDOW
    });
    let panel = content(PanelFit {
        width,
        height,
        narrow,
    });

    dialog
        .animation(ModalAnimation::Fade)
        .label(label)
        // With a menu open in it, a phone's Back is the menu's: the panel
        // goes when it is taken off, not by the system closing it first.
        .close_on_escape(false)
        .on_cancel(move || {
            if !close_menu() {
                leave();
            }
        })
        .child(
            view()
                .flex_1()
                .w_full()
                .h_full()
                .items_center()
                .justify_center()
                .pb(move || px(lifted.get()))
                .on_layout(move |frame: &Bounds<Points>| {
                    room.set((frame.size.width.0, frame.size.height.0));
                })
                .child(
                    button()
                        .absolute()
                        .top(px(0.0))
                        .bottom(px(0.0))
                        .left(px(0.0))
                        .right(px(0.0))
                        .bg(move || theme().background.opacity(BACKDROP_OPACITY))
                        .accessibility_label(close_label)
                        .on_press(close),
                )
                .child(panel),
        )
}

/// How far a panel stays from the edges of a window this wide.
fn margin(across: f32) -> f32 {
    if across < NARROW_WINDOW {
        NARROW_PANEL_MARGIN
    } else {
        PANEL_MARGIN
    }
}

/// How far a panel goes up for a `keyboard` this high, in a window `across`
/// wide and `down` high.
fn lift(keyboard: f32, across: f32, down: f32) -> f32 {
    keyboard.min(down - 2.0 * margin(across) - LEAST_DOWN).max(0.0)
}

/// What a panel has of the `room` of a window `across` wide, along one
/// side of it: all but its margins and no more than `most`, which it has
/// while the window is not laid out.
fn fit(room: f32, across: f32, most: f32) -> f32 {
    if room <= 0.0 {
        return most;
    }
    (room - 2.0 * margin(across)).clamp(0.0, most)
}

#[cfg(test)]
mod tests {
    use nsh_core::element::{Runtime, create_root};

    use super::super::{dialog_open, track_dialogs};
    use super::*;

    #[test]
    fn a_panel_is_a_dialog_until_it_is_gone_and_a_view_over_the_window_is_none() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let labels = ("Song", "Close");
        let most = (720.0, 540.0);
        let (root, open) = create_root(|| {
            track_dialogs();
            dialog_open()
        });
        let shown = |panel: fn((&'static str, &'static str), (f32, f32))| {
            root.run(|| create_root(|| panel(labels, most)).0)
        };
        let browsed = shown(|labels, most| {
            let _ = window_view(labels, || {}, || {}, most, |_| view());
        });
        assert!(!open());
        let [editor, prompt] = [(); 2].map(|()| {
            shown(|labels, most| {
                let _ = window_panel(labels, || {}, most, |_| view());
            })
        });
        assert!(open());
        // The one under it is still there.
        prompt.dispose();
        assert!(open());
        editor.dispose();
        assert!(!open());
        browsed.dispose();
        root.dispose();
    }

    #[test]
    fn a_panel_has_what_the_window_leaves_it_and_no_more_than_its_most() {
        // Not laid out: the most.
        assert_eq!(fit(0.0, 0.0, 920.0), 920.0);
        assert_eq!(fit(1280.0, 1280.0, 920.0), 920.0);
        assert_eq!(fit(900.0, 900.0, 920.0), 836.0);
        // A narrow window's margins are less, down as across.
        assert_eq!(fit(599.0, 599.0, 920.0), 583.0);
        assert_eq!(fit(700.0, 599.0, 720.0), 684.0);
        assert_eq!(fit(700.0, 600.0, 720.0), 636.0);
        // No room for the margins themselves.
        assert_eq!(fit(40.0, 800.0, 720.0), 0.0);
    }

    #[test]
    fn a_keyboard_lifts_a_panel_that_stays_high_enough_to_use() {
        let height = |keyboard, across, down| {
            fit(down - lift(keyboard, across, down), across, f32::INFINITY)
        };
        // Upright, all that the keyboard leaves; on its side, not so.
        assert_eq!(height(330.0, 412.0, 915.0), 569.0);
        assert_eq!(height(260.0, 915.0, 412.0), LEAST_DOWN);
        assert_eq!(lift(0.0, 915.0, 412.0), 0.0);
        // A window without room for that is not made higher.
        assert_eq!(height(260.0, 915.0, 200.0), 136.0);
    }

    #[test]
    fn a_panel_with_no_most_has_what_the_window_has_room_for() {
        assert_eq!(fit(0.0, 1280.0, f32::INFINITY), f32::INFINITY);
        assert_eq!(fit(800.0, 1280.0, f32::INFINITY), 736.0);
        assert_eq!(fit(40.0, 1280.0, f32::INFINITY), 0.0);
    }
}
