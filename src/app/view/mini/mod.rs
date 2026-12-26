use nsh_base::theme;
use nsh_core::prelude::*;

use super::playback::playing_title;
use super::{BAR_CELL_WIDTH, BAR_ICON_SIZE, TOP_BAR_HEIGHT};
use crate::app::mini::Message as MiniMessage;
use crate::app::store::store;
use crate::app::Message;
use crate::ui::{Icon, Tone, chrome_button};

const TITLE_PADDING: f32 = 10.0;
const TITLE_TEXT_SIZE: f32 = 12.0;

/// The mini player's content: the name of what plays, which drags the
/// window, and the cell that goes back to the full one, over the edges that
/// resize the frameless window (macOS resizes its framed one itself).
pub(crate) fn root() -> impl IntoElement {
    let store = store();
    let border = move || theme().border;
    let title = store.select(playing_title);
    let bar = view()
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
        );
    let root = view()
        .flex_1()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .child(bar);
    #[cfg(not(target_os = "macos"))]
    let root = root.child(super::window_frame::resize_edges());
    root
}
