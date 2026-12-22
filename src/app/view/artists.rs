//! The Artists tab: everyone the library credits as a grid of tiles, each
//! the cover of an album of theirs over their name and how much of the
//! library they are on. A press on one opens the artist over the window,
//! as the Albums tab opens an album: what they tell of themselves over
//! every song they are on, listed as the library's are.

use nsh_base::{button, theme};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use super::albums::{
    columns_in, cover_square, least_side, overlay, side_in, stat, tag, ARTISTS_TEXT_SIZE,
    ARTIST_TEXT_SIZE, CLOSE_CELL_SIZE, HEADER_HEIGHT, HEADER_PADDING_X, HEADER_PADDING_Y, INFO_GAP,
    INFO_HEIGHT, INFO_PADDING, NAME_TEXT_SIZE, STAT_GAP, TILE_EXTRA, TITLE_TEXT_SIZE,
};
use super::format::total_duration;
use super::BAR_ICON_SIZE;
use crate::app::artists::{Summary, Tile};
use crate::app::listing::Listing;
use crate::app::store::{store, Store};
use crate::app::Message;
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{chrome_button, menu_divider, menu_row, strip, subject_menu, Icon, Tone};

/// The Artists tab: the artists the search finds, in the order the user
/// chose, as a grid that fills the tab's width with tiles of the size the
/// user chose; a virtualized list, a row of tiles a row.
pub(super) fn artists() -> impl IntoElement {
    let store = store();
    let count = store.select(|model| model.artists.tiles().len());
    let size = store.select(|model| model.artists.preferences.size);
    // What the tab says in place of the grid.
    let notice = store.select(|model| {
        if !model.artists.tiles().is_empty() {
            None
        } else if model.search_query.trim().is_empty() {
            Some(
                "No artists yet. Music tagged with an artist shows here once it is in the library.",
            )
        } else {
            Some("No artists match the search.")
        }
    });
    let width = signal(0.0f32);
    let measured = computed(move || width.get() > 0.0);
    let columns = computed(move || columns_in(width.get(), least_side(size.get())));
    let side = computed(move || side_in(width.get(), columns.get()));

    view()
        .flex_1()
        .min_h(px(0.0))
        .on_layout(move |frame: &Bounds<Points>| width.set(frame.size.width.0))
        .child(dynamic(move || match notice.get() {
            Some(said) => strip(said)
                .border_b_1()
                .border_color(move || theme().border)
                .into_element(),
            None => view().into_element(),
        }))
        .child(when(measured, move || {
            list(
                move || count.get(),
                move |at| tile(store, at, side, columns),
            )
            .columns(move || columns.get())
            .estimated_item_size(move || px(side.get() + TILE_EXTRA))
            .flex_1()
            .element_ref(&store.artist_grid())
        }))
}

