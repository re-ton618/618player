//! What became of saving tags: a box over the window, beside where Save
//! was just pressed, for as long as it matters. The words and the cell
//! that undoes the save stand together in it; where files were left as they
//! are, the cell that closes it does too. What is under the box and around
//! it goes on working.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::BAR_ICON_SIZE;
use crate::app::store::{Store, store};
use crate::app::tag_saves::{self, Message as SavesMessage};
use crate::app::{Message, Model};
use crate::ui::{Icon, Tone, chrome_accent_button, chrome_button};

/// Its cells: as wide as they are tall at least, for a finger on a phone.
const CELL_WIDTH: f32 = 44.0;
const UNDO_WIDTH: f32 = 72.0;
/// The most it is wide, where it names files; and what it leaves of the
/// window around it.
const MAX_WIDTH: f32 = 560.0;
const MARGIN: f32 = 16.0;
const PADDING_X: f32 = 16.0;
const PADDING_Y: f32 = 10.0;
const TEXT_SIZE: f32 = 13.0;
/// How far under the window's middle its own is: about where the editor
/// had Save, whose cell is further to the right than the box goes. A
/// second press there undoes nothing.
const UNDER_MIDDLE: f32 = 200.0;
/// The accent behind Undo.
const UNDO_TINT: f32 = 0.1;

/// Over the window, unless an album or the like is open there, which has
/// the notice over itself ([`tag_saves_over_panel`]).
pub(in crate::app) fn tag_saves() -> impl IntoElement {
    shown(|model| !tag_saves::under_panel(model))
}

/// Over the panel it is put in, which is in front of all else.
pub(super) fn tag_saves_over_panel() -> impl IntoElement {
    shown(|_| true)
}

fn shown(here: fn(&Model) -> bool) -> impl IntoElement {
    let store = store();
    let open = store.select(move |model| here(model) && tag_saves::said(model).is_some());
    when(open, move || {
        overlay()
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
            .left(px(0.0))
            .right(px(0.0))
            .px(px(MARGIN))
            // In the middle of what this leaves, it is half as far under
            // the window's.
            .pt(px(2.0 * UNDER_MIDDLE))
            .items_center()
            .justify_center()
            .pointer_events(PointerEvents::BoxNone)
            .child(notice(store))
    })
}

fn notice(store: Store) -> View {
    let accent = move || theme().primary;
    let border = move || theme().border;
    let send = move |message| store.dispatch(Message::TagSaves(message));
    let said = store.select(tag_saves::said);
    let undoable = store.select(tag_saves::undoable);
    let stays = store.select(tag_saves::stays);
    view()
        .max_w(px(MAX_WIDTH))
        .min_h(px(CELL_WIDTH))
        .flex_row()
        .bg(move || theme().popover)
        .border_1()
        .border_color(accent)
        .on_mouse_enter(move |_: &MouseEvent| send(SavesMessage::Hovered(true)))
        .on_mouse_leave(move |_: &MouseEvent| send(SavesMessage::Hovered(false)))
        .child(
            view()
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .justify_center()
                .px(px(PADDING_X))
                .py(px(PADDING_Y))
                .role(AccessibilityRole::Text)
                .child(
                    text(move || said.get().unwrap_or_default())
                        .text_size(px(TEXT_SIZE))
                        .line_height(nsh_core::LineHeight::Multiple(1.5))
                        .text_color(move || theme().foreground),
                ),
        )
        .child(when(undoable, move || {
            chrome_accent_button("Undo", move || send(SavesMessage::UndoPressed))
                .min_w(px(UNDO_WIDTH))
                .bg(move || theme().primary.opacity(UNDO_TINT))
                .border_l_1()
                .border_color(border)
        }))
        .child(when(stays, move || {
            chrome_button(Icon::Close, BAR_ICON_SIZE, "Close", Tone::Quiet, move || {
                send(SavesMessage::Closed)
            })
            .w(px(CELL_WIDTH))
            .border_l_1()
            .border_color(border)
        }))
}
