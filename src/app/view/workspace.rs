use nsh_base::dock::{dock_area, DockAreaLayout, DockPanel, DockPlacement, DockTab, PanelId};
use nsh_base::theme;
use nsh_core::element::{watch_measure, StyleRefinement};
use nsh_core::prelude::*;

use super::track_list::track_list;
use super::{
    add_tab_menu, albums, artists, equalizer, mixes, mornye, now_playing, playlists, queue_list,
    room, settings, sleep_timer, song_information, stats, tab_strip, visualizer, REGION_GAP,
};
use crate::app::listing::Listing;
use crate::app::store::{store, Store};
use crate::app::tabs::{Kind, Message as TabMessage};
use crate::app::Message;
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::strip;

/// A tab group's header: its cells are this tall, with its bottom line
/// under.
pub(super) const TAB_STRIP_HEIGHT: f32 = 32.0;
/// The room between two tab groups, as between the window's regions. A
/// drag in it moves what the groups on its two sides take.
const GROUP_GAP: f32 = REGION_GAP;
/// The tint over where a dragged tab would land: 15% of the accent.
const DROP_TINT: f32 = 0.15;
/// How much the line of the pane in use stands out: 15% of the way from
/// the line's own lightness to the text's.
const LIT: f32 = 0.15;
/// How long that line takes to come and to go, in milliseconds.
const LIGHT_MS: f32 = 120.0;
const FADE_MS: f32 = 250.0;

/// The tab groups: one at first, each a bordered region of its own, a
/// header of tabs over the body of the one it shows. A tab dragged out of
/// its header shows where it would land: on a header, at that place in it;
/// on the middle of a body, in that group; on a side of one, in a new group
/// that takes that half. Groups share the room between the bars with only
/// the regions' gap between them: a drag in the gap moves what each takes,
/// and a group that loses its last tab gives its room to what was beside
/// it.
///
/// Narrower than 600, one group shows at a time, every tab in its header;
/// nothing splits there. A phone has its own (`mobile::workspace`).
pub(in crate::app) fn workspace() -> impl IntoElement {
    let store = store();
    let across = signal(0.0f32);
    let layout = store.select(move |model| model.tabs.layout_in(across.get()));
    let fitting = store.select(|model| model.tabs.awaits_fit());
    let tabs = move |message| store.dispatch(Message::Tabs(message));

    dock_area()
        .component_ref(&store.dock())
        .layout(move || layout.get())
        .on_layout_change(move |next: &DockAreaLayout| {
            tabs(TabMessage::Arranged(next.center.clone()))
        })
        .group_style(group)
        .tab_bar_style(tab_strip::tab_bar)
        .handle_accessibility_label("Resize tab groups")
        .drop_indicator_style(|s| {
            s.bg(move || theme().primary.opacity(DROP_TINT))
                .border_1()
                .border_color(move || theme().primary)
        })
        .render_tab(move |tab: &DockTab| {
            of_panel(&tab.panel, |kind| tab_strip::tab(store, kind, tab.active))
        })
        .render_toolbar(move |tab: &DockTab| {
            let zoomed = tab.zoomed;
            of_panel(&tab.panel, |kind| {
                view()
                    .flex_row()
                    .child(add_tab_menu::add_tab_menu(Some(kind)))
                    .when(zoomed, |bar| bar.child(tab_strip::unzoom(store)))
            })
        })
        .render_drag_preview(|tab: &DockTab| of_panel(&tab.panel, tab_strip::drag_preview))
        .render_panel(move |panel: &DockPanel| of_panel(&panel.id, |kind| body(store, kind)))
        .render_empty(|_: &DockPlacement| empty())
        .flex_1()
        .min_h(px(0.0))
        // The first workspace takes its proportions from the room it gets.
        .on_layout(move |frame: &Bounds<Points>| {
            store.laid_out(frame.size);
            across.set(frame.size.width.0);
            if fitting.get_untracked() {
                tabs(TabMessage::Fit(frame.size.width.0));
            }
        })
        // Every group keeps half the gap clear around it: at the outside
        // that half is taken back, so the groups end where the bars do.
        .m(px(-GROUP_GAP / 2.0))
}

/// A tab group's frame: a region like the bars, on `background` with its
/// line around it and half the gap clear on every side.
fn group(style: StyleRefinement) -> StyleRefinement {
    style
        .m(px(GROUP_GAP / 2.0))
        .bg(move || theme().background)
        .border_1()
        .border_color(move || theme().border)
}

