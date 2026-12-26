//! Mini player: how large its text is, whether it has a list and what that
//! shows, and (Windows) whether it stays over the other windows.

use nsh_base::{theme, ButtonElement};
use nsh_core::prelude::*;

use crate::app::lists::Column;
use crate::app::mini::{Message as MiniMessage, Preferences, TextSize};
use crate::app::store::Store;
use crate::app::Message;
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{self, choices_row, section_title};

/// Mini player: the text's size and the list; what the list shows, while it
/// does; and staying on top, which only Windows lets an app ask for.
pub(super) fn page(store: Store) -> View {
    let listed = store.select(|model| model.mini.preferences.list);
    view()
        .w_full()
        .child(section_title("Look"))
        .child(choices_row("Text size", TextSize::ALL.map(|size| {
            pick(store, size.label(), move |p| p.text == size, MiniMessage::TextChosen(size))
        })))
        .child(choices_row("List", [("Shown", true), ("Hidden", false)].map(|(label, on)| {
            pick(store, label, move |p| p.list == on, MiniMessage::ListChosen(on))
        })))
        .child(when(listed, move || list_shows(store)))
        .when(cfg!(windows), |page| {
            let on_top = [("On", true), ("Off", false)].map(|(label, on)| {
                pick(store, label, move |p| p.on_top == on, MiniMessage::OnTopChosen(on))
            });
            page.child(section_title("Window")).child(choices_row("Stay on top", on_top))
        })
}

/// What a row of the list tells beside the title and the artist: a cell
/// each, that turns it on and off, on as many lines as a narrow pane needs.
/// The first line's edge is the line of the row over it.
fn list_shows(store: Store) -> View {
    let column = |column: Column| {
        let shown = move |p: &Preferences| p.columns.contains(&column);
        pick(store, column.label(), shown, MiniMessage::ColumnToggled(column))
    };
    let cover = pick(store, "Cover", |p| p.covers, MiniMessage::CoversToggled);
    ui::wrap("The list shows", Preferences::OFFERED.map(column).into_iter().chain([cover]))
        .mt(px(-CHROME_BORDER_WIDTH))
        .border_b_1()
        .border_color(move || theme().border)
}

/// The cell that sends `message`, chosen while `chosen` holds of the
/// preferences.
fn pick(
    store: Store,
    label: &'static str,
    chosen: impl Fn(&Preferences) -> bool + 'static,
    message: MiniMessage,
) -> ButtonElement {
    let chosen = store.select(move |model| chosen(&model.mini.preferences));
    ui::choice(
        label,
        move || chosen.get(),
        move || store.dispatch(Message::Mini(message.clone())),
    )
    .border_l_1()
    .border_color(move || theme().border)
}