/// A cell of the grid, as an album's is: the cover of an album of theirs,
/// square, over their name and, in smaller muted text, how many songs and
/// albums they are on. The artist of the track that plays has their name
/// in the accent. A press opens them; the secondary button opens the menu
/// that plays or queues their songs.
fn tile(store: Store, at: Position, side: Memo<f32>, columns: Memo<u32>) -> impl IntoElement {
    let shown = store.select(move |model| model.artists.tiles().get(at.index()).cloned());
    let playing = store.select(move |model| {
        let Some(artist) = model.artists.tiles().get(at.index()) else {
            return false;
        };
        model
            .current_track()
            .is_some_and(|track| model.artists.credits(track, &artist.key))
    });
    let cover = store.album_cover(store.select(move |model| {
        model
            .artists
            .tiles()
            .get(at.index())
            .map(|artist| artist.cover.clone())
    }));
    let has_cover = computed(move || cover.with(Option::is_some));
    let read = move |of: fn(&Tile) -> SharedString| {
        move || shown.with(|artist| artist.as_ref().map(of).unwrap_or_default())
    };
    // The artist the cell shows when it is asked about, not when it was
    // made.
    let ask = move |message: &dyn Fn(SharedString) -> Message| {
        let artist =
            shown.with_untracked(|artist| artist.as_ref().map(|artist| artist.key.clone()));
        if let Some(artist) = artist {
            store.dispatch(message(artist));
        }
    };
    let border = move || theme().border;

    let art = view()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .bg(move || theme().card)
        .child(when(has_cover, move || {
            image(move || cover.get().unwrap_or_else(|| ImageSrc::from("")))
                .w_full()
                .h_full()
                .object_fit(ResizeMode::Cover)
        }));
    let info = view()
        .w_full()
        .h(px(INFO_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .px(px(INFO_PADDING))
        .justify_center()
        .gap(px(INFO_GAP))
        .border_t_1()
        .border_color(border)
        .child(
            text(read(|artist| artist.name.clone()))
                .text_size(px(TITLE_TEXT_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .number_of_lines(1)
                .text_color(move || {
                    if playing.get() {
                        theme().primary
                    } else {
                        theme().foreground
                    }
                }),
        )
        .child(
            text(read(|artist| artist.detail.clone()))
                .text_size(px(ARTISTS_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        );

    // The last tile of a row meets the tab's own edge.
    let right_line = move || {
        let last = (at.index() as u32 + 1).is_multiple_of(columns.get().max(1));
        AbsoluteLength::from(px(if last { 0.0 } else { CHROME_BORDER_WIDTH }))
    };
    let face = button()
        .w_full()
        .h(move || px(side.get() + TILE_EXTRA))
        .border_r(right_line)
        .border_b_1()
        .border_color(border)
        .transition_colors()
        .style_when(playing, |s| s.bg(move || theme().card))
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .accessibility_label(read(|artist| {
            SharedString::from(format!("{}, {}", artist.name, artist.detail))
        }))
        .on_press(move || ask(&Message::ArtistPressed))
        .child(art)
        .child(info);

    subject_menu(face, move |menu| {
        menu
            .child(menu_row("Open", move || ask(&Message::ArtistPressed)))
            .child(menu_divider())
            .child(menu_row("Play", move || ask(&Message::ArtistPlayPressed)))
            .child(menu_row("Play Next", move || {
                ask(&|artist| Message::ArtistQueuePressed { artist, next: true })
            }))
            .child(menu_row("Add to Queue", move || {
                ask(&|artist| Message::ArtistQueuePressed {
                    artist,
                    next: false,
                })
            }))
    })
}

/// The open artist, while the model has one.
pub(in crate::app) fn artist_view() -> impl IntoElement {
    let store = store();
    let open = store.select(|model| model.artists.opened().is_some());
    when(open, move || {
        let close = move || store.dispatch(Message::ArtistClosed);
        overlay(
            store,
            Listing::Artist,
            ("Artist", "Close artist"),
            close,
            header(store, close),
        )
    })
}

/// What the open artist tells of themselves, on `card` with its bottom
/// line: a cover of theirs, where the user has it shown; their name over
/// what they play the most of; how many songs and albums they are on, how
/// long those play and how often they were listened to; and at its end the
/// cell that closes them.
fn header(store: Store, close: impl Fn() + Copy + 'static) -> View {
    let border = move || theme().border;
    let summary = store.select(|model| model.artists.summary().cloned());
    let with_cover = store.select(|model| model.artists.preferences.cover);
    let read = move |of: fn(&Summary) -> SharedString| {
        move || summary.with(|summary| summary.as_ref().map(of).unwrap_or_default())
    };

    let identity = view()
        .w_full()
        .gap(px(4.0))
        .child(tag("ARTIST"))
        .child(
            text(read(|summary| summary.name.clone()))
                .text_size(px(NAME_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .child(
            text(read(|summary| summary.genres.clone()))
                .text_size(px(ARTIST_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        );
    let stats = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .gap(px(STAT_GAP))
        .child(stat(
            "SONGS",
            read(|summary| summary.songs.to_string().into()),
        ))
        .child(stat(
            "ALBUMS",
            read(|summary| summary.albums.to_string().into()),
        ))
        .child(stat(
            "DURATION",
            read(|summary| total_duration(summary.duration_ms).into()),
        ))
        .child(stat(
            "PLAYS",
            read(|summary| summary.plays.to_string().into()),
        ));

    view()
        .w_full()
        .h(px(HEADER_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_b_1()
        .border_color(border)
        .child(when(with_cover, move || {
            cover_square(
                store,
                store.select(|model| model.artists.summary().map(|summary| summary.cover.clone())),
                "Artist cover",
            )
        }))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(HEADER_PADDING_X))
                .py(px(HEADER_PADDING_Y))
                .justify_between()
                .selectable(true)
                .child(identity)
                .child(stats),
        )
        .child(
            chrome_button(
                Icon::Close,
                BAR_ICON_SIZE,
                "Close artist",
                Tone::Danger,
                close,
            )
            .w(px(CLOSE_CELL_SIZE))
            .h(px(CLOSE_CELL_SIZE + CHROME_BORDER_WIDTH))
            .border_l_1()
            .border_b_1()
            .border_color(border),
        )
}
