mod add_tab_menu;
mod albums;
mod artists;
mod columns;
mod duplicates;
mod edit_panel;
mod equalizer;
mod folders;
mod format;
mod lyric_finder;
pub(super) mod mini;
mod mixes;
mod mornye;
mod musicbrainz;
mod now_playing;
mod open_view;
mod playback;
mod playlist_notice;
mod playlist_prompt;
mod update_prompt;
mod playlists;
mod quality;
mod access;
mod queue_list;
mod queue_stack;
mod room;
mod room_pick;
mod join_prompt;
mod search_offers;
mod selected;
mod settings;
mod sleep_timer;
mod smart_editor;
mod song_information;
mod stats;
mod sync;
mod tab_strip;
mod tag_editor;
mod tag_saves;
mod top_bar;
mod track_list;
mod track_menu;
mod track_rows;
mod visualizer;
mod volume_control;
mod waveform;
#[cfg(not(target_os = "macos"))]
mod window_frame;
mod workspace;

pub(super) use albums::album_view;
pub(super) use artists::{artist_view, genre_view};
pub(super) use folders::{folder_menu, folder_notice, with_folder_menu};
pub(super) use format::{
    count, file_name, file_size, sample_rate, time_left, total_duration,
};
pub(super) use lyric_finder::lyric_finder;
pub(super) use mixes::mix_view;
pub(super) use musicbrainz::musicbrainz;
pub(super) use playback::{progress, skip_cell};
pub(super) use playlist_notice::playlist_notice;
pub(super) use playlist_prompt::playlist_prompt;
pub(super) use smart_editor::smart_editor;
pub(super) use update_prompt::update_prompt;
pub(super) use join_prompt::{host_prompt, join_prompt};
pub(super) use playlists::{
    add_menu, confirm_delete, kind_tag, no_songs, smart_rows, track_count, year_span, EXPORT,
};
pub(super) use room_pick::{pick_playlist, pick_song};
pub(super) use search_offers::{search_offers, Look as OffersLook};
pub(super) use settings::category_page;
pub(super) use sleep_timer::{sleep_timer_armed, sleep_timer_cell};
pub(super) use tag_editor::tag_editor;
pub(super) use tag_saves::tag_saves;
pub(super) use song_information::{
    channel_layout, current_artwork, current_details, Details, Field, Section,
};
pub(super) use top_bar::room_cell;
pub(super) use track_list::{folder_list, track_list};
pub(super) use track_rows::LARGE_TEXT;
pub(super) use track_menu::{favourite, go_to, rating, SHOW_IN_LIBRARY};
pub(super) use workspace::content;

use nsh_base::theme;
use nsh_core::prelude::*;

use super::store::store;

/// The app bar (the window's title bar), border included.
pub(super) const TOP_BAR_HEIGHT: f32 = 40.0;
/// The playback bar: an app bar at the bottom, border included.
pub(super) const PLAYBACK_BAR_HEIGHT: f32 = 40.0;
/// An icon cell of an app bar.
pub(super) const BAR_CELL_WIDTH: f32 = 40.0;
/// Icons in bars and headers.
pub(super) const BAR_ICON_SIZE: f32 = 12.0;
/// The window's padding, and the room between regions: the bars and the
/// workspace's tab groups.
const WINDOW_PADDING: f32 = 8.0;
const REGION_GAP: f32 = 8.0;

/// The main window's content: the top bar, the workspace and the playback
/// bar, over the edges that resize the frameless window (macOS resizes its
/// framed one itself), and under the album, what a room's guest picks from
/// and the prompt that open over it. Every scroll view in it draws the
/// app's bar.
pub(crate) fn root() -> impl IntoElement {
    crate::ui::use_app_scrollbars();
    let mini = store().select(|model| model.mini.shows());
    let root = view()
        .flex_1()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .text_size(px(11.0))
        .child(
            view()
                .flex_1()
                .p(px(WINDOW_PADDING))
                .gap(px(REGION_GAP))
                .child(top_bar::top_bar())
                .child(workspace::workspace())
                .child(playback::playback_bar()),
        );
    let root = root.child(workspace::outlines());
    #[cfg(not(target_os = "macos"))]
    let root = root.child(window_frame::resize_edges());
    // The prompt after the album: it may be asked for from the album's
    // tracks, and goes over it.
    root.child(albums::album_view())
        .child(artists::artist_view())
        .child(artists::genre_view())
        .child(mixes::mix_view())
        .child(room_pick::pick_song())
        .child(room_pick::pick_playlist())
        .child(open_view::open_view())
        .child(tag_editor::tag_editor())
        .child(musicbrainz::musicbrainz())
        .child(playlist_prompt::playlist_prompt())
        .child(smart_editor::smart_editor())
        .child(playlist_notice::playlist_notice())
        // Over all else, as any of those may ask. The mini player has its own
        // while it shows, and an update waits until it is gone.
        .child(when(move || !mini.get(), || {
            view()
                .child(join_prompt::host_prompt())
                .child(join_prompt::join_prompt())
                .child(update_prompt::update_prompt())
                .child(crate::ui::questions())
        }))
        .child(tag_saves::tag_saves())
}
