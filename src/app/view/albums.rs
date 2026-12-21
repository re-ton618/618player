//! The Albums tab: the library's albums as a grid of tiles, each a cover
//! over the album's name and who is on it. A press on one opens the album
//! over the window: what it tells of itself, with the cell that closes it
//! at its end, over its tracks, listed as the library's are.

use std::ops::RangeInclusive;

use nsh_base::{button, dialog, theme};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use super::format::total_duration;
use super::track_list::{track_list, HEADER_HEIGHT as TITLES_HEIGHT};
use super::track_rows::row_height;
use super::BAR_ICON_SIZE;
use crate::app::albums::{Size, Summary, Tile};
use crate::app::listing::Listing;
use crate::app::store::{store, Store};
use crate::app::thumbnails::Source;
use crate::app::{tag_editor, Message};
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{
    caption, chrome_button, menu_divider, menu_row, strip, subject_menu, Icon, Tone, SHOW_IN_FOLDER,
};

/// The block under a tile's cover: the album's name over who is on it,
/// inset 8.
pub(super) const INFO_HEIGHT: f32 = 46.0;
pub(super) const INFO_PADDING: f32 = 8.0;
pub(super) const INFO_GAP: f32 = 3.0;
pub(super) const TITLE_TEXT_SIZE: f32 = 12.0;
pub(super) const ARTISTS_TEXT_SIZE: f32 = 10.0;
/// What a tile is taller than it is wide by: the line under its cover,
/// the block under that and its bottom line, less the right line its
/// square cover is narrower by.
pub(super) const TILE_EXTRA: f32 = INFO_HEIGHT + CHROME_BORDER_WIDTH;

/// The open album's panel: at most this wide, and clear of the window's
/// edges by its margin (less in a window as narrow as a phone's).
const PANEL_MAX_WIDTH: f32 = 920.0;
const PANEL_MARGIN: f32 = 32.0;
const NARROW_PANEL_MARGIN: f32 = 8.0;
const NARROW_WINDOW: f32 = 600.0;
/// The tracks the panel has room for at least, however few the album has.
const MIN_ROWS: usize = 4;
/// What the window shows through the backdrop.
const BACKDROP_OPACITY: f32 = 0.6;
/// The panel's header: what the album tells of itself, inset 16 across,
/// 14 down, with its bottom line; its cover, where it shows one, a square
/// as tall.
pub(super) const HEADER_HEIGHT: f32 = 132.0;
pub(super) const HEADER_PADDING_X: f32 = 16.0;
pub(super) const HEADER_PADDING_Y: f32 = 14.0;
/// The cell that closes the album: square, at the header's top end.
pub(super) const CLOSE_CELL_SIZE: f32 = 32.0;
pub(super) const NAME_TEXT_SIZE: f32 = 20.0;
pub(super) const ARTIST_TEXT_SIZE: f32 = 12.0;
pub(super) const STAT_GAP: f32 = 28.0;
const STAT_TEXT_SIZE: f32 = 12.0;
const TAG_TEXT_SIZE: f32 = 9.0;
const TAG_LETTER_SPACING: f32 = 0.8;

/// The least a tile's side is: the grid has as many columns as fit at it,
/// and they share what room is left.
pub(super) const fn least_side(size: Size) -> f32 {
    match size {
        Size::Small => 124.0,
        Size::Medium => 164.0,
        Size::Large => 224.0,
    }
}

/// How many tiles at least `least` wide fit side by side in `width`.
pub(super) fn columns_in(width: f32, least: f32) -> u32 {
    ((width / least).floor() as u32).max(1)
}

/// How wide each of `columns` tiles is in `width`: they take all of it.
pub(super) fn side_in(width: f32, columns: u32) -> f32 {
    (width / columns.max(1) as f32).max(0.0)
}

/// The Albums tab: the albums the search finds, in the order the user
/// chose, as a grid that fills the tab's width with tiles of the size the
/// user chose, each against the next with only their lines between them;
/// a virtualized list, a row of tiles a row, that reads the covers of the
/// tiles it comes near ahead of them.
pub(super) fn albums() -> impl IntoElement {
    let store = store();
    let count = store.select(|model| model.albums.tiles().len());
    let size = store.select(|model| model.albums.preferences.size);
    // What the tab says in place of the grid.
    let notice = store.select(|model| {
        if !model.albums.tiles().is_empty() {
            None
        } else if model.search_query.trim().is_empty() {
            Some("No albums yet. Music tagged with an album shows here once it is in the library.")
        } else {
            Some("No albums match the search.")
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
            .on_prefetch(move |tiles: &RangeInclusive<usize>| {
                store.prefetch_album_covers(|model| {
                    let shown = model.albums.tiles();
                    tiles
                        .clone()
                        .filter_map(|at| shown.get(at))
                        .map(|album| album.cover.clone())
                        .collect()
                });
            })
            .flex_1()
            .element_ref(&store.album_grid())
        }))
}

