//! The playback bar's quality box: how fine what plays is, in two short
//! lines, and over it the file's figures, what is sent to the system and
//! what the app does to it on the way, in joined cells: while the pointer
//! is on the box, or until it is dismissed once it was pressed.

use nsh_base::{popover, theme, OpenChangeReason, PopoverEvent};
use nsh_core::prelude::*;

use crate::app::quality::{self, Line, Quality};
use crate::app::store::{store, Store};
use crate::ui::caption;

/// Room for "320 KBPS" and "176.4 KHZ".
pub(super) const QUALITY_WIDTH: f32 = 64.0;
const LINE_TEXT_SIZE: f32 = 10.0;
const LINE_GAP: f32 = 2.0;
/// Clears the bar's line over the box.
const POPUP_OFFSET: f32 = 1.0;
/// Every row of the popup, a section's title and its figures alike, with
/// the line over it.
const ROW_HEIGHT: f32 = 28.0;
const CELL_PADDING: f32 = 10.0;
const TITLE_TEXT_SIZE: f32 = 9.0;
const TITLE_SPACING: f32 = 0.8;
const ROW_TEXT_SIZE: f32 = 11.0;

/// The box, with its right edge; nothing while there is nothing to say.
pub(super) fn quality_box() -> impl IntoElement {
    let store = store();
    let lines = store.select(quality::lines);
    when(computed(move || lines.with(Option::is_some)), move || {
        shown_box(store, lines)
    })
}

fn shown_box(store: Store, lines: Memo<Option<[String; 2]>>) -> impl IntoElement {
    let open = signal(false);
    // A press opened it, not the pointer: it stays until it is dismissed.
    let held = signal(false);
    let close = move || {
        open.set(false);
        held.set(false);
    };
    let line = move |at: usize| {
        move || {
            lines.with(|lines| {
                let line = lines.as_ref().map(|lines| lines[at].clone());
                SharedString::from(line.unwrap_or_default())
            })
        }
    };

    let trigger = view()
        .w(px(QUALITY_WIDTH))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(LINE_GAP))
        .border_r_1()
        .border_color(move || theme().border)
        .role(AccessibilityRole::Button)
        .label("Quality")
        .transition_colors()
        .hover(|s| s.bg(move || theme().background))
        .active(|s| s.bg(move || theme().border))
        .on_mouse_enter(move |_: &MouseEvent| open.set(true))
        .on_mouse_leave(move |_: &MouseEvent| {
            if !held.get_untracked() {
                open.set(false);
            }
        })
        // In the color of a mode of the queue that is on.
        .child(caption(line(0), LINE_TEXT_SIZE).text_color(move || theme().primary))
        .child(
            caption(line(1), LINE_TEXT_SIZE)
                .tabular_nums()
                .text_color(move || theme().primary),
        );

    popover()
        .open(move || Some(open.get()))
        .on_open_change(move |event: &PopoverEvent| {
            let PopoverEvent::OpenChange(next, reason) = event else {
                return;
            };
            let hovered = open.get_untracked() && !held.get_untracked();
            if *next || (hovered && *reason == OpenChangeReason::TriggerPress) {
                // A press on the box the pointer opened keeps it open.
                open.set(true);
                held.set(true);
            } else {
                close();
            }
        })
        .placement(Placement::Top)
        .offset(px(POPUP_OFFSET))
        .trigger(trigger)
        .popup_style(move |s| {
            // As wide as what it says.
            s.bg(move || theme().popover)
                .border_1()
                .border_color(move || theme().border)
        })
        // Followed only while it is seen.
        .child(dynamic(move || open.get().then(|| panel(store).into_element())))
}

/// What is told of what plays, as it changes.
fn panel(store: Store) -> View {
    let quality = store.select(quality::told);
    view().child(dynamic(move || {
        quality.with(|quality| {
            quality
                .as_ref()
                .map(|quality| told(quality).into_element())
        })
    }))
}

/// All that is told of it, a section each; one with nothing to say is left
/// out. The names are in a column as wide as the longest of them, and what
/// they say in another, so that both have one width in every section; a
/// section's title is over both.
fn told(quality: &Quality) -> View {
    let sections: [(&'static str, &[Line]); 3] = [
        ("File", &quality.file),
        ("Sent to the system", &quality.sent),
        ("Changed by the player", &quality.changed),
    ];
    let sections = sections.into_iter().filter(|(_, lines)| !lines.is_empty());
    let (mut names, mut says) = (Vec::new(), Vec::new());
    let mut titles = Vec::new();
    for (title, lines) in sections {
        let row = names.len();
        titles.push(title_cell(row, title));
        names.push(under_title(row));
        says.push(under_title(row));
        for (at, (name, value)) in lines.iter().enumerate() {
            let row = row + 1 + at;
            names.push(
                cell(row)
                    .border_r_1()
                    .child(figure(*name).text_color(move || theme().muted_foreground)),
            );
            says.push(cell(row).child(
                figure(value.clone())
                    .tabular_nums()
                    .text_color(move || theme().popover_foreground),
            ));
        }
    }
    view()
        .flex_row()
        .child(view().flex_shrink_0().children(names))
        .child(view().flex_1().flex_shrink_0().children(says))
        .children(titles)
}

/// The cell of a row, with the line that parts it from the one over it;
/// over the first is the popup's own edge.
fn cell(row: usize) -> View {
    let cell = view()
        .h(px(ROW_HEIGHT))
        .flex_shrink_0()
        .justify_center()
        .px(px(CELL_PADDING))
        .border_color(move || theme().border);
    if row == 0 { cell } else { cell.border_t_1() }
}

/// What is under a title in either column.
fn under_title(row: usize) -> View {
    cell(row).bg(move || theme().card)
}

/// A section's title, over both columns.
fn title_cell(row: usize, title: &'static str) -> View {
    view()
        .absolute()
        .top(px(row as f32 * ROW_HEIGHT))
        .left_0()
        .right_0()
        .h(px(ROW_HEIGHT))
        .justify_center()
        .px(px(CELL_PADDING))
        .child(
            caption(title.to_uppercase(), TITLE_TEXT_SIZE)
                .letter_spacing(AbsoluteLength::from(px(TITLE_SPACING)))
                .text_color(move || theme().muted_foreground),
        )
}

fn figure(says: impl Into<SharedString>) -> Text {
    text(says.into())
        .text_size(px(ROW_TEXT_SIZE))
        .number_of_lines(1)
}