/// The line of the pane a key worked, brighter over its own for a moment
/// ([`Store::pane_lit`]): the panes' own lines are all of one style. It
/// covers the window, in whose coordinates the panes are measured, and
/// takes no presses. A lone pane has none.
pub(super) fn outlines() -> impl IntoElement {
    let store = store();
    let panes = store.select(|model| {
        let panes = model.tabs.panes();
        if panes.len() > 1 {
            panes
        } else {
            Vec::new()
        }
    });
    view()
        .absolute()
        .top(px(0.0))
        .bottom(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .pointer_events(PointerEvents::None)
        .child(each(
            panes,
            |&(pane, _): &(u64, Kind)| pane,
            move |pane, _| {
                let shown = computed(move || pane.get().1);
                outline(store, shown)
            },
        ))
}

/// The bright line of the pane that shows the tab of `shown`.
fn outline(store: Store, shown: Memo<Kind>) -> View {
    let lit = computed(move || store.pane_lit() == Some(shown.get()));
    // Left, top, width and height of the pane: its body, the header over
    // it and the line around both.
    let frame = signal((0.0f32, 0.0f32, 0.0f32, 0.0f32));
    watch_measure(
        move || store.pane(shown.get_untracked()).node(),
        move |body: &Measurement, _| {
            let header = TAB_STRIP_HEIGHT + CHROME_BORDER_WIDTH;
            let next = (
                body.page.x.0 - CHROME_BORDER_WIDTH,
                body.page.y.0 - header - CHROME_BORDER_WIDTH,
                body.frame.size.width.0 + 2.0 * CHROME_BORDER_WIDTH,
                body.frame.size.height.0 + header + 2.0 * CHROME_BORDER_WIDTH,
            );
            if frame.get_untracked() != next {
                frame.set(next);
            }
        },
    );
    view()
        .absolute()
        .left(move || px(frame.get().0))
        .top(move || px(frame.get().1))
        .w(move || px(frame.get().2))
        .h(move || px(frame.get().3))
        .pointer_events(PointerEvents::None)
        .border_1()
        .border_color(lit_line)
        .opacity(move || if lit.get() { 1.0_f32 } else { 0.0 })
        .transition_opacity()
        .duration(move || if lit.get() { LIGHT_MS } else { FADE_MS })
        .ease_out()
}

/// The color of the line of the pane in use: the theme's own line, lighter
/// in a dark theme and darker in a light one. Its hue stays, as a blend
/// with the text, near white in every dark theme, would gray it.
fn lit_line() -> Hsla {
    let line = color(theme().border);
    let text = color(theme().foreground);
    Hsla {
        l: line.l + (text.l - line.l) * LIT,
        ..line
    }
}

/// What `draw` makes of the tab that a panel of the dock area is.
fn of_panel<E: IntoElement>(panel: &PanelId, draw: impl FnOnce(Kind) -> E) -> AnyElement {
    match Kind::of(panel) {
        Some(kind) => draw(kind).into_element(),
        None => view().into_element(),
    }
}

/// The body of the tab of `kind`, which fills its group under the header.
/// A press in it gives its group the focus, and so do the pointer coming
/// over it and Tab reaching it: it is a stop of the keyboard's, from which
/// Tab goes on to what it holds.
fn body(store: Store, kind: Kind) -> impl IntoElement {
    let shown = store.select(move |model| model.tabs.shows(kind));
    let body = view()
        .element_ref(&store.pane(kind))
        .focusable(shown)
        .on_focus(move || store.dispatch(Message::Tabs(TabMessage::Focus(kind))))
        .on_mouse_enter(move |event: &MouseEvent| {
            // Not while a tab or a split is dragged over it.
            if event.pressed_button.is_none() {
                store.pane_hovered(kind);
            }
        })
        .min_w(px(0.0))
        .min_h(px(0.0))
        .overflow_hidden()
        .on_mouse_up(move |_: &MouseEvent| {
            store.dispatch(Message::Tabs(TabMessage::Focus(kind)));
        });
    match kind {
        // The library stays mounted while hidden, keeping its scroll
        // position; the rest are made when their tab shows.
        Kind::Library => body.child(track_list(Listing::Library)),
        _ => body.child(when(move || shown.get(), move || content(kind))),
    }
}

/// What the tab of `kind` shows under its group's header.
pub(in crate::app) fn content(kind: Kind) -> AnyElement {
    match kind {
        Kind::Library => super::access::tracks(Listing::Library).into_element(),
        Kind::Albums => albums::albums().into_element(),
        Kind::Artists => artists::artists().into_element(),
        Kind::Genres => artists::genres().into_element(),
        Kind::RecentlyAdded => super::access::tracks(Listing::RecentlyAdded).into_element(),
        Kind::MostPlayed => track_list(Listing::MostPlayed).into_element(),
        Kind::Folders => super::folders::folders().into_element(),
        Kind::NowPlaying => now_playing::now_playing().into_element(),
        Kind::Queue => queue_list::queue_list().into_element(),
        Kind::SongInformation => song_information::song_information().into_element(),
        Kind::Playlists => playlists::playlists().into_element(),
        Kind::Mixes => mixes::mixes().into_element(),
        Kind::Stats => stats::stats().into_element(),
        Kind::Mornye => mornye::mornye().into_element(),
        Kind::Room => room::room().into_element(),
        Kind::LyricFinder => super::lyric_finder::lyric_finder(|| {}).into_element(),
        Kind::Visualizer => visualizer::visualizer().into_element(),
        Kind::Equalizer => equalizer::equalizer().into_element(),
        Kind::Duplicates => super::duplicates::duplicates().into_element(),
        Kind::Sync => super::sync::sync().into_element(),
        Kind::SleepTimer => sleep_timer::sleep_timer().into_element(),
        Kind::Settings => settings::settings().into_element(),
    }
}

/// The region with no tab open: a header with only the menu that opens
/// them, over one plain strip that says so.
fn empty() -> View {
    view()
        .flex_1()
        .style_with(group)
        .child(
            view()
                .style_with(tab_strip::tab_bar)
                .child(add_tab_menu::add_tab_menu(None)),
        )
        .child(
            strip("No tabs open. Use + to open one.")
                .border_b_1()
                .border_color(move || theme().border),
        )
}
