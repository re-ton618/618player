//! Playback's output device: the list of the devices there are, and what
//! plays while the chosen one is not there.

use nsh_base::{theme, SelectItem};
use nsh_core::prelude::*;

use crate::app::output_device::{self, SYSTEM_DEFAULT};
use crate::app::store::Store;
use crate::app::Message;
use crate::audio::Device;
use crate::ui::{dropdown, label_column_row, warning_strip};

/// The value of the system's default in the list: no device's id is empty.
const NO_DEVICE: &str = "";
/// The list is no narrower than a device's name is long.
const LIST_MIN_WIDTH: f32 = 240.0;

/// "Device", then the chosen one's name over the rest of the row, which
/// opens the list; and under it, while the system's default plays in the
/// chosen one's place, that it does.
pub(super) fn device(store: Store) -> View {
    let border = move || theme().border;
    let look = move || store.dispatch(Message::OutputDevice(output_device::Message::Look));
    let offered = store.select(|model| model.output_device.offered());
    let chosen = store.select(|model| model.output_device.chosen().cloned());
    let note = store.select(|model| model.output_device.note());

    let list = dropdown(
        "Output device",
        LIST_MIN_WIDTH,
        move || {
            chosen.with(|chosen| match chosen {
                Some(device) => SharedString::from(device.name.clone()),
                None => SharedString::from(SYSTEM_DEFAULT),
            })
        },
        move || {
            offered.with(|devices| {
                std::iter::once(SelectItem::new(NO_DEVICE, SYSTEM_DEFAULT))
                    .chain(devices.iter().map(item))
                    .collect()
            })
        },
        move || {
            chosen.with(|chosen| {
                let id = chosen.as_ref().map_or(NO_DEVICE, |device| &device.id);
                SharedString::from(id.to_owned())
            })
        },
        move |id| {
            let id = (id != NO_DEVICE).then(|| id.to_owned());
            store.dispatch(Message::OutputDevice(output_device::Message::Chosen(id)));
        },
    )
    // A device may have come since the page was opened.
    .on_open(look)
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
