//! What the user shows of a few things and in what order, as rows: the
//! columns of a list, the lines of a status.

use nsh_base::{theme, ButtonElement};
use nsh_core::prelude::*;

use super::{CELL_PADDING, TAG_LETTER_SPACING, TAG_TEXT_SIZE};
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{caption, chrome_text_button, section_title, sign_button, Edge, Icon, Tone};

/// A row, 28 and its bottom line; the cells that move it are square to it.
const ROW_HEIGHT: f32 = 28.0 + CHROME_BORDER_WIDTH;
const TEXT_SIZE: f32 = 11.0;
const MOVE_ICON_SIZE: f32 = 10.0;
/// The cell that shows or hides what the row is of: room for "HIDDEN".
const SHOWN_CELL_WIDTH: f32 = 72.0;

/// What the cells of a row are called.
pub(super) struct Said {
    pub(super) show: &'static str,
    pub(super) hide: &'static str,
    pub(super) earlier: &'static str,
    pub(super) later: &'static str,
}

/// The title over the rows, with the cell that has them as they were at
/// first.
pub(super) fn title(label: &'static str, on_reset: impl Fn() + 'static) -> View {
    let reset = chrome_text_button("Reset", on_reset)
        .border_l_1()
        .border_color(move || theme().border);
    section_title(label).child(reset)
}

/// A `row` for each of `shown`, in their order, then for the rest of `all`:
/// it is told which of the two its own is.
pub(super) fn rows<T: Copy + PartialEq>(
    shown: &[T],
    all: impl IntoIterator<Item = T>,
    row: impl Fn(T, bool) -> View,
) -> View {
    let hidden = all.into_iter().filter(|one| !shown.contains(one));
    let lines: Vec<_> = shown
        .iter()
        .map(|&one| row(one, true))
        .chain(hidden.map(|one| row(one, false)))
        .collect();
    view().w_full().children(lines)
}

/// One of them: its name; while it is shown, the `extra` cell it may have
/// and those that move it a place earlier (`on_move` is told true) and
/// later; and the cell that hides it, or shows it after the others.
pub(super) fn row(
    said: &'static Said,
    label: &'static str,
    shown: bool,
    extra: Option<ButtonElement>,
    on_move: impl Fn(bool) + Copy + 'static,
    on_toggle: impl Fn() + 'static,
) -> View {
    let shift = move |icon, label, earlier: bool| {
        sign_button(icon, MOVE_ICON_SIZE, label, Tone::Quiet, Edge::Left, move || on_move(earlier))
    };
    let toggle = tag_cell(
        if shown { "SHOWN" } else { "HIDDEN" },
        SHOWN_CELL_WIDTH,
        shown,
        if shown { said.hide } else { said.show },
        on_toggle,
    );

    view()
        .w_full()
        .h(px(ROW_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(move || theme().border)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(CELL_PADDING))
                .justify_center()
                .child(
                    text(label)
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || {
                            if shown {
                                theme().foreground
                            } else {
                                theme().muted_foreground
                            }
                        }),
                ),
        )
        .children(extra)
        .when(shown, |row| {
            row.child(shift(Icon::SortAscending, said.earlier, true))
                .child(shift(Icon::SortDescending, said.later, false))
        })
        .child(toggle)
}

/// A cell of a row that says which of two it is at, `on` in the accent, and
/// has it be the other when pressed, which `does` says.
pub(super) fn tag_cell(
    tag: &'static str,
    width: f32,
    on: bool,
    does: &'static str,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    nsh_base::button()
        .group()
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .border_l_1()
        .border_color(move || theme().border)
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .selected(move || on)
        .accessibility_label(does)
        .on_press(on_press)
        .child(
            caption(tag, TAG_TEXT_SIZE)
                .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
                .text_color(move || if on { theme().primary } else { theme().muted_foreground }),
        )
}
