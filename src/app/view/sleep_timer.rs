//! The Sleep Timer tab: one piece, as the Mornye tab's. While a timer is
//! armed, what it will do and when, counting down, beside the cell that
//! calls it off; under that, the rows that set one, which takes the place
//! of the one armed: a few lengths to press, a field for any number of
//! minutes, a field for a time on the clock, and what the timer does when
//! it is due. The timer is the app's ([`crate::app::sleep_timer`]): this
//! tab sets it and watches.

use nsh_base::{ButtonElement, input, theme};
use nsh_core::prelude::*;

use super::BAR_ICON_SIZE;
use crate::app::Message;
use crate::app::dates::Hours;
use crate::app::sleep_timer::{self, Action, MOST_MINUTES, Message as TimerMessage, When};
use crate::app::store::{Store, store};
use crate::app::tabs::{Kind, Message as TabMessage};
use crate::theme as tokens;
use crate::ui::{self, Icon, Tone, chrome_button, hint};

/// The piece: at most this wide, with this much around it.
const PIECE_MAX_WIDTH: f32 = 520.0;
const PIECE_MARGIN: f32 = 16.0;
/// The lengths a press sets, in minutes.
const LENGTHS: [(u32, &str); 5] = [
    (15, "15 min"),
    (30, "30 min"),
    (45, "45 min"),
    (60, "1 hour"),
    (90, "1.5 hours"),
];
/// The cell that takes what a field holds.
const SET_WIDTH: f32 = 60.0;
const FIELD_PADDING: f32 = 10.0;
const TEXT_SIZE: f32 = 11.0;
/// The most a field takes: "11:30 pm" and some slack.
const ENTRY_LENGTH: u32 = 10;

/// The Sleep Timer tab: the piece, across the top of the tab's middle.
pub(super) fn sleep_timer() -> impl IntoElement {
    let store = store();
    let border = move || theme().border;
    let set = move |when| store.dispatch(Message::SleepTimer(TimerMessage::Set(when)));

    let lengths = LENGTHS
        .into_iter()
        .fold(ui::label_column_row("In"), |row, (minutes, label)| {
            row.child(
                ui::button(label, move || set(When::In(minutes)))
                    .flex_1()
                    .min_w(px(0.0))
                    .justify_center()
                    .border_l_1()
                    .border_color(border),
            )
        });

    let minutes = entry(
        "Minutes",
        || format!("1 to {MOST_MINUTES}"),
        move |typed| sleep_timer::parse_minutes(typed).map(When::In),
        set,
    );
    let hours = store.select(|model| model.dates.hours);
    let time = entry(
        "At",
        move || match hours.get() {
            Hours::Twelve => "11:30 pm".to_owned(),
            Hours::TwentyFour => "23:30".to_owned(),
        },
        |typed| sleep_timer::parse_time(typed).map(|(hour, minute)| When::At { hour, minute }),
        set,
    );

    let action = store.select(|model| model.sleep_timer.action());
    let does = move |label, does: Action| {
        ui::choice(
            label,
            move || action.get() == does,
            move || store.dispatch(Message::SleepTimer(TimerMessage::ActionChosen(does))),
        )
        .border_l_1()
        .border_color(border)
    };
    // A phone's app has no window of its own to close.
    let then = (!cfg!(target_os = "android")).then(|| {
        ui::label_column_row("Then")
            .child(does("Pause", Action::Pause))
            .child(does("Pause and close 618 Player", Action::Close))
    });

    let piece = view()
        .w_full()
        .max_w(px(PIECE_MAX_WIDTH))
        .bg(move || theme().card)
        .border_1()
        .border_color(border)
        .child(armed(store))
        .child(lengths)
        .child(minutes)
        .child(time)
        .child(then)
        .child(
            // The rows own the lines under them: the piece's is under this.
            ui::strip(
                "The timer goes on with this tab closed, fades what plays out over its last \
                 seconds, and is not kept when the app closes.",
            ),
        );

    scroll().flex_1().min_h(px(0.0)).child(
        view()
            .w_full()
            .items_center()
            .p(px(PIECE_MARGIN))
            .child(piece),
    )
}

