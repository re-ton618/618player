use std::cell::Cell;

use nsh_base::theme;
use nsh_core::prelude::{List as Rows, *};

use super::columns::{self, Width};
use super::queue_stack::stack;
use super::selected;
use super::track_list::COUNT_GAP;
use super::track_menu::track_menu;
use super::track_rows::{cover, cover_room, row_height, Layout};
use crate::app::dates;
use crate::app::lists::{Column, List};
use crate::app::queue::Entry;
use crate::app::selection::{Item, Message as SelectionMessage, Place, Press};
use crate::app::store::{store, Store};
use crate::app::thumbnails::Source;
use crate::app::{Layout as Screen, Message};
use crate::library::{Opinion, Track};
use crate::theme as tokens;
use crate::ui::{caption, Edge, hint, Icon, list, sign_button, strip, Tone};

/// The column titles: 28 and their bottom line, as the library's are.
const HEADER_HEIGHT: f32 = 29.0;
const HEADER_TEXT_SIZE: f32 = 10.0;
const HEADER_LETTER_SPACING: f32 = 0.8;
const CELL_TEXT_SIZE: f32 = 12.0;
/// The place in the queue: room for four digits.
const NUMBER_WIDTH: f32 = 32.0;
const CELL_GAP: f32 = 12.0;
const HORIZONTAL_PADDING: f32 = 10.0;
/// The least the columns are side by side in: under it a song's name is
/// cut to a few letters, and the figures run into the cells beside them.
const COLUMNS_WIDTH: f32 = 560.0;
/// Between a column's title and how many are queued.
const TITLE_GAP: f32 = 6.0;
/// The cells that move and remove a row: square to it (a library row,
/// [`row_height`]), with small glyphs.
const ACTION_ICON_SIZE: f32 = 10.0;
/// The cell of the guest who asked for the row's track, before those.
const ADDED_BY_WIDTH: f32 = 96.0;

/// What the queue says while there is nothing in it.
pub(super) const EMPTY: &str =
    "Nothing is queued. Press a song in the library to play it from there.";

/// What a queue row shows of its entry: its place, then a cell a column.
#[derive(Debug, Clone, PartialEq, Default)]
struct Row {
    key: u64,
    index: usize,
    number: SharedString,
    cells: Vec<SharedString>,
    /// The guest of this player's room who asked for it; empty for the
    /// user's own.
    added_by: SharedString,
    opinion: Opinion,
    /// The entry that plays, or would.
    current: bool,
    /// The library knows its track.
    known: bool,
    /// Its file is there: it will be played rather than stepped over.
    present: bool,
}

impl Row {
    fn of(
        index: usize,
        entry: Entry,
        track: Option<&Track>,
        added_by: Option<&str>,
        current: bool,
        columns: &[Column],
        dates: dates::Format,
    ) -> Self {
        // A track the library does not know has no more than a name.
        let cell = |column: Column| match track {
            Some(track) => columns::cell(column, track, dates),
            None if column == Column::Title => "Unknown track".to_owned(),
            None => String::new(),
        };
        Self {
            key: entry.key,
            index,
            number: (index + 1).to_string().into(),
            cells: columns.iter().map(|&column| cell(column).into()).collect(),
            added_by: added_by.unwrap_or_default().to_owned().into(),
            opinion: track.map(|track| track.opinion).unwrap_or_default(),
            current,
            known: track.is_some(),
            present: track.is_some_and(|track| track.present),
        }
    }
}

/// The Queue tab: what plays, in the order it plays, as a list across the
/// tab; the current entry marked as in the library. A press on a row
/// plays it; its cells move it up or down and remove it. While the guests
/// of this player's room asked for any of it, a cell before those says who
/// did, and there is none otherwise. A phone, and a pane too narrow for
/// columns, has it in one ([`stack`]). Rows of another
/// density, or with other columns, are other rows: the list is made again
/// when the user chooses how it is laid out.
pub(super) fn queue_list() -> impl IntoElement {
    let store = store();
    let layout = store.select(|model| Layout::of(model, List::Queue));
    let width = signal(0.0f32);
    let phone = Screen::current() == Screen::Mobile;
    let stacked = computed(move || phone || stacks(width.get()));
    view()
        .flex_1()
        .min_h(px(0.0))
        .on_layout(move |frame: &Bounds<Points>| width.set(frame.size.width.0))
        .child(dynamic(move || {
            if stacked.get() {
                return untracked(|| stack(store, width).into_element());
            }
            let layout = layout.get();
            untracked(move || queue(store, layout).into_element())
        }))
}

