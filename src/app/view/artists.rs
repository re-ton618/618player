//! The Artists tab: everyone the library credits as a grid of tiles, each
//! the cover of an album of theirs over their name and how much of the
//! library they are on. A press on one opens the artist over the window,
//! as the Albums tab opens an album: what they tell of themselves over
//! every song they are on, listed as the library's are. The Genres tab is
//! the same of the library's genres: what differs is a [`Shelf`].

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
use crate::app::genres;
use crate::app::listing::Listing;
use crate::app::store::{store, Store};
use crate::app::{Message, Model};
use crate::library::Track;
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{chrome_button, menu_divider, menu_row, strip, subject_menu, Icon, Tone};

/// What the tab shows tiles of, and opens over the window.
#[derive(Clone, Copy)]
struct Shelf {
    tiles: fn(&Model) -> &[Tile],
    /// Whether the track is of what the tile of this key is of.
    is_of: fn(&Model, &Track, &str) -> bool,
    opened: fn(&Model) -> bool,
    summary: fn(&Model) -> Option<&Summary>,
    grid: fn(&Store) -> ElementRef,
    listing: Listing,
    /// What the tab says with no tile to show: of a library that has
    /// none, and of a search that finds none.
    none: &'static str,
    none_found: &'static str,
    /// The word over the open one's name, the name of its dialog, what
    /// closes that, and what its cover is.
    tag: &'static str,
    label: &'static str,
    close_label: &'static str,
    cover_label: &'static str,
    /// The tile of this key was pressed, or a row of its menu was.
    open: fn(SharedString) -> Message,
    close: fn() -> Message,
    play: fn(SharedString) -> Message,
    queue: fn(SharedString, bool) -> Message,
}

const ARTISTS: Shelf = Shelf {
    tiles: |model| model.artists.tiles(),
    is_of: |model, track, key| model.artists.credits(track, key),
    opened: |model| model.artists.opened().is_some(),
    summary: |model| model.artists.summary(),
    grid: Store::artist_grid,
    listing: Listing::Artist,
    none: "No artists yet. Music tagged with an artist shows here once it is in the library.",
    none_found: "No artists match the search.",
    tag: "ARTIST",
    label: "Artist",
    close_label: "Close artist",
    cover_label: "Artist cover",
    open: Message::ArtistPressed,
    close: || Message::ArtistClosed,
    play: Message::ArtistPlayPressed,
    queue: |artist, next| Message::ArtistQueuePressed { artist, next },
};

const GENRES: Shelf = Shelf {
    tiles: |model| model.genres.tiles(),
    is_of: |_, track, key| genres::is_of(track, key),
    opened: |model| model.genres.opened().is_some(),
    summary: |model| model.genres.summary(),
    grid: Store::genre_grid,
    listing: Listing::Genre,
    none: "No genres yet. Music shows here by its genre once it is in the library.",
    none_found: "No genres match the search.",
    tag: "GENRE",
    label: "Genre",
    close_label: "Close genre",
    cover_label: "Genre cover",
    open: |genre| Message::Genres(genres::Message::Pressed(genre)),
    close: || Message::Genres(genres::Message::Closed),
    play: |genre| Message::Genres(genres::Message::PlayPressed(genre)),
    queue: |genre, next| Message::Genres(genres::Message::QueuePressed { genre, next }),
};

/// The Artists tab: the artists the search finds, in the order the user
/// chose.
pub(super) fn artists() -> impl IntoElement {
    grid(ARTISTS)
}

/// The Genres tab: the genres the search finds, in that order too.
pub(super) fn genres() -> impl IntoElement {
    grid(GENRES)
}

/// The tiles of `shelf` as a grid that fills the tab's width with tiles of
/// the size the user chose; a virtualized list, a row of tiles a row.
fn grid(shelf: Shelf) -> impl IntoElement {
    let store = store();
    let count = store.select(move |model| (shelf.tiles)(model).len());
    let size = store.select(|model| model.artists.preferences.size);
    // What the tab says in place of the grid.
    let notice = store.select(move |model| {
        if !(shelf.tiles)(model).is_empty() {
            None
        } else if model.search_query.trim().is_empty() {
            Some(shelf.none)
        } else {
            Some(shelf.none_found)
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
                move |at| tile(store, shelf, at, side, columns),
            )
            .columns(move || columns.get())
            .estimated_item_size(move || px(side.get() + TILE_EXTRA))
            .flex_1()
            .element_ref(&(shelf.grid)(&store))
        }))
}

