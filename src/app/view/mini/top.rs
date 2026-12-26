use nsh_base::theme;
use nsh_core::prelude::*;

use crate::app::keybinds::{Action, APPLE, OS};
use crate::app::mini::{Message as MiniMessage, TextSize};
use crate::app::room;
use crate::app::store::{store, Store};
use crate::app::view::playback::{
    artwork_cell, names, playing_album, playing_title, progress, transport, PROGRESS_HIT_HEIGHT,
    TIME_TEXT_SIZE, TRACK_ARTIST_TEXT_SIZE, TRACK_INFO_WIDTH, TRACK_TITLE_TEXT_SIZE,
};
#[cfg(not(target_os = "macos"))]
use crate::app::view::top_bar::close_cell;
use crate::app::view::top_bar::traffic_lights_room;
use crate::app::view::track_menu::song_menu;
use crate::app::view::volume_control::minimal;
use crate::app::view::{BAR_ICON_SIZE, PLAYBACK_BAR_HEIGHT};
use crate::app::Message;
#[cfg(target_os = "macos")]
use crate::settings::TRAFFIC_LIGHTS_CELL_WIDTH;
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{chrome_button, hint, Icon, Tone};

/// How tall the top is, and the progress under it, each with its bottom
/// line: whole points, so that the lines stay sharp. A cell is as wide with
/// the line beside it, which leaves its sign a square.
pub(super) fn row(text: TextSize) -> f32 {
    (PLAYBACK_BAR_HEIGHT * text.scale()).round()
}

/// How tall the top and the progress under it are together, lines included.
pub(super) fn head_height(text: TextSize) -> f32 {
    2.0 * row(text)
}

/// The least the top is wide: the cover, the names, four cells and the
/// window's buttons.
pub(super) fn head_width(text: TextSize) -> f32 {
    #[cfg(target_os = "macos")]
    let buttons = TRAFFIC_LIGHTS_CELL_WIDTH;
    #[cfg(not(target_os = "macos"))]
    let buttons = row(text);
    5.0 * row(text) + (TRACK_INFO_WIDTH * text.scale()).round() + buttons
}

/// What plays and the cells that work it, over how far it is and the volume.
pub(super) fn top() -> impl IntoElement {
    let store = store();
    let text = store.select(|model| model.mini.preferences.text);
    dynamic(move || head(store, text.get()).into_element())
}

fn head(store: Store, text: TextSize) -> View {
    let border = move || theme().border;
    let icon_size = BAR_ICON_SIZE * text.scale();
    let line = move || view().flex_1().w_full().flex_row().border_b_1().border_color(border);
    let cells = line()
        .child(traffic_lights_room())
        .child(playing(store, text))
        .child(transport(store, row(text), icon_size))
        .child(full_window_cell(store, icon_size).w(px(row(text) - CHROME_BORDER_WIDTH)));
    #[cfg(not(target_os = "macos"))]
    let cells = cells.child(close_cell(row(text), icon_size));
    view()
        .h(px(head_height(text)))
        .flex_shrink_0()
        .bg(move || theme().card)
        .child(cells)
        .child(
            line()
                .child(progress(store, PROGRESS_HIT_HEIGHT, TIME_TEXT_SIZE * text.scale()))
                .child(minimal(row(text), text.scale())),
        )
}

/// The cover and the names of what plays, which drag the window. The
/// secondary button opens the song's menu, but not on Linux: NSH gives that
/// button to the window manager's menu wherever a press drags.
fn playing(store: Store, text: TextSize) -> impl IntoElement {
    let track = store.select(room::library_track);
    let shown = view()
        .h_full()
        .flex_row()
        .window_drag(true)
        .child(artwork_cell(row(text) - CHROME_BORDER_WIDTH))
        .child(names(
            playing_title,
            playing_album,
            TRACK_TITLE_TEXT_SIZE * text.scale(),
            TRACK_ARTIST_TEXT_SIZE * text.scale(),
            true,
        ));
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .child(song_menu(shown, store, move || track.get()))
}

/// The cell that goes back to the full window, its key in the tooltip.
fn full_window_cell(store: Store, icon_size: f32) -> nsh_base::ButtonElement {
    const LABEL: &str = "Full window";
    let key = store.select(|model| model.keybinds.keystroke(Action::MiniPlayer));
    chrome_button(Icon::Expand, icon_size, LABEL, Tone::Quiet, move || {
        store.dispatch(Message::Mini(MiniMessage::Toggled))
    })
    .tooltip(hint(move || match key.get() {
        Some(key) => SharedString::from(format!("{LABEL} ({})", key.label(OS, APPLE))),
        None => SharedString::from(LABEL),
    }))
}
