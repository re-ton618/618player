//! The editor of a playlist that fills itself: a panel over the window
//! with a row a rule (what of a song it is about, what it asks of that and
//! for which value) between the playlist's name and its order and limit.
//! Its last row says what the playlist would hold now, or what is missing,
//! with Save at its end. Escape, a press outside it and the closing cell
//! close it with nothing changed.

use nsh_base::{SelectItem, button, input, theme};
use nsh_core::prelude::*;

use super::BAR_ICON_SIZE;
use crate::app::{Layout, Message};
use crate::app::bar;
use crate::app::smart::{Ask, Editor, Limits, Message as SmartMessage, Rule, by_label, field_label};
use crate::app::store::{Store, store};
use crate::library::rules::Field;
use crate::library::smart::By;
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{
    Icon, PanelFit, Tone, bar_menu, caption, choice, chrome_accent_button, chrome_button,
    chrome_glyph, dropdown, label_column_row, menu_row, select_once_open, selection, warning_strip,
    window_panel,
};

const LABEL: &str = "Smart playlist";
/// The panel: at most this wide and this tall.
const PANEL_MAX_WIDTH: f32 = 560.0;
const PANEL_MAX_HEIGHT: f32 = 720.0;
/// The title, 28 and its bottom line, as section titles are; the cell that
/// closes the editor is a square of it.
const TITLE_CELL: f32 = 28.0;
const TITLE_HEIGHT: f32 = TITLE_CELL + CHROME_BORDER_WIDTH;
const TITLE_TEXT_SIZE: f32 = 10.0;
const TITLE_LETTER_SPACING: f32 = 0.8;
/// A rule's row, as the form's rows are: 36 and its bottom line.
const ROW_HEIGHT: f32 = 36.0;
const CELL_PADDING: f32 = 10.0;
const TEXT_SIZE: f32 = 11.0;
/// The cells of a rule before its value: what it is about and what it
/// asks, narrower on a screen as narrow as a phone's.
const FIELD_WIDTH: f32 = 116.0;
const ASK_WIDTH: f32 = 132.0;
const NARROW_FIELD_WIDTH: f32 = 90.0;
const NARROW_ASK_WIDTH: f32 = 126.0;
/// The cell that offers the values there are.
const VALUES_WIDTH: f32 = 28.0;
const SMALL_ICON: f32 = 10.0;
/// A row of what it offers, and one as tall as a finger presses.
const MENU_ROW_HEIGHT: f32 = 30.0;
const TOUCHED_ROW_HEIGHT: f32 = 44.0;
/// The lists the cells open are no narrower than what they offer is long.
const LIST_WIDTH: f32 = 132.0;
const LIMIT_WIDTH: f32 = 96.0;
const BUTTONS_HEIGHT: f32 = 32.0;
/// Save, while there is nothing it could.
const UNSAVABLE_OPACITY: f32 = 0.5;
const NAME_LENGTH: u32 = 120;
const VALUE_LENGTH: u32 = 200;

/// The editor, while the model has one.
pub(in crate::app) fn smart_editor() -> impl IntoElement {
    let store = store();
    let open = store.select(|model| model.playlists.editor.is_some());
    when(open, move || editor(store))
}

/// Something of the editor, or `otherwise` once it is closed.
fn of<T: Clone + PartialEq + 'static>(
    store: Store,
    otherwise: T,
    read: impl Fn(&Editor) -> T + 'static,
) -> Memo<T> {
    store.select(move |model| {
        let editor = model.playlists.editor.as_ref();
        editor.map_or_else(|| otherwise.clone(), &read)
    })
}

/// Something of the rule of `key`, or `otherwise` once it is gone.
fn of_rule<T: Clone + PartialEq + 'static>(
    store: Store,
    key: u64,
    otherwise: T,
    read: impl Fn(&Rule) -> T + 'static,
) -> Memo<T> {
    of(store, otherwise.clone(), move |editor| {
        editor.rule(key).map_or_else(|| otherwise.clone(), &read)
    })
}

fn send(store: Store, message: SmartMessage) {
    store.dispatch(Message::Smart(message));
}

