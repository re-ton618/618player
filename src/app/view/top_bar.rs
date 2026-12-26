use nsh_base::{input, theme};
#[cfg(not(target_os = "macos"))]
use nsh_core::desktop::WindowControl;
#[cfg(target_os = "macos")]
use nsh_core::element::desktop::title_bar;
use nsh_core::prelude::*;

use super::search_offers::{search_offers, Look};
use super::{BAR_CELL_WIDTH, BAR_ICON_SIZE, TOP_BAR_HEIGHT};
use crate::app::{bar, mini};
use crate::app::room::Sync;
use crate::app::room_shade::{questions, Question};
use crate::app::store::{store, Store};
use crate::app::tabs::{Kind, Message as TabMessage};
use crate::app::Message;
use crate::platform::room::HOST_PEER;
#[cfg(target_os = "macos")]
use crate::settings::TRAFFIC_LIGHTS_CELL_WIDTH;
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
#[cfg(not(target_os = "macos"))]
use crate::ui::chrome_glyph;
use crate::ui::{
    bar_menu, chrome_button, chrome_text_glyph, chrome_tinted_glyph, menu_divider, menu_line, menu_row,
    menu_text_size, selection, Icon, Tone,
};

/// The search cell, its edges included.
const SEARCH_WIDTH: f32 = 300.0;
/// The search cell's inset, and the room between its icon and its field.
const SEARCH_PADDING: f32 = 10.0;
const SEARCH_ICON_GAP: f32 = 6.0;
const SEARCH_TEXT_SIZE: f32 = 11.0;
/// The cell that empties it: a square inside the bar's lines, and its left
/// line.
const CLEAR_WIDTH: f32 = TOP_BAR_HEIGHT - 2.0 * CHROME_BORDER_WIDTH + CHROME_BORDER_WIDTH;
/// What the search offers, in rows as tall as a menu's.
const OFFERS: Look = Look {
    row_height: 30.0,
    text_size: 11.0,
};
/// The cell beside the search that shows while this player is in a room.
const ROOM_WIDTH: f32 = 56.0;
/// The inset of a question in its menu, and what is between its lines.
const QUESTION_PADDING: f32 = 10.0;
const QUESTION_PADDING_Y: f32 = 8.0;
const QUESTION_GAP: f32 = 4.0;
/// A cell that answers it, until it takes a press.
const UNREADY_OPACITY: f32 = 0.35;

