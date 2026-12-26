mod frame;
mod list;
mod top;

use nsh_base::theme;
use nsh_core::prelude::*;

use crate::app::store::store;
#[cfg(not(target_os = "macos"))]
use crate::app::view::window_frame::{resize_edges, side_edges};

pub(crate) use frame::attributes;

/// The mini player's content: what plays over the library's songs, over the
/// edges that resize the frameless window (macOS resizes its framed one
/// itself).
pub(crate) fn root() -> impl IntoElement {
    let store = store();
    frame::hold(store);
    let listed = store.select(|model| model.mini.preferences.list);
    let root = view()
        .flex_1()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .child(top::top())
        .child(when(move || listed.get(), list::list));
    #[cfg(not(target_os = "macos"))]
    let root = root.child(
        when(move || listed.get(), resize_edges).otherwise(side_edges),
    );
    root
}
