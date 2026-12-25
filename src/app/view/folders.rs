//! The Folders tab: the bar that says which folder shows and leads back
//! up, over the folders in it and its songs, listed as the library's are.

use std::path::Path;
use std::sync::Arc;

use nsh_base::{button, theme};
use nsh_core::prelude::*;

use super::track_list::folder_list;
use super::track_rows::{cover_room, row_height};
use crate::app::folders::{self, songs_said, Entry, Message as FoldersMessage, Row, Step};
use crate::app::lists::Density;
use crate::app::store::{store, Store};
use crate::app::Message;
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{
    bar_menu, chrome_button, chrome_glyph, hint, menu_divider, menu_row, strip, subject_menu,
    Icon, Tone, SHOW_IN_FOLDER,
};

/// The bar: 28 and its bottom line, as column titles are.
const BAR_HEIGHT: f32 = 28.0;
const CELL_PADDING: f32 = 10.0;
const BAR_TEXT_SIZE: f32 = 11.0;
const BAR_ICON_SIZE: f32 = 12.0;
/// How many folders on the way to the open one have a cell, it among them;
/// those before them are in a menu.
const STEPS: usize = 4;
/// A folder on the way is cut at this width; the open one has what is left.
const STEP_MAX_WIDTH: f32 = 180.0;
const NAME_TEXT_SIZE: f32 = 12.0;
const DETAIL_TEXT_SIZE: f32 = 11.0;
const ROW_GAP: f32 = 12.0;
const FOLDER_ICON_SIZE: f32 = 14.0;
const OPEN_ICON_SIZE: f32 = 10.0;

/// The Folders tab.
pub(super) fn folders() -> impl IntoElement {
    let store = store();
    view()
        .flex_1()
        .min_h(px(0.0))
        .child(bar(store))
        .child(folder_notice(store))
        .child(folder_list(row))
}

/// What the tab says while it has nothing to list, with the stack's line.
pub(in crate::app) fn folder_notice(store: Store) -> AnyElement {
    let notice = store.select(folders::notice);
    dynamic(move || {
        notice.get().map(|said| {
            strip(said)
                .border_b_1()
                .border_color(move || theme().border)
                .into_element()
        })
    })
}

