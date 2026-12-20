use nsh_base::{input, theme};
use nsh_core::prelude::*;

use super::split::Split;
use super::{BAR_ICON_SIZE, TOP_BAR_HEIGHT};
use crate::app::store::store;
use crate::app::tabs::{Half, Kind, Message as TabMessage};
use crate::app::Message;
use crate::theme as tokens;
use crate::ui::{chrome_button, Icon, Tone};

/// The search field's inset, and the room between its icon and its text.
const SEARCH_PADDING: f32 = 14.0;
const SEARCH_ICON_GAP: f32 = 10.0;
const SEARCH_TEXT_SIZE: f32 = 15.0;
/// The settings cell: a square inside the bar's lines, and its right line.
const SETTINGS_WIDTH: f32 = TOP_BAR_HEIGHT - 2.0 + 1.0;

/// The screen's top bar: settings on the left, the search across the
/// rest, and at its end, in a room, the cell that says so. No window buttons: the system owns the window. Settings open in
/// the upper tab group unless they are open in the lower, and the group
/// they are in takes the room when it was its header alone; so does the
/// upper group when the search is typed in.
pub(super) fn top_bar(split: Signal<Split>) -> impl IntoElement {
    let store = store();
    let border = move || theme().border;
    let reveal = move |half| split.update(|split| *split = split.revealing(half));
    let settings_in = store.select(|model| model.tabs.half_of(Kind::Settings));
    let upper = store.select(|model| model.tabs.half(Half::Upper).first().copied());

    let settings = chrome_button(
        Icon::Settings,
        BAR_ICON_SIZE,
        "Settings",
        Tone::Quiet,
        move || {
            let kind = Kind::Settings;
            let open = match (settings_in.get_untracked(), upper.get_untracked()) {
                (None, Some(beside)) => TabMessage::OpenBeside { kind, beside },
                _ => TabMessage::Open(kind),
            };
            store.dispatch(Message::Tabs(open));
            reveal(settings_in.get_untracked().unwrap_or(Half::Upper));
        },
    )
    .w(px(SETTINGS_WIDTH))
    .border_r_1()
    .border_color(border);

    let query = store.select(|model| model.search_query.clone());
    let field = input()
        .value(query)
        .on_change(move |text: &str| {
            store.dispatch(Message::SearchChanged(text.to_owned()));
            reveal(Half::Upper);
        })
        .placeholder("Search tracks, artists, albums")
        .placeholder_color(|| color(tokens::text_faint()))
        .caret_color(|| color(theme().primary))
        .selection_color(|| color(theme().popover).blend(color(theme().primary.opacity(0.35))))
        .flex_1()
        .min_w(px(0.0))
        .text_size(px(SEARCH_TEXT_SIZE))
        .text_color(move || theme().foreground);

    let search = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .gap(px(SEARCH_ICON_GAP))
        .px(px(SEARCH_PADDING))
        .focus_within(|s| s.bg(move || theme().popover))
        .child(
            Icon::Search
                .view(BAR_ICON_SIZE)
                .text_color(tokens::text_faint),
        )
        .child(field);

    // In a room, the cell that says so, at the bar's end: its menu opens
    // the Listen Together tab above.
    let in_room = store.select(|model| model.room.in_a_room());
    let room = when(in_room, move || {
        view()
            .h_full()
            .border_l_1()
            .border_color(border)
            .child(crate::app::view::room_cell(move || reveal(Half::Upper)))
    });

    // While a sleep timer is armed, the cell that says so: it opens the
    // Sleep Timer tab above.
    let sleep_timer = when(crate::app::view::sleep_timer_armed(store), move || {
        crate::app::view::sleep_timer_cell(move || reveal(Half::Upper))
            .w(px(SETTINGS_WIDTH))
            .h_full()
            .border_l_1()
            .border_color(border)
    });

    view()
        .h(px(TOP_BAR_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_1()
        .border_color(border)
        .child(settings)
        .child(search)
        .child(sleep_timer)
        .child(room)
}
