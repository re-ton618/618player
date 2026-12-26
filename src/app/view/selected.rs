//! What a list of songs shows of its selection ([`crate::app::selection`]):
//! the tint of a selected row, how many are selected beside its first wide
//! column's title, and on a phone the cell that ends selecting, with them.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::columns::{self, Width};
use crate::app::selection::{self, Item, Message as SelectionMessage, Place};
use crate::app::store::Store;
use crate::app::{Layout as Screen, Message};
use crate::app::lists::Column;
use crate::ui::{caption, chrome_accent_button};

const COUNT_TEXT_SIZE: f32 = 10.0;
const COUNT_LETTER_SPACING: f32 = 0.8;
const COUNT_PADDING: f32 = 10.0;
/// The tint of a selected row, and under the pointer.
const TINT: f32 = 0.16;
const HOVERED_TINT: f32 = 0.24;

/// Whether the row that shows `item` is selected.
pub(super) fn is_selected(
    store: Store,
    item: impl Fn() -> Option<Item> + 'static,
) -> Memo<bool> {
    store.select(move |model| item().is_some_and(|item| selection::is_selected(model, item)))
}

/// The ground of a selected row.
pub(super) fn ground(hovered: bool) -> AdaptiveColor {
    let tint = if hovered { HOVERED_TINT } else { TINT };
    theme().primary.opacity(tint)
}

/// Which of `columns` has the count beside its title: the first with room
/// for it.
pub(super) fn beside(columns: &[Column], dates: crate::app::dates::Format) -> usize {
    columns
        .iter()
        .position(|&column| matches!(columns::width(column, dates), Width::Portion(_)))
        .unwrap_or_default()
}

/// "3 SELECTED", while any row `place` shows is. A phone's titles have no
/// room for it: it is with what ends selecting there ([`done`]).
pub(super) fn count(store: Store, place: Place) -> Option<impl IntoElement> {
    let count = store.select(move |model| model.selection.shown(place));
    (Screen::current() == Screen::Desktop)
        .then(|| when(move || count.get() > 0, move || said(count)))
}

fn said(count: Memo<usize>) -> impl IntoElement {
    caption(
        move || SharedString::from(format!("{} SELECTED", count.get())),
        COUNT_TEXT_SIZE,
    )
    .letter_spacing(AbsoluteLength::from(px(COUNT_LETTER_SPACING)))
    .number_of_lines(1)
    .tabular_nums()
    .text_color(move || theme().primary)
}

/// At the end of the column titles, over them, while a phone selects: how
/// many are, and the cell that ends it. Nothing on a computer, where Escape
/// does.
pub(super) fn done(store: Store, place: Place) -> Option<impl IntoElement> {
    (Screen::current() == Screen::Mobile).then(|| {
        let picking = store.select(move |model| model.selection.picking(place));
        let count = store.select(move |model| model.selection.shown(place));
        when(
            move || picking.get(),
            move || {
                let end = chrome_accent_button("Done", move || {
                    store.dispatch(Message::Selection(SelectionMessage::Left(place)));
                });
                view()
                    .absolute()
                    .top(px(0.0))
                    .bottom(px(0.0))
                    .right(px(0.0))
                    .flex_row()
                    .items_center()
                    .pl(px(COUNT_PADDING))
                    .gap(px(COUNT_PADDING))
                    .bg(move || theme().card)
                    .border_l_1()
                    .border_color(move || theme().border)
                    .child(said(count))
                    .child(
                        end.border_l_1()
                            .border_color(move || theme().border),
                    )
            },
        )
    })
}
