//! What scrolls, with the keyboard up: a tap on a row or a cell of it
//! counts at once, where nsh by itself has the first one only put the
//! keyboard away. One on nothing still does that.

use nsh_core::element::{KeyboardTaps, List, Scroll};
use nsh_core::prelude::*;

/// nsh's scroll view, whose cells take a tap while something is typed.
pub(crate) fn scroll() -> Scroll {
    nsh_core::prelude::scroll().keyboard_taps(KeyboardTaps::Handled)
}

/// nsh's virtualized list, whose rows take a tap while something is typed.
pub(crate) fn list<R: IntoElement>(
    count: impl IntoReactive<usize>,
    row: impl Fn(Position) -> R + 'static,
) -> List {
    nsh_core::prelude::list(count, row).keyboard_taps(KeyboardTaps::Handled)
}

/// Puts a phone's keyboard away, once what was typed for is done: it covers
/// half of what there is to see.
pub(crate) fn put_keyboard_away() {
    if !is_desktop() {
        dismiss_keyboard();
    }
}
