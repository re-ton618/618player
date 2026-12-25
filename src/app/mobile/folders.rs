//! The phone's Folders tab: the library's folders as an index, and each
//! folder a page in its place (`super::pages`), however deep: the bar that
//! goes back to the one it is in, its name under the way there, then the
//! folders in it as an index has its rows, over its songs.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::pages::{bar, index_row, Pages, BAR_HEIGHT};
use crate::app::folders::{self, songs_said, Message as FoldersMessage, Row, Step};
use crate::app::lists::Density;
use crate::app::store::{store, Store};
use crate::app::tabs::Kind;
use crate::app::view::{folder_list, folder_menu, folder_notice, with_folder_menu};
use crate::app::Message;
use crate::ui::{bar_menu, chrome_glyph, Icon, Tone, SHOW_IN_FOLDER};

const ICON_SIZE: f32 = 18.0;
const MENU_ROW_HEIGHT: f32 = 44.0;
/// The header: inset 16 across and 14 down, as a playlist's is.
const HEADER_PADDING_X: f32 = 16.0;
const HEADER_PADDING_Y: f32 = 14.0;
const HEADER_GAP: f32 = 4.0;
const NAME_TEXT_SIZE: f32 = 20.0;
const DETAIL_TEXT_SIZE: f32 = 13.0;
/// A name, and the way to it, take this many lines at the most.
const HEADER_LINES: u32 = 2;

/// The Folders tab.
pub(super) fn folders(pages: Pages) -> impl IntoElement {
    let store = store();
    let trail = store.select(folders::trail);
    view()
        .flex_1()
        .min_h(px(0.0))
        .child(dynamic(move || {
            let trail = trail.get();
            untracked(move || top(store, pages, trail))
        }))
        .child(folder_notice(store))
        .child(folder_list(row))
}

/// What is over the list while a folder is open: the bar back to the one
/// it is in, with its ⋯ menu at the end, and its header.
fn top(store: Store, pages: Pages, mut trail: Vec<Step>) -> Option<AnyElement> {
    let border = move || theme().border;
    let Step {
        path,
        name,
        songs,
        missing,
    } = trail.pop()?;
    let above = trail
        .last()
        .map_or_else(|| "Folders".into(), |step| step.name.clone());
    let way = trail
        .iter()
        .map(|step| step.name.as_ref())
        .collect::<Vec<&str>>()
        .join(" \u{203a} ");
    let muted = |value: String| {
        text(value)
            .text_size(px(DETAIL_TEXT_SIZE))
            .text_color(move || theme().muted_foreground)
    };

    let entries = folders::menu(songs, missing, SHOW_IN_FOLDER);
    let menu = (!entries.is_empty()).then(|| {
        bar_menu(
            chrome_glyph(Icon::More, ICON_SIZE, "Folder menu", Tone::Quiet)
                .w(px(BAR_HEIGHT))
                .h(px(BAR_HEIGHT))
                .border_l_1()
                .border_color(border),
        )
        .children(folder_menu(store, &path, &entries, Some(MENU_ROW_HEIGHT)))
    });
    let bar = bar(pages, Kind::Folders, above, move || {
        store.dispatch(Message::Folders(FoldersMessage::UpPressed));
        true
    })
    .when_some(menu, |bar, menu| bar.child(menu));
    let header = view()
        .w_full()
        .flex_shrink_0()
        .px(px(HEADER_PADDING_X))
        .py(px(HEADER_PADDING_Y))
        .gap(px(HEADER_GAP))
        .border_b_1()
        .border_color(border)
        .when(!way.is_empty(), |header| {
            header.child(muted(way).number_of_lines(HEADER_LINES))
        })
        .child(
            text(name)
                .text_size(px(NAME_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .number_of_lines(HEADER_LINES)
                .text_color(move || theme().foreground),
        )
        .child(muted(songs_said(songs)));
    Some(
        view()
            .w_full()
            .flex_shrink_0()
            .child(bar)
            .child(header)
            .into_element(),
    )
}

/// A folder of the list, as a row of an index whatever the songs' rows
/// are: a press opens it; held, its menu plays or queues it.
fn row(store: Store, row: Row, _: Density) -> AnyElement {
    let Row {
        path,
        name,
        songs,
        whole,
        missing,
    } = row;
    let held = if missing {
        "Not found".to_owned()
    } else {
        songs_said(songs)
    };
    let detail = match whole {
        Some(whole) => format!("{held} \u{b7} {whole}"),
        None => held,
    };
    let opened = path.clone();
    let open = index_row(name, detail.into(), move |event: &PressEvent| {
        store.dispatch(Message::Folders(FoldersMessage::FolderPressed {
            folder: opened.clone(),
            clicks: event.clicks,
        }));
    });
    let entries = folders::menu(songs, missing, SHOW_IN_FOLDER);
    with_folder_menu(open, store, path, entries, Some(MENU_ROW_HEIGHT))
}
