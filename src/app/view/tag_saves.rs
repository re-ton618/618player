//! What became of saving tags: a box over the window, in the middle over
//! the playback bar, for as long as it matters. The words and the cell that
//! undoes the save stand together in it. Files that were left as they are
//! are named under them, and there is a cell that closes it. What is under
//! the box and around it goes on working.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::{BAR_ICON_SIZE, PLAYBACK_BAR_HEIGHT, REGION_GAP, WINDOW_PADDING};
use crate::app::listing::Listing;
use crate::app::selection::over_the_window;
use crate::app::store::{Store, store};
use crate::app::tag_saves::{self, Message as SavesMessage};
use crate::app::{Layout, Message, Model, mobile};
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{Icon, Tone, chrome_accent_button, chrome_button};

/// The row of the words and the cells, inside the box's lines.
const ROW_HEIGHT: f32 = 44.0;
const UNDO_WIDTH: f32 = 72.0;
/// The most it is wide, where it names files; and what it leaves of the
/// window beside it.
const MAX_WIDTH: f32 = 560.0;
const MARGIN: f32 = 16.0;
const PADDING_X: f32 = 16.0;
const PADDING_Y: f32 = 10.0;
const TEXT_SIZE: f32 = 13.0;
const FILES_TEXT_SIZE: f32 = 11.0;
/// The accent behind Undo.
const UNDO_TINT: f32 = 0.1;
/// From the window's bottom to the box: the playback bar and the room
/// between them.
const OVER_PLAYBACK: f32 = WINDOW_PADDING + PLAYBACK_BAR_HEIGHT + REGION_GAP;

/// Over the window, unless an album or the like is open there, which has
/// the notice over itself ([`tag_saves_over_panel`]).
pub(in crate::app) fn tag_saves() -> impl IntoElement {
    shown(|model| !tag_saves::under_panel(model))
}

/// Over the panel of `listing`, which it is put in, while that is in front.
pub(super) fn tag_saves_over_panel(listing: Listing) -> impl IntoElement {
    shown(move |model| over_the_window(model) == Some(listing))
}

fn shown(here: impl Fn(&Model) -> bool + 'static) -> impl IntoElement {
    let store = store();
    let open = store.select(move |model| here(model) && tag_saves::said(model).is_some());
    let over = match Layout::current() {
        Layout::Desktop => OVER_PLAYBACK,
        Layout::Mobile => mobile::OVER_PLAYBACK,
    };
    when(open, move || {
        overlay()
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
            .left(px(0.0))
            .right(px(0.0))
            .px(px(MARGIN))
            .pb(px(over))
            .items_center()
            .justify_end()
            .pointer_events(PointerEvents::BoxNone)
            .child(notice(store))
    })
}

fn notice(store: Store) -> View {
    let accent = move || theme().primary;
    let border = move || theme().border;
    let send = move |message| store.dispatch(Message::TagSaves(message));
    let said = store.select(tag_saves::said);
    // What became of it, and a line for each file that was left.
    let part = move |files: bool| {
        said.with(|said| {
            let said = said.as_deref().unwrap_or_default();
            let (became, left) = said.split_once('\n').unwrap_or((said, ""));
            SharedString::from(if files { left } else { became }.to_owned())
        })
    };
    let named = computed(move || !part(true).is_empty());
    let undoable = store.select(tag_saves::undoable);
    let stays = store.select(tag_saves::stays);
    let row = view()
        .h(px(ROW_HEIGHT))
        .flex_row()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .justify_center()
                .px(px(PADDING_X))
                .role(AccessibilityRole::Text)
                .child(
                    text(move || part(false))
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(2)
                        .text_color(move || theme().foreground),
                ),
        )
        .child(when(undoable, move || {
            chrome_accent_button("Undo", move || send(SavesMessage::UndoPressed))
                .min_w(px(UNDO_WIDTH))
                .bg(move || theme().primary.opacity(UNDO_TINT))
                .border_l_1()
                .border_color(border)
        }))
        .child(when(stays, move || {
            chrome_button(Icon::Close, BAR_ICON_SIZE, "Close", Tone::Quiet, move || {
                send(SavesMessage::Closed)
            })
            // A square inside its line.
            .w(px(ROW_HEIGHT + CHROME_BORDER_WIDTH))
            .border_l_1()
            .border_color(border)
        }));
    view()
        .max_w(px(MAX_WIDTH))
        .bg(move || theme().popover)
        .border_1()
        .border_color(accent)
        .on_mouse_enter(move |_: &MouseEvent| send(SavesMessage::Hovered(true)))
        .on_mouse_leave(move |_: &MouseEvent| send(SavesMessage::Hovered(false)))
        .child(row)
        .child(when(named, move || {
            view()
                .px(px(PADDING_X))
                .py(px(PADDING_Y))
                .border_t_1()
                .border_color(border)
                .role(AccessibilityRole::Text)
                .child(
                    text(move || part(true))
                        .text_size(px(FILES_TEXT_SIZE))
                        .line_height(nsh_core::LineHeight::Multiple(1.5))
                        .text_color(move || theme().muted_foreground),
                )
        }))
}
