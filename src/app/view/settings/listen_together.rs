//! Listen Together: what the rooms this player opens are like, whether it
//! plays its own copy of a track in another's, and its trusted friends.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::friends::friends;
use crate::app::room::Message as RoomMessage;
use crate::app::store::Store;
use crate::app::view::room::{guests_keep, votes_to_skip, GUESTS_KEEP, VOTES_TO_SKIP};
use crate::app::Message;
use crate::ui::{self, choices_row, section_title};

pub(super) fn page(store: Store) -> View {
    let border = move || theme().border;
    // In another player's room, a track this library has is played from
    // here, or the host's file of it is taken all the same.
    let plays_own = store.select(|model| model.room.plays_own());
    let own = [("Off", false), ("On", true)].map(|(label, on)| {
        ui::choice(
            label,
            move || plays_own.get() == on,
            move || store.dispatch(Message::Room(RoomMessage::OwnChosen(on))),
        )
        .border_l_1()
        .border_color(border)
    });
    let edged = move |cell: nsh_base::ButtonElement| cell.border_l_1().border_color(border);

    view()
        .w_full()
        .child(section_title("Rooms"))
        .child(choices_row(GUESTS_KEEP, guests_keep(store).map(edged)))
        .child(choices_row(VOTES_TO_SKIP, votes_to_skip(store).map(edged)))
        .child(choices_row("Play my own copy of a room's track", own))
        .child(friends(store))
}