fn editor(store: Store) -> impl IntoElement {
    let border = move || theme().border;
    let close = move || send(store, SmartMessage::Closed);
    // What it is open on stays while it is open.
    let (title, new) = store.peek(|model| {
        let editor = model.playlists.editor.as_ref();
        editor.map_or(("", false), |editor| (editor.title(), editor.is_new()))
    });

    let panel = move |PanelFit { width, height, narrow }: PanelFit| {
        view()
            .w(move || px(width.get()))
            .max_h(move || px(height.get()))
            .bg(move || theme().popover)
            .border_1()
            .border_color(border)
            .child(
                view()
                    .h(px(TITLE_HEIGHT))
                    .flex_shrink_0()
                    .flex_row()
                    .bg(move || theme().card)
                    .border_b_1()
                    .border_color(border)
                    .child(
                        view()
                            .flex_1()
                            .h_full()
                            .justify_center()
                            .px(px(CELL_PADDING))
                            .role(AccessibilityRole::Header)
                            .child(
                                caption(title.to_uppercase(), TITLE_TEXT_SIZE)
                                    .letter_spacing(AbsoluteLength::from(px(TITLE_LETTER_SPACING)))
                                    .text_color(move || theme().muted_foreground),
                            ),
                    )
                    .child(
                        chrome_button(Icon::Close, BAR_ICON_SIZE, "Close", Tone::Danger, close)
                            .w(px(TITLE_CELL))
                            .h_full()
                            .flex_shrink_0()
                            .border_l_1()
                            .border_color(border),
                    ),
            )
            .child(
                scroll()
                    .w_full()
                    .flex_shrink(1.0)
                    .min_h(px(0.0))
                    // A press on a cell is one, though a phone's keyboard shows.
                    .keyboard_taps(KeyboardTaps::Handled)
                    .child(form(store, new, narrow)),
            )
            .child(last_row(store))
    };
    let most = (PANEL_MAX_WIDTH, PANEL_MAX_HEIGHT);
    window_panel((LABEL, "Cancel"), close, most, panel)
}

fn form(store: Store, new: bool, narrow: Memo<bool>) -> View {
    let border = move || theme().border;
    let name = of(store, String::new(), |editor| editor.name.clone());
    // One that has its name is opened for its rules.
    let field = if new { select_once_open(input(), name) } else { input().value(name) };
    let all = of(store, true, |editor| editor.all);
    let match_choice = move |label, on: bool| {
        choice(
            label,
            move || all.get() == on,
            move || send(store, SmartMessage::AllChosen(on)),
        )
        .border_l_1()
        .border_color(border)
    };
    let rules = of(store, Vec::new(), |editor| {
        editor.rules().iter().map(|rule| rule.key).collect::<Vec<_>>()
    });

    let left_out = of(store, None, |editor| {
        editor.left_out().map(|left_out| SharedString::from(left_out.to_owned()))
    });
    view()
        .w_full()
        .child(dynamic(move || {
            left_out.get().map(|left_out| {
                warning_strip(left_out).border_b_1().border_color(border).into_element()
            })
        }))
        .child(
            label_column_row("Name").child(
                text_cell(
                    field
                        .on_change(move |text: &str| {
                            send(store, SmartMessage::NameChanged(text.to_owned()));
                        })
                        .max_length(NAME_LENGTH)
                        .placeholder("Playlist name")
                        .label("Name"),
                    store,
                )
                .flex_1()
                .border_l_1()
                .border_color(border),
            ),
        )
        .child(
            label_column_row("Match")
                .child(match_choice("All rules", true))
                .child(match_choice("Any rule", false)),
        )
        .child(each(
            rules,
            |key: &u64| *key,
            move |key, _| rule_row(store, key.get_untracked(), narrow),
        ))
        .child(add_rule(store))
        .child(sort_row(store))
        .child(limit_row(store))
}

/// A cell that holds a text field, on `background` while it is typed in;
/// Enter saves. The caller gives it its width.
fn text_cell(field: nsh_base::Input, store: Store) -> View {
    view()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .px(px(CELL_PADDING))
        .focus_within(|s| s.bg(move || theme().background))
        .child(
            field
                .on_submit(move |_: &str| send(store, SmartMessage::SavePressed))
                .placeholder_color(|| color(tokens::text_faint()))
                .caret_color(|| color(theme().primary))
                .selection_color(|| selection(theme().popover))
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(TEXT_SIZE)),
        )
}

