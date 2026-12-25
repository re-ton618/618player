//! A listing of tracks: its column titles over a virtualized list, a row
//! a track. Which columns it has, and in what order, is the user's choice
//! ([`Layout`]); its rows and their order are the model's.

use std::ops::RangeInclusive;

use nsh_base::{button, theme};
use nsh_core::prelude::*;

use super::columns;
use super::track_menu::track_menu;
use super::track_rows::{cover, cover_room, has_covers, row_height, Layout};
use crate::app::dates;
use crate::app::folders::{self, Message as FoldersMessage};
use crate::app::listing::Listing;
use crate::app::lists::{Column, Density, List};
use crate::app::store::{store, Store};
use crate::app::thumbnails::Source;
use crate::app::Message;
use crate::library::{Opinion, SortDirection, Track};
use crate::ui::{caption, Icon};

/// The column titles: 28 and their bottom line.
pub(super) const HEADER_HEIGHT: f32 = 29.0;
const HEADER_TEXT_SIZE: f32 = 10.0;
const HEADER_LETTER_SPACING: f32 = 0.8;
const SORT_ICON_SIZE: f32 = 8.0;
const CELL_TEXT_SIZE: f32 = 12.0;
const CELL_GAP: f32 = 12.0;
const HORIZONTAL_PADDING: f32 = 10.0;

/// What a row shows of its track: a cell a column.
#[derive(Debug, Clone, PartialEq, Default)]
struct Row {
    id: i64,
    cells: Vec<SharedString>,
    opinion: Opinion,
}

impl Row {
    fn of(track: &Track, columns: &[Column], dates: dates::Format) -> Self {
        Self {
            id: track.id,
            cells: columns
                .iter()
                .map(|&column| columns::cell(column, track, dates).into())
                .collect(),
            opinion: track.opinion,
        }
    }
}

/// The column titles of `listing` over the virtualized list of its rows.
/// Rows of another density, or with other columns, are other rows: the
/// list is made again when the user chooses how it is laid out. Rows with
/// covers read those of the rows the list comes near ahead of them.
pub(in crate::app) fn track_list(listing: Listing) -> impl IntoElement {
    rows(listing, None)
}

/// Draws the row of a folder, in lists of this density.
pub(in crate::app) type FolderRow = fn(Store, folders::Row, Density) -> AnyElement;

/// What the Folders tab lists: the folders in the open one, each as
/// `folder` draws it, then its songs as every list of tracks has them, in
/// one list. The column titles are the songs': without any there are none.
pub(in crate::app) fn folder_list(folder: FolderRow) -> impl IntoElement {
    rows(Listing::Folder, Some(folder))
}

fn rows(listing: Listing, folder: Option<FolderRow>) -> impl IntoElement {
    let store = store();
    let count = store.select(move |model| model.rows_above(listing) + model.rows(listing).len());
    let titled =
        store.select(move |model| folder.is_none() || !model.rows(listing).is_empty());
    let layout = store.select(move |model| Layout::of(model, List::of(listing)));

    view().flex_1().min_h(px(0.0)).child(dynamic(move || {
        let layout = layout.get();
        untracked(move || {
            let titles = layout.clone();
            let header = when(titled, move || header(store, listing, &titles));
            let height = row_height(layout.density);
            let covers = has_covers(layout.density);
            let list = list(
                move || count.get(),
                move |at| match folder {
                    Some(folder) => folder_or_track(store, folder, layout.clone(), at),
                    None => track_row(store, listing, layout.clone(), at),
                },
            )
            .estimated_item_size(px(height))
            .when(covers, |list| {
                list.on_prefetch(move |rows: &RangeInclusive<usize>| {
                    store.prefetch_covers(|model| {
                        rows.clone()
                            .filter_map(|row| model.listed_track(listing, row))
                            .map(Source::of)
                            .collect()
                    });
                })
            })
            .flex_1()
            .element_ref(&store.list(listing));

            view()
                .flex_1()
                .min_h(px(0.0))
                .child(header)
                .child(list)
                .into_element()
        })
    }))
}

/// A cell of the Folders tab's list: a folder, or a track under them. It
/// is made again when it is given another folder.
fn folder_or_track(store: Store, folder: FolderRow, layout: Layout, at: Position) -> AnyElement {
    let shown = store.select(move |model| folders::row(model, at.index()));
    view()
        .w_full()
        .child(dynamic(move || {
            let shown = shown.get();
            untracked(|| match shown {
                Some(row) => folder(store, row, layout.density),
                None => track_row(store, Listing::Folder, layout.clone(), at),
            })
        }))
        .into_element()
}

