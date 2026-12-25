//! What became of saving tags, a strip over the playback bar for as long
//! as it matters: with the cell that undoes the save, or, where files were
//! left as they are, the one that closes it.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::BAR_ICON_SIZE;
use crate::app::store::{Store, store};
use crate::app::tag_saves::{self, Message as SavesMessage};
use crate::app::{Layout, Message};
use crate::ui::{Icon, Tone, chrome_accent_button, chrome_button, strip};

/// Its cells: as wide as they are tall at least, for a finger on a phone.
const CELL_WIDTH: f32 = 32.0;
const CELL_WIDTH_ON_A_PHONE: f32 = 44.0;

pub(in crate::app) fn tag_saves() -> impl IntoElement {
    let store = store();
    let open = store.select(|model| tag_saves::said(model).is_some());
    when(open, move || notice(store))
}

fn notice(store: Store) -> impl IntoElement {
    let border = move || theme().border;
    let send = move |message| store.dispatch(Message::TagSaves(message));
    let least = match Layout::current() {
        Layout::Desktop => CELL_WIDTH,
        Layout::Mobile => CELL_WIDTH_ON_A_PHONE,
    };
    let said = store.select(tag_saves::said);
    let undoable = store.select(tag_saves::undoable);
    let stays = store.select(tag_saves::stays);
    view()
        .w_full()
        .min_h(px(least))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_1()
        .border_color(border)
        .on_mouse_enter(move |_: &MouseEvent| send(SavesMessage::Hovered(true)))
        .on_mouse_leave(move |_: &MouseEvent| send(SavesMessage::Hovered(false)))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .justify_center()
                .child(strip(move || said.get().unwrap_or_default())),
        )
        .child(when(undoable, move || {
            chrome_accent_button("Undo", move || send(SavesMessage::UndoPressed))
                .min_w(px(least))
                .border_l_1()
                .border_color(border)
        }))
        .child(when(stays, move || {
            chrome_button(Icon::Close, BAR_ICON_SIZE, "Close", Tone::Quiet, move || {
                send(SavesMessage::Closed)
            })
            .w(px(least))
            .border_l_1()
            .border_color(border)
        }))
}
