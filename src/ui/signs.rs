//! Cells that hold a sign and nothing else: an icon, a tick, a "?". Each
//! is a square as tall as its row, whatever the row is: it measures itself,
//! so nobody who makes one says how wide it is.

use nsh_base::{popover, theme, ButtonElement};
use nsh_core::prelude::*;

use super::{glyph, hint, strip, Icon, Tone};
use crate::app::Layout;
use crate::theme::CHROME_BORDER_WIDTH;

/// What is in a tick cell.
const TICK_SIZE: f32 = 14.0;
/// The "?" of a help cell.
const HELP_TEXT_SIZE: f32 = 12.0;
/// What a help cell opens: at most this wide.
const HELP_MAX_WIDTH: f32 = 320.0;

/// The line a sign cell has at a side. The square is what is beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edge {
    None,
    Left,
    Right,
}

impl Edge {
    /// How wide a cell with this line is in a row `tall`.
    fn wide(self, tall: f32) -> f32 {
        tall + if self == Self::None { 0.0 } else { CHROME_BORDER_WIDTH }
    }

    fn lines(self) -> (f32, f32) {
        match self {
            Self::None => (0.0, 0.0),
            Self::Left => (CHROME_BORDER_WIDTH, 0.0),
            Self::Right => (0.0, CHROME_BORDER_WIDTH),
        }
    }
}

/// Makes `$element` a square cell of a row, with its line at `$edge`. In
/// something that is no row (what a menu hangs from) it has to be told its
/// height, and no more. A macro, as views and components take styles through
/// different traits.
macro_rules! squared {
    ($element:expr, $edge:expr) => {{
        let edge: Edge = $edge;
        let (left, right) = edge.lines();
        // As wide as it was measured to be tall, from its first layout on.
        let wide = signal(None::<f32>);
        $element
            // Not all of the row's height, which a row that has only a least
            // height does not know.
            .h(Length::Auto)
            .self_stretch()
            .style_with(move |s| match wide.get() {
                Some(wide) => s.w(px(wide)),
                None => s.aspect_square(),
            })
            .on_layout(move |frame: &Bounds<Points>| {
                let square = edge.wide(frame.size.height.0);
                if wide.get_untracked().is_none_or(|wide| (wide - square).abs() > 0.1) {
                    wide.set(Some(square));
                }
            })
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .justify_center()
            .border_l(px(left))
            .border_r(px(right))
            .border_color(move || theme().border)
    }};
}

/// A square cell that takes no press. The caller puts the sign in it.
pub(crate) fn sign_cell(edge: Edge) -> View {
    squared!(view(), edge)
}

/// A square cell that is pressed, called `label`. The caller puts the sign
/// in it.
pub(super) fn sign_pressed(
    label: &'static str,
    edge: Edge,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    squared!(chrome_states!(nsh_base::button()), edge)
        .accessibility_label(label)
        .on_press(on_press)
}

/// A square cell that shows `icon` and is pressed.
pub(crate) fn sign_button(
    icon: Icon,
    icon_size: f32,
    label: &'static str,
    tone: Tone,
    edge: Edge,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    sign_pressed(label, edge, on_press).child(glyph(icon, icon_size, tone))
}

/// A [`sign_button`]'s look with no press of its own: the trigger of a menu.
pub(crate) fn sign_glyph(
    icon: Icon,
    icon_size: f32,
    label: &'static str,
    tone: Tone,
    edge: Edge,
) -> View {
    squared!(chrome_states!(view()), edge)
        .role(AccessibilityRole::Button)
        .label(label)
        .child(glyph(icon, icon_size, tone))
}

/// How much of what a tick is of is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tick {
    Off,
    /// Some of it is, and some is not.
    Part,
    On,
}

impl From<bool> for Tick {
    fn from(on: bool) -> Self {
        if on { Self::On } else { Self::Off }
    }
}

/// The tick at the start of a row, with its right line: the whole square is
/// the accent with the tick, or a dash for a part, in the color of the
/// ground; and empty while it is off. The row takes the press.
pub(crate) fn tick_cell(tick: impl Fn() -> Tick + Copy + 'static) -> View {
    sign_cell(Edge::Right)
        .style_when(move || tick() != Tick::Off, |s| s.bg(move || theme().primary))
        .child(dynamic(move || {
            let sign = match tick() {
                Tick::Off => return None,
                Tick::Part => Icon::Mixed,
                Tick::On => Icon::Check,
            };
            Some(sign.view(TICK_SIZE).text_color(move || theme().background))
        }))
}

/// The "?" that explains a setting: in its tooltip, and pressed, as a phone
/// has no pointer to rest on it, in a box under it.
pub(crate) fn help_cell(says: &'static str, edge: Edge) -> impl IntoElement {
    let sign = squared!(chrome_states!(view()), edge)
        .role(AccessibilityRole::Button)
        .label("What this does")
        .accessibility_description(says)
        .child(
            text("?")
                .text_size(px(HELP_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().muted_foreground)
                .group_hover(|s| s.text_color(move || theme().foreground)),
        );
    let sign = match Layout::current() {
        Layout::Desktop => sign.tooltip(hint(says)),
        Layout::Mobile => sign,
    };
    popover()
        .offset(px(CHROME_BORDER_WIDTH))
        .margin(px(8.0))
        .popup_style(|s| {
            s.max_w(px(HELP_MAX_WIDTH))
                .bg(move || theme().popover)
                .border_1()
                .border_color(move || theme().border)
        })
        .trigger(sign)
        .child(strip(says))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_is_as_wide_as_its_row_is_tall_beside_its_line() {
        for (edge, wide) in [(Edge::None, 36.0), (Edge::Left, 37.0), (Edge::Right, 37.0)] {
            assert_eq!(edge.wide(36.0), wide);
            let (left, right) = edge.lines();
            assert_eq!(edge.wide(36.0) - left - right, 36.0);
        }
    }
}