/// A rule: what it is about, what it asks, the value it asks for, and the
/// cell that takes it away.
fn rule_row(store: Store, key: u64, narrow: Memo<bool>) -> View {
    let border = move || theme().border;
    let first = Field::Genre;
    let field = of_rule(store, key, first, |rule| rule.field);
    let ask = of_rule(store, key, Ask::of(first)[0], |rule| rule.ask);
    let value = of_rule(store, key, String::new(), |rule| rule.value.clone());
    let wrong = of_rule(store, key, false, Rule::wrong);
    let takes_value = computed(move || ask.get().takes_value());
    let example = computed(move || ask.get().example(field.get()).to_owned());
    let offers = computed(move || takes_value.get() && bar::offers_values(field.get()));

    let field_cell = dropdown(
        "What the rule is about",
        LIST_WIDTH,
        move || field_label(field.get()).into(),
        || {
            let item = |field: Field| SelectItem::new(field.slug(), field_label(field));
            Field::ALL.map(item).to_vec()
        },
        move || field.get().slug().into(),
        move |slug| {
            if let Some(field) = Field::called(slug) {
                send(store, SmartMessage::FieldChosen(key, field));
            }
        },
    )
    .w(move || px(if narrow.get() { NARROW_FIELD_WIDTH } else { FIELD_WIDTH }))
    .h_full();
    // What it asks of that; and one that is not offered, but was kept.
    let asks = computed(move || {
        let (field, ask) = (field.get(), ask.get());
        let mut asks = Ask::of(field).to_vec();
        if !asks.contains(&ask) {
            asks.push(ask);
        }
        asks
    });
    let ask_cell = dropdown(
        "What it asks",
        LIST_WIDTH,
        move || ask.get().label().into(),
        move || {
            let item = |ask: &Ask| SelectItem::new(ask.label(), ask.label());
            asks.with(|asks| asks.iter().map(item).collect())
        },
        move || ask.get().label().into(),
        move |label| {
            let asks = asks.get_untracked();
            if let Some(ask) = asks.into_iter().find(|ask| ask.label() == label) {
                send(store, SmartMessage::AskChosen(key, ask));
            }
        },
    )
    .w(move || px(if narrow.get() { NARROW_ASK_WIDTH } else { ASK_WIDTH }))
    .h_full()
    .border_l_1()
    .border_color(border);

    let value_cell = move || {
        text_cell(
            input()
                .value(value)
                .on_change(move |text: &str| {
                    send(store, SmartMessage::ValueChanged(key, text.to_owned()));
                })
                .max_length(VALUE_LENGTH)
                .placeholder(example)
                .label("Value")
                .text_color(move || {
                    if wrong.get() { theme().destructive } else { theme().foreground }
                }),
            store,
        )
        .flex_1()
    };
    let values_cell = move || {
        bar_menu(
            chrome_glyph(Icon::SortDescending, SMALL_ICON, "Values", Tone::Quiet)
                .w(px(VALUES_WIDTH))
                .h_full(),
        )
        .child(dynamic(move || {
            let values = untracked(|| {
                let field = field.get();
                store.peek(|model| bar::values(field, &model.tracks))
            });
            let row = |name: String| {
                let picked = name.clone();
                menu_row(name, move || {
                    send(store, SmartMessage::ValueChanged(key, picked.clone()));
                })
                .h(px(if Layout::current() == Layout::Mobile {
                    TOUCHED_ROW_HEIGHT
                } else {
                    MENU_ROW_HEIGHT
                }))
                .into_element()
            };
            values.into_iter().map(row).collect::<Vec<_>>()
        }))
    };

    view()
        .w_full()
        .h(px(ROW_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .child(field_cell)
        .child(ask_cell)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_row()
                .border_l_1()
                .border_color(border)
                .child(when(takes_value, value_cell))
                .child(when(offers, values_cell)),
        )
        .child(
            chrome_button(Icon::Close, SMALL_ICON, "Remove rule", Tone::Danger, move || {
                send(store, SmartMessage::RuleRemoved(key));
            })
            .w(px(ROW_HEIGHT))
            .h_full()
            .flex_shrink_0()
            .border_l_1()
            .border_color(border),
        )
}

/// The row that adds a rule.
fn add_rule(store: Store) -> impl IntoElement {
    button()
        .group()
        .w_full()
        .h(px(ROW_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(CELL_PADDING))
        .px(px(CELL_PADDING))
        .border_b_1()
        .border_color(move || theme().border)
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .accessibility_label("Add rule")
        .on_press(move || send(store, SmartMessage::RuleAdded))
        .child(Icon::Add.view(SMALL_ICON).text_color(move || theme().muted_foreground))
        .child(
            text("Add rule")
                .text_size(px(TEXT_SIZE))
                .text_color(move || theme().muted_foreground)
                .group_hover(|s| s.text_color(move || theme().foreground)),
        )
}

/// What the songs are sorted by, and which way: random runs none.
fn sort_row(store: Store) -> View {
    let border = move || theme().border;
    let by = of(store, By::Artist, |editor| editor.by);
    let descending = of(store, false, |editor| editor.descending);
    let runs = computed(move || !matches!(by.get(), By::Random(_)));
    label_column_row("Sort")
        .child(
            dropdown(
                "Sort by",
                LIST_WIDTH,
                move || by_label(by.get()).0.into(),
                || By::ALL.map(|by| SelectItem::new(by.slug(), by_label(by).0)).to_vec(),
                move || by.get().slug().into(),
                move |slug| {
                    if let Some(by) = By::called(slug) {
                        send(store, SmartMessage::SortChosen(by));
                    }
                },
            )
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .border_l_1()
            .border_color(border),
        )
        .child(when(runs, move || {
            let way = move |descending: bool| by_label(by.get()).1[usize::from(descending)];
            dropdown(
                "Direction",
                LIST_WIDTH,
                move || way(descending.get()).into(),
                move || {
                    let item = |value: &'static str, title| SelectItem::new(value, title);
                    vec![item("up", way(false)), item("down", way(true))]
                },
                move || if descending.get() { "down" } else { "up" }.into(),
                move |value| send(store, SmartMessage::DescendingChosen(value == "down")),
            )
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .border_l_1()
            .border_color(border)
        }))
}

/// What ends the playlist, and after how many of them.
fn limit_row(store: Store) -> View {
    let border = move || theme().border;
    let limits = of(store, Limits::None, |editor| editor.limits);
    let most = of(store, String::new(), |editor| editor.limit.clone());
    let limited = computed(move || limits.get() != Limits::None);
    let choices = Limits::ALL.map(|limit| {
        choice(
            limit.label(),
            move || limits.get() == limit,
            move || send(store, SmartMessage::LimitChosen(limit)),
        )
        .border_l_1()
        .border_color(border)
    });
    label_column_row("Limit").children(choices).child(when(limited, move || {
        text_cell(
            input()
                .value(most)
                .on_change(move |text: &str| {
                    send(store, SmartMessage::LimitChanged(text.to_owned()));
                })
                .keyboard_type(KeyboardType::Number)
                .max_length(5)
                .label("Limit")
                .text_color(move || theme().foreground),
            store,
        )
        .flex_shrink_0()
        .w(px(LIMIT_WIDTH))
        .border_l_1()
        .border_color(border)
    }))
}

/// What the playlist would hold, or what is missing, and Save.
fn last_row(store: Store) -> View {
    let border = move || theme().border;
    let said = of(store, (String::new(), false), Editor::said);
    let warning = computed(move || said.with(|said| said.1));
    let says = computed(move || SharedString::from(said.with(|said| said.0.clone())));
    let unsavable = of(store, true, |editor| !editor.savable());
    view()
        .w_full()
        .h(px(BUTTONS_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .justify_center()
                .px(px(CELL_PADDING))
                .role(AccessibilityRole::Text)
                .child(
                    text(says)
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || {
                            if warning.get() {
                                color(tokens::warning())
                            } else {
                                color(theme().muted_foreground)
                            }
                        }),
                ),
        )
        .child(
            chrome_accent_button("Save", move || send(store, SmartMessage::SavePressed))
                .h_full()
                .flex_shrink_0()
                .disabled(unsavable)
                .style_when(unsavable, |s| s.opacity(UNSAVABLE_OPACITY))
                .border_l_1()
                .border_color(border),
        )
}
