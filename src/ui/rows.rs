//! The rows of a form and the cells in them: a name in a fixed column,
//! then cells that fill the rest, each with its left edge.

use nsh_base::{theme, ButtonElement, Input};
use nsh_core::prelude::*;

use super::{help_cell, Edge};
use crate::app::Layout;
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};

/// A form row, and a single-line field in one.
pub(crate) const ROW_HEIGHT: f32 = 36.0;
/// The name column of a [`label_column_row`].
pub(crate) const LABEL_COLUMN_WIDTH: f32 = 78.0;
/// A cell's inset, and its text.
const CELL_PADDING: f32 = 10.0;
/// What a name of several lines keeps off its row's edges.
const NAME_PADDING_Y: f32 = 4.0;
const CELL_TEXT_SIZE: f32 = 11.0;
/// A section title: 28 and its bottom line, as column titles are.
const SECTION_TITLE_HEIGHT: f32 = 29.0;
const SECTION_TITLE_TEXT_SIZE: f32 = 10.0;
const SECTION_TITLE_LETTER_SPACING: f32 = 0.8;
/// The fill of the chosen cell of a [`choice`]: 10% of the accent.
const CHOSEN_TINT: f32 = 0.1;

/// A text cell of a row on `background`: as tall as its row, `card` on
/// hover, `border` while pressed. The caller sets its width and its edge.
macro_rules! cell_states {
    ($element:expr) => {{
        $element
            .group()
            .h_full()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .px(px(CELL_PADDING))
            .transition_colors()
            .hover(|s| s.bg(move || theme().card))
            .active(|s| s.bg(move || theme().border))
            .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
    }};
}

