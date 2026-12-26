//! 618 Player: `nsh.json`'s `"root"` names [`App`].

mod app;
mod audio;
mod diagnostics;
mod library;
mod names;
mod platform;
mod settings;
mod theme;
mod ui;

use nsh_core::desktop::WindowPosition;
use nsh_core::element::desktop::window as app_window;
use nsh_core::prelude::*;

pub use settings::{APP_ID, DEFAULT_SIZE, TITLE};

/// The app's UI set (`nsh.json` `"rust"`).
#[native_module("618player/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

/// The app's root: the store (which draws the app in its saved theme), the
/// main window that shows it and, but on a phone, the mini player's.
#[component]
pub fn App() -> impl IntoElement {
    diagnostics::start();
    platform::init();
    ui::track_dialogs();
    let store = app::Store::new();
    provide_context(store);
    store.bind_window();
    let main = app_window()
        .id("main")
        .title(TITLE)
        .default_size(settings::default_size())
        .default_position(WindowPosition::Center)
        // Opens where, as large as and in the mode (maximized or not) the
        // last run left it; the default size and place only the first time.
        .restore_bounds(true)
        .attributes(settings::window_attributes())
        // However it is closed: where playback is goes into the session.
        .on_close_press(move |_| store.window_closing(false))
        .open(store.window_open())
        .on_open_change(move |_| store.window_closed())
        .content(app::root);
    match app::Layout::current() {
        app::Layout::Desktop => view().child(main).child(mini_window(store)).into_element(),
        app::Layout::Mobile => main.into_element(),
    }
}

/// The mini player's window, whose title is what a window manager's rules
/// know it by.
fn mini_window(store: app::Store) -> impl IntoElement {
    let asks = store.mini_asks();
    app_window()
        .id("mini")
        .title(settings::MINI_TITLE)
        .default_size(settings::mini_default_size())
        .restore_bounds(true)
        .attributes(move || settings::mini_attributes(asks.get()))
        // Closed, it closes the app, as the main window does.
        .on_close_press(move |_| store.window_closing(false))
        .open(store.mini_open())
        .on_open_change(move |_| store.window_closed())
        .content(app::mini_root)
}

/// `bytes` written as hex, two lowercase digits a byte.
pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut written, byte| {
            let _ = write!(written, "{byte:02x}");
            written
        })
}
