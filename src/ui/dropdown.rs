//! A cell that shows what is chosen and opens a list to choose from.

use nsh_base::{SelectElement, SelectEntry, SelectEvent, SelectItem, select, theme};
use nsh_core::prelude::*;

use super::{sign_cell, Edge, Icon};
use super::menus::{open_changed, open_state};
use crate::app::Layout;
use crate::theme::text_faint;

const CELL_PADDING: f32 = 10.0;
/// What says that the cell opens, in a square at its end.
const CHEVRON_SIZE: f32 = 10.0;
const TEXT_SIZE: f32 = 11.0;
/// The list: a row, as tall as a finger presses on a phone, its inset
/// above and below them, and the most of it shown before it scrolls.
const ROW_HEIGHT: f32 = if cfg!(any(target_os = "android", target_os = "ios")) {
    44.0
} else {
    30.0
};
const LIST_PADDING: f32 = 4.0;
const LIST_MAX_HEIGHT: f32 = 360.0;
/// Clears the row's line under the trigger.
const LIST_OFFSET: f32 = 1.0;
/// The fill of the chosen row: 10% of the accent.
const CHOSEN_TINT: f32 = 0.1;

/// A cell, called `label` to a screen reader, that says `shown` and opens
/// the list of `items`, no narrower than `least`, of which the one of the
/// value `chosen` is in the accent; `choose` is told the value of another.
/// The caller gives it its width and its edge.
pub(crate) fn dropdown(
    label: &'static str,
    least: f32,
    shown: impl Fn() -> SharedString + 'static,
    items: impl Fn() -> Vec<SelectItem> + 'static,
    chosen: impl Fn() -> SharedString + Copy + 'static,
    choose: impl Fn(&str) + 'static,
) -> SelectElement {
    let trigger = view()
        .size_full()
        .flex_row()
        .items_center()
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .child(
            text(shown)
                .flex_1()
                .min_w(px(0.0))
                .px(px(CELL_PADDING))
                .text_size(px(TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .child(
            sign_cell(Edge::Left)
                .child(Icon::SortDescending.view(CHEVRON_SIZE).text_color(text_faint)),
        );
    let list = select()
        .items(items)
        .value(chosen)
        .on_change(move |value: &Option<SharedString>| {
            if let Some(value) = value {
                choose(value);
            }
        })
        .accessibility_label(label)
        .trigger(trigger)
        .offset(px(LIST_OFFSET))
        .popup_style(move |s| {
            s.min_w(px(least))
                .py(px(LIST_PADDING))
                .max_h(px(LIST_MAX_HEIGHT))
                .bg(move || theme().popover)
                .border_1()
                .border_color(move || theme().border)
        })
        .item_style(|s| s.h(px(ROW_HEIGHT)).flex_row().items_center())
        .item_class("focus:bg-card")
        .render_item(move |entry: &SelectEntry| {
            let value = entry.value.clone();
            let current = computed(move || chosen() == value);
            row(entry.title.clone(), current)
        });
    if Layout::current() == Layout::Desktop {
        return list;
    }
    // A phone's Back closes the list, not the panel it is opened in.
    let open = open_state();
    list.open(move || Some(open.get()))
        .on_open_change(move |event: &SelectEvent| {
            if let SelectEvent::OpenChange(next, _) = event {
                open_changed(open, *next);
            }
        })
}

/// What may be chosen: its name; the chosen one's in the accent on a tint
/// of it.
fn row(name: SharedString, chosen: Memo<bool>) -> View {
    view()
        .w_full()
        .h(px(ROW_HEIGHT))
        .flex_row()
        .items_center()
        .px(px(CELL_PADDING))
        .style_when(chosen, |s| {
            s.bg(move || theme().primary.opacity(CHOSEN_TINT))
        })
        .child(
            text(name)
                .text_size(px(TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || {
                    if chosen.get() {
                        theme().primary
                    } else {
                        theme().popover_foreground
                    }
                }),
        )
}
