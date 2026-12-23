//! Keybinds: the preset the keys come from, what is held for them and how
//! far a resizing key goes; then every action with its keystroke, which a
//! press changes to the next one pressed.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::CELL_PADDING;
use crate::app::input::heard;
use crate::app::keybinds::{Action, Base, Message as KeyMessage, Preset, Section, APPLE, OS, STEPS};
use crate::app::store::Store;
use crate::app::Message;
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{
    self, chrome_button, chrome_text_button, label_column_row, section_title, strip, Icon, Tone,
};

const ROW_HEIGHT: f32 = 28.0 + CHROME_BORDER_WIDTH;
const TEXT_SIZE: f32 = 11.0;
const KEYS_WIDTH: f32 = 180.0;
const RESET_WIDTH: f32 = 56.0;
const CLEAR_ICON_SIZE: f32 = 10.0;
/// The fill of the cell that waits for a keystroke: 10% of the accent.
const WAITING_TINT: f32 = 0.1;

pub(super) fn page(store: Store) -> View {
    let border = move || theme().border;
    let send = move |message| store.dispatch(Message::Keybinds(message));
    let keybinds = store.select(|model| model.keybinds.clone());
    let changed = computed(move || keybinds.with(|keybinds| keybinds.any_changed()));

    let preset = move |choice: Preset| {
        ui::choice(
            choice.label(),
            move || keybinds.with(|keybinds| keybinds.preset == choice),
            move || send(KeyMessage::PresetChosen(choice)),
        )
        .border_l_1()
        .border_color(border)
    };
    let base = move |choice: Base| {
        ui::choice(
            choice.label(),
            move || keybinds.with(|keybinds| keybinds.base == choice),
            move || send(KeyMessage::BaseChosen(choice)),
        )
        .border_l_1()
        .border_color(border)
    };
    let step = move |percent: u8| {
        let label = match percent {
            2 => "2%",
            5 => "5%",
            _ => "10%",
        };
        ui::choice(
            label,
            move || keybinds.with(|keybinds| keybinds.step == percent),
            move || send(KeyMessage::StepChosen(percent)),
        )
        .border_l_1()
        .border_color(border)
    };
    let reset = when(changed, move || {
        chrome_text_button("Reset all", move || send(KeyMessage::AllReset))
            .border_l_1()
            .border_color(border)
    });

    let page = view()
        .w_full()
        .child(section_title("Keys").child(reset))
        .child(label_column_row("Preset").children(Preset::ALL.map(preset)))
        .child(label_column_row("Modifier").children(Base::ALL.map(base)))
        .child(label_column_row("Resize by").children(STEPS.map(step)))
        .child(
            strip(
                "Press a keystroke to change it, then the new one. \
                 Escape keeps the old one, Backspace turns the action off.",
            )
            .border_b_1()
            .border_color(border),
        );
    Section::ALL.into_iter().fold(page, |page, section| {
        page.child(section_title(section.label()))
            .children(Action::of(section).map(|action| action_row(store, action)))
    })
}

/// An action: its name, its keystroke, the cell that turns it off while it
/// has one, and the one that takes the preset's again once it is another.
fn action_row(store: Store, action: Action) -> View {
    let border = move || theme().border;
    let send = move |message| store.dispatch(Message::Keybinds(message));
    let changed = store.select(move |model| model.keybinds.is_changed(action));
    let bound = store.select(move |model| model.keybinds.keystroke(action).is_some());

    view()
        .w_full()
        .h(px(ROW_HEIGHT))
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
                .child(
                    text(action.label())
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || theme().foreground),
                ),
        )
        .child(when(changed, move || {
            ui::button("Reset", move || send(KeyMessage::Reset(action)))
                .w(px(RESET_WIDTH))
                .justify_center()
                .border_l_1()
                .border_color(border)
        }))
        .child(when(bound, move || {
            chrome_button(
                Icon::Close,
                CLEAR_ICON_SIZE,
                "Turn off",
                Tone::Danger,
                move || send(KeyMessage::Bound(action, None)),
            )
            .w(px(ROW_HEIGHT))
            .border_l_1()
            .border_color(border)
        }))
        .child(keys_cell(store, action))
}

/// The keystroke of `action`. Pressed, it waits for another one, which it
/// shows while it is held and takes as it is let go: taken at once, the key
/// would go on into what it was just given to.
fn keys_cell(store: Store, action: Action) -> View {
    let send = move |message| store.dispatch(Message::Keybinds(message));
    let keystroke = store.select(move |model| model.keybinds.keystroke(action));
    let waiting = store.select(move |model| model.rebinding() == Some(action));
    let held = signal(None::<nsh_core::keymap::Keystroke>);
    let refused = signal(false);
    let cell = element_ref();

    let said = move || {
        let label = match (waiting.get(), held.get()) {
            (true, _) if refused.get() => return "The system keeps that one".into(),
            (true, None) => return "Press a key\u{2026}".into(),
            (true, held) => held,
            (false, _) => keystroke.get(),
        };
        label.map_or_else(
            || SharedString::from("None"),
            |keystroke| keystroke.label(OS, APPLE).into(),
        )
    };
    let wait = move || {
        held.set(None);
        refused.set(false);
        send(KeyMessage::RebindPressed(action));
        cell.focus();
    };
    let down = move |event: &KeyEvent| {
        if !waiting.get_untracked() || event.repeat {
            return;
        }
        let Some(keystroke) = heard(event) else {
            return;
        };
        if keystroke.modifiers == Default::default() {
            match event.key.as_ref() {
                "Escape" => return send(KeyMessage::RebindCancelled),
                "Backspace" => return send(KeyMessage::Bound(action, None)),
                _ => {}
            }
        }
        let kept = keystroke.reserved(OS).is_some();
        refused.set(kept);
        held.set((!kept).then_some(keystroke));
    };
    let up = move |event: &KeyEvent| {
        let Some(keystroke) = held.get_untracked().filter(|_| waiting.get_untracked()) else {
            return;
        };
        // A Mac tells of no key let go while Command is held, only of
        // Command itself.
        let let_go = heard(event).is_some_and(|up| up.key == keystroke.key)
            || event.modifiers == Default::default();
        if let_go {
            held.set(None);
            send(KeyMessage::Bound(action, Some(keystroke)));
        }
    };

    view()
        .element_ref(&cell)
        .group()
        .w(px(KEYS_WIDTH))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .border_l_1()
        .border_color(move || theme().border)
        .transition_colors()
        .style_when(waiting, |s| {
            s.bg(move || theme().primary.opacity(WAITING_TINT))
        })
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .role(AccessibilityRole::Button)
        .label(format!("Change the keystroke of {}", action.label()))
        .focusable(true)
        .capture_keys(move || {
            if waiting.get() {
                KeyCapture::All
            } else {
                KeyCapture::None
            }
        })
        .on_press(wait)
        .on_key_down(down)
        .on_key_up(up)
        .on_blur(move || {
            if waiting.get_untracked() {
                send(KeyMessage::RebindCancelled);
            }
        })
        .child(
            text(said)
                .text_size(px(TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || {
                    if waiting.get() {
                        theme().primary
                    } else if keystroke.with(|keystroke| keystroke.is_some()) {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
}
