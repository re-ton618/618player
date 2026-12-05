//! The phone's views: the same store and messages as the desktop's
//! (`super::view`), laid out for one screen and touch.
//!
//! The bars, the workspace's tab group and the Now Playing sheet under it
//! are the phone's own; the other tabs' bodies and the playlist prompt are the
//! desktop's until theirs are drawn here: their own pages and sizes
//! (48–56 pt touch targets, 14–16 pt text), never flags in the desktop's
//! views.

mod now_playing;
mod playback;
mod split;
mod top_bar;
mod workspace;

use nsh_base::theme;
use nsh_core::prelude::*;

use super::view::{album_view, artist_view, playlist_prompt};
use split::Split;

/// The top bar, border included; its cells are squares inside its lines.
const TOP_BAR_HEIGHT: f32 = 52.0;
/// Inside its lines, each bottom row (the Now Playing bar, the progress and
/// the controls) is this tall, and its icon cells are squares this wide:
/// touch targets.
const ROW_HEIGHT: f32 = 62.0;
/// Icons in the bars.
const BAR_ICON_SIZE: f32 = 18.0;
/// The screen's padding, and the room between top-level regions.
const SCREEN_PADDING: f32 = 6.0;
const REGION_GAP: f32 = 6.0;

/// The screen's content, clear of the status and navigation bars: the top
/// bar, the workspace and the playback bar. No resize edges: the system
/// owns the window.
pub(crate) fn root() -> impl IntoElement {
    crate::ui::use_app_scrollbars();
    // The tabs have the room at first; the Now Playing sheet is its bar.
    let split = signal(Split::Upper);
    view()
        .flex_1()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .text_size(px(11.0))
        .p_safe_area()
        .child(
            view()
                .flex_1()
                .p(px(SCREEN_PADDING))
                .gap(px(REGION_GAP))
                .child(top_bar::top_bar(split))
                .child(workspace::workspace(split))
                .child(playback::playback_bar()),
        )
        .child(album_view())
        .child(artist_view())
        .child(playlist_prompt())
}
