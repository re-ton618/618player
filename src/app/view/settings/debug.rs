//! Debug: whether the app collects debug information
//! ([`crate::diagnostics`]), off until the user turns it on and kept so
//! across launches, and while it does, the cell that copies it.

use nsh_base::theme;
use nsh_core::prelude::*;

use crate::ui::{self, choices_row, label_column_row, section_title};

/// Debug: the choice to collect, and while it is on, the cell that puts
/// what was collected on the clipboard.
pub(super) fn page() -> View {
    let border = move || theme().border;
    let collecting = signal(crate::diagnostics::collecting());
    let copied = signal(false);

    let collect = move |label, on: bool| {
        ui::choice(
            label,
            move || collecting.get() == on,
            move || {
                crate::diagnostics::collect(on);
                collecting.set(on);
                copied.set(false);
            },
        )
        .border_l_1()
        .border_color(border)
    };
    let copy = move || {
        let wrote = set_clipboard_text(crate::diagnostics::report());
        spawn(async move {
            if !matches!(wrote.await, nsh_core::element::ClipboardWrite::Failed) {
                copied.set(true);
            }
        });
    };

    view()
        .w_full()
        .child(section_title("Debug"))
        .child(
            choices_row("Collect debug information", [
                collect("Off", false),
                collect("On", true),
            ]),
        )
        .child(dynamic(move || {
            if !collecting.get() {
                return view().into_element();
            }
            let says = if copied.get() {
                "Copied"
            } else {
                "Copy debug information"
            };
            label_column_row("Debug information")
                .child(
                    ui::button(says, copy)
                        .flex_1()
                        .justify_center()
                        .border_l_1()
                        .border_color(border),
                )
                .into_element()
        }))
}
