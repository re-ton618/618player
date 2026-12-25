//! Library's Mornye section: how to pair and the fields that do, or the
//! Mornye paired with beside the cell that opens its tab; under them, what
//! is being asked and what went wrong.

use nsh_base::{input, theme};
use nsh_core::prelude::*;

use super::CELL_PADDING;
use crate::app::Message;
use crate::app::store::Store;
use crate::app::tabs::{Kind, Message as TabMessage};
use crate::platform::mornye::Paired;
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{self, chrome_text_button, hint, label_column_row, section_title};

const FIELD_TEXT_SIZE: f32 = 11.0;
const ADDRESS_LENGTH: u32 = 255;
/// The digits of the code Mornye shows while it pairs.
const CODE_LENGTH: usize = 6;
/// What the field takes: Mornye shows the code in two threes, and its
/// security code (which the user is told is not it) is eight and a space.
const CODE_FIELD_LENGTH: u32 = 9;

/// Mornye: its title, then the fields for whichever of the two it is in,
/// paired or not; then what it is asked or said, while there is something.
pub(super) fn section(store: Store) -> View {
    let paired = store.select(|model| model.mornye.paired().cloned());

    view()
        .w_full()
        .child(dynamic(move || match paired.get() {
            Some(paired) => paired_with(store, paired).into_element(),
            None => pairing(store).into_element(),
        }))
        .child(status(store))
}

/// Not paired: how to, the address Mornye shows and the code it shows, and
/// the cell that pairs. Return in either field pairs too.
fn pairing(store: Store) -> View {
    let border = move || theme().border;
    let busy = store.select(|model| model.mornye.busy());
    let address = signal(String::new());
    let code = signal(String::new());
    let unready = computed(move || {
        busy.get()
            || address.with(|address| address.trim().is_empty())
            || code.with(|code| {
                // Six digits, or the eight of the security code, which
                // Mornye's own answer is not needed to turn away.
                let typed = code.chars().filter(|c| !c.is_whitespace()).count();
                typed != CODE_LENGTH && typed != CODE_LENGTH + 2
            })
    });
    let pair = move || {
        if !unready.get_untracked() {
            store.dispatch(Message::MornyePairPressed {
                address: address.get_untracked(),
                pin: code.get_untracked(),
            });
        }
    };

    view()
        .w_full()
        .child(section_title("Mornye"))
        .child(
            ui::strip(
                "Keep Mornye open in the tray or CLI. Use \u{201c}Mornye on your phone\u{201d} \
                 to add 618 Player as a client by pairing 618 Player as a phone. Input the \
                 phone pairing code in 618 Player, and it'll use the default settings to \
                 fetch tracks. Pairing takes Mornye 5.6.0 or newer.",
            )
            .border_b_1()
            .border_color(border),
        )
        .child(
            label_column_row("Address").child(
                field(address, "192.168.1.20:47710", ADDRESS_LENGTH, pair)
                    .border_l_1()
                    .border_color(border),
            ),
        )
        .child(
            label_column_row("Code")
                .child(
                    field(code, "The six digits", CODE_FIELD_LENGTH, pair)
                        .border_l_1()
                        .border_color(border),
                )
                .child(
                    ui::button("Pair", pair)
                        .disabled(unready)
                        .border_l_1()
                        .border_color(border),
                ),
        )
}

/// Paired: with whom (where it answers and its security code told on
/// hover) beside the cell that opens the Mornye tab, under the title whose
/// cell forgets it; then whose settings a fetch goes by.
fn paired_with(store: Store, paired: Paired) -> View {
    let border = move || theme().border;
    let Paired {
        name,
        address,
        code,
    } = paired;
    let with = view()
        .w_full()
        .h(px(ui::ROW_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(CELL_PADDING))
                .justify_center()
                .tooltip(hint(format!("{address} \u{b7} security code {code}")))
                .child(
                    text(format!("Paired with {name}"))
                        .text_size(px(FIELD_TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || theme().foreground),
                ),
        )
        .child(
            ui::button("Open the Mornye tab", move || {
                store.dispatch(Message::Tabs(TabMessage::Open(Kind::Mornye)));
            })
            .border_l_1()
            .border_color(border),
        );

    view()
        .w_full()
        .child(
            section_title("Mornye").child(
                chrome_text_button("Forget", move || {
                    store.dispatch(Message::MornyeForgetPressed)
                })
                .border_l_1()
                .border_color(border),
            ),
        )
        .child(with)
        .child(
            ui::strip(
                "Mornye fetching will use the default configured settings for sources and \
                 loaded extensions. Adjust them in the Mornye app, and they'll apply here \
                 when using the Mornye tab.",
            )
            .border_b_1()
            .border_color(border),
        )
}

/// What Mornye is being asked, or what came of the last thing it was: a
/// plain strip, or a warning one for what went wrong. Nothing otherwise.
fn status(store: Store) -> View {
    let border = move || theme().border;
    let line = store.select(|model| model.mornye.line());
    let plain = computed(move || line.with(|line| matches!(line, Some((_, false)))));
    let wrong = computed(move || line.with(|line| matches!(line, Some((_, true)))));
    let said = move || SharedString::from(line.get().map(|(said, _)| said).unwrap_or_default());

    view()
        .w_full()
        .child(when(plain, move || {
            ui::strip(said).border_b_1().border_color(border)
        }))
        .child(when(wrong, move || {
            ui::warning_strip(said).border_b_1().border_color(border)
        }))
}

/// A field cell of a row: it fills what the row has left, on `card` while
/// it is typed in.
fn field(
    value: Signal<String>,
    placeholder: &'static str,
    most: u32,
    on_submit: impl Fn() + 'static,
) -> View {
    let typed = input()
        .value(value)
        .on_change(move |text: &str| value.set(text.to_owned()))
        .on_submit(move |_: &str| on_submit())
        .max_length(most)
        .placeholder(placeholder)
        .placeholder_color(|| color(tokens::text_faint()))
        .caret_color(|| color(theme().primary))
        .selection_color(|| ui::selection(theme().background))
        .flex_1()
        .min_w(px(0.0))
        .text_size(px(FIELD_TEXT_SIZE))
        .text_color(move || theme().foreground);

    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .px(px(CELL_PADDING))
        .focus_within(|s| s.bg(move || theme().card))
        .child(typed)
}