/// A flat, borderless text cell of a row, in the text color. (A quiet
/// and a destructive tone join it when a row first needs them.)
pub(crate) fn button(label: &'static str, on_press: impl Fn() + 'static) -> ButtonElement {
    cell_states!(nsh_base::button())
        .accessibility_label(label)
        .on_press(on_press)
        .child(
            text(label)
                .text_size(px(CELL_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
}

/// A [`button`] in the accent, semibold: the action a row is for.
pub(crate) fn accent_button(label: &'static str, on_press: impl Fn() + 'static) -> ButtonElement {
    cell_states!(nsh_base::button())
        .accessibility_label(label)
        .on_press(on_press)
        .child(
            text(label)
                .text_size(px(CELL_TEXT_SIZE))
                .number_of_lines(1)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().primary),
        )
}

/// One of a row of equal cells that choose one of two or three: the
/// chosen one in the accent on a tint of it, the rest muted. The caller
/// gives each its left edge.
pub(crate) fn choice(
    label: &'static str,
    chosen: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    cell_states!(nsh_base::button())
        .flex_1()
        .min_w(px(0.0))
        .justify_center()
        .style_when(chosen, |s| {
            s.bg(move || theme().primary.opacity(CHOSEN_TINT))
        })
        .selected(chosen)
        .accessibility_label(label)
        .on_press(on_press)
        .child(
            text(label)
                .text_size(px(CELL_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || {
                    if chosen() {
                        theme().primary
                    } else {
                        theme().muted_foreground
                    }
                })
                .group_hover(move |s| {
                    s.text_color(move || {
                        if chosen() {
                            theme().primary
                        } else {
                            theme().foreground
                        }
                    })
                }),
        )
}

/// The one column the names of a page's rows share, so that what they
/// choose begins at one line all the way down ([`named_page`]).
#[derive(Clone, Copy)]
struct Names {
    /// What the longest of them takes, its "?" with it.
    widest: Signal<f32>,
    page: Signal<f32>,
}

impl Names {
    /// The column's width, and whether that is all it gets: a name longer
    /// than its share of a narrow page is cut, or takes a second line on a
    /// phone.
    fn column(self) -> (f32, bool) {
        let share = match Layout::current() {
            Layout::Desktop => 0.5,
            Layout::Mobile => 0.45,
        };
        let (widest, most) = (self.widest.get(), (self.page.get() * share).round());
        (widest.min(most), most < widest)
    }
}

/// A page of rows whose names are all in one column, as wide as the
/// longest of them needs. The owner it is called in holds nothing else.
pub(crate) fn named_page(page: impl FnOnce() -> View) -> View {
    let names = Names {
        widest: signal(LABEL_COLUMN_WIDTH),
        page: signal(f32::INFINITY),
    };
    provide_context(names);
    page().on_layout(move |frame: &Bounds<Points>| names.page.set(frame.size.width.0))
}

/// A row's name, muted, and the "?" that says `help` behind it, in a
/// column at least [`LABEL_COLUMN_WIDTH`] wide: a [`named_page`]'s, else as
/// wide as this name needs.
fn name_cell(name: &'static str, help: Option<&'static str>) -> View {
    let said = text(name)
        .text_size(px(CELL_TEXT_SIZE))
        .text_color(move || theme().muted_foreground);
    let said = match Layout::current() {
        Layout::Desktop => said.number_of_lines(1),
        Layout::Mobile => said,
    };
    let cell = view()
        .min_w(px(LABEL_COLUMN_WIDTH))
        .max_w_full()
        .flex_shrink_0()
        .flex_row()
        .child(
            view()
                .flex_auto()
                .min_w(px(0.0))
                .px(px(CELL_PADDING))
                .py(px(NAME_PADDING_Y))
                .justify_center()
                .child(said),
        )
        .children(help.map(|says| help_cell(says, Edge::Left)));
    let Some(names) = use_context::<Names>() else {
        return cell;
    };
    let said = measure_text(&format!("{CELL_TEXT_SIZE}px system-ui"), name).0;
    let square = help.map_or(0.0, |_| ROW_HEIGHT + CHROME_BORDER_WIDTH);
    let wide = (said * untracked(font_scale)).ceil() + 2.0 * CELL_PADDING + square;
    if wide > names.widest.get_untracked() {
        names.widest.set(wide);
    }
    cell.style_with(move |s| match names.column() {
        (column, true) => s.w(px(column)),
        (column, false) => s.min_w(px(column)),
    })
}

/// A form row, 36 and its bottom line: its name ([`name_cell`]); then the
/// cells the caller adds, each with its left edge, filling the rest. On a
/// phone it is taller when its name needs a second line. Rows of a
/// scrolling page each own the line under them.
pub(crate) fn label_column_row(name: &'static str) -> View {
    named_row(name, None)
}

fn named_row(name: &'static str, help: Option<&'static str>) -> View {
    let row = view().w_full();
    let row = match Layout::current() {
        Layout::Desktop => row.h(px(ROW_HEIGHT + CHROME_BORDER_WIDTH)),
        Layout::Mobile => row.min_h(px(ROW_HEIGHT + CHROME_BORDER_WIDTH)),
    };
    row.flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(move || theme().border)
        .child(name_cell(name, help))
}

/// A [`label_column_row`] of cells that choose one of a few, each with its
/// left edge. On a phone they [`wrap`].
pub(crate) fn choices_row(
    name: &'static str,
    cells: impl IntoIterator<Item = ButtonElement>,
) -> View {
    explained_row(name, None, cells)
}

/// A [`choices_row`] with a "?" between its name and its cells, for what a
/// name does not say ([`help_cell`]). What is to be read before anything is
/// chosen goes in a [`strip`](super::strip) under the row instead.
pub(crate) fn asked_row(
    name: &'static str,
    help: &'static str,
    cells: impl IntoIterator<Item = ButtonElement>,
) -> View {
    explained_row(name, Some(help), cells)
}

fn explained_row(
    name: &'static str,
    help: Option<&'static str>,
    cells: impl IntoIterator<Item = ButtonElement>,
) -> View {
    match Layout::current() {
        Layout::Desktop => named_row(name, help).children(cells.into_iter().collect::<Vec<_>>()),
        Layout::Mobile => wrapped_row(name, help, cells),
    }
}

/// A [`choices_row`] with more cells than a narrow pane has room for: they
/// [`wrap`] in either layout.
pub(crate) fn wrapped_row(
    name: &'static str,
    help: Option<&'static str>,
    cells: impl IntoIterator<Item = ButtonElement>,
) -> View {
    // The first line's edge is the line of what is over the row.
    wrapped(name, help, cells)
        .mt(px(-CHROME_BORDER_WIDTH))
        .border_b_1()
        .border_color(move || theme().border)
}

/// A name and the `cells` that choose for it, on as many lines as they
/// need, under the name too unless it is in a [`named_page`]'s column: a phone is narrow, and its text as large as its user has it. Each
/// cell is as wide as what it says, they share what a line has left, and
/// each owns the line over it. The left edge of one that starts a line is
/// off the row's side.
pub(crate) fn wrap(name: &'static str, cells: impl IntoIterator<Item = ButtonElement>) -> View {
    wrapped(name, None, cells)
}

/// [`wrap`], with the "?" that says `help` behind the name.
fn wrapped(
    name: &'static str,
    help: Option<&'static str>,
    cells: impl IntoIterator<Item = ButtonElement>,
) -> View {
    let border = move || theme().border;
    let cells = cells.into_iter().map(|cell| {
        cell.flex_auto()
            .flex_shrink_0()
            .max_w_full()
            .h(Length::Auto)
            .min_h(px(ROW_HEIGHT + CHROME_BORDER_WIDTH))
            .border_t_1()
            .border_color(border)
    });
    let cells = cells.collect::<Vec<_>>();
    let named = name_cell(name, help)
        .min_h(px(ROW_HEIGHT + CHROME_BORDER_WIDTH))
        .border_t_1()
        .border_color(border);
    let row = view().flex_shrink_0().flex_row();
    if use_context::<Names>().is_some() {
        let cells = view().flex_1().min_w(px(0.0)).flex_row().flex_wrap().content_stretch().children(cells);
        return row.child(named).child(cells);
    }
    row.ml(px(-CHROME_BORDER_WIDTH)).flex_wrap().child(named).children(cells)
}

/// What tells the text field of one row from another's.
pub(crate) struct Field<P> {
    /// What it holds: what is typed is put in it.
    pub(crate) typed: Signal<String>,
    /// What it shows while it is empty.
    pub(crate) placeholder: P,
    /// The most characters it takes.
    pub(crate) most: u32,
    /// It has the focus when it appears.
    pub(crate) auto_focus: bool,
    /// Its whole text is selected when it takes the focus.
    pub(crate) select_on_focus: bool,
    /// It has a left edge, as the cells of a [`label_column_row`] have.
    pub(crate) edged: bool,
    /// Digits are typed: a phone's keyboard has them alone.
    pub(crate) digits: bool,
}

/// A text field cell of a row on `card`: it fills what the row has left,
/// on `background` while it is typed in. `on_change` is told what was
/// typed, which `typed` then holds; `on_submit` is told of Enter.
pub(crate) fn field<P: IntoReactive<String>>(
    of: Field<P>,
    on_change: impl Fn(&str) + 'static,
    on_submit: impl Fn() + 'static,
) -> View {
    field_at(element_ref(), of, on_change, on_submit)
}

/// A [`field`] that its caller may give the focus, as `at`.
pub(crate) fn field_at<P: IntoReactive<String>>(
    at: ElementRef,
    of: Field<P>,
    on_change: impl Fn(&str) + 'static,
    on_submit: impl Fn() + 'static,
) -> View {
    let typed = of.typed;
    let input = nsh_base::input()
        .element_ref(&at)
        .value(typed)
        .on_change(move |text: &str| {
            typed.set(text.to_owned());
            on_change(text);
        })
        .on_submit(move |_: &str| on_submit());
    let input = if of.auto_focus {
        input.auto_focus(true)
    } else {
        input
    };
    let input = if of.select_on_focus {
        input.select_text_on_focus(true)
    } else {
        input
    };
    let keyboard = if of.digits { KeyboardType::Number } else { KeyboardType::Default };
    let input = input
        .keyboard_type(keyboard)
        .max_length(of.most)
        .placeholder(of.placeholder)
        .placeholder_color(|| color(tokens::text_faint()))
        .caret_color(|| color(theme().primary))
        .selection_color(|| super::selection(theme().card))
        .flex_1()
        .min_w(px(0.0))
        .text_size(px(CELL_TEXT_SIZE))
        .text_color(move || theme().foreground);

    let cell = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .px(px(CELL_PADDING));
    let cell = if of.edged {
        cell.border_l_1().border_color(move || theme().border)
    } else {
        cell
    };
    cell.focus_within(|s| s.bg(move || theme().background))
        .child(input)
}

/// A `field` that is typed in as soon as it opens, over the `value` it has
/// then: that is selected. GTK is given the value once the field has the
/// focus, which leaves the caret at its end, so it is selected again when
/// both are there.
pub(crate) fn select_once_open(field: Input, value: Memo<String>) -> Input {
    let at = element_ref();
    request_animation_frame(move |_| value.with_untracked(|value| select_text(at, value)));
    field.value(value).element_ref(&at).auto_focus(true).select_text_on_focus(true)
}

/// Selects all of `text`, which is what the field `at` holds.
pub(crate) fn select_text(at: ElementRef, text: &str) {
    at.set_selection(0, text.encode_utf16().count() as u32);
}

/// The title of a section of a page: 28 and its bottom line on `card`, a
/// 10pt uppercase tag, then room for the section's actions, which the
/// caller adds as trailing cells with their left edges.
pub(crate) fn section_title(label: &'static str) -> View {
    view()
        .w_full()
        .h(px(SECTION_TITLE_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_b_1()
        .border_color(move || theme().border)
        .role(AccessibilityRole::Header)
        .label(label)
        .child(
            view()
                .h_full()
                .flex_shrink_0()
                .px(px(CELL_PADDING))
                .justify_center()
                .child(
                    super::caption(label.to_uppercase(), SECTION_TITLE_TEXT_SIZE)
                        .letter_spacing(AbsoluteLength::from(px(SECTION_TITLE_LETTER_SPACING)))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(view().flex_1())
}