/// Has a list of the queue open at what plays, one entry above it. It goes
/// there again when another queue takes the place of this one or the user
/// asks for what plays, and else stays where the user scrolls it.
pub(super) fn opens_at_current(store: Store, list: Rows) -> Rows {
    let rows = element_ref();
    let opens_at = move || store.peek(|model| model.queue.opens_at());
    let made = store.select(|model| model.queue.made());
    let opening = Cell::new(true);
    effect(move || {
        made.get();
        // The list is not there yet to be told the first time.
        if !opening.replace(false) {
            rows.scroll_to_index(opens_at() as u32, Percentage(0.0), px(0.0), false);
        }
    });
    list.initial_scroll_index(opens_at()).element_ref(&rows)
}

/// Whether a pane this wide, once it is laid out, has no room for the
/// queue's columns side by side: its rows are then of two lines.
fn stacks(width: f32) -> bool {
    width > 0.0 && width < COLUMNS_WIDTH
}

/// The queue laid out as `layout` says: its column titles over its list.
fn queue(store: Store, layout: Layout) -> View {
    let count = store.select(|model| model.queue.entries().len());
    let empty = computed(move || count.get() == 0);
    let added = store.select(|model| model.room.has_added());
    let border = move || theme().border;
    let row_height = row_height(layout.density);

    let title = |said: &'static str| {
        caption(said, HEADER_TEXT_SIZE)
            .letter_spacing(AbsoluteLength::from(px(HEADER_LETTER_SPACING)))
            .text_color(move || theme().muted_foreground)
    };
    // A column's title; the first has how many are queued beside it, and
    // how many of them are selected goes where there is room.
    let counted = selected::beside(&layout.columns, layout.dates);
    let column = |(index, &column): (usize, &Column)| {
        let named = view()
            .flex_row()
            .items_center()
            .gap(px(TITLE_GAP))
            .child(title(columns::title(column)))
            .when(index == 0, |named| {
                named.child(
                    caption(
                        move || SharedString::from(count.get().to_string()),
                        HEADER_TEXT_SIZE,
                    )
                    .tabular_nums()
                    .text_color(tokens::text_faint),
                )
            })
            .when(index == counted, |named| {
                let selected = selected::count(store, Place::Queue);
                named
                    .w_full()
                    .overflow_hidden()
                    .children(selected.map(|count| view().pl(px(COUNT_GAP - TITLE_GAP)).child(count)))
            });
        columns::width(column, layout.dates).apply(view().h_full().justify_center().child(named))
    };
    // The titles sit over the cells they name: the row's own padding and
    // gaps, then the order and removal cells, each with its left line.
    let titles = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .gap(px(CELL_GAP))
        .px(px(HORIZONTAL_PADDING))
        .child(Width::Fixed(NUMBER_WIDTH).apply(view().h_full().justify_center().child(title("#"))))
        .children(
            layout
                .columns
                .iter()
                .enumerate()
                .map(column)
                .collect::<Vec<_>>(),
        );
    // Over the rows' last cells, which are wider than the one beside it as
    // the rows are taller.
    let order = view()
        .w(px(row_height * 3.0 - HEADER_HEIGHT))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .border_l_1()
        .border_color(border)
        .child(title("ORDER"));
    let clear = sign_button(
        Icon::Close,
        ACTION_ICON_SIZE,
        "Clear queue",
        Tone::Danger,
        Edge::Left,
        move || store.dispatch(Message::QueueClearPressed),
    );

    let header = view()
        .h(px(HEADER_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_b_1()
        .border_color(border)
        .when_some(cover_room(layout.density), |header, room| {
            header.child(room)
        })
        .child(titles)
        .child(when(added, move || {
            added_by_cell().child(title("ADDED BY"))
        }))
        .child(order)
        .child(clear)
        .children(selected::done(store, Place::Queue));

    let list = list(
        move || count.get(),
        move |at| queue_row(store, layout.clone(), added, at),
    );
    let list = opens_at_current(store, list).estimated_item_size(px(row_height)).flex_1();

    view()
        .flex_1()
        .min_h(px(0.0))
        .child(header)
        .child(when(empty, move || {
            strip(EMPTY)
                .border_b_1()
                .border_color(move || theme().border)
        }))
        .child(list)
}

/// The cell of a row, and of the titles over the rows, that says who asked
/// for the track.
fn added_by_cell() -> View {
    view()
        .w(px(ADDED_BY_WIDTH))
        .h_full()
        .flex_shrink_0()
        .justify_center()
        .px(px(HORIZONTAL_PADDING))
        .border_l_1()
        .border_color(move || theme().border)
}

/// A cell of the list: it shows whichever entry it is given, a detailed
/// one behind its track's cover. The current one is `card` with accent
/// text; one whose file is gone is faint. The secondary button opens the
/// menu of its track ([`track_menu`]).
fn queue_row(
    store: Store,
    layout: Layout,
    added: Memo<bool>,
    at: Position,
) -> impl IntoElement {
    let Layout {
        density,
        columns: shown,
        dates,
        ..
    } = layout;
    let row_height = row_height(density);
    let row = {
        let shown = shown.clone();
        store.select(move |model| {
            let index = at.index();
            model.queued_track(index).map(|(entry, track, current)| {
                let adder = model.room.added(entry.key);
                Row::of(index, entry, track, adder.as_deref(), current, &shown, dates)
            })
        })
    };
    let current = move || row.with(|row| row.as_ref().is_some_and(|row| row.current));
    let present = move || row.with(|row| row.as_ref().is_none_or(|row| row.present));
    let place = move || row.with_untracked(|row| row.as_ref().map(|row| (row.key, row.index)));
    // One of a track the library does not know cannot be acted on.
    let item = move || {
        row.with(|row| {
            let known = row.as_ref().filter(|row| row.known);
            known.map(|row| Item::Queued(row.key))
        })
    };
    let is_selected = selected::is_selected(store, item);
    let border = move || theme().border;
    let by = move || {
        let by = row.with(|row| row.as_ref().map(|row| row.added_by.clone()));
        by.unwrap_or_default()
    };

    // The cell of column `index`; of none, the entry's place. The first
    // column leads.
    let opinion = move || row.with(|row| row.as_ref().map(|row| row.opinion).unwrap_or_default());
    let cell = move |index: Option<usize>, column: Option<Column>, width: Width| {
        let read = move |row: &Row| match index {
            Some(index) => row.cells.get(index).cloned().unwrap_or_default(),
            None => row.number.clone(),
        };
        let leading = index == Some(0);
        let color = move || {
            if !present() {
                tokens::text_faint()
            } else if current() {
                theme().primary
            } else if leading {
                theme().foreground
            } else {
                theme().muted_foreground
            }
        };
        let drawn = column.and_then(|column| columns::drawn(column, opinion, color));
        let said = drawn.unwrap_or_else(|| {
            text(move || row.with(|row| row.as_ref().map(read).unwrap_or_default()))
                .text_size(px(CELL_TEXT_SIZE))
                .number_of_lines(1)
                .tabular_nums()
                .text_color(color)
                .into_element()
        });
        width.apply(view().h_full().justify_center().child(said))
    };
    let cover = cover(store, density, move |model| {
        let (_, track, _) = model.queued_track(at.index())?;
        track.map(Source::of)
    });
    // A view rather than a button, whose press does not tell what is held
    // with it.
    let entry = view()
        .role(AccessibilityRole::Button)
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .transition_colors()
        .hover(move |s| {
            s.bg(move || {
                if is_selected.get() {
                    selected::ground(false)
                } else {
                    theme().card
                }
            })
        })
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .accessibility_state(move || AccessibilityState {
            selected: is_selected.get(),
            ..AccessibilityState::default()
        })
        .on_press(move |event: &PressEvent| {
            if let Some((key, _)) = place() {
                store.dispatch(Message::Selection(SelectionMessage::Pressed(
                    Item::Queued(key),
                    Press::with(event),
                )));
            }
        })
        .when_some(cover, |entry, cover| entry.child(cover))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_row()
                .gap(px(CELL_GAP))
                .px(px(HORIZONTAL_PADDING))
                .child(cell(None, None, Width::Fixed(NUMBER_WIDTH)))
                .children(
                    shown
                        .iter()
                        .enumerate()
                        .map(|(index, &column)| {
                            cell(Some(index), Some(column), columns::width(column, dates))
                        })
                        .collect::<Vec<_>>(),
                ),
        );

    let action = move |icon, label, tone, message: fn(u64, usize) -> Message| {
        sign_button(
            icon,
            ACTION_ICON_SIZE,
            label,
            tone,
            Edge::Left,
            move || {
                if let Some((key, index)) = place() {
                    store.dispatch(message(key, index));
                }
            },
        )
    };

    let line = view()
        .h(px(row_height))
        .flex_row()
        .border_b_1()
        .border_color(border)
        .style_when(current, |s| s.bg(move || theme().card))
        .style_when(move || is_selected.get(), |s| s.bg(move || selected::ground(false)))
        .child(entry)
        .child(when(added, move || {
            added_by_cell().tooltip(hint(by)).child(
                text(by)
                    .text_size(px(CELL_TEXT_SIZE))
                    .number_of_lines(1)
                    .text_color(move || {
                        if present() {
                            theme().muted_foreground
                        } else {
                            tokens::text_faint()
                        }
                    }),
            )
        }))
        .child(action(
            Icon::SortAscending,
            "Move up",
            Tone::Quiet,
            |key, index| Message::QueueMovePressed {
                key,
                to: index.saturating_sub(1),
            },
        ))
        .child(action(
            Icon::SortDescending,
            "Move down",
            Tone::Quiet,
            |key, index| Message::QueueMovePressed { key, to: index + 1 },
        ))
        .child(action(
            Icon::Close,
            "Remove from queue",
            Tone::Danger,
            |key, _| Message::QueueRemovePressed(key),
        ));
    track_menu(line, store, item)
}