/// A cell of the grid, as an album's is: the cover of an album of theirs,
/// square, over their name and, in smaller muted text, how many songs and
/// albums they are on. The artist of the track that plays has their name
/// in the accent. A press opens them; the secondary button opens the menu
/// that plays or queues their songs.
fn tile(
    store: Store,
    shelf: Shelf,
    at: Position,
    side: Memo<f32>,
    columns: Memo<u32>,
) -> impl IntoElement {
    let shown = store.select(move |model| (shelf.tiles)(model).get(at.index()).cloned());
    let playing = store.select(move |model| {
        let Some(tile) = (shelf.tiles)(model).get(at.index()) else {
            return false;
        };
        model
            .current_track()
            .is_some_and(|track| (shelf.is_of)(model, track, &tile.key))
    });
    let cover = store.album_cover(store.select(move |model| {
        (shelf.tiles)(model)
            .get(at.index())
            .map(|tile| tile.cover.clone())
    }));
    let has_cover = computed(move || cover.with(Option::is_some));
    let read = move |of: fn(&Tile) -> SharedString| {
        move || shown.with(|tile| tile.as_ref().map(of).unwrap_or_default())
    };
    // What the cell shows when it is asked about, not when it was made.
    let ask = move |message: &dyn Fn(SharedString) -> Message| {
        let key = shown.with_untracked(|tile| tile.as_ref().map(|tile| tile.key.clone()));
        if let Some(key) = key {
            store.dispatch(message(key));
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
            text(read(|tile| tile.name.clone()))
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
            text(read(|tile| tile.detail.clone()))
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
        .accessibility_label(read(|tile| {
            SharedString::from(format!("{}, {}", tile.name, tile.detail))
        }))
        .on_press(move || ask(&shelf.open))
        .child(art)
        .child(info);

    subject_menu(face, move |menu| {
        menu
            .child(menu_row("Open", move || ask(&shelf.open)))
            .child(menu_divider())
            .child(menu_row("Play", move || ask(&shelf.play)))
            .child(menu_row("Play Next", move || ask(&|key| (shelf.queue)(key, true))))
            .child(menu_row("Add to Queue", move || ask(&|key| (shelf.queue)(key, false))))
    })
}

/// The open artist, while the model has one.
pub(in crate::app) fn artist_view() -> impl IntoElement {
    opened(ARTISTS)
}

/// The open genre, while the model has one.
pub(in crate::app) fn genre_view() -> impl IntoElement {
    opened(GENRES)
}

fn opened(shelf: Shelf) -> impl IntoElement {
    let store = store();
    let open = store.select(move |model| (shelf.opened)(model));
    when(open, move || {
        let close = move || store.dispatch((shelf.close)());
        overlay(
            store,
            shelf.listing,
            (shelf.label, shelf.close_label),
            close,
            header(store, shelf, close),
        )
    })
}

/// What the open artist tells of themselves, on `card` with its bottom
/// line: a cover of theirs, where the user has it shown; their name over
/// what they play the most of (a genre's, over who it has the most of);
/// how many songs and albums they are on, how long those play and how
/// often they were listened to; and at its end the cell that closes them.
fn header(store: Store, shelf: Shelf, close: impl Fn() + Copy + 'static) -> View {
    let border = move || theme().border;
    let summary = store.select(move |model| (shelf.summary)(model).cloned());
    let with_cover = store.select(|model| model.artists.preferences.cover);
    let read = move |of: fn(&Summary) -> SharedString| {
        move || summary.with(|summary| summary.as_ref().map(of).unwrap_or_default())
    };

    let identity = view()
        .w_full()
        .gap(px(4.0))
        .child(tag(shelf.tag))
        .child(
            text(read(|summary| summary.name.clone()))
                .text_size(px(NAME_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .child(
            text(read(|summary| summary.about.clone()))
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
                store.select(move |model| {
                    (shelf.summary)(model).map(|summary| summary.cover.clone())
                }),
                shelf.cover_label,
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
                shelf.close_label,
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
