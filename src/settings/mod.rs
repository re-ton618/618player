use nsh_core::desktop::{WindowAttributes, WindowLevel};
#[cfg(not(target_os = "macos"))]
use nsh_core::desktop::WindowFrameStyle;
#[cfg(target_os = "macos")]
use nsh_core::desktop::{TitleBarOptions, TitleBarStyle};
use nsh_core::prelude::*;

pub(crate) mod arranged;
mod yes_or_no;

pub(crate) use yes_or_no::YesOrNo;

pub const TITLE: &str = "618 Player";
pub const APP_ID: &str = "com.player618.app";
/// The window's size on the first launch, fitted to a smaller display;
/// later launches open it as the last one left it.
pub const DEFAULT_SIZE: (i32, i32) = (1280, 800);
const MIN_SIZE: (f32, f32) = (840.0, 520.0);
pub(crate) const MINI_TITLE: &str = "618 Player Mini";
/// Wider than any display: a window with a greatest height needs a greatest
/// width beside it.
const WIDEST: f32 = 32_767.0;
/// The top bar's place in the window (`app::view`): the window's padding
/// from its top left corner, and its height.
const TOP_BAR_INSET: f32 = 8.0;
const TOP_BAR_HEIGHT: f32 = 40.0;
/// The cell at the top bar's left end that macOS's traffic lights sit
/// centered in, as wide as two of its cells.
#[cfg(target_os = "macos")]
pub(crate) const TRAFFIC_LIGHTS_CELL_WIDTH: f32 = 80.0;
/// AppKit's traffic lights: from the close button's left to the zoom
/// button's right, and a button's frame height.
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHTS_SPAN: f32 = 54.0;
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHT_HEIGHT: f32 = 16.0;

/// The attributes of the main window.
pub(crate) fn window_attributes() -> WindowAttributes {
    // The phone's views, tried at the desk, fit a window as small as one.
    let desktop = crate::app::Layout::current() == crate::app::Layout::Desktop;
    let least = desktop.then(|| size(px(MIN_SIZE.0), px(MIN_SIZE.1)));
    attributes(least, TOP_BAR_INSET, TOP_BAR_HEIGHT)
}

/// The attributes of the mini player's window: no narrower or lower than
/// `least`, no taller than `tallest` where that is given, and never as large
/// as the display. Its top bar is `bar` tall, at the window's edges.
pub(crate) fn mini_attributes(
    least: Size<Points>,
    tallest: Option<Points>,
    level: WindowLevel,
    bar: f32,
) -> WindowAttributes {
    let mut attributes = attributes(Some(least), 0.0, bar);
    attributes.max_size = Some(tallest.map(|height| size(px(WIDEST), height)));
    attributes.maximizable = Some(false);
    attributes.level = Some(level);
    attributes
}

/// What both windows have. On Windows and Linux they are frameless, as the
/// app draws its own title bar, window buttons and resize edges. On macOS a
/// borderless window can be neither minimized nor put in full screen, so they
/// keep the system frame with its title bar hidden: the app draws the bar
/// around the system's traffic lights, and the system resizes the window.
/// The bar is `bar` tall, `inset` from the window's top left corner.
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
fn attributes(min_size: Option<Size<Points>>, inset: f32, bar: f32) -> WindowAttributes {
    let mut attributes = WindowAttributes::default();
    #[cfg(target_os = "macos")]
    {
        let mut title_bar = TitleBarOptions::default();
        title_bar.style = TitleBarStyle::Hidden;
        // As tall as the top bar with the padding above and below it.
        title_bar.height = Some(px(2.0 * inset + bar));
        title_bar.controls_offset = Some(point(
            px(inset + (TRAFFIC_LIGHTS_CELL_WIDTH - TRAFFIC_LIGHTS_SPAN) / 2.0),
            px(inset + (bar - TRAFFIC_LIGHT_HEIGHT) / 2.0),
        ));
        attributes.title_bar = Some(title_bar);
    }
    #[cfg(not(target_os = "macos"))]
    {
        attributes.frame = Some(WindowFrameStyle::None);
    }
    attributes.min_size = min_size.map(Some);
    attributes
}

pub(crate) fn default_size() -> Size<Points> {
    size(px(DEFAULT_SIZE.0 as f32), px(DEFAULT_SIZE.1 as f32))
}

/// The mini player's size the first time it opens.
pub(crate) fn mini_default_size() -> Size<Points> {
    size(px(420.0), px(480.0))
}