/// What the armed timer will do and when, beside the cell that calls it
/// off; that none is set, otherwise.
fn armed(store: Store) -> View {
    let border = move || theme().border;
    let status = store.select(sleep_timer::status);
    let is_armed = computed(move || status.with(Option::is_some));
    let said = move || SharedString::from(status.get().unwrap_or_default());

    view().w_full().flex_shrink_0().child(
        when(is_armed, move || {
            view()
                .w_full()
                .min_h(px(ui::ROW_HEIGHT))
                .flex_row()
                .border_b_1()
                .border_color(border)
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .px(px(FIELD_PADDING))
                        .justify_center()
                        .role(AccessibilityRole::Text)
                        .child(
                            text(said)
                                .text_size(px(TEXT_SIZE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().primary),
                        ),
                )
                .child(
                    ui::button("Cancel", move || {
                        store.dispatch(Message::SleepTimer(TimerMessage::CancelPressed))
                    })
                    .justify_center()
                    .border_l_1()
                    .border_color(border),
                )
        })
        .otherwise(move || {
            ui::strip("No sleep timer is set.")
                .border_b_1()
                .border_color(border)
        }),
    )
}

/// A row of the form with a field: what is typed sets a timer once `read`
/// makes one of it, by Enter or by the cell at the row's end.
fn entry(
    name: &'static str,
    placeholder: impl Fn() -> String + 'static,
    read: impl Fn(&str) -> Option<When> + Copy + 'static,
    set: impl Fn(When) + Copy + 'static,
) -> View {
    let typed = signal(String::new());
    let unready = computed(move || typed.with(|typed| read(typed).is_none()));
    let enter = move || {
        if let Some(when) = typed.with_untracked(|typed| read(typed)) {
            typed.set(String::new());
            set(when);
        }
    };
    let field = input()
        .value(typed)
        .on_change(move |text: &str| typed.set(text.to_owned()))
        .on_submit(move |_: &str| enter())
        .max_length(ENTRY_LENGTH)
        .placeholder(placeholder)
        .placeholder_color(|| color(tokens::text_faint()))
        .caret_color(|| color(theme().primary))
        .selection_color(|| color(theme().card).blend(color(theme().primary.opacity(0.35))))
        .flex_1()
        .min_w(px(0.0))
        .text_size(px(TEXT_SIZE))
        .text_color(move || theme().foreground);

    ui::label_column_row(name)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_row()
                .items_center()
                .px(px(FIELD_PADDING))
                .border_l_1()
                .border_color(move || theme().border)
                .focus_within(|s| s.bg(move || theme().background))
                .child(field),
        )
        .child(
            ui::accent_button("Set", enter)
                .w(px(SET_WIDTH))
                .justify_center()
                .border_l_1()
                .border_color(move || theme().border)
                .disabled(unready),
        )
}

/// The sign that a timer is armed, for a bar: a crescent in the accent,
/// with what the timer will do in its tooltip, that opens the Sleep Timer
/// tab (`opened` is told). The caller shows it while one is armed
/// ([`sleep_timer_armed`]), and gives it its width and its edge.
pub(in crate::app) fn sleep_timer_cell(opened: impl Fn() + 'static) -> ButtonElement {
    let store = store();
    let status = store.select(sleep_timer::status);
    chrome_button(
        Icon::Moon,
        BAR_ICON_SIZE,
        "Sleep timer",
        Tone::Accent,
        move || {
            store.dispatch(Message::Tabs(TabMessage::Open(Kind::SleepTimer)));
            opened();
        },
    )
    .tooltip(hint(move || {
        SharedString::from(status.get().unwrap_or_default())
    }))
}

/// Whether a sleep timer is armed: while it is, the bars show
/// [`sleep_timer_cell`].
pub(in crate::app) fn sleep_timer_armed(store: Store) -> Memo<bool> {
    store.select(|model| model.sleep_timer.is_armed())
}
