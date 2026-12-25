//! Artists: how large the Artists tab's covers are and the order its
//! artists are in; who a track is read as crediting; and how the artist it
//! opens shows: its cover, the order of its songs and their columns. The
//! Genres tab's grid and the genre it opens are shown the same way, but
//! for their columns, which are among the lists'.

use nsh_base::{theme, ButtonElement};
use nsh_core::prelude::*;

use super::lists::columns;
use crate::app::albums::Size;
use crate::app::artists::{Credits, Order, Preferences, SongOrder};
use crate::app::lists::List;
use crate::app::store::Store;
use crate::app::Message;
use crate::ui::{self, chrome_text_button, label_column_row, section_title};

/// Artists: the grid's covers, small to large, and its order; where shared
/// credits split and whether album artists count; then the open artist's
/// cover, the order of their songs, and the columns those are listed in.
pub(super) fn page(store: Store) -> View {
    let border = move || theme().border;
    let preferences = store.select(|model| model.artists.preferences);
    let pick = move |label, chosen: fn(Preferences) -> bool, message: Message| {
        pick(store, preferences, label, chosen, message)
    };
    let reset = chrome_text_button("Reset", move || {
        store.dispatch(Message::ListColumnsReset(List::Artists))
    })
    .border_l_1()
    .border_color(border);

    view()
        .w_full()
        .child(section_title("Artists and Genres grid"))
        .child(label_column_row("Covers").children(Size::ALL.map(|size| {
            choice(store, preferences, size.label(), size, |p| p.size, Message::ArtistSizeChosen)
        })))
        .child(label_column_row("Sort by").children(Order::ALL.map(|order| {
            choice(store, preferences, order.label(), order, |p| p.order, Message::ArtistOrderChosen)
        })))
        .child(section_title("Credits"))
        .child(label_column_row("Split").children(Credits::ALL.map(|credits| {
            choice(
                store,
                preferences,
                credits.label(),
                credits,
                |p| p.credits,
                Message::ArtistCreditsChosen,
            )
        })))
        .child(
            label_column_row("Albums")
                .child(pick(
                    "Track artist only",
                    |p| !p.album_artists,
                    Message::ArtistAlbumArtistsChosen(false),
                ))
                .child(pick(
                    "Album artist too",
                    |p| p.album_artists,
                    Message::ArtistAlbumArtistsChosen(true),
                )),
        )
        .child(section_title("Open artist or genre"))
        .child(
            label_column_row("Cover")
                .child(pick("Hidden", |p| !p.cover, Message::ArtistCoverChosen(false)))
                .child(pick("Shown", |p| p.cover, Message::ArtistCoverChosen(true))),
        )
        .child(label_column_row("Songs by").children(SongOrder::ALL.map(|order| {
            choice(
                store,
                preferences,
                order.label(),
                order,
                |p| p.songs,
                Message::ArtistSongOrderChosen,
            )
        })))
        .child(section_title("Columns").child(reset))
        .child(columns(store, Some(List::Artists)))
}

/// The cell that chooses `value`, chosen while `read` of the preferences
/// gives it.
fn choice<T: Copy + PartialEq + 'static>(
    store: Store,
    preferences: Memo<Preferences>,
    label: &'static str,
    value: T,
    read: fn(Preferences) -> T,
    message: fn(T) -> Message,
) -> ButtonElement {
    pick(
        store,
        preferences,
        label,
        move |p| read(p) == value,
        message(value),
    )
}

/// The cell that sends `message`, chosen while `chosen` holds of the
/// preferences.
fn pick(
    store: Store,
    preferences: Memo<Preferences>,
    label: &'static str,
    chosen: impl Fn(Preferences) -> bool + Copy + 'static,
    message: Message,
) -> ButtonElement {
    ui::choice(
        label,
        move || chosen(preferences.get()),
        move || store.dispatch(message.clone()),
    )
    .border_l_1()
    .border_color(move || theme().border)
}
