//! Lists: how much a row of the lists of tracks shows, how dates are
//! written, and the columns each list has.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::{CELL_PADDING, TAG_LETTER_SPACING, TAG_TEXT_SIZE};
use crate::app::dates::{self, Hours, Style};
use crate::app::lists::{Column, Density, List};
use crate::app::store::Store;
use crate::app::{Layout, Message};
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{
    self, caption, chrome_button, chrome_text_button, label_column_row, section_title, Icon, Tone,
};

/// A column's line, 28 and its bottom line; the cells that move it are
/// square to it.
const COLUMN_ROW_HEIGHT: f32 = 28.0 + CHROME_BORDER_WIDTH;
const COLUMN_TEXT_SIZE: f32 = 11.0;
const MOVE_ICON_SIZE: f32 = 10.0;
/// The cell that shows or hides a column: room for "HIDDEN".
const SHOWN_CELL_WIDTH: f32 = 72.0;
const LISTS_A_ROW_ON_A_PHONE: usize = 4;

/// Lists: the rows' density; how a date is written, with the time of day
/// or without, on which clock; then the columns of the chosen list, the
/// ones it shows first, in their order, each with the cells that move it
/// and the cell that hides it.
pub(super) fn page(store: Store) -> View {
    let border = move || theme().border;
    let density = store.select(|model| model.list_preferences.density);
    let format = store.select(|model| model.dates);
    let list = store.select(|model| model.settings_list);

    let rows = move |choice: Density| {
        ui::choice(
            choice.label(),
            move || density.get() == choice,
            move || store.dispatch(Message::ListDensityChosen(choice)),
        )
        .border_l_1()
        .border_color(border)
    };
    // A choice of how dates are written: `change` makes it of the format
    // as it is, and it is the chosen one while it would change nothing.
    let date = move |label, change: fn(dates::Format) -> dates::Format| {
        ui::choice(
            label,
            move || {
                let format = format.get();
                change(format) == format
            },
            move || store.dispatch(Message::DateFormatChosen(change(format.get_untracked()))),
        )
        .border_l_1()
        .border_color(border)
    };
    let of_list = move |choice: List| {
        ui::choice(
            choice.label(),
            move || list.get() == choice,
            move || store.dispatch(Message::SettingsListPressed(choice)),
        )
        .border_l_1()
        .border_color(border)
    };
    // Side by side, their names do not fit the width of a phone.
    let lists_a_row = match Layout::current() {
        Layout::Desktop => List::ALL.len(),
        Layout::Mobile => LISTS_A_ROW_ON_A_PHONE,
    };
    let reset = chrome_text_button("Reset", move || {
        store.dispatch(Message::ListColumnsReset(list.get_untracked()))
    })
    .border_l_1()
    .border_color(border);

    view()
        .w_full()
        .child(section_title("Rows"))
        .child(
            label_column_row("Style")
                .child(rows(Density::Detailed))
                .child(rows(Density::Compact)),
        )
        .child(section_title("Dates"))
        .child(
            label_column_row("Format")
                .child(date("Dec 1, 2026", |format| dates::Format {
                    style: Style::Short,
                    ..format
                }))
                .child(date("2026-12-01", |format| dates::Format {
                    style: Style::Iso,
                    ..format
                }))
                .child(date("12/01/26", |format| dates::Format {
                    style: Style::Numeric,
                    ..format
                })),
        )
        .child(
            label_column_row("Time")
                .child(date("Hidden", |format| dates::Format {
                    time: false,
                    ..format
                }))
                .child(date("Shown", |format| dates::Format {
                    time: true,
                    ..format
                })),
        )
        .child(
            label_column_row("Clock")
                .child(date("12-hour", |format| dates::Format {
                    hours: Hours::Twelve,
                    ..format
                }))
                .child(date("24-hour", |format| dates::Format {
                    hours: Hours::TwentyFour,
                    ..format
                })),
        )
        .child(section_title("Columns").child(reset))
        .children(List::ALL.chunks(lists_a_row).enumerate().map(|(row, lists)| {
            // Only the first of the rows has the label.
            label_column_row(if row == 0 { "List" } else { "" })
                .children(lists.iter().copied().map(of_list))
        }))
        .child(columns(store, None))
}

/// The columns of `fixed`, else of the list Settings shows: the ones it
/// has, in their order, then the ones it leaves out. Made again whenever
/// they change, as every line's place may have.
pub(super) fn columns(store: Store, fixed: Option<List>) -> impl IntoElement {
    let chosen = store.select(move |model| {
        let list = fixed.unwrap_or(model.settings_list);
        (list, model.list_preferences.columns(list).to_vec())
    });
    dynamic(move || {
        let (list, shown) = chosen.get();
        untracked(move || {
            let hidden = Column::ALL
                .into_iter()
                .filter(|column| !shown.contains(column));
            let lines: Vec<_> = shown
                .iter()
                .map(|&column| column_row(store, list, column, true))
                .chain(hidden.map(|column| column_row(store, list, column, false)))
                .collect();
            view().w_full().children(lines).into_element()
        })
    })
}

/// A column of `list`: its name; while the list shows it, the cells that
/// move it a place earlier and later; and the cell that hides it, or shows
/// it after the others.
fn column_row(store: Store, list: List, column: Column, shown: bool) -> View {
    let border = move || theme().border;
    let shift = move |icon, label, earlier: bool| {
        chrome_button(icon, MOVE_ICON_SIZE, label, Tone::Quiet, move || {
            store.dispatch(Message::ListColumnMoved {
                list,
                column,
                earlier,
            })
        })
        .w(px(COLUMN_ROW_HEIGHT))
        .border_l_1()
        .border_color(border)
    };
    let toggle = nsh_base::button()
        .group()
        .w(px(SHOWN_CELL_WIDTH))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .border_l_1()
        .border_color(border)
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .selected(move || shown)
        .accessibility_label(if shown { "Hide column" } else { "Show column" })
        .on_press(move || store.dispatch(Message::ListColumnToggled(list, column)))
        .child(
            caption(if shown { "SHOWN" } else { "HIDDEN" }, TAG_TEXT_SIZE)
                .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
                .text_color(move || {
                    if shown {
                        theme().primary
                    } else {
                        theme().muted_foreground
                    }
                }),
        );

    view()
        .w_full()
        .h(px(COLUMN_ROW_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(CELL_PADDING))
                .justify_center()
                .child(
                    text(column.label())
                        .text_size(px(COLUMN_TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || {
                            if shown {
                                theme().foreground
                            } else {
                                theme().muted_foreground
                            }
                        }),
                ),
        )
        .when(shown, |row| {
            row.child(shift(Icon::SortAscending, "Move column earlier", true))
                .child(shift(Icon::SortDescending, "Move column later", false))
        })
        .child(toggle)
}
