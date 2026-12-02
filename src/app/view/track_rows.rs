//! What a row of a list of tracks is in each [`Density`]: how tall, and
//! the cover a detailed one starts with. Shared by the listings and the
//! queue, whose rows are the same rows.

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use super::PLAYBACK_BAR_HEIGHT;
use crate::app::lists::Density;
use crate::app::store::Store;
use crate::app::thumbnails::Source;
use crate::theme::CHROME_BORDER_WIDTH;

/// A compact row, its bottom line included.
const COMPACT_ROW_HEIGHT: f32 = 32.0;
/// A detailed row's cover: as large as the playback bar's.
const COVER_SIZE: f32 = PLAYBACK_BAR_HEIGHT - 2.0 * CHROME_BORDER_WIDTH;
/// A detailed row: its cover over its bottom line.
const DETAILED_ROW_HEIGHT: f32 = COVER_SIZE + CHROME_BORDER_WIDTH;

/// A row, its bottom line included.
pub(super) const fn row_height(density: Density) -> f32 {
    match density {
        Density::Compact => COMPACT_ROW_HEIGHT,
        Density::Detailed => DETAILED_ROW_HEIGHT,
    }
}

/// The room at the start of a row that its cover takes, which the column
/// titles leave too: none where the rows have no cover.
pub(super) fn cover_room(density: Density) -> Option<View> {
    (density == Density::Detailed).then(|| view().w(px(COVER_SIZE)).h_full().flex_shrink_0())
}

/// The cover a detailed row starts with: that of the track `source`
/// names, filling the row's height over its line; empty until it is read,
/// and for a track that has none. None where the rows have no cover.
pub(super) fn cover(
    store: Store,
    density: Density,
    source: impl Fn(&crate::app::Model) -> Option<Source> + 'static,
) -> Option<View> {
    let room = cover_room(density)?;
    let cover = store.cover(store.select(source));
    let shown = computed(move || cover.with(Option::is_some));
    Some(room.child(when(shown, move || {
        image(move || cover.get().unwrap_or_else(|| ImageSrc::from("")))
            .w(px(COVER_SIZE))
            .h(px(COVER_SIZE))
            .object_fit(ResizeMode::Cover)
    })))
}