/// The column titles: `card`, 10pt semibold and spaced, with their bottom
/// line, the order the list is in marked. A press on one sorts by it,
/// where the listing sorts. They leave the room the rows' covers take.
fn header(store: Store, listing: Listing, layout: &Layout) -> View {
    let sort = store.select(move |model| model.sort_of(listing));
    let dates = layout.dates;
    let column = move |&column: &Column| {
        let (title, by) = (columns::title(column), columns::sort(column));
        let width = columns::width(column, dates);
        let marker = move |direction, icon: Icon| {
            when(
                move || sort.get() == Some((by, direction)),
                move || {
                    icon.view(SORT_ICON_SIZE)
                        .text_color(move || theme().muted_foreground)
                        .group_hover(|s| s.text_color(move || theme().foreground))
                },
            )
        };
        let content = view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                caption(title, HEADER_TEXT_SIZE)
                    .letter_spacing(AbsoluteLength::from(px(HEADER_LETTER_SPACING)))
                    .text_color(move || theme().muted_foreground)
                    .group_hover(|s| s.text_color(move || theme().foreground)),
            )
            .child(marker(SortDirection::Ascending, Icon::SortAscending))
            .child(marker(SortDirection::Descending, Icon::SortDescending));
        let title = if listing.sortable() {
            button()
                .group()
                .h_full()
                .justify_center()
                .accessibility_label(format!("Sort by {}", title.to_lowercase()))
                .on_press(move || store.dispatch(Message::SortChanged(by)))
                .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
                .child(content)
                .into_element()
        } else {
            content.into_element()
        };
        width.apply(view().h_full().justify_center().child(title))
    };

    view()
        .h(px(HEADER_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_b_1()
        .border_color(move || theme().border)
        .when_some(cover_room(layout.density), |header, room| {
            header.child(room)
        })
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_row()
                .gap(px(CELL_GAP))
                .px(px(HORIZONTAL_PADDING))
                .children(layout.columns.iter().map(column).collect::<Vec<_>>()),
        )
}

/// A cell of the list: it shows whichever row it is given. A line with
/// its bottom edge, a detailed one behind its track's cover; the current
/// track is `card` with accent text. A press plays it; the secondary
/// button opens its menu ([`track_menu`]). What a room's guest picks a
/// track from has no menu: a press there picks.
fn track_row(store: Store, listing: Listing, layout: Layout, at: Position) -> AnyElement {
    let Layout {
        density,
        columns: shown,
        dates,
    } = layout;
    let row = {
        let shown = shown.clone();
        store.select(move |model| {
            model
                .listed_track(listing, at.index())
                .map(|track| Row::of(track, &shown, dates))
        })
    };
    let current_id = store.select(|model| model.current_track().map(|track| track.id));
    let id = move || row.with(|row| row.as_ref().map(|row| row.id));
    let current = move || id().is_some_and(|id| current_id.get() == Some(id));
    let opinion = move || {
        row.with(|row| row.as_ref().map(|row| row.opinion))
            .unwrap_or_default()
    };
    let cell = move |index: usize, column: Column| {
        let color = move || {
            if current() {
                theme().primary
            } else if index == 0 {
                theme().foreground
            } else {
                theme().muted_foreground
            }
        };
        let said = columns::drawn(column, opinion, color).unwrap_or_else(|| {
            text(move || {
                row.with(|row| {
                    row.as_ref()
                        .and_then(|row| row.cells.get(index).cloned())
                        .unwrap_or_default()
                })
            })
            .text_size(px(CELL_TEXT_SIZE))
            .number_of_lines(1)
            .tabular_nums()
            .text_color(color)
            .into_element()
        });
        columns::width(column, dates).apply(view().h_full().justify_center().child(said))
    };

    // The track the cell shows when it is asked about, not when it was made.
    let pressed = move |event: &PressEvent| {
        if let Some(id) = row.with_untracked(|row| row.as_ref().map(|row| row.id)) {
            store.dispatch(match listing {
                // It may have come up under a folder's double click.
                Listing::Folder => Message::Folders(FoldersMessage::SongPressed {
                    track: id,
                    clicks: event.clicks,
                }),
                _ => Message::TrackPressed(listing, id),
            });
        }
    };

    let cover = cover(store, density, move |model| {
        model.listed_track(listing, at.index()).map(Source::of)
    });
    // A view rather than a button, whose press does not tell its clicks.
    let line = view()
        .role(AccessibilityRole::Button)
        .h(px(row_height(density)))
        .flex_row()
        .border_b_1()
        .border_color(move || theme().border)
        .transition_colors()
        .style_when(current, |s| s.bg(move || theme().card))
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .on_press(pressed)
        .when_some(cover, |line, cover| line.child(cover))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_row()
                .gap(px(CELL_GAP))
                .px(px(HORIZONTAL_PADDING))
                .children(
                    shown
                        .iter()
                        .enumerate()
                        .map(|(index, &column)| cell(index, column))
                        .collect::<Vec<_>>(),
                ),
        );

    if listing == Listing::Request {
        return line.into_element();
    }

    let in_playlist = listing == Listing::Playlist;
    track_menu(line, store, in_playlist, id).into_element()
}
