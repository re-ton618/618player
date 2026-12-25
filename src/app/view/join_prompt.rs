//! The question about a link the app was opened with, in the look of the
//! app's other prompts: whether its room is to be joined, what the user is
//! to know before, and the cells that say no and yes; or why the link is to
//! no room. Escape and a press outside say no, and nothing but the cell that
//! says yes does. In the same look, whether the user hosts the room they are
//! in: Escape and a press outside put that away, and answer nothing.

use nsh_base::{theme, ButtonElement};
use nsh_core::prelude::*;

use crate::app::links::{Asked, Message as LinksMessage};
use crate::app::room::handing::asks_in_front;
use crate::app::room::Message as RoomMessage;
use crate::app::store::{store, Store};
use crate::app::Message;
use crate::platform::room::HOST_PEER;
use crate::ui::{asking, chrome_accent_button, chrome_text_button};

/// The cell that says yes, until it can be pressed.
const UNREADY_OPACITY: f32 = 0.35;

/// The question, while the model has one.
pub(in crate::app) fn join_prompt() -> impl IntoElement {
    let store = store();
    let asked = store.select(|model| model.links.asked().cloned());
    dynamic(move || {
        asked
            .get()
            .map(|asked| prompt(store, &asked).into_element())
    })
}

/// The question whether to host, while it waits and was not put away.
pub(in crate::app) fn host_prompt() -> impl IntoElement {
    let store = store();
    let asked = store.select(asks_in_front);
    let ready = store.select(|model| model.room.is_settled(HOST_PEER));
    dynamic(move || {
        asked.get().map(|(question, means)| {
            let send = move |message| store.dispatch(Message::Room(message));
            // A press that was on its way as the question came answers nothing.
            let cell = move |button: ButtonElement| {
                button
                    .flex_1()
                    .h_full()
                    .disabled(move || !ready.get())
                    .opacity(move || if ready.get() { 1.0 } else { UNREADY_OPACITY })
            };
            let answers = vec![
                cell(chrome_text_button("No", move || send(RoomMessage::HostAnswered(false)))),
                cell(chrome_accent_button("Host", move || send(RoomMessage::HostAnswered(true))))
                    .border_l_1()
                    .border_color(move || theme().border),
            ];
            let close = move || send(RoomMessage::HostPutAway);
            asking(question, vec![means], answers, "Answer later", close).into_element()
        })
    })
}

fn prompt(store: Store, asked: &Asked) -> impl IntoElement {
    let border = move || theme().border;
    let send = move |message| store.dispatch(Message::Links(message));
    let close = move || send(LinksMessage::Closed);
    let title = asked.title();
    let ready = store.select(|model| model.links.is_ready());

    let cell = move |button: ButtonElement| button.flex_1().h_full();
    let answers = match asked {
        Asked::Join { .. } => vec![
            cell(chrome_text_button("Cancel", close)),
            // A press that was on its way as the question came is no yes.
            cell(chrome_accent_button("Join", move || send(LinksMessage::JoinPressed)))
                .disabled(move || !ready.get())
                .opacity(move || if ready.get() { 1.0 } else { UNREADY_OPACITY })
                .border_l_1()
                .border_color(border),
        ],
        Asked::Refused(_) => vec![cell(chrome_text_button("Close", close))],
    };
    asking(title, asked.says(), answers, "Cancel", close)
}
