//! The Albums tab: the library's albums as a grid of tiles, each a cover
//! over the album's name and who is on it. A press on one opens the album
//! over the window: what it tells of itself, with the cell that closes it
//! at its end, over its tracks, listed as the library's are.

use std::ops::RangeInclusive;

use nsh_base::{button, theme, ButtonElement};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use super::format::total_duration;
use super::tag_saves::tag_saves_over_panel;
use super::track_list::{track_list, HEADER_HEIGHT as TITLES_HEIGHT};
use super::track_rows::row_height;
use super::BAR_ICON_SIZE;
use crate::app::albums::{Size, Summary, Tile};
use crate::app::listing::Listing;
use crate::app::selection::leave_or;
use crate::app::store::{store, Store};
use crate::app::thumbnails::Source;
use crate::app::{musicbrainz, tag_editor, Layout, Message};
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{
    caption, Edge, Icon, list, menu_divider, menu_row, PanelFit, SHOW_IN_FOLDER, sign_button,
    strip, subject_menu, Tone, window_view,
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

/// The open album's panel: at most this wide.
const PANEL_MAX_WIDTH: f32 = 920.0;
/// The tracks the panel has room for at least, however few the album has.
const MIN_ROWS: usize = 4;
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
const STAT_GAP: f32 = 28.0;
const STAT_GAP_ON_A_PHONE: f32 = 12.0;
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

/// `length` as the screen can draw it: a whole number of its pixels, of
/// which a point has `ratio`.
fn on_pixels(length: f32, ratio: f32) -> f32 {
    (length * ratio).round() / ratio
}

/// Where the tile in `column` of a row of `columns` in `width` is, and how
/// wide: how far from the even share of the row its cell is at, and its
/// width. The tiles take all of the row, and each edge is on a pixel, so
/// that no tile covers the line of the one before.
fn on_the_row(width: f32, columns: u32, column: u32, ratio: f32) -> (f32, f32) {
    let edge = |column: u32| width * column as f32 / columns as f32;
    let (left, right) = (edge(column), edge(column + 1));
    let start = on_pixels(left, ratio);
    (start - left, on_pixels(right, ratio) - start)
}

/// A grid of tiles that fills the width it is laid out in, each against
/// the next with only their lines between them.
#[derive(Clone, Copy)]
pub(super) struct Grid {
    width: Signal<f32>,
    pub(super) columns: Memo<u32>,
    /// How wide a tile is, give or take a pixel.
    side: Memo<f32>,
}

impl Grid {
    /// A grid of tiles at least `least` wide.
    pub(super) fn new(least: impl Fn() -> f32 + 'static) -> Self {
        let width = signal(0.0f32);
        let columns = computed(move || columns_in(width.get(), least()));
        let side = computed(move || {
            on_pixels(width.get() / columns.get() as f32, pixel_ratio())
        });
        Self {
            width,
            columns,
            side,
        }
    }

    /// It was laid out in `frame`.
    pub(super) fn laid_out(self, frame: &Bounds<Points>) {
        self.width.set(frame.size.width.0);
    }

    /// Whether it was laid out.
    pub(super) fn measured(self) -> bool {
        self.width.get() > 0.0
    }

    /// How tall a tile is that is `extra` taller than wide.
    pub(super) fn tall(self, extra: f32) -> Points {
        px(self.side.get() + extra)
    }

    /// `face` as the tile `at`, `extra` taller than wide. It owns its right
    /// and bottom lines, the last of a row only its bottom one: that meets
    /// the tab's own edge.
    pub(super) fn tile(self, face: ButtonElement, at: Position, extra: f32) -> ButtonElement {
        let placed = computed(move || {
            let columns = self.columns.get();
            let column = at.index() as u32 % columns;
            let (shift, wide) = on_the_row(self.width.get(), columns, column, pixel_ratio());
            (shift, wide, column + 1 == columns)
        });
        face.ml(move || px(placed.get().0))
            .w(move || px(placed.get().1))
            .h(move || self.tall(extra))
            .border_r(move || {
                let last = placed.get().2;
                AbsoluteLength::from(px(if last { 0.0 } else { CHROME_BORDER_WIDTH }))
            })
            .border_b_1()
            .border_color(move || theme().border)
    }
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
    let grid = Grid::new(move || least_side(size.get()));

    view()
        .flex_1()
        .min_h(px(0.0))
        .on_layout(move |frame: &Bounds<Points>| grid.laid_out(frame))
        .child(dynamic(move || match notice.get() {
            Some(said) => strip(said)
                .border_b_1()
                .border_color(move || theme().border)
                .into_element(),
            None => view().into_element(),
        }))
        .child(when(move || grid.measured(), move || {
            list(
                move || count.get(),
                move |at| tile(store, at, grid),
            )
            .columns(move || grid.columns.get())
            .estimated_item_size(move || grid.tall(TILE_EXTRA))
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

/// A cell of the `grid`: it shows whichever album it is given. A tile: the
/// album's cover, square, over its name and, in smaller muted text, who is on it, each cut to a line. The album
/// that plays has its name in the accent. A press opens it; the secondary
/// button opens the menu that plays or queues it, or shows its folder.
fn tile(store: Store, at: Position, grid: Grid) -> impl IntoElement {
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

    let face = grid
        .tile(button(), at, TILE_EXTRA)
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

    subject_menu(face, move |menu| {
        menu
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
            // The tags its tracks share.
            .when(tag_editor::OFFERED, |menu| {
                menu.child(menu_row("Edit Tags\u{2026}", move || {
                    ask(&|album| Message::TagEditor(tag_editor::Message::AlbumPressed(album)))
                }))
                .child(menu_row("Look Up on MusicBrainz\u{2026}", move || {
                    ask(&|album| Message::MusicBrainz(musicbrainz::Message::AlbumPressed(album)))
                }))
            })
    })
}

/// The open album, while the model has one.
pub(in crate::app) fn album_view() -> impl IntoElement {
    let store = store();
    page(store, Listing::Album, move || opened(store))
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

/// The page of `listing` over the window, while it is open: made anew when
/// it is raised over another, as the panel made last is in front.
pub(super) fn page<E: IntoElement>(
    store: Store,
    listing: Listing,
    panel: impl Fn() -> E + 'static,
) -> impl IntoElement {
    let layer = store.select(move |model| {
        Vec::from_iter(model.lists(listing).then(|| model.layers[listing.index()]))
    });
    each(layer, |layer: &u32| *layer, move |_, _| panel())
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
    let rows = store.select(move |model| model.rows(listing).len());
    let density = store.select(|model| model.list_preferences.density);
    // The panel has no most of its own down the window: its tracks say
    // how tall it is.
    let most = (PANEL_MAX_WIDTH, f32::INFINITY);
    let panel = move |PanelFit { width, height: room, .. }: PanelFit| {
        let height = computed(move || {
            let listed = rows.get().max(MIN_ROWS) as f32 * row_height(density.get());
            let wanted = HEADER_HEIGHT + TITLES_HEIGHT + listed + 3.0 * CHROME_BORDER_WIDTH;
            wanted.min(room.get())
        });
        view()
            .w(move || px(width.get()))
            .h(move || px(height.get()))
            .bg(move || theme().background)
            .border_1()
            .border_color(move || theme().border)
            .child(header)
            .child(track_list(listing))
            .child(tag_saves_over_panel(listing))
    };
    // Escape and a phone's Back let go of what is selected first.
    let cancel = move || leave_or(store, listing, close);
    window_view(labels, cancel, close, most, panel)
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
    let stats = stats_row()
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
        .child(corner(sign_button(
            Icon::Close,
            BAR_ICON_SIZE,
            "Close album",
            Tone::Danger,
            Edge::Left,
            close,
        )))
}

/// The cell at the top end of a header that is taller than it, with its
/// bottom line.
pub(super) fn corner(cell: impl IntoElement) -> View {
    view()
        .h(px(CLOSE_CELL_SIZE + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(move || theme().border)
        .child(cell)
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

/// The row of [`stat`]s of a panel's header, always one line of them: the
/// header has no height for a second. They stand closer on a phone, where
/// the width left beside the cover holds four only so, and with the room
/// under the cell that closes the panel, which is no lower than itself.
pub(super) fn stats_row() -> View {
    let (gap, under) = match Layout::current() {
        Layout::Desktop => (STAT_GAP, 0.0),
        Layout::Mobile => (STAT_GAP_ON_A_PHONE, CLOSE_CELL_SIZE),
    };
    view()
        .flex_row()
        .overflow_hidden()
        .gap(px(gap))
        .mr(px(-under))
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
        assert!(least_side(Size::Small) < least && least < least_side(Size::Large));
    }

    #[test]
    fn the_tiles_of_a_row_share_it_and_every_line_is_on_a_pixel() {
        for (width, columns, ratio) in
            [(1_582.0, 9, 1.0), (1_000.0, 3, 1.0), (411.5, 2, 2.625), (1_333.0, 7, 1.25)]
        {
            let mut end = 0.0;
            for column in 0..columns {
                let (shift, wide) = on_the_row(width, columns, column, ratio);
                let cell = width * column as f32 / columns as f32;
                // Where the one before ended.
                assert!((cell + shift - end).abs() < 0.01, "{width}: {column}");
                end = cell + shift + wide;
                assert!((end * ratio - (end * ratio).round()).abs() < 0.01, "{width}: {column}");
                assert!((wide - width / columns as f32).abs() <= 1.0 / ratio + 0.01);
            }
            assert!((end - width).abs() <= 0.5 / ratio + 0.01);
        }
    }
}
