//! What came of a playlist file, over the window: what was made of one
//! that was imported, over the songs of it that were not found, each its
//! name over its path; or where one was exported to. Escape, a press
//! outside it and its close cell close it.

use std::sync::Arc;

use nsh_base::theme;
use nsh_core::prelude::*;

use super::room_pick::{bar, titled, HEADER_HEIGHT};
use super::BAR_ICON_SIZE;
use crate::app::playlists::{Message as PlaylistsMessage, Notice};
use crate::app::store::{store, Store};
use crate::app::Message;
use crate::library::m3u::Lost;
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{chrome_button, strip, warning_strip, window_panel, Icon, PanelFit, Tone};

const MAX_WIDTH: f32 = 520.0;
const MAX_HEIGHT: f32 = 560.0;
/// A song's row under its bottom line.
const ROW_HEIGHT: f32 = 44.0 + CHROME_BORDER_WIDTH;
const ROW_PADDING: f32 = 12.0;
const ROW_GAP: f32 = 3.0;
const NAME_TEXT_SIZE: f32 = 12.0;
const PATH_TEXT_SIZE: f32 = 10.0;

/// The notice, while the model has one.
pub(in crate::app) fn playlist_notice() -> impl IntoElement {
    let store = store();
    let notice = store.select(|model| model.playlists.notice.clone());
    dynamic(move || {
        notice
            .get()
            .map(|notice| panel(store, notice).into_element())
    })
}

fn panel(store: Store, notice: Notice) -> impl IntoElement {
    let border = move || theme().border;
    let close = move || store.dispatch(Message::Playlists(PlaylistsMessage::NoticeClosed));
    let Notice {
        title,
        said,
        failed,
        lost,
    } = notice;
    let said = if failed {
        warning_strip(said)
    } else {
        strip(said)
    };
    let closing = chrome_button(Icon::Close, BAR_ICON_SIZE, "Close", Tone::Danger, close)
        .w(px(HEADER_HEIGHT))
        .border_l_1()
        .border_color(border);

    let panel = move |PanelFit { width, height, .. }: PanelFit| {
        view()
            .w(move || px(width.get()))
            .max_h(move || px(height.get()))
            .bg(move || theme().background)
            .border_1()
            .border_color(border)
            .child(bar().child(titled(title)).child(closing))
            .child(said.selectable(true))
            .when(!lost.is_empty(), |panel| panel.child(songs(lost)))
    };
    window_panel((title, "Close"), close, (MAX_WIDTH, MAX_HEIGHT), panel)
}

/// The songs that were not found, as tall as they are together where the
/// panel has room for it: there may be thousands, and only those in sight
/// are made.
fn songs(lost: Arc<[Lost]>) -> impl IntoElement {
    let count = lost.len();
    view()
        .w_full()
        .h(px(ROW_HEIGHT * count as f32))
        .flex_shrink(1.0)
        .min_h(px(0.0))
        .border_t_1()
        .border_color(move || theme().border)
        .role(AccessibilityRole::List)
        .label("Songs not found")
        .child(
            list(
                move || count,
                move |at: Position| {
                    let lost = Arc::clone(&lost);
                    dynamic(move || lost.get(at.index()).map(|song| row(song).into_element()))
                },
            )
            .estimated_item_size(px(ROW_HEIGHT))
            .flex_1(),
        )
}

fn row(song: &Lost) -> View {
    let place = if song.kept {
        format!("In the playlist, not on the disk now \u{b7} {}", song.path)
    } else {
        song.path.clone()
    };
    view()
        .w_full()
        .h(px(ROW_HEIGHT))
        .justify_center()
        .gap(px(ROW_GAP))
        .px(px(ROW_PADDING))
        .border_b_1()
        .border_color(move || theme().border)
        .role(AccessibilityRole::Text)
        .label(format!("{}, {place}", song.name))
        .child(
            text(song.name.clone())
                .text_size(px(NAME_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .child(
            text(place)
                .text_size(px(PATH_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        )
}
