use nsh_base::{input, theme};
use nsh_core::prelude::*;

use super::split::Split;
use super::{BAR_ICON_SIZE, TOP_BAR_HEIGHT};
use crate::app::bar;
use crate::app::store::store;
use crate::app::tabs::{Half, Kind, Message as TabMessage};
use crate::app::view::{search_offers, OffersLook};
use crate::app::Message;
use crate::theme as tokens;
use crate::ui::{chrome_button, selection, Icon, Tone};

/// The search field's inset, and the room between its icon and its text.
const SEARCH_PADDING: f32 = 14.0;
const SEARCH_ICON_GAP: f32 = 10.0;
const SEARCH_TEXT_SIZE: f32 = 15.0;
const CLEAR_ICON_SIZE: f32 = 14.0;
/// What the search offers, in rows as tall as a finger presses.
const OFFERS: OffersLook = OffersLook {
    row_height: 44.0,
    text_size: 14.0,
};
/// The settings cell: a square inside the bar's lines, and its right line.
const SETTINGS_WIDTH: f32 = TOP_BAR_HEIGHT - 2.0 + 1.0;

/// The screen's top bar: settings on the left, the search across the
/// rest, and at its end the cell that empties it and, in a room, the cell
/// that says so. No window buttons: the system owns the window. Settings
/// open in the upper tab group unless they are open in the lower, and the group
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

    let query = store.select(|model| bar::text(model).to_owned());
    let typed = store.select(|model| !bar::text(model).is_empty());
    let focused = signal(false);
    let (cell, input_field) = (element_ref(), element_ref());
    // The offers are as wide as the search is.
    let width = signal(0.0f32);
    let field = input()
        .element_ref(&input_field)
        .value(query)
        .on_change(move |text: &str| {
            store.dispatch(Message::SearchChanged(text.to_owned()));
            reveal(Half::Upper);
        })
        .on_submit(move |text: &str| {
            store.dispatch(Message::Bar(bar::Message::Entered(text.to_owned())));
        })
        .on_focus(move |_: &()| focused.set(true))
        .on_blur(move |_: &()| focused.set(false))
        .placeholder("Search, or > for commands")
        .label("Search")
        .placeholder_color(|| color(tokens::text_faint()))
        .caret_color(|| color(theme().primary))
        .selection_color(|| selection(theme().popover))
        .flex_1()
        .min_w(px(0.0))
        .text_size(px(SEARCH_TEXT_SIZE))
        .text_color(move || theme().foreground);

    let offers = search_offers(
        cell,
        move || width.get(),
        focused,
        OFFERS,
        // A command has nothing more to be typed for, and the tab it opened
        // is to be seen.
        move |opened| {
            if store.peek(|model| model.bar.offers().is_empty()) {
                input_field.blur();
            }
            if let Some(half) = opened.and_then(|kind| store.peek(|model| model.tabs.half_of(kind))) {
                reveal(half);
            }
        },
    );
    let search = view()
        .element_ref(&cell)
        .on_layout(move |frame: &Bounds<Points>| width.set(frame.size.width.0))
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .gap(px(SEARCH_ICON_GAP))
        .px(px(SEARCH_PADDING))
        .focus_within(|s| s.bg(move || theme().popover))
        // The lists are filtered while something is typed, wherever the
        // focus is.
        .style_when(move || typed.get(), |s| s.bg(move || theme().popover))
        // All of it is typed in, not the line of text alone. The field is
        // what a screen reader and a keyboard come to.
        .focusable(false)
        .on_press(move || input_field.focus())
        .child(
            Icon::Search
                .view(BAR_ICON_SIZE)
                .text_color(tokens::text_faint),
        )
        .child(field)
        .child(offers);

    // While there is something in it, the cell that empties it.
    let clear = when(typed, move || {
        chrome_button(
            Icon::Close,
            CLEAR_ICON_SIZE,
            "Clear search",
            Tone::Quiet,
            move || store.dispatch(Message::SearchChanged(String::new())),
        )
        .w(px(SETTINGS_WIDTH))
        .bg(move || theme().popover)
        .border_l_1()
        .border_color(border)
    });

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
        .child(clear)
        .child(sleep_timer)
        .child(room)
}
