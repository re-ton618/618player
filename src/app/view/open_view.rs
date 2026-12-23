//! The list of views a key opens over the window, as a tiling window
//! manager's launcher: typing narrows it, the arrows go through it and
//! Enter opens the view, as a tab of the focused pane or in a pane of its
//! own beside it. Escape and a press outside it close it.

use nsh_base::{command, theme, CommandEntry, CommandItem};
use nsh_core::element::Placement;
use nsh_core::prelude::*;

use crate::app::input::Spot;
use crate::app::store::{store, Store};
use crate::app::tabs::Kind;
use crate::app::Message;
use crate::theme as tokens;
use crate::ui::{caption, selection, strip, window_panel, PanelFit};

const MAX_WIDTH: f32 = 420.0;
const MAX_HEIGHT: f32 = 480.0;
const SEARCH_HEIGHT: f32 = 40.0;
const ROW_HEIGHT: f32 = 32.0;
const PADDING: f32 = 12.0;
const TEXT_SIZE: f32 = 12.0;
const TAG_TEXT_SIZE: f32 = 9.0;

/// The list, while the model has it open.
pub(super) fn open_view() -> impl IntoElement {
    let store = store();
    let opening = store.select(|model| model.opening);
    dynamic(move || opening.get().map(|spot| list(store, spot).into_element()))
}

fn list(store: Store, spot: Spot) -> impl IntoElement {
    let close = move || store.dispatch(Message::ViewPickClosed);
    let title = match spot {
        Spot::Tab => "Open a view",
        Spot::Aside(Placement::Right) => "Open a view to the right",
        Spot::Aside(_) => "Open a view below",
    };
    // The one that is open somewhere moves from there, and is marked.
    let items: Vec<CommandItem> = store.peek(|model| {
        Kind::ALL
            .into_iter()
            .filter(|kind| kind.offered())
            .map(|kind| {
                CommandItem::new(kind.slug(), kind.label()).checked(model.tabs.is_open(kind))
            })
            .collect()
    });

    let panel = move |PanelFit { width, height, .. }: PanelFit| {
        let views = command()
            .items(items)
            .auto_focus(true)
            .placeholder(title)
            .accessibility_label(title)
            .search_bar_style(|s| {
                s.h(px(SEARCH_HEIGHT))
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .px(px(PADDING))
                    .bg(move || theme().card)
                    .border_b_1()
                    .border_color(move || theme().border)
            })
            .search_style(|s| {
                s.flex_1()
                    .text_size(px(TEXT_SIZE))
                    .text_color(move || theme().foreground)
                    .placeholder_color(|| color(tokens::text_faint()))
                    .caret_color(|| color(theme().primary))
                    .selection_color(|| selection(theme().card))
            })
            .list_style(|s| s.flex_shrink(1.0).min_h(px(0.0)))
            .item_class("focus:bg-card active:bg-border")
            .render_item(|entry: &CommandEntry| row(entry))
            .empty(strip("No view is called that."))
            .on_select(move |slug: &SharedString| {
                if let Some(kind) = Kind::from_slug(slug) {
                    store.pick_view(kind);
                }
            })
            .on_cancel(close)
            .w_full()
            .flex_shrink(1.0)
            .min_h(px(0.0));
        view()
            .w(move || px(width.get()))
            .max_h(move || px(height.get()))
            .bg(move || theme().background)
            .border_1()
            .border_color(move || theme().border)
            .child(views)
    };
    window_panel((title, "Close"), close, (MAX_WIDTH, MAX_HEIGHT), panel)
}

/// A view: its name, and at the row's end whether it is open already.
fn row(entry: &CommandEntry) -> View {
    view()
        .w_full()
        .h(px(ROW_HEIGHT))
        .flex_row()
        .items_center()
        .px(px(PADDING))
        .child(
            text(entry.label.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .when(entry.checked, |row| {
            row.child(
                caption("OPEN", TAG_TEXT_SIZE).text_color(move || theme().muted_foreground),
            )
        })
}
