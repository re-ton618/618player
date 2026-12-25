//! The playback bar's quality box: how fine what plays is, in two short
//! lines, and over it the file's figures, what is sent to the system and
//! what the app changes on the way: while the pointer is on the box, or
//! until it is dismissed once it was pressed.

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
const POPUP_WIDTH: f32 = 280.0;
const POPUP_PADDING: f32 = 10.0;
const SECTION_GAP: f32 = 10.0;
const ROW_GAP: f32 = 4.0;
const NAME_WIDTH: f32 = 84.0;
const TITLE_TEXT_SIZE: f32 = 9.0;
const TITLE_SPACING: f32 = 0.8;
const ROW_TEXT_SIZE: f32 = 11.0;

/// The box, with its left edge; nothing while there is nothing to say.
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
        .border_l_1()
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
        .child(caption(line(0), LINE_TEXT_SIZE).text_color(move || theme().muted_foreground))
        .child(
            caption(line(1), LINE_TEXT_SIZE)
                .tabular_nums()
                .text_color(move || theme().foreground),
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
            s.w(px(POPUP_WIDTH))
                .p(px(POPUP_PADDING))
                .bg(move || theme().popover)
                .border_1()
                .border_color(move || theme().border)
        })
        // Followed only while it is seen.
        .child(dynamic(move || open.get().then(|| panel(store).into_element())))
}

/// What is told of what plays, as it changes.
fn panel(store: Store) -> View {
    let quality = store.select(quality::told);
    view().w_full().child(dynamic(move || {
        quality.with(|quality| {
            quality
                .as_ref()
                .map(|quality| told(quality).into_element())
        })
    }))
}

/// All that is told of it, a section each; one with nothing to say is left
/// out.
fn told(quality: &Quality) -> View {
    let sections = [
        ("File", &quality.file),
        ("Sent to the system", &quality.sent),
        ("Changed by the player", &quality.changed),
    ];
    view().w_full().gap(px(SECTION_GAP)).children(
        sections
            .into_iter()
            .filter(|(_, lines)| !lines.is_empty())
            .map(|(title, lines)| section(title, lines)),
    )
}

fn section(title: &'static str, lines: &[Line]) -> View {
    view()
        .w_full()
        .gap(px(ROW_GAP))
        .child(
            caption(title.to_uppercase(), TITLE_TEXT_SIZE)
                .letter_spacing(AbsoluteLength::from(px(TITLE_SPACING)))
                .text_color(move || theme().muted_foreground),
        )
        .children(lines.iter().map(|(name, says)| {
            view()
                .w_full()
                .flex_row()
                .child(
                    text(*name)
                        .w(px(NAME_WIDTH))
                        .flex_shrink_0()
                        .text_size(px(ROW_TEXT_SIZE))
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(says.clone())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(ROW_TEXT_SIZE))
                        .text_color(move || theme().popover_foreground),
                )
        }))
}
