//! The phone's views: the same store and messages as the desktop's
//! (`super::view`), laid out for one screen and touch.
//!
//! The bars, the workspace's tab group, the Now Playing sheet under it, and
//! the Playlists, Folders, Song Information and Settings tabs are the phone's own; the other tabs'
//! bodies, the settings' sections and the playlist prompt are the
//! desktop's until theirs are drawn here, never flags in the desktop's
//! views.
//!
//! # The 618 style on a phone
//!
//! The desktop's rules hold (`crate::ui`): everything is a block, dividers
//! are edges, nothing floats, a color is a theme role, a size is a named
//! constant, a control is the cell of its row, a message is a strip. On a
//! phone, also:
//!
//! - A finger presses it: a cell is 44–62 pt (`ROW_HEIGHT`), text 13–16 pt
//!   and 20 pt for a page's name; tags stay small, spaced and muted.
//! - One column. Nothing sits beside the list it opens: a tab the desktop
//!   draws as a column of entries beside the chosen one's page is two
//!   pages here (`pages`), the index, then the entry's page in its place.
//! - An index is rows the screen's width, each its name in full over a
//!   muted line of what it holds, and the chevron that says it opens.
//! - A page starts with its bar: the cell that says where it goes back to
//!   ("‹ Back to Settings"), boxed by its right edge, then the rest of the
//!   bar, the page's own cells (its ⋯ menu) at its end. The system's back
//!   button goes back too; it shuts the open sheet first, and with nothing
//!   to go back from it leaves the app, which goes on playing. Nothing
//!   under the bar repeats the index row that opened the page. A page
//!   whose subject has more than a name (artwork, figures) gives it a
//!   header under the bar, with the room the desktop's column took: its
//!   name in full, its artwork, its figures as a row of equal cells.
//! - A tab keeps the page it shows while other tabs or the sheet show;
//!   closing it forgets it.
//! - A row's menu opens on a long press, as the right button opens it on
//!   the desktop; a menu's rows are 44 pt.

mod folders;
mod now_playing;
mod pages;
mod playback;
mod playlists;
mod settings;
mod song_information;
mod split;
mod top_bar;
mod workspace;

use nsh_base::theme;
use nsh_core::prelude::*;

use super::view::{
    album_view, artist_view, genre_view, host_prompt, join_prompt, mix_view, musicbrainz, pick_playlist, pick_song,
    playlist_notice, playlist_prompt, smart_editor, tag_editor, tag_saves, update_prompt,
};
use pages::Pages;
use split::Split;
use super::store::store;
use super::tabs::Half;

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
/// From the screen's bottom to what stands over the playback bar and the
/// Now Playing bar on it, and the room between each.
pub(super) const OVER_PLAYBACK: f32 =
    SCREEN_PADDING + playback::HEIGHT + REGION_GAP + now_playing::BAR_HEIGHT + REGION_GAP;

/// Leaves the app for what was on the screen before it. In a computer's
/// window, laid out as a phone's, there is nothing to leave it for.
fn leave_screen() {
    #[cfg(target_os = "android")]
    crate::platform::leave_screen();
}

/// The screen's content, clear of the status and navigation bars: the top
/// bar, the workspace and the playback bar. No resize edges: the system
/// owns the window.
pub(crate) fn root() -> impl IntoElement {
    crate::ui::use_app_scrollbars();
    // The tabs have the room at first; the Now Playing sheet is its bar.
    let split = signal(Split::Upper);
    let pages = Pages::new(split);
    // Back, once nothing over the tabs or in the one that shows took it:
    // what listens after this is asked before it. It shuts the open sheet,
    // else leaves the app where it is, playing and in its room; it never
    // ends it.
    on_back_press(move || {
        match split.get_untracked().back() {
            Some(shut) => split.set(shut),
            None => leave_screen(),
        }
        true
    });
    // A link that is to a room of this player's shows it, over the Now
    // Playing sheet too.
    let shown = store().select(|model| model.links.shown());
    effect(move || {
        if shown.get() > 0 {
            split.update(|split| *split = split.revealing(Half::Upper));
        }
    });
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
                .child(workspace::workspace(split, pages))
                .child(playback::playback_bar()),
        )
        .child(album_view())
        .child(artist_view())
        .child(genre_view())
        .child(mix_view())
        .child(pick_song())
        .child(pick_playlist())
        .child(tag_editor())
        .child(musicbrainz())
        .child(playlist_prompt())
        .child(smart_editor())
        .child(playlist_notice())
        .child(host_prompt())
        .child(join_prompt())
        .child(update_prompt())
        // Over all else: any of those may ask.
        .child(crate::ui::questions())
        .child(tag_saves())
}
