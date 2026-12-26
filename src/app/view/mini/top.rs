use nsh_base::theme;
use nsh_core::prelude::*;

use crate::app::mini::{Message as MiniMessage, TextSize};
use crate::app::store::store;
use crate::app::view::playback::playing_title;
use crate::app::view::{BAR_CELL_WIDTH, BAR_ICON_SIZE, TOP_BAR_HEIGHT};
use crate::app::Message;
use crate::ui::{Icon, Tone, chrome_button};

const TITLE_PADDING: f32 = 10.0;
const TITLE_TEXT_SIZE: f32 = 12.0;

/// How tall the top and the progress under it are together.
#[allow(dead_code)]
pub(super) fn head_height(_text: TextSize) -> f32 {
    TOP_BAR_HEIGHT
}

/// The least the top and the progress under it are wide.
pub(super) fn head_width(text: TextSize) -> f32 {
    match text {
        TextSize::Small => 360.0,
        TextSize::Normal => 422.0,
    }
}

/// What plays and the cells that work it, over how far it is.
pub(super) fn top() -> impl IntoElement {
    let store = store();
    let border = move || theme().border;
    let title = store.select(playing_title);
    view()
        .h(px(TOP_BAR_HEIGHT))
        .flex_row()
        .items_center()
        .bg(move || theme().card)
        .border_b_1()
        .border_color(border)
        .window_drag(true)
        .child(
            text(move || title.get())
                .flex_1()
                .min_w(px(0.0))
                .px(px(TITLE_PADDING))
                .text_size(px(TITLE_TEXT_SIZE))
                .number_of_lines(1),
        )
        .child(
            chrome_button(Icon::Expand, BAR_ICON_SIZE, "Full window", Tone::Quiet, move || {
                store.dispatch(Message::Mini(MiniMessage::Toggled))
            })
            .w(px(BAR_CELL_WIDTH))
            .h_full()
            .border_l_1()
            .border_color(border),
        )
}
