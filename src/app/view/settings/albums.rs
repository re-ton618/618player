//! Albums: how large the Albums tab's covers are, the order its albums
//! are in, and whether the album it opens shows its cover.

use nsh_base::theme;
use nsh_core::prelude::*;

use crate::app::albums::{Order, Size};
use crate::app::store::Store;
use crate::app::Message;
use crate::ui::{self, label_column_row, section_title};

/// Albums: the grid's covers, small to large, and its order; then the
/// open album's cover, hidden or shown.
pub(super) fn page(store: Store) -> View {
    let border = move || theme().border;
    let size = store.select(|model| model.albums.preferences.size);
    let order = store.select(|model| model.albums.preferences.order);
    let cover = store.select(|model| model.albums.preferences.cover);

    let sized = move |choice: Size| {
        ui::choice(
            choice.label(),
            move || size.get() == choice,
            move || store.dispatch(Message::AlbumSizeChosen(choice)),
        )
        .border_l_1()
        .border_color(border)
    };
    let ordered = move |choice: Order| {
        ui::choice(
            choice.label(),
            move || order.get() == choice,
            move || store.dispatch(Message::AlbumOrderChosen(choice)),
        )
        .border_l_1()
        .border_color(border)
    };
    let covered = move |label, choice: bool| {
        ui::choice(
            label,
            move || cover.get() == choice,
            move || store.dispatch(Message::AlbumCoverChosen(choice)),
        )
        .border_l_1()
        .border_color(border)
    };

    view()
        .w_full()
        .child(section_title("Grid"))
        .child(label_column_row("Covers").children(Size::ALL.map(sized)))
        .child(label_column_row("Sort by").children(Order::ALL.map(ordered)))
        .child(section_title("Open album"))
        .child(
            label_column_row("Cover")
                .child(covered("Hidden", false))
                .child(covered("Shown", true)),
        )
}
