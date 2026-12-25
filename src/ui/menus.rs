//! The app's menus: a `popover` panel with one line around it, of rows
//! that fill on hover as the bars' cells do.

use std::cell::RefCell;

use nsh_base::{
    context_menu, menu, menu_item, menu_separator, submenu, theme, ContextMenuElement,
    ContextMenuEvents, MenuElement, MenuEvent, MenuItemElement, MenuSeparatorElement, SubmenuElement,
};
use nsh_core::element::StyleRefinement;
use nsh_core::platform::{Idiom, SizeClass};
use nsh_core::prelude::*;

use super::Icon;
use crate::app::Layout;

/// A menu row and its text, and on a phone, where a finger presses it.
const ROW_HEIGHT: f32 = 30.0;
const TOUCHED_ROW_HEIGHT: f32 = 44.0;
const ROW_TEXT_SIZE: f32 = 11.0;
const TOUCHED_ROW_TEXT_SIZE: f32 = 14.0;
const ROW_PADDING: f32 = 10.0;
/// What ends a row that is chosen.
const MARK_SIZE: f32 = 10.0;
/// The menu's inset above and below its rows.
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

/// How tall a menu's rows are.
fn row_height() -> f32 {
    match Layout::current() {
        Layout::Desktop => ROW_HEIGHT,
        Layout::Mobile => TOUCHED_ROW_HEIGHT,
    }
}

/// How large what they say is.
pub(crate) fn row_text_size() -> f32 {
    match Layout::current() {
        Layout::Desktop => ROW_TEXT_SIZE,
        Layout::Mobile => TOUCHED_ROW_TEXT_SIZE,
    }
}

/// A row of a menu, which closes it and runs `on_select`.
pub(crate) fn menu_row(
    label: impl Into<SharedString>,
    on_select: impl Fn() + 'static,
) -> MenuItemElement {
    let label: SharedString = label.into();
    menu_item()
        .on_select(on_select)
        .h(px(row_height()))
        .flex_row()
        .items_center()
        .px(px(ROW_PADDING))
        .hover(|s| s.bg(move || theme().card))
        .focus_visible(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .child(
            text(label)
                .text_size(px(row_text_size()))
                .number_of_lines(1)
                .text_color(move || theme().popover_foreground),
        )
}

/// A line of a menu that says something and takes no press: what it
/// says, and at its end, muted, what is said of that.
pub(crate) fn menu_line(says: impl Into<SharedString>, of_it: &'static str) -> View {
    let says: SharedString = says.into();
    view()
        .h(px(row_height()))
        .flex_row()
        .items_center()
        .gap(px(ROW_PADDING))
        .px(px(ROW_PADDING))
        .child(
            text(says)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(row_text_size()))
                .number_of_lines(1)
                .text_color(move || theme().popover_foreground),
        )
        .child(
            text(of_it)
                .text_size(px(row_text_size()))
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
    submenu().trigger(submenu_row(label).child(submenu_chevron()))
}

/// A [`menu_submenu`] whose row shows, before its chevron, what is chosen
/// in the menu it opens.
pub(crate) fn menu_submenu_showing(
    label: &'static str,
    chosen: impl IntoElement,
) -> SubmenuElement {
    let row = submenu_row(label);
    submenu().trigger(row.child(chosen).child(submenu_chevron()))
}

fn submenu_row(label: &'static str) -> View {
    view()
        .h(px(row_height()))
        .flex_row()
        .items_center()
        .gap(px(ROW_PADDING))
        .px(px(ROW_PADDING))
        .hover(|s| s.bg(move || theme().card))
        .child(
            text(label)
                .flex_1()
                .text_size(px(row_text_size()))
                .number_of_lines(1)
                .text_color(move || theme().popover_foreground),
        )
}

fn submenu_chevron() -> impl IntoElement {
    text("\u{203a}")
        .text_size(px(row_text_size()))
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
    let menu = menu()
        .offset(px(MENU_OFFSET))
        .popup_style(panel)
        .trigger(trigger);
    if Layout::current() == Layout::Desktop {
        return menu;
    }
    let open = open_state();
    menu.open(move || Some(open.get()))
        .on_open_change(move |event: &MenuEvent| {
            if let MenuEvent::OpenChange(next, _) = event {
                open_changed(open, *next);
            }
        })
}

thread_local! {
    /// Whether each menu or list to choose from that opened on a phone still
    /// is. nsh has the
    /// system's back button close the panel over the window that a menu was
    /// opened in, and the menu with it: the panel asks here first
    /// ([`close_menu`]).
    static OPENED: RefCell<Vec<Signal<bool>>> = const { RefCell::new(Vec::new()) };
}

/// Whether the menu that is made is open.
pub(super) fn open_state() -> Signal<bool> {
    let open = signal(false);
    // One that goes while it is open is not there to be closed.
    cleanup(move || OPENED.with_borrow_mut(|menus| menus.retain(|menu| *menu != open)));
    open
}

pub(super) fn open_changed(open: Signal<bool>, next: bool) {
    OPENED.with_borrow_mut(|menus| {
        menus.retain(|menu| *menu != open);
        if next {
            menus.push(open);
        }
    });
    open.set(next);
}

/// Closes the menu that is open; false when none is.
pub(crate) fn close_menu() -> bool {
    let last = OPENED.with_borrow_mut(Vec::pop);
    if let Some(open) = last {
        open.set(false);
    }
    last.is_some()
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
    let menu = context_menu()
        .popup_style(panel)
        .trigger(subject)
        .child(dynamic(move || {
            untracked(|| rows(MenuRows(Vec::new())).0)
        }));
    if Layout::current() == Layout::Desktop {
        return menu;
    }
    let open = open_state();
    menu.open(move || Some(open.get()))
        .on_open_change(move |event: &ContextMenuEvents| {
            if let ContextMenuEvents::OpenChange(next, _) = event {
                open_changed(open, *next);
            }
        })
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

#[cfg(test)]
mod tests {
    use nsh_core::element::{Runtime, create_root};

    use super::*;

    #[test]
    fn back_closes_the_menu_that_opened_last_and_with_none_open_is_the_panels() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (root, song) = create_root(open_state);
        assert!(!close_menu());

        open_changed(song, true);
        assert!(song.get_untracked());
        assert!(close_menu());
        assert!(!song.get_untracked());
        // The next Back finds none: the panel goes.
        assert!(!close_menu());

        // One the user closed, and one that went while it was open.
        open_changed(song, true);
        open_changed(song, false);
        assert!(!close_menu());
        open_changed(song, true);
        root.dispose();
        assert!(!close_menu());
    }
}
