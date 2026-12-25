//! Whether a dialog is over the window. While one is, the keyboard is its
//! alone: the app's own keys ([`crate::app`]'s `input` and `selection`) are
//! bound only while [`dialog_open`] says none is.

use nsh_base::dialog;
use nsh_core::element::Dialog;
use nsh_core::prelude::*;

/// How many dialogs are open.
#[derive(Clone, Copy)]
struct Dialogs(Signal<u32>);

/// Has the calling owner, the app's root, know of the dialogs under it.
pub(crate) fn track_dialogs() {
    provide_context(Dialogs(signal(0)));
}

/// Whether a dialog is open; reactive.
pub(crate) fn dialog_open() -> impl Fn() -> bool + Copy {
    let Dialogs(count) = dialogs();
    move || count.get() > 0
}

/// A dialog that is known to be open for as long as the calling owner
/// lives. All that asks for something, edits or waits for an answer is made
/// here; what is only browsed over the window ([`super::window_view`]) is no
/// dialog, and the app's keys go on working there.
pub(crate) fn tracked_dialog() -> Dialog {
    let Dialogs(count) = dialogs();
    count.update(|count| *count += 1);
    cleanup(move || count.update(|count| *count -= 1));
    dialog()
}

fn dialogs() -> Dialogs {
    use_context().expect("the root tracks the dialogs")
}
