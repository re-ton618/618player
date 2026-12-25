//! The trusted friends' section of the Playback page: whether they see when
//! this player has a room open, what becomes of one who joins it, and who
//! they are, each beside the cell that ends it. One that calls itself
//! otherwise than it did has a row of its own under it, which asks what it
//! is to be called.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::CELL_PADDING;
use crate::app::friends::{Joining, Message as FriendsMessage};
use crate::app::store::Store;
use crate::app::view::room::friends_unwritten;
use crate::app::Message;
use crate::platform::room::friends::{Friend, FriendId};
use crate::ui::{self, label_column_row, section_title, strip, warning_strip, ROW_HEIGHT};

const TEXT_SIZE: f32 = 11.0;
const ROW_PADDING: f32 = 5.0;

const NOBODY: &str = "You have no trusted friends yet. In a room together, choose Trust in the menu \
                      beside their name. Both of you have to say yes.";
/// What others learn by it: the first half holds whatever is chosen here.
const LEARNT: &str = "Your trusted friends can tell when your app is open and learn your network \
                      address, and n0, whose servers connect you, can tell which addresses belong \
                      together.";

pub(super) fn friends(store: Store) -> View {
    let border = move || theme().border;
    let choices = store.select(|model| model.friends.choices());
    let shown = [("Off", false), ("On", true)].map(|(label, on)| {
        ui::choice(
            label,
            move || choices.get().shown == on,
            move || store.dispatch(Message::Friends(FriendsMessage::ShownChosen(on))),
        )
        .border_l_1()
        .border_color(border)
    });
    let joining = Joining::ALL.map(|joining| {
        ui::choice(
            joining.label(),
            move || choices.get().joining == joining,
            move || store.dispatch(Message::Friends(FriendsMessage::JoiningChosen(joining))),
        )
        .border_l_1()
        .border_color(border)
    });

    // Each as the app calls it, beside what it calls itself now.
    let friends = store.select(|model| {
        let friends = model.friends.friends().iter();
        let called = |friend: &Friend| Some((friend.clone(), model.friends.called(friend.id)?));
        friends.filter_map(called).collect::<Vec<_>>()
    });
    let rows = dynamic(move || {
        let friends = friends.get();
        if friends.is_empty() {
            return strip(NOBODY).border_b_1().border_color(border).into_element();
        }
        let list = friends.into_iter().fold(view().w_full(), |list, (friend, called)| {
            let id = friend.id;
            let remove = ui::button("Remove", move || {
                store.dispatch(Message::Friends(FriendsMessage::RemovePressed(id)));
            });
            list.child(row(called).child(remove.flex_shrink_0().border_l_1().border_color(border)))
                .children(renamed(store, friend))
        });
        list.into_element()
    });
    let unwritten = store.select(|model| friends_unwritten(model.friends.unwritten()));
    let any = computed(move || unwritten.with(Option::is_some));
    let still = move || SharedString::from(unwritten.get().unwrap_or_default());

    view()
        .w_full()
        .child(section_title("Trusted friends"))
        .child(label_column_row("Friends can see when I have a room open").children(shown))
        .child(strip(LEARNT).border_b_1().border_color(border))
        .child(label_column_row("When a trusted friend joins").children(joining))
        .child(when(any, move || warning_strip(still).border_b_1().border_color(border)))
        .child(rows)
}

/// A row of the list: what it says, all of it; the caller adds its cells.
fn row(says: String) -> View {
    view()
        .w_full()
        .min_h(px(ROW_HEIGHT + 1.0))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(move || theme().border)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .px(px(CELL_PADDING))
                .py(px(ROW_PADDING))
                .justify_center()
                .child(text(says).text_size(px(TEXT_SIZE)).text_color(move || theme().foreground)),
        )
}

/// Asks what a friend is to be called that calls itself otherwise now: a
/// name is only its word, and may be somebody else's.
fn renamed(store: Store, friend: Friend) -> Option<View> {
    let Friend { id, name, claims, .. } = friend;
    let claims = claims?;
    let call = move |id: FriendId, name: String| {
        move || store.dispatch(Message::Friends(FriendsMessage::Called(id, name.clone())))
    };
    let says = format!("They call themselves \u{201c}{claims}\u{201d} now. You know them as \u{201c}{name}\u{201d}.");
    let border = move || theme().border;
    let cell = |cell: nsh_base::ButtonElement| cell.flex_shrink_0().border_l_1().border_color(border);
    Some(
        row(says)
            .child(cell(ui::button("Keep the old name", call(id, name))))
            .child(cell(ui::button("Use the new name", call(id, claims)))),
    )
}