/// A cell of the grid: it shows whichever album it is given. A tile
/// `side` wide that owns its right and bottom lines, the last of a row of
/// `columns` only its bottom one: the album's cover, square, over its name
/// and, in smaller muted text, who is on it, each cut to a line. The album
/// that plays has its name in the accent. A press opens it; the secondary
/// button opens the menu that plays or queues it, or shows its folder.
fn tile(store: Store, at: Position, side: Memo<f32>, columns: Memo<u32>) -> impl IntoElement {
    let shown = store.select(move |model| model.albums.tiles().get(at.index()).cloned());
    let playing = store.select(move |model| {
        let album = model.albums.tiles().get(at.index());
        let current = model.current_track().map(|track| track.album_identity());
        album.is_some_and(|album| current == Some(album.identity.as_str()))
    });
    let cover = store.album_cover(store.select(move |model| {
        model
            .albums
            .tiles()
            .get(at.index())
            .map(|album| album.cover.clone())
    }));
    let has_cover = computed(move || cover.with(Option::is_some));
    let read = move |of: fn(&Tile) -> SharedString| {
        move || shown.with(|album| album.as_ref().map(of).unwrap_or_default())
    };
    // The album the cell shows when it is asked about, not when it was made.
    let ask = move |message: &dyn Fn(SharedString) -> Message| {
        let album =
            shown.with_untracked(|album| album.as_ref().map(|album| album.identity.clone()));
        if let Some(album) = album {
            store.dispatch(message(album));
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
            text(read(|album| album.title.clone()))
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
            text(read(|album| album.artists.clone()))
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
        .accessibility_label(read(|album| {
            SharedString::from(format!("{}, {}", album.title, album.artists))
        }))
        .on_press(move || ask(&Message::AlbumPressed))
        .child(art)
        .child(info);

    subject_menu(face)
        .child(menu_row("Open", move || ask(&Message::AlbumPressed)))
        .child(menu_divider())
        .child(menu_row("Play", move || ask(&Message::AlbumPlayPressed)))
        .child(menu_row("Play Next", move || {
            ask(&|album| Message::AlbumQueuePressed { album, next: true })
        }))
        .child(menu_row("Add to Queue", move || {
            ask(&|album| Message::AlbumQueuePressed { album, next: false })
        }))
        .when_some(SHOW_IN_FOLDER, |menu, label| {
            menu.child(menu_divider()).child(menu_row(label, move || {
                ask(&Message::ShowAlbumInFolderPressed)
            }))
        })
        // The tags its tracks share: no list selects several tracks, so
        // an album or a playlist is what several are edited by.
        .when(tag_editor::OFFERED, |menu| {
            menu.child(menu_row("Edit Tags\u{2026}", move || {
                ask(&|album| Message::TagEditor(tag_editor::Message::AlbumPressed(album)))
            }))
        })
}

/// The open album, while the model has one.
pub(in crate::app) fn album_view() -> impl IntoElement {
    let store = store();
    let open = store.select(|model| model.albums.opened().is_some());
    when(open, move || opened(store))
}

/// The album over the window: a panel in its middle, as tall as its
/// tracks need and no taller than the window has room for, its header
/// over its tracks. Escape, a press outside it and its close cell close
/// it.
fn opened(store: Store) -> impl IntoElement {
    let close = move || store.dispatch(Message::AlbumClosed);
    overlay(
        store,
        Listing::Album,
        ("Album", "Close album"),
        close,
        header(store, close),
    )
}

/// A panel in the window's middle, `header` over the tracks of
/// `listing`: as tall as they need and no taller than the window has room
/// for. Escape and a press outside it `close` it; `labels` name the
/// dialog and what closes it.
pub(super) fn overlay(
    store: Store,
    listing: Listing,
    labels: (&'static str, &'static str),
    close: impl Fn() + Copy + 'static,
    header: View,
) -> impl IntoElement {
    let (label, close_label) = labels;
    let rows = store.select(move |model| model.rows(listing).len());
    let density = store.select(|model| model.list_preferences.density);
    // The room the window has, once it is laid out.
    let room = signal((0.0f32, 0.0f32));
    let margin = move |width: f32| {
        if width < NARROW_WINDOW {
            NARROW_PANEL_MARGIN
        } else {
            PANEL_MARGIN
        }
    };
    let width = computed(move || {
        let (room, _) = room.get();
        if room <= 0.0 {
            return PANEL_MAX_WIDTH;
        }
        (room - 2.0 * margin(room)).clamp(0.0, PANEL_MAX_WIDTH)
    });
    let height = computed(move || {
        let listed = rows.get().max(MIN_ROWS) as f32 * row_height(density.get());
        let wanted = HEADER_HEIGHT + TITLES_HEIGHT + listed + 3.0 * CHROME_BORDER_WIDTH;
        let (across, room) = room.get();
        if room <= 0.0 {
            return wanted;
        }
        wanted.min((room - 2.0 * margin(across)).max(0.0))
    });

    let panel = view()
        .w(move || px(width.get()))
        .h(move || px(height.get()))
        .bg(move || theme().background)
        .border_1()
        .border_color(move || theme().border)
        .child(header)
        .child(track_list(listing));

    dialog()
        .animation(ModalAnimation::Fade)
        .label(label)
        .on_cancel(close)
        .child(
            view()
                .flex_1()
                .w_full()
                .h_full()
                .items_center()
                .justify_center()
                .on_layout(move |frame: &Bounds<Points>| {
                    room.set((frame.size.width.0, frame.size.height.0));
                })
                .child(
                    button()
                        .absolute()
                        .top(px(0.0))
                        .bottom(px(0.0))
                        .left(px(0.0))
                        .right(px(0.0))
                        .bg(move || theme().background.opacity(BACKDROP_OPACITY))
                        .accessibility_label(close_label)
                        .on_press(close),
                )
                .child(panel),
        )
}

/// What the open album tells of itself, on `card` with its bottom line:
/// its cover, where the user has it shown; its name over who it is filed
/// under; how many tracks it has, its year, how long it plays and what its
/// files are; and at its end the cell that closes it.
fn header(store: Store, close: impl Fn() + Copy + 'static) -> View {
    let border = move || theme().border;
    let summary = store.select(|model| model.albums.summary().cloned());
    let with_cover = store.select(|model| model.albums.preferences.cover);
    let read = move |of: fn(&Summary) -> SharedString| {
        move || summary.with(|summary| summary.as_ref().map(of).unwrap_or_default())
    };
    let formatted = computed(move || {
        summary.with(|summary| {
            summary
                .as_ref()
                .is_some_and(|summary| !summary.format.is_empty())
        })
    });

    let identity = view()
        .w_full()
        .gap(px(4.0))
        .child(tag("ALBUM"))
        .child(
            text(read(|summary| summary.title.clone()))
                .text_size(px(NAME_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .child(
            text(read(|summary| summary.artist.clone()))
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
            "TRACKS",
            read(|summary| summary.tracks.to_string().into()),
        ))
        .child(stat("YEAR", read(|summary| year(summary).into())))
        .child(stat(
            "DURATION",
            read(|summary| total_duration(summary.duration_ms).into()),
        ))
        .child(when(formatted, move || {
            stat("FORMAT", read(|summary| summary.format.clone()))
        }));

    view()
        .w_full()
        .h(px(HEADER_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_b_1()
        .border_color(border)
        .child(when(with_cover, move || art(store)))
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
                "Close album",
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

/// The open album's cover, a square as tall as the header with its right
/// line: empty until it is read, and for an album that has none.
fn art(store: Store) -> View {
    cover_square(
        store,
        store.select(|model| model.albums.summary().map(|summary| summary.cover.clone())),
        "Album cover",
    )
}

/// The cover `source` names, a square as tall as a panel's header with
/// its right line: empty until it is read, and where there is none.
pub(super) fn cover_square(
    store: Store,
    source: Memo<Option<Source>>,
    label: &'static str,
) -> View {
    let cover = store.album_cover(source);
    let shown = computed(move || cover.with(Option::is_some));
    view()
        .w(px(HEADER_HEIGHT + CHROME_BORDER_WIDTH))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .bg(move || theme().background)
        .border_r_1()
        .border_color(move || theme().border)
        .child(
            when(shown, move || {
                image(move || cover.get().unwrap_or_else(|| ImageSrc::from("")))
                    .w(px(HEADER_HEIGHT))
                    .h(px(HEADER_HEIGHT))
                    .object_fit(ResizeMode::Cover)
                    .label(label)
                    .into_element()
            })
            .otherwise(move || {
                text("No artwork")
                    .text_size(px(TAG_TEXT_SIZE + 1.0))
                    .text_color(tokens::text_faint)
                    .into_element()
            }),
        )
}

/// A 9pt tag, semibold and spaced, muted.
pub(super) fn tag(label: &'static str) -> Text {
    caption(label, TAG_TEXT_SIZE)
        .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
        .text_color(move || theme().muted_foreground)
}

/// A figure of the header: its tag over it.
pub(super) fn stat(label: &'static str, value: impl Fn() -> SharedString + 'static) -> View {
    view()
        .gap(px(4.0))
        .role(AccessibilityRole::Text)
        .child(tag(label))
        .child(
            text(value)
                .text_size(px(STAT_TEXT_SIZE))
                .number_of_lines(1)
                .tabular_nums()
                .text_color(move || theme().foreground),
        )
}

/// "1994", or a dash when the album tells none.
fn year(summary: &Summary) -> String {
    summary
        .year
        .map_or_else(|| "\u{2014}".to_owned(), |year| year.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_has_as_many_columns_as_fit_and_they_share_the_width() {
        let least = least_side(Size::Medium);
        // Not even one fits: one all the same.
        assert_eq!(columns_in(100.0, least), 1);
        let fits = |columns: f32| columns * least;
        assert_eq!(columns_in(fits(3.0), least), 3);
        assert_eq!(columns_in(fits(3.0) - 1.0, least), 2);
        assert_eq!(side_in(fits(3.0), 3), least);
        // The room left over is the tiles'.
        assert!(side_in(fits(3.0) + 30.0, 3) > least);
        assert!(least_side(Size::Small) < least && least < least_side(Size::Large));
    }
}