/// The bar over the list, on `card`: the cell that goes up, a cell for
/// each folder on the way to the open one, which a press shows, and at its
/// end the open one's menu. The cells share the bar when it is narrow.
fn bar(store: Store) -> View {
    let border = move || theme().border;
    let trail = store.select(folders::trail);
    let open = move |folder| store.dispatch(Message::Folders(FoldersMessage::Opened(folder)));
    // A folder a press goes back to.
    let back = move |name: SharedString, folder| {
        button()
            .h_full()
            .min_w(px(0.0))
            .max_w(px(STEP_MAX_WIDTH))
            .flex_shrink(1.0)
            .justify_center()
            .px(px(CELL_PADDING))
            .border_r_1()
            .border_color(border)
            .transition_colors()
            .hover(|s| s.bg(move || theme().background))
            .active(|s| s.bg(move || theme().border))
            .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
            .accessibility_label(format!("Go to {name}"))
            .on_press(move || open(Clone::clone(&folder)))
            .child(said(name).text_color(move || theme().muted_foreground))
    };

    view()
        .w_full()
        .h(px(BAR_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_b_1()
        .border_color(border)
        .child(dynamic(move || {
            let mut steps = trail.get();
            untracked(move || {
                let here = steps.pop();
                let early = steps.len().saturating_sub(STEPS - 1);
                let late = steps.split_off(early);
                let mut cells = Vec::new();
                let Some(Step {
                    path,
                    name,
                    songs,
                    missing,
                }) = here else {
                    cells.push(current("Library folders".into()).into_element());
                    return cells;
                };
                cells.push(
                    chrome_button(
                        Icon::Back,
                        BAR_ICON_SIZE,
                        "Up a folder",
                        Tone::Quiet,
                        move || store.dispatch(Message::Folders(FoldersMessage::UpPressed)),
                    )
                    .w(px(BAR_HEIGHT))
                    .border_r_1()
                    .border_color(border)
                    .into_element(),
                );
                cells.push(back("Library folders".into(), None).into_element());
                if !steps.is_empty() {
                    let earlier = steps.into_iter().map(|step| {
                        menu_row(step.name, move || open(Some(step.path.clone())))
                    });
                    let more = chrome_glyph(
                        Icon::More,
                        BAR_ICON_SIZE,
                        "Folders on the way",
                        Tone::Quiet,
                    )
                    .w(px(BAR_HEIGHT))
                    .h(px(BAR_HEIGHT))
                    .border_r_1()
                    .border_color(border);
                    cells.push(bar_menu(more).children(earlier).into_element());
                }
                cells.extend(
                    late.into_iter()
                        .map(|step| back(step.name, Some(step.path)).into_element()),
                );
                let whole = path.to_string_lossy().into_owned();
                cells.push(current(name).tooltip(hint(whole)).into_element());
                let entries = folders::menu(songs, missing, SHOW_IN_FOLDER);
                if entries.is_empty() {
                    return cells;
                }
                let menu = chrome_glyph(Icon::More, BAR_ICON_SIZE, "Folder menu", Tone::Quiet)
                    .w(px(BAR_HEIGHT))
                    .h(px(BAR_HEIGHT))
                    .border_l_1()
                    .border_color(border);
                cells.push(
                    bar_menu(menu)
                        .children(folder_menu(store, &path, &entries, None))
                        .into_element(),
                );
                cells
            })
        }))
}

/// The cell of the bar that names what shows: it takes what is left.
fn current(name: SharedString) -> View {
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .justify_center()
        .px(px(CELL_PADDING))
        .child(said(name).text_color(move || theme().foreground))
}

fn said(name: SharedString) -> Text {
    text(name)
        .text_size(px(BAR_TEXT_SIZE))
        .number_of_lines(1)
}

/// The rows of the menu of the folder at `path`, one for each of `entries`
/// ([`folders::menu`]), each `tall` where that is not a menu's own.
pub(in crate::app) fn folder_menu(
    store: Store,
    path: &Arc<Path>,
    entries: &[Entry],
    tall: Option<f32>,
) -> Vec<AnyElement> {
    let queue = |next| FoldersMessage::QueuePressed {
        folder: path.clone(),
        next,
    };
    let mut rows = Vec::new();
    for &entry in entries {
        let (label, message) = match entry {
            Entry::Play => ("Play", FoldersMessage::PlayPressed(path.clone())),
            Entry::PlayNext => ("Play Next", queue(true)),
            Entry::AddToQueue => ("Add to Queue", queue(false)),
            Entry::Show(label) => (label, FoldersMessage::ShowPressed(path.clone())),
        };
        if matches!(entry, Entry::Show(_)) && !rows.is_empty() {
            rows.push(menu_divider().into_element());
        }
        let row = menu_row(label, move || {
            store.dispatch(Message::Folders(message.clone()));
        });
        rows.push(match tall {
            Some(height) => row.h(px(height)).into_element(),
            None => row.into_element(),
        });
    }
    rows
}

/// `line`, the row of the folder at `path`, with its menu
/// ([`folder_menu`]); as it is when that would have nothing in it.
pub(in crate::app) fn with_folder_menu(
    line: View,
    store: Store,
    path: Arc<Path>,
    entries: Vec<Entry>,
    tall: Option<f32>,
) -> AnyElement {
    if entries.is_empty() {
        return line.into_element();
    }
    subject_menu(line, move |menu| {
        folder_menu(store, &path, &entries, tall)
            .into_iter()
            .fold(menu, |menu, row| menu.child(row))
    })
    .into_element()
}

/// A folder of the list, as tall as a song's row: its glyph where a song
/// has its cover, its name, where it is when the library is made of it,
/// how many songs it holds, and the chevron that says a press opens it.
/// The one with the song that plays has its name in the accent. The
/// secondary button opens its menu.
fn row(store: Store, row: Row, density: Density) -> AnyElement {
    let Row {
        path,
        name,
        songs,
        whole,
        missing,
    } = row;
    let playing = {
        let path = path.clone();
        store.select(move |model| {
            model
                .current_track()
                .is_some_and(|track| track.path.starts_with(&path))
        })
    };
    let opened = path.clone();
    let glyph = Icon::Folder
        .view(FOLDER_ICON_SIZE)
        .text_color(move || theme().muted_foreground);
    let (before, inside) = match cover_room(density) {
        Some(room) => (
            Some(room.items_center().justify_center().child(glyph)),
            None,
        ),
        None => (None, Some(glyph)),
    };
    let muted = |value: SharedString| {
        text(value)
            .text_size(px(DETAIL_TEXT_SIZE))
            .number_of_lines(1)
            .text_color(move || theme().muted_foreground)
    };
    let held = if missing {
        "Not found".to_owned()
    } else {
        songs_said(songs)
    };

    // A view rather than a button, whose press does not tell its clicks.
    let line = view()
        .role(AccessibilityRole::Button)
        .w_full()
        .h(px(row_height(density)))
        .flex_row()
        .border_b_1()
        .border_color(move || theme().border)
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .label(format!("{name}, {held}"))
        .on_press(move |event: &PressEvent| {
            store.dispatch(Message::Folders(FoldersMessage::FolderPressed {
                folder: opened.clone(),
                clicks: event.clicks,
            }));
        })
        .when_some(before, |line, before| line.child(before))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_row()
                .items_center()
                .gap(px(ROW_GAP))
                .px(px(CELL_PADDING))
                .when_some(inside, |line, glyph| line.child(glyph))
                .child(
                    text(name)
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .text_size(px(NAME_TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || {
                            if playing.get() {
                                theme().primary
                            } else {
                                theme().foreground
                            }
                        }),
                )
                .child(match whole {
                    Some(whole) => muted(whole).flex_1().min_w(px(0.0)).into_element(),
                    None => view().flex_1().into_element(),
                })
                .child(muted(held.into()).tabular_nums().flex_shrink_0())
                .child(
                    Icon::Open
                        .view(OPEN_ICON_SIZE)
                        .text_color(move || theme().muted_foreground),
                ),
        );

    let entries = folders::menu(songs, missing, SHOW_IN_FOLDER);
    with_folder_menu(line, store, path, entries, None)
}
