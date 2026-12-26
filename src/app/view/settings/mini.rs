//! Mini player: how large its text is, whether it has a list, with covers or
//! without, and the columns of that; and (Windows) whether it stays over the
//! other windows.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::lists::columns_of;
use crate::app::lists::List;
use crate::app::mini::{Message as MiniMessage, Preferences, TextSize};
use crate::app::store::Store;
use crate::app::Message;
use crate::ui::{self, choices_row, section_title};

/// Mini player: the text's size, the list and its covers; staying on top,
/// which only Windows lets an app ask for; and the list's columns, as every
/// list has them. What is the list's is there while there is a list.
pub(super) fn page(store: Store) -> View {
    let listed = store.select(|model| model.mini.preferences.list);
    let shown = [("Hidden", false), ("Shown", true)];
    let covers = move || choices(store, "Covers", shown, |p| p.covers, MiniMessage::CoversChosen);
    view()
        .w_full()
        .child(section_title("Look"))
        .child(choices(
            store,
            "Text size",
            TextSize::ALL.map(|size| (size.label(), size)),
            |p| p.text,
            MiniMessage::TextChosen,
        ))
        .child(choices(store, "List", shown, |p| p.list, MiniMessage::ListChosen))
        .child(when(listed, covers))
        .when(cfg!(windows), |page| {
            let on_top = [("Off", false), ("On", true)];
            page.child(section_title("Window"))
                .child(choices(store, "Stay on top", on_top, |p| p.on_top, MiniMessage::OnTopChosen))
        })
        .child(when(listed, move || columns_of(store, List::MiniPlayer)))
}

/// A row of the values `read` can have of the preferences, each a cell that
/// chooses it.
fn choices<T: Copy + PartialEq + 'static, const N: usize>(
    store: Store,
    name: &'static str,
    values: [(&'static str, T); N],
    read: fn(&Preferences) -> T,
    message: fn(T) -> MiniMessage,
) -> View {
    choices_row(name, values.map(|(label, value)| {
        let chosen = store.select(move |model| read(&model.mini.preferences) == value);
        ui::choice(
            label,
            move || chosen.get(),
            move || store.dispatch(Message::Mini(message(value))),
        )
        .border_l_1()
        .border_color(move || theme().border)
    }))
}
