//! The app's menus: a `popover` panel with one line around it, of rows
//! that fill on hover as the bars' cells do.

use nsh_base::{
    context_menu, menu, menu_item, menu_separator, submenu, theme, ContextMenuElement, MenuElement,
    MenuItemElement, MenuSeparatorElement, SubmenuElement,
};
use nsh_core::element::StyleRefinement;
use nsh_core::platform::{Idiom, SizeClass};
use nsh_core::prelude::*;

use super::Icon;

/// A menu row, and the menu's inset above and below its rows.
pub(crate) const ROW_HEIGHT: f32 = 30.0;
const ROW_PADDING: f32 = 10.0;
const ROW_TEXT_SIZE: f32 = 11.0;
/// What ends a row that is chosen.
const MARK_SIZE: f32 = 10.0;
const MENU_PADDING: f32 = 4.0;
const MENU_WIDTH: f32 = 180.0;
/// Clears the line under a bar's trigger.
const MENU_OFFSET: f32 = 1.0;

/// The row that shows a file in the system's file manager, named as the
/// system names it; a phone has none to show it in.
pub(crate) const SHOW_IN_FOLDER: Option<&str> = if cfg!(target_os = "android") {
    None
} else if cfg!(target_os = "windows") {
    Some("Show in Explorer")
} else if cfg!(target_os = "macos") {
    Some("Show in Finder")
} else {
    Some("Show in Folder")
};

/// A row of a menu, which closes it and runs `on_select`.
pub(crate) fn menu_row(
    label: impl Into<SharedString>,
    on_select: impl Fn() + 'static,
) -> MenuItemElement {
    let label: SharedString = label.into();
    menu_item()
        .on_select(on_select)
        .h(px(ROW_HEIGHT))
        .flex_row()
        .items_center()
        .px(px(ROW_PADDING))
        .hover(|s| s.bg(move || theme().card))
        .focus_visible(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .child(
            text(label)
                .text_size(px(ROW_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().popover_foreground),
        )
}

/// A line of a menu that says something and takes no press: what it
/// says, and at its end, muted, what is said of that.
pub(crate) fn menu_line(says: impl Into<SharedString>, of_it: &'static str) -> View {
    let says: SharedString = says.into();
    view()
        .h(px(ROW_HEIGHT))
        .flex_row()
        .items_center()
        .gap(px(ROW_PADDING))
        .px(px(ROW_PADDING))
        .child(
            text(says)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(ROW_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().popover_foreground),
        )
        .child(
            text(of_it)
                .text_size(px(ROW_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        )
}

/// A row of a menu that is chosen or not: it ends with `mark` where it is,
/// and with a line where it is for some of what the menu is about and not
/// for the rest (`None`). Choosing it closes the menu and runs `on_select`.
pub(crate) fn menu_choice(
    label: &'static str,
    mark: Icon,
    chosen: Option<bool>,
    on_select: impl Fn() + 'static,
) -> MenuItemElement {
    let shown = match chosen {
        Some(true) => Some((mark, theme().primary)),
        Some(false) => None,
        None => Some((Icon::Mixed, theme().muted_foreground)),
    };
    menu_row(label, on_select)
        .checked(Some(chosen == Some(true)))
        .when(chosen.is_none(), |row| {
            row.accessibility_description("Of some of them")
        })
        .justify_between()
        .gap(px(ROW_PADDING))
        .when_some(shown, |row, (mark, color)| {
            row.child(mark.view(MARK_SIZE).text_color(color))
        })
}

/// A row of a menu that opens the menu beside it, which the caller gives
/// its rows ([`menu_row`]); it ends with a chevron.
pub(crate) fn menu_submenu(label: &'static str) -> SubmenuElement {
    submenu().trigger(submenu_row(label, ROW_HEIGHT).child(submenu_chevron()))
}

/// A [`menu_submenu`] whose row shows, before its chevron, what is chosen
/// in the menu it opens; `height` tall, as the menu's other rows are.
pub(crate) fn menu_submenu_showing(
    label: &'static str,
    height: f32,
    chosen: impl IntoElement,
) -> SubmenuElement {
    let row = submenu_row(label, height);
    submenu().trigger(row.child(chosen).child(submenu_chevron()))
}

fn submenu_row(label: &'static str, height: f32) -> View {
    view()
        .h(px(height))
        .flex_row()
        .items_center()
        .gap(px(ROW_PADDING))
        .px(px(ROW_PADDING))
        .hover(|s| s.bg(move || theme().card))
        .child(
            text(label)
                .flex_1()
                .text_size(px(ROW_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().popover_foreground),
        )
}

fn submenu_chevron() -> impl IntoElement {
    text("\u{203a}")
        .text_size(px(ROW_TEXT_SIZE))
        .text_color(move || theme().muted_foreground)
}

/// The line between groups of a menu's rows.
pub(crate) fn menu_divider() -> MenuSeparatorElement {
    menu_separator()
        .h(px(1.0))
        .my(px(MENU_PADDING))
        .bg(move || theme().border)
}

/// A menu hanging from `trigger`, a cell of a bar; the caller gives it its
/// rows ([`menu_row`]).
pub(crate) fn bar_menu(trigger: impl IntoElement) -> MenuElement {
    menu()
        .offset(px(MENU_OFFSET))
        .popup_style(panel)
        .trigger(trigger)
}

/// The rows of a [`subject_menu`] as they are given.
pub(crate) struct MenuRows(Vec<AnyElement>);

impl MenuRows {
    pub(crate) fn child(mut self, row: impl IntoElement) -> Self {
        self.0.push(row.into_element());
        self
    }
}

impl FluentBuilder for MenuRows {}

/// A menu about `subject`, which the secondary button opens where the
/// pointer is, of the rows `rows` gives it ([`menu_row`]). They are made
/// each time it opens and go as it closes: every row of a list has a menu,
/// and hardly any is ever opened.
pub(crate) fn subject_menu(
    subject: impl IntoElement,
    rows: impl Fn(MenuRows) -> MenuRows + 'static,
) -> ContextMenuElement {
    context_menu()
        .popup_style(panel)
        .trigger(subject)
        .child(dynamic(move || {
            untracked(|| rows(MenuRows(Vec::new())).0)
        }))
}

/// Whether a menu shows as a sheet at the bottom of the screen, as nsh has
/// it: on a phone, and on a tablet while its window is as narrow as one.
fn as_sheet() -> bool {
    !is_desktop() && (idiom() != Idiom::Pad || horizontal_size_class() == SizeClass::Compact)
}

/// The look of a menu's popup; as a sheet, its last row is over the phone's
/// own bar.
fn panel(style: StyleRefinement) -> StyleRefinement {
    style
        .min_w(px(MENU_WIDTH))
        .pt(px(MENU_PADDING))
        .pb(move || px(MENU_PADDING + if as_sheet() { safe_area().bottom.0 } else { 0.0 }))
        .bg(move || theme().popover)
        .border_1()
        .border_color(move || theme().border)
}
