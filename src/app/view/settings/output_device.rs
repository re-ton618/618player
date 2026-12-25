//! Playback's output device: the list of the devices there are, and what
//! plays while the chosen one is not there.

use nsh_base::{select, theme, SelectEntry, SelectItem};
use nsh_core::prelude::*;

use super::{CELL_PADDING, CHOSEN_TINT};
use crate::app::output_device;
use crate::app::store::Store;
use crate::app::Message;
use crate::audio::Device;
use crate::ui::{label_column_row, warning_strip};

const DEVICE_TEXT_SIZE: f32 = 11.0;
/// The system's default in the list, and the value it has there: no
/// device's id is empty.
const SYSTEM_DEFAULT: &str = "System default";
const NO_DEVICE: &str = "";
/// The list: its rows, its inset above and below them, and the most of it
/// shown before it scrolls; no narrower than a device's name is long.
const LIST_ROW_HEIGHT: f32 = 30.0;
const LIST_PADDING: f32 = 4.0;
const LIST_MAX_HEIGHT: f32 = 360.0;
const LIST_MIN_WIDTH: f32 = 240.0;
/// Clears the row's line under the trigger.
const LIST_OFFSET: f32 = 1.0;

/// "Device", then the chosen one's name over the rest of the row, which
/// opens the list; and under it, while the system's default plays in the
/// chosen one's place, that it does.
pub(super) fn device(store: Store) -> View {
    let border = move || theme().border;
    let look = move || store.dispatch(Message::OutputDevice(output_device::Message::Look));
    let offered = store.select(|model| model.output_device.offered());
    let chosen = store.select(|model| model.output_device.chosen().cloned());
    let note = store.select(|model| model.output_device.note());

    let trigger = view()
        .size_full()
        .flex_row()
        .items_center()
        .px(px(CELL_PADDING))
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .child(
            text(move || {
                chosen.with(|chosen| match chosen {
                    Some(device) => SharedString::from(device.name.clone()),
                    None => SharedString::from(SYSTEM_DEFAULT),
                })
            })
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(DEVICE_TEXT_SIZE))
            .number_of_lines(1)
            .text_color(move || theme().foreground),
        );
    let list = select()
        .items(move || {
            offered.with(|devices| {
                std::iter::once(SelectItem::new(NO_DEVICE, SYSTEM_DEFAULT))
                    .chain(devices.iter().map(item))
                    .collect::<Vec<_>>()
            })
        })
        .value(move || {
            chosen.with(|chosen| {
                let id = chosen.as_ref().map_or(NO_DEVICE, |device| &device.id);
                SharedString::from(id.to_owned())
            })
        })
        .on_change(move |id: &Option<SharedString>| {
            if let Some(id) = id {
                let id = (id.as_ref() != NO_DEVICE).then(|| id.to_string());
                store.dispatch(Message::OutputDevice(output_device::Message::Chosen(id)));
            }
        })
        // A device may have come since the page was opened.
        .on_open(look)
        .accessibility_label("Output device")
        .trigger(trigger)
        .offset(px(LIST_OFFSET))
        .popup_style(|s| {
            s.min_w(px(LIST_MIN_WIDTH))
                .py(px(LIST_PADDING))
                .max_h(px(LIST_MAX_HEIGHT))
                .bg(move || theme().popover)
                .border_1()
                .border_color(move || theme().border)
        })
        .item_style(|s| s.h(px(LIST_ROW_HEIGHT)).flex_row().items_center())
        .item_class("focus:bg-card")
        .render_item(move |entry: &SelectEntry| {
            let id = entry.value.clone();
            let current = store.select(move |model| {
                model
                    .output_device
                    .chosen()
                    .map_or(NO_DEVICE, |device| &device.id)
                    == id.as_ref()
            });
            list_row(entry.title.clone(), move || current.get())
        })
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .border_l_1()
        .border_color(border);

    // Looked for as the page opens: known by the time the list does.
    effect(move || untracked(look));
    view()
        .w_full()
        .child(label_column_row("Device").child(list))
        .child(dynamic(move || {
            note.get().map(|note| {
                warning_strip(note)
                    .border_b_1()
                    .border_color(border)
                    .into_element()
            })
        }))
}

fn item(device: &Device) -> SelectItem {
    SelectItem::new(device.id.clone(), device.name.clone())
}

/// A device in the list: its name; the `chosen` one's in the accent on a
/// tint of it.
fn list_row(name: SharedString, chosen: impl Fn() -> bool + Copy + 'static) -> View {
    view()
        .w_full()
        .h(px(LIST_ROW_HEIGHT))
        .flex_row()
        .items_center()
        .px(px(CELL_PADDING))
        .style_when(chosen, |s| {
            s.bg(move || theme().primary.opacity(CHOSEN_TINT))
        })
        .child(
            text(name)
                .text_size(px(DEVICE_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || {
                    if chosen() {
                        theme().primary
                    } else {
                        theme().popover_foreground
                    }
                }),
        )
}
