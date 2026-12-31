//! Lists: how much a row of the lists of tracks shows, how dates are
//! written, and the columns each list has.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::arranged::{self, Said};
use crate::app::dates::{self, Hours, Style};
use crate::app::lists::{Column, Density, List};
use crate::app::store::Store;
use crate::app::Message;
use crate::ui::{self, choices_row, section_title};

/// What the cells of a column's row are called.
const COLUMN: Said = Said {
    show: "Show column",
    hide: "Hide column",
    earlier: "Move column earlier",
    later: "Move column later",
};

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

    view()
        .w_full()
        .child(section_title("Rows"))
        .child(
            choices_row("Style", [rows(Density::Detailed), rows(Density::Compact)]),
        )
        .child(section_title("Dates"))
        .child(
            choices_row("Format", [
                date("Dec 1, 2026", |format| dates::Format {
                    style: Style::Short,
                    ..format
                }),
                date("2026-12-01", |format| dates::Format {
                    style: Style::Iso,
                    ..format
                }),
                date("12/01/26", |format| dates::Format {
                    style: Style::Numeric,
                    ..format
                }),
            ]),
        )
        .child(
            choices_row("Time", [
                date("Hidden", |format| dates::Format {
                    time: false,
                    ..format
                }),
                date("Shown", |format| dates::Format {
                    time: true,
                    ..format
                }),
            ]),
        )
        .child(
            choices_row("Clock", [
                date("12-hour", |format| dates::Format {
                    hours: Hours::Twelve,
                    ..format
                }),
                date("24-hour", |format| dates::Format {
                    hours: Hours::TwentyFour,
                    ..format
                }),
            ]),
        )
        .child(columns_title(store, move || list.get_untracked()))
        // The mini player's are on its own page alone: a phone has none.
        .child(choices_row(
            "List",
            List::ALL.into_iter().filter(|&list| list != List::MiniPlayer).map(of_list),
        ))
        .child(columns(store, None))
}

/// The columns of `list` under their title, for the page of that list alone.
pub(super) fn columns_of(store: Store, list: List) -> View {
    view()
        .w_full()
        .child(columns_title(store, move || list))
        .child(columns(store, Some(list)))
}

/// The title over the columns of `list`, with the cell that gives it back
/// the ones it had at first.
fn columns_title(store: Store, list: impl Fn() -> List + 'static) -> View {
    arranged::title("Columns", move || store.dispatch(Message::ListColumnsReset(list())))
}

/// The columns of `fixed`, else of the list Settings shows: the ones it
/// has, in their order, then the ones it leaves out. Made again whenever
/// they change, as every line's place may have.
fn columns(store: Store, fixed: Option<List>) -> impl IntoElement {
    let chosen = store.select(move |model| {
        let list = fixed.unwrap_or(model.settings_list);
        (list, model.list_preferences.columns(list).to_vec())
    });
    dynamic(move || {
        let (list, shown) = chosen.get();
        untracked(move || {
            arranged::rows(&shown, Column::ALL, |column, shown| {
                column_row(store, list, column, shown)
            })
            .into_element()
        })
    })
}

/// A column of `list`, in its place or left out.
fn column_row(store: Store, list: List, column: Column, shown: bool) -> View {
    arranged::row(
        &COLUMN,
        column.label(),
        shown,
        None,
        move |earlier| {
            store.dispatch(Message::ListColumnMoved {
                list,
                column,
                earlier,
            })
        },
        move || store.dispatch(Message::ListColumnToggled(list, column)),
    )
}
