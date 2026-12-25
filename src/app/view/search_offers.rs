//! What the search at the top of the window offers as one types
//! ([`crate::app::bar`]), hanging from its cell: shared by the desktop's
//! and the phone's, whose rows are taller. The keyboard stays in the
//! field: the arrows go through the offers, Enter and Tab take one, and
//! Escape or a press outside closes them.

use std::sync::Arc;

use nsh_base::{button, theme};
use nsh_core::keymap::When;
use nsh_core::prelude::*;

use crate::app::bar::{Message as BarMessage, Note, Offer};
use crate::app::keybinds::{APPLE, OS};
use crate::app::store::{store, Store};
use crate::app::tabs::Kind;
use crate::app::Message;
use crate::ui::strip;

const PADDING: f32 = 10.0;
const GAP: f32 = 12.0;
/// The offers in sight, the last of them in part to show there are more.
const ROWS_IN_SIGHT: f32 = 10.5;

/// How the offers are laid out.
#[derive(Clone, Copy)]
pub(in crate::app) struct Look {
    pub(in crate::app) row_height: f32,
    pub(in crate::app) text_size: f32,
}

/// The offers under `cell`, as wide as it is, while there are any or a
/// command is typed. `focused` tells whether the search has the keyboard;
/// `taken` is told the tab an offer opened, if it did.
pub(in crate::app) fn search_offers(
    cell: ElementRef,
    width: impl Fn() -> f32 + Copy + 'static,
    focused: Signal<bool>,
    look: Look,
    taken: impl Fn(Option<Kind>) + Copy + 'static,
) -> impl IntoElement {
    let store = store();
    let open = store.select(|model| model.bar.shows());
    let take = move |at: usize| {
        let opens = store.peek(|model| model.bar.offers().get(at).map(Offer::opens));
        if let Some(opens) = opens {
            store.take_offer(at);
            taken(opens);
        }
    };
    let dismiss = move || store.dispatch(Message::Bar(BarMessage::Dismissed));
    bind_keys(store, move || open.get() && focused.get(), take, dismiss);
    // The keyboard went elsewhere: the offers with it, unless it is a press
    // on one of them that takes it. The pointer is over none once they are
    // gone: nothing says that it left them.
    let over = signal(false);
    effect(move || {
        if !open.get() {
            over.set(false);
        } else if !focused.get() && !over.get_untracked() {
            untracked(dismiss);
        }
    });
    // A phone's may close while the field keeps the focus.
    let typing = computed(|| keyboard_height().0 > 0.0);
    let typed = std::cell::Cell::new(false);
    effect(move || {
        let typing = typing.get();
        if typed.replace(typing) && !typing && open.get_untracked() {
            untracked(dismiss);
        }
    });

    when(open, move || {
        let offers = store.select(|model| Arc::clone(model.bar.offers()));
        let height = computed(move || {
            let rows = offers.with(|offers| offers.len()) as f32;
            rows.min(ROWS_IN_SIGHT) * look.row_height
        });
        let rows = element_ref();
        // The one the arrows went to is in sight.
        let at = store.select(|model| model.bar.at());
        effect(move || {
            if let Some(at) = at.get() {
                rows.scroll_to_index(at as u32, Percentage(0.5), px(0.0), false);
            }
        });
        let says = store.select(|model| model.bar.says());
        overlay()
            .anchor(&cell)
            .placement(Placement::Bottom)
            .align(Align::Start)
            .on_press_outside(move |_: &Point<Points>| dismiss())
            .on_cancel(dismiss)
            .child(
                view()
                    .w(move || px(width()))
                    .bg(move || theme().popover)
                    .border_1()
                    .border_color(move || theme().border)
                    .role(AccessibilityRole::List)
                    .label("Suggestions")
                    .on_mouse_enter(move |_: &MouseEvent| over.set(true))
                    .on_mouse_leave(move |_: &MouseEvent| over.set(false))
                    .child(dynamic(move || {
                        if let Some(says) = says.get() {
                            return strip(says).into_element();
                        }
                        view()
                            .w_full()
                            .h(move || px(height.get()))
                            .child(
                                list(
                                    move || offers.with(|offers| offers.len()),
                                    move |at: Position| {
                                        dynamic(move || {
                                            let index = at.index();
                                            let offer =
                                                offers.with(|offers| offers.get(index).cloned());
                                            offer.map(|offer| {
                                                row(store, index, offer, look, take).into_element()
                                            })
                                        })
                                    },
                                )
                                .estimated_item_size(px(look.row_height))
                                // A tap takes an offer at once, and the
                                // phone's keyboard stays for what is next.
                                .keyboard_taps(KeyboardTaps::Handled)
                                .flex_1()
                                .element_ref(&rows),
                            )
                            .into_element()
                    })),
            )
    })
}

/// The keys the offers take from the field while they show.
fn bind_keys(
    store: Store,
    active: impl Fn() -> bool + 'static,
    take: impl Fn(usize) + Copy + 'static,
    dismiss: impl Fn() + Copy + 'static,
) {
    let any = store.select(|model| !model.bar.offers().is_empty());
    let chosen = store.select(|model| model.bar.at().is_some());
    let commands = store.select(|model| model.bar.commands());
    effect(move || {
        if !active() {
            return;
        }
        let bind = |keys: &str, repeat, press: Box<dyn Fn()>| {
            let options = KeyOptions {
                when: When::Always,
                repeat,
                for_focus: true,
                ..KeyOptions::default()
            };
            on_key_with(keys, options, move |_| press());
        };
        let step = move |forward| store.dispatch(Message::Bar(BarMessage::Stepped { forward }));
        let take_at = move || {
            let at = store.peek(|model| model.bar.at());
            take(at.unwrap_or(0));
        };
        bind("escape", false, Box::new(dismiss));
        if any.get() {
            bind("down", true, Box::new(move || step(true)));
            bind("up", true, Box::new(move || step(false)));
            bind("tab", false, Box::new(take_at));
        }
        // With none gone to, Enter goes to what the search found; and a
        // command there is none of is not searched for.
        if chosen.get() {
            bind("enter", false, Box::new(take_at));
        } else if commands.get() {
            bind("enter", false, Box::new(|| {}));
        }
    });
}

/// An offer: what it is, and at its end what is said of it. The one Enter
/// takes is on the border color.
fn row(
    store: Store,
    at: usize,
    offer: Offer,
    look: Look,
    take: impl Fn(usize) + Copy + 'static,
) -> impl IntoElement {
    let chosen = store.select(move |model| model.bar.at() == Some(at));
    let note: SharedString = match &offer.note {
        Note::Says(says) => says.clone(),
        Note::Keys(keys) => keys.map(|keys| keys.label(OS, APPLE).into()).unwrap_or_default(),
    };
    button()
        .focusable(false)
        .w_full()
        .h(px(look.row_height))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .px(px(PADDING))
        .style_when(chosen, |s| s.bg(move || theme().border))
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .selected(chosen)
        .accessibility_label(format!("{}, {note}", offer.label))
        .on_press(move || take(at))
        .child(
            text(offer.label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(look.text_size))
                .number_of_lines(1)
                .text_color(move || theme().popover_foreground),
        )
        .child(
            text(note)
                .text_size(px(look.text_size - 1.0))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        )
}