/// The window's title bar: quick access on the left, the search centered,
/// Settings and the window buttons on the right (macOS: the system's
/// traffic lights, on the left). Its background drags the window.
/// Leading cells own their right edge, the search both, and trailing cells
/// their left, so every seam is one line. While this player is in a room,
/// a cell beside the search says so ([`room_cell`]).
pub(super) fn top_bar() -> impl IntoElement {
    let store = store();
    let border = move || theme().border;

    let quick_access = view()
        .flex_row()
        .h_full()
        .child(traffic_lights_room())
        .child(
            bar_menu(chrome_text_glyph("File").border_r_1().border_color(border))
                .child(menu_row("Add Folder to Library…", move || {
                    store.dispatch(Message::AddFolderPressed)
                }))
                .child(menu_row("Mini Player", move || {
                    store.dispatch(Message::Mini(mini::Message::Toggled))
                })),
        );

    let settings = chrome_button(
        Icon::Settings,
        BAR_ICON_SIZE,
        "Settings",
        Tone::Quiet,
        move || store.dispatch(Message::Tabs(TabMessage::Open(Kind::Settings))),
    )
    .w(px(BAR_CELL_WIDTH))
    .border_l_1()
    .border_color(border);

    let query = store.select(|model| bar::text(model).to_owned());
    let typed = store.select(|model| !bar::text(model).is_empty());
    let focused = signal(false);
    let cell = element_ref();
    let search = input()
        .element_ref(&store.search())
        .value(query)
        .on_change(move |text: &str| store.dispatch(Message::SearchChanged(text.to_owned())))
        .on_submit(move |text: &str| store.dispatch(Message::Bar(bar::Message::Entered(text.to_owned()))))
        .on_focus(move |_: &()| focused.set(true))
        .on_blur(move |_: &()| focused.set(false))
        .placeholder("Search, or > for commands")
        .label("Search")
        .placeholder_color(|| color(tokens::text_faint()))
        .caret_color(|| color(theme().primary))
        .selection_color(|| selection(theme().popover))
        .flex_1()
        .min_w(px(0.0))
        .mr(px(SEARCH_PADDING))
        .text_size(px(SEARCH_TEXT_SIZE))
        .text_color(move || theme().foreground);
    // While there is something in it, the cell that empties it.
    let clear = when(typed, move || {
        chrome_button(
            Icon::Close,
            BAR_ICON_SIZE,
            "Clear search",
            Tone::Quiet,
            move || store.dispatch(Message::SearchChanged(String::new())),
        )
        .w(px(CLEAR_WIDTH))
        .border_l_1()
        .border_color(border)
    });

    // As wide a gap before the search as the room's cell is behind it,
    // so that the search stays in the middle.
    let in_room = store.select(|model| model.room.in_a_room());
    let centered_search = view()
        .absolute()
        .top(px(0.0))
        .bottom(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .flex_row()
        .justify_center()
        .pointer_events(PointerEvents::BoxNone)
        .child(when(in_room, || {
            view().w(px(ROOM_WIDTH)).pointer_events(PointerEvents::None)
        }))
        .child(
            view()
                .element_ref(&cell)
                .w(px(SEARCH_WIDTH))
                .h_full()
                .flex_row()
                .items_center()
                .gap(px(SEARCH_ICON_GAP))
                .pl(px(SEARCH_PADDING))
                .border_l_1()
                .border_r_1()
                .border_color(border)
                .focus_within(|s| s.bg(move || theme().popover))
                // The lists are filtered while something is typed, wherever
                // the focus is.
                .style_when(move || typed.get(), |s| s.bg(move || theme().popover))
                .window_drag(false)
                .child(
                    Icon::Search
                        .view(BAR_ICON_SIZE)
                        .text_color(tokens::text_faint),
                )
                .child(search)
                .child(clear),
        )
        .child(search_offers(cell, || SEARCH_WIDTH, focused, OFFERS, |_| {}))
        .child(when(in_room, move || {
            view()
                .w(px(ROOM_WIDTH))
                .h_full()
                .border_r_1()
                .border_color(border)
                .window_drag(false)
                .child(room_cell(|| {}))
        }));

    // While a sleep timer is armed, the cell that says so, before the
    // settings'.
    let sleep_timer = when(super::sleep_timer_armed(store), move || {
        super::sleep_timer_cell(|| {})
            .w(px(BAR_CELL_WIDTH))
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
        .window_drag(true)
        .child(quick_access)
        .child(view().flex_1())
        .child(sleep_timer)
        .child(settings)
        .child(window_controls())
        .child(centered_search)
}

/// The cell that shows while this player is in a room, the one it hosts
/// or the one it listens to: pressed, a menu of who is in the room, the
/// host first, over how the room is heard here when that is not simply
/// the room, and the row that opens the Listen Together tab (`opened` is told),
/// where the rest of the room is. The room goes on whether that tab is
/// open or not. A guest that is to hear the room sees by the color of the word
/// whether it does where the host is, and the menu says it in words. What
/// waits for the user's answer has a color of its own in place of that; the
/// menu says it first, over the cells that answer it.
pub(in crate::app) fn room_cell(opened: impl Fn() + 'static) -> nsh_base::MenuElement {
    let store = store();
    let people = store.select(|model| model.room.people());
    let sync = store.select(|model| model.room.sync());
    let note = store.select(|model| {
        let note = model.room.note().or_else(|| model.room.host_note());
        note.or_else(|| model.room.sync().map(|sync| sync.label().to_owned()))
    });
    let waits = store.select(questions);
    let rows = dynamic(move || {
        let people = people.get().into_iter();
        let list = view().w_full();
        let list = waits.get().into_iter().fold(list, |list, asked| {
            list.child(question(store, asked))
        });
        let list = people.fold(list, |list, (name, said)| {
            list.child(menu_line(name, said))
        });
        match note.get() {
            Some(note) => list.child(menu_divider()).child(menu_line(note, "")),
            None => list,
        }
        .into_element()
    });
    let tint = move || match sync.get() {
        _ if waits.with(|waits| !waits.is_empty()) => Some(tokens::waiting()),
        Some(Sync::With) => Some(tokens::success()),
        Some(Sync::Behind) => Some(tokens::warning()),
        None => None,
    };
    bar_menu(chrome_tinted_glyph("Room", tint))
        .child(rows)
        .child(menu_divider())
        .child(menu_row("Open Listen Together", move || {
            store.dispatch(Message::Tabs(TabMessage::Open(Kind::Room)));
            opened();
        }))
}

/// What waits for the user's answer, in the menu: who asks what, all that is
/// to be known of it, and the cells that say no and yes. They take no press
/// for a moment after they came or moved, as those in the tab.
fn question(store: Store, asked: Question) -> View {
    let who = asked.who;
    let settled = store.select(move |model| model.room.is_settled(who));
    let answer = |says, yes: bool| {
        let answer = asked.answered(yes);
        menu_row(says, move || store.dispatch(Message::Room(answer.clone())))
            .flex_1()
            .justify_center()
            .disabled(move || !settled.get())
            .opacity(move || if settled.get() { 1.0 } else { UNREADY_OPACITY })
    };
    let said = |said: String, color: fn() -> AdaptiveColor| {
        text(said).text_size(px(menu_text_size())).text_color(color)
    };
    view()
        .w_full()
        .child(
            view()
                .w_full()
                .px(px(QUESTION_PADDING))
                .py(px(QUESTION_PADDING_Y))
                .gap(px(QUESTION_GAP))
                .child(said(asked.title.clone(), || theme().popover_foreground))
                .when(!asked.text.is_empty(), |lines| {
                    // Of one who asks to be let in it is a warning.
                    let color = if who == HOST_PEER { || theme().muted_foreground } else { tokens::warning };
                    lines.child(said(asked.text.clone(), color))
                }),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .border_t_1()
                .border_b_1()
                .border_color(move || theme().border)
                .child(answer("No", false))
                .child(answer(asked.yes, true).border_l_1().border_color(move || theme().border)),
        )
}

/// The cell macOS draws its traffic lights centered in
/// ([`crate::settings`] places them), with its own right edge. In full
/// screen, where the title bar is the system's, it closes up.
#[cfg(target_os = "macos")]
pub(super) fn traffic_lights_room() -> View {
    let shown = move || title_bar().left.0 > 0.0;
    view()
        .h_full()
        .w(move || {
            px(if shown() {
                TRAFFIC_LIGHTS_CELL_WIDTH
            } else {
                0.0
            })
        })
        .border_r_1()
        .border_color(move || {
            if shown() {
                theme().border
            } else {
                theme().card
            }
        })
}

#[cfg(not(target_os = "macos"))]
pub(super) fn traffic_lights_room() -> View {
    view()
}

/// The window buttons the app draws: macOS shows its traffic lights instead.
#[cfg(target_os = "macos")]
fn window_controls() -> View {
    view()
}

/// Under a tiling window manager only Close: such managers minimize no
/// window and lay it out themselves (Omarchy's Hyprland ignores maximize
/// requests), so the other two would do nothing.
#[cfg(not(target_os = "macos"))]
fn window_controls() -> View {
    let mut controls = view().flex_row().h_full();
    if !tiling_window_manager() {
        controls = controls
            .child(window_button(
                Icon::Minimize,
                BAR_CELL_WIDTH,
                BAR_ICON_SIZE,
                "Minimize",
                Tone::Warning,
                WindowControl::Minimize,
            ))
            .child(window_button(
                Icon::Maximize,
                BAR_CELL_WIDTH,
                BAR_ICON_SIZE,
                "Maximize",
                Tone::Success,
                WindowControl::Maximize,
            ));
    }
    controls.child(close_cell(BAR_CELL_WIDTH, BAR_ICON_SIZE))
}

/// The cell that closes the window it is in, `cell` wide with its left edge.
#[cfg(not(target_os = "macos"))]
pub(super) fn close_cell(cell: f32, icon_size: f32) -> View {
    window_button(Icon::Close, cell, icon_size, "Close", Tone::Danger, WindowControl::Close)
}

#[cfg(not(target_os = "macos"))]
fn window_button(
    icon: Icon,
    cell: f32,
    icon_size: f32,
    label: &'static str,
    tone: Tone,
    control: WindowControl,
) -> View {
    chrome_glyph(icon, icon_size, label, tone)
        .w(px(cell))
        .border_l_1()
        .border_color(move || theme().border)
        // Linux reads the bar's drag before the button: a press here
        // would wait to drag the window and never press the button.
        .window_drag(false)
        .window_control(control)
}

/// Whether the session's window manager tiles: named by
/// `XDG_CURRENT_DESKTOP` (a `:`-separated list), or its IPC socket set.
#[cfg(target_os = "linux")]
fn tiling_window_manager() -> bool {
    const DESKTOPS: [&str; 12] = [
        "Hyprland",
        "sway",
        "i3",
        "niri",
        "river",
        "qtile",
        "bspwm",
        "dwm",
        "awesome",
        "xmonad",
        "herbstluftwm",
        "leftwm",
    ];
    const SOCKETS: [&str; 3] = ["HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK", "NIRI_SOCKET"];
    let named = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktops| {
        desktops
            .split(':')
            .any(|d| DESKTOPS.iter().any(|t| d.eq_ignore_ascii_case(t)))
    });
    named || SOCKETS.iter().any(|v| std::env::var_os(v).is_some())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn tiling_window_manager() -> bool {
    false
}
