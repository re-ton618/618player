//! A listing of tracks: its column titles over a virtualized list, a row
//! a track. Which columns it has, and in what order, is the user's choice
//! ([`Layout`]); its rows and their order are the model's.

use std::ops::RangeInclusive;

use nsh_base::{button, theme};
use nsh_core::prelude::{List as Rows, *};

use super::columns;
use super::selected;
use super::track_menu::track_menu;
use super::track_rows::{
    cover, cover_room, has_covers, layout_of, row_height, Layout, CELL_GAP, HORIZONTAL_PADDING,
};
use crate::app::dates;
use crate::app::folders;
use crate::app::listing::{notice, Listing, Notice};
use crate::app::lists::{Column, Density, List};
use crate::app::store::{store, Store};
use crate::app::thumbnails::Source;
use crate::app::selection::{Item, Message as SelectionMessage, Place, Press};
use crate::app::{Layout as Screen, Message};
use crate::library::{Opinion, SortDirection, Track};
use crate::ui::{accent_button, caption, list, put_keyboard_away, strip, Icon};

/// The column titles: 28 and their bottom line.
pub(super) const HEADER_HEIGHT: f32 = 29.0;
const HEADER_TEXT_SIZE: f32 = 10.0;
const HEADER_LETTER_SPACING: f32 = 0.8;
const SORT_ICON_SIZE: f32 = 8.0;
const CELL_TEXT_SIZE: f32 = 12.0;
/// The cell that adds a folder, as a finger presses it.
const TOUCHED_HEIGHT: f32 = 48.0;
/// Between a column's title and how many rows are selected.
pub(super) const COUNT_GAP: f32 = 8.0;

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
    let titled =
        store.select(move |model| folder.is_none() || !model.rows(listing).is_empty());
    let layout = layout_of(store, List::of(listing));

    view().flex_1().min_h(px(0.0)).child(dynamic(move || {
        let layout = layout.get();
        untracked(move || {
            let titles = layout.clone();
            let header = when(titled, move || header(store, listing, &titles));
            let density = layout.density;
            let list = listed(store, listing, density, move |at| match folder {
                Some(folder) => folder_or_track(store, folder, layout.clone(), at),
                None => track_row(store, listing, layout.clone(), at),
            });

            view()
                .flex_1()
                .min_h(px(0.0))
                .child(header)
                .child(noticed(store, listing))
                .child(list.element_ref(&store.list(listing)))
                .into_element()
        })
    }))
}

/// The virtualized list of the rows of `listing`, each as `row` draws it at
/// this density.
pub(super) fn listed(
    store: Store,
    listing: Listing,
    density: Density,
    row: impl Fn(Position) -> AnyElement + 'static,
) -> Rows {
    let count = store.select(move |model| model.rows_above(listing) + model.rows(listing).len());
    list(move || count.get(), row)
        .estimated_item_size(px(row_height(density)))
        .when(has_covers(density), |list| {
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
}

/// What the list of `listing` says while it has no rows ([`notice`]).
pub(super) fn noticed(store: Store, listing: Listing) -> impl IntoElement {
    let notice = store.select(move |model| notice(model, listing));
    dynamic(move || notice.get().map(|notice| said(store, notice).into_element()))
}

/// What the list says in place of rows, and at its end the cell that adds a
/// folder where that is what it takes; under it on a phone, whose width the
/// words need.
fn said(store: Store, notice: Notice) -> View {
    let border = move || theme().border;
    let row = view().w_full().flex_shrink_0().border_b_1().border_color(border);
    if !notice.adds_folder {
        return row.child(strip(notice.said));
    }
    let add = accent_button("Add folder", move || store.dispatch(Message::AddFolderPressed));
    match Screen::current() {
        Screen::Desktop => row
            .flex_row()
            .child(view().flex_1().min_w(px(0.0)).child(strip(notice.said)))
            .child(add.h(Length::Auto).border_l_1().border_color(border)),
        Screen::Mobile => row.child(strip(notice.said)).child(
            add.justify_center()
                .w_full()
                .h(px(TOUCHED_HEIGHT))
                .border_t_1()
                .border_color(border),
        ),
    }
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
    let place = Place::Listing(listing);
    let counted = selected::beside(&layout.columns, dates);
    let column = move |(index, &column): (usize, &Column)| {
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
        // How many are selected is said beside it, and is no part of what
        // sorts.
        let titled = view().h_full().flex_row().items_center().gap(px(COUNT_GAP));
        let titled = titled.child(title).when(index == counted, |titled| {
            // Cut where the column ends, not written over the next.
            titled
                .w_full()
                .overflow_hidden()
                .children(selected::count(store, place))
        });
        width.apply(view().h_full().justify_center().child(titled))
            .min_w(px(layout.least(column)))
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
                .children(layout.columns.iter().enumerate().map(column).collect::<Vec<_>>()),
        )
        .children(selected::done(store, place))
}

/// A cell of the list: it shows whichever row it is given. A line with
/// its bottom edge, a detailed one behind its track's cover; the current
/// track is `card` with accent text, a selected one tinted in the accent. A
/// press plays it, or selects it ([`crate::app::selection`]); the secondary
/// button opens its menu ([`track_menu`]). What a room's guest picks a
/// track from has no menu and no selection: a press there picks.
pub(super) fn track_row(
    store: Store,
    listing: Listing,
    layout: Layout,
    at: Position,
) -> AnyElement {
    let (density, shown, dates) = (layout.density, layout.columns.clone(), layout.dates);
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
            .text_size(px(CELL_TEXT_SIZE * layout.text))
            .number_of_lines(1)
            .tabular_nums()
            .text_color(color)
            .into_element()
        });
        layout
            .width(column)
            .apply(view().h_full().justify_center().child(said))
            .min_w(px(layout.least(column)))
    };

    let item = move || id().map(|id| Item::Listed(listing, id));
    let is_selected = selected::is_selected(store, item);
    // The track the cell shows when it is pressed, not when it was made.
    let pressed = move |event: &PressEvent| {
        if let Some(item) = untracked(item) {
            // The song that was looked for is found.
            put_keyboard_away();
            store.dispatch(match item {
                Item::Listed(Listing::Request, track) => {
                    Message::TrackPressed(Listing::Request, track)
                }
                _ => Message::Selection(SelectionMessage::Pressed(
                    item,
                    Press::with(event),
                )),
            });
        }
    };

    let cover = cover(store, density, move |model| {
        model.listed_track(listing, at.index()).map(Source::of)
    });
    // A view rather than a button, whose press tells neither its clicks nor
    // what is held with it.
    let line = view()
        .role(AccessibilityRole::Button)
        .h(px(row_height(density)))
        .flex_row()
        .border_b_1()
        .border_color(move || theme().border)
        .transition_colors()
        .style_when(current, |s| s.bg(move || theme().card))
        .style_when(move || is_selected.get(), |s| s.bg(move || selected::ground(false)))
        .hover(move |s| {
            s.bg(move || {
                if is_selected.get() {
                    selected::ground(true)
                } else {
                    theme().card
                }
            })
        })
        .accessibility_state(move || AccessibilityState {
            selected: is_selected.get(),
            ..AccessibilityState::default()
        })
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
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

    track_menu(line, store, item).into_element()
}
