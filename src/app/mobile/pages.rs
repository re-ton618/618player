//! The phone's tabs of two pages, where the desktop's put a column beside
//! what it opens: first the index of what the tab holds, then, in its
//! place, the page of the entry chosen from it under the bar that goes
//! back. The model keeps which tabs show their page, not the tabs'
//! bodies, which are made again whenever their tab shows: a tab comes back
//! as it was left, until it is closed.

use nsh_base::{button, theme, ButtonElement};
use nsh_core::prelude::*;

use super::split::Split;
use crate::app::selection;
use crate::app::store::{store, Store};
use crate::app::tabs::Kind;
use crate::app::Message;
use crate::ui::Icon;

/// The bar over an index or a page: its cells are this tall, its bottom
/// line under them; a square cell of it is as wide.
pub(super) const BAR_HEIGHT: f32 = 48.0;
/// The back cell: its glyph, inset this much, this far from what it says.
const BACK_PADDING_LEFT: f32 = 10.0;
const BACK_PADDING_RIGHT: f32 = 16.0;
const BACK_GAP: f32 = 4.0;
const BACK_ICON_SIZE: f32 = 20.0;
const BACK_TEXT_SIZE: f32 = 15.0;
/// A row of an index: at least this tall, its bottom line included; inset
/// 16 across and 12 down, its name over a line of what it holds.
const ROW_MIN_HEIGHT: f32 = 64.0;
const ROW_PADDING_X: f32 = 16.0;
const ROW_PADDING_Y: f32 = 12.0;
const ROW_GAP: f32 = 12.0;
const LINE_GAP: f32 = 3.0;
const NAME_TEXT_SIZE: f32 = 15.0;
const DETAIL_TEXT_SIZE: f32 = 13.0;
const OPEN_ICON_SIZE: f32 = 16.0;

/// Which tabs show their page rather than their index, and the split that
/// says whether the tab group has the room to show either.
#[derive(Clone, Copy)]
pub(super) struct Pages {
    store: Store,
    split: Signal<Split>,
}

impl Pages {
    /// What the model has every tab show, in the room `split` gives.
    pub(super) fn new(split: Signal<Split>) -> Self {
        Self {
            store: store(),
            split,
        }
    }

    /// Whether the tab of `kind` shows its page; tracked.
    pub(super) fn shows_page(self, kind: Kind) -> bool {
        self.store.select(move |model| model.pages.contains(&kind)).get()
    }

    /// The tab of `kind` shows its page.
    pub(super) fn open(self, kind: Kind) {
        self.store.dispatch(Message::PageTurned { kind, open: true });
    }

    /// The tab of `kind` shows its index; false when it already did.
    pub(super) fn back(self, kind: Kind) -> bool {
        let shown = self.store.peek(|model| model.pages.contains(&kind));
        if shown {
            self.store.dispatch(Message::PageTurned { kind, open: false });
        }
        shown
    }
}

/// The bar over the page of `kind`'s tab: the cell that says it goes back
/// to `index`, with its right edge; then the rest of the bar, where the
/// caller adds the page's own cells, each with its left edge. While the
/// page shows and the tab group has the room, the system's back button
/// goes back too.
pub(super) fn back_bar(pages: Pages, kind: Kind, index: &'static str) -> View {
    bar(pages, kind, index.into(), move || pages.back(kind))
}

/// The bar over a page of `kind`'s tab: [`back_bar`]'s, which goes back to
/// `index` by `on_back`; that is false when there was nowhere to go. A name
/// too long for the bar is cut.
pub(super) fn bar(
    pages: Pages,
    kind: Kind,
    index: SharedString,
    on_back: impl Fn() -> bool + Copy + 'static,
) -> View {
    let store = store();
    // What is selected on the page is let go first.
    on_back_press(move || {
        pages.split.get_untracked() == Split::Upper && (selection::leave(store, kind) || on_back())
    });

    let back: ButtonElement = button()
        .h_full()
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(BACK_GAP))
        .pl(px(BACK_PADDING_LEFT))
        .pr(px(BACK_PADDING_RIGHT))
        .border_r_1()
        .border_color(move || theme().border)
        .transition_colors()
        .hover(|s| s.bg(move || theme().background))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .accessibility_label(format!("Back to {index}"))
        .on_press(move || {
            selection::leave(store, kind);
            on_back();
        })
        .child(
            Icon::Back
                .view(BACK_ICON_SIZE)
                .text_color(move || theme().foreground),
        )
        .child(
            text(format!("Back to {index}"))
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(BACK_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        );

    view()
        .w_full()
        .h(px(BAR_HEIGHT + 1.0))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_b_1()
        .border_color(move || theme().border)
        .child(back)
        .child(view().flex_1().min_w(px(0.0)))
}

/// A row of an index, with its bottom line: `name` over `detail`, muted,
/// both whole however long, and the chevron that says a press opens its
/// page.
pub(super) fn index_row<M>(
    name: SharedString,
    detail: SharedString,
    on_press: impl IntoListener<PressEvent, M>,
) -> View {
    // A view rather than a button, whose press does not tell its clicks.
    view()
        .role(AccessibilityRole::Button)
        .w_full()
        .min_h(px(ROW_MIN_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(ROW_GAP))
        .px(px(ROW_PADDING_X))
        .py(px(ROW_PADDING_Y))
        .border_b_1()
        .border_color(move || theme().border)
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .label(format!("{name}, {detail}"))
        .on_press(on_press)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(LINE_GAP))
                .child(
                    text(name)
                        .text_size(px(NAME_TEXT_SIZE))
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(detail)
                        .text_size(px(DETAIL_TEXT_SIZE))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            Icon::Open
                .view(OPEN_ICON_SIZE)
                .text_color(move || theme().muted_foreground),
        )
}
