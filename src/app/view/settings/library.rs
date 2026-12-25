//! Library: the folders it is made of, what it holds, whether lyrics it
//! lacks are looked up online, the way to the user's other devices, and (on a computer) where a deleted file
//! goes and the Mornye that fetches more of it.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::{CELL_PADDING, TAG_LETTER_SPACING, TAG_TEXT_SIZE};
use crate::app::access;
use crate::app::store::Store;
use crate::app::tabs::{Kind, Message as TabMessage};
use crate::app::Message;
use crate::library::Folder;
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{
    self, caption, chrome_button, chrome_text_button, hint, section_title, Icon, Tone,
};

/// A folder line, 28 and its bottom line; its remove cell is square to it.
const FOLDER_ROW_HEIGHT: f32 = 28.0 + CHROME_BORDER_WIDTH;
const FOLDER_TEXT_SIZE: f32 = 11.0;
const REMOVE_ICON_SIZE: f32 = 10.0;
/// What is to be known of a folder an older version copied into the app.
const COPIED: &str = "An older version of 618 Player copied a folder into the app instead of reading the \
    real one: songs added to that since are not in it. You can add the real folder and remove the copy. \
    The playlists that have songs of the copy lose them then, and you are asked whether its files stay.";

/// Library: the folders it is made of, each with the cell that takes it
/// out, under the title whose cell adds one; then what it holds; then
/// whether lyrics are looked up; then the way to the Sync tab; then, on a computer, where a deleted file
/// goes, and Mornye.
pub(super) fn page(store: Store) -> View {
    let border = move || theme().border;
    let folders = store.select(|model| model.folders.clone());
    let empty = store.select(|model| model.folders.is_empty());
    let unread = store.select(|model| model.access.unread().map(|why| SharedString::from(why.to_owned())));
    let copied = store.select(|model| model.folders.iter().any(|folder| access::is_copy(&folder.path)));
    let summary = store.select(|model| {
        let catalog = &model.catalog;
        SharedString::from(format!(
            "{} tracks \u{b7} {} albums \u{b7} {} album artists",
            catalog.track_count(),
            catalog.albums().len(),
            catalog.artists().len()
        ))
    });

    let page = view()
        .w_full()
        .child(
            section_title("Folders").child(
                chrome_text_button("Add folder", move || {
                    store.dispatch(Message::AddFolderPressed)
                })
                .border_l_1()
                .border_color(border),
            ),
        )
        .child(crate::app::view::access::notice(store))
        .child(dynamic(move || unread.get().map(|why| {
            ui::warning_strip(why).border_b_1().border_color(border)
        })))
        .child(when(copied, move || {
            ui::strip(COPIED).border_b_1().border_color(border)
        }))
        .child(when(empty, move || {
            ui::strip("No folders in the library.")
                .border_b_1()
                .border_color(border)
        }))
        .child(each(
            folders,
            // A folder that is lost or back is drawn again.
            |folder: &Folder| (folder.id, folder.available),
            move |folder, _| folder_row(store, folder.get_untracked()),
        ))
        .child(ui::strip(summary).border_b_1().border_color(border))
        .child(lyrics(store))
        .child(sync(store));
    #[cfg(not(target_os = "android"))]
    let page = page
        .child(deletion(store))
        .child(super::mornye::section(store));
    page
}

/// Whether the lyrics of a song that has none are looked up on LRCLIB as
/// it plays, and what that sends to whom.
fn lyrics(store: Store) -> View {
    use crate::app::lyrics_lookup::Message as LookupMessage;

    let border = move || theme().border;
    let enabled = store.select(|model| model.lyrics_lookup.enabled());
    let look_up = move |label, on: bool| {
        ui::choice(
            label,
            move || enabled.get() == on,
            move || store.dispatch(Message::LyricsLookup(LookupMessage::Chosen(on))),
        )
        .border_l_1()
        .border_color(border)
    };

    view()
        .w_full()
        .child(section_title("Lyrics"))
        .child(
            ui::choices_row("Look up missing lyrics online", [
                look_up("Off", false),
                look_up("On", true),
            ]),
        )
        .child(
            ui::strip(
                "When on, playing a song without lyrics sends its title, artist, album and length to lrclib.net. Lyrics that are found are saved as an .lrc file beside the song, or in the app where that cannot be done.",
            )
            .border_b_1()
            .border_color(border),
        )
}

/// The way to the Sync tab.
fn sync(store: Store) -> View {
    view()
        .w_full()
        .child(section_title("Your other devices"))
        .child(
            ui::label_column_row("Songs, playlists and ratings")
                .child(view().flex_1())
                .child(
                    ui::button("Sync", move || {
                        store.dispatch(Message::Tabs(TabMessage::Open(Kind::Sync)));
                    })
                    .border_l_1()
                    .border_color(move || theme().border),
                ),
        )
}

/// Where a file deleted from a track's menu goes: to the system's trash,
/// or off the disk for good; and the way to the Duplicates tab, which
/// deletes the same way.
#[cfg(not(target_os = "android"))]
fn deletion(store: Store) -> View {
    use crate::app::deletion::Mode;

    let border = move || theme().border;
    let chosen = store.select(|model| model.deletion);
    let mode = move |choice: Mode| {
        ui::choice(
            choice.label(),
            move || chosen.get() == choice,
            move || store.dispatch(Message::DeletionChosen(choice)),
        )
        .border_l_1()
        .border_color(border)
    };

    view()
        .w_full()
        .child(section_title("Files"))
        .child(
            ui::choices_row("When deleting a file", [mode(Mode::Trash), mode(Mode::Permanent)]),
        )
        .child(
            ui::label_column_row("The same song more than once")
                .child(view().flex_1())
                .child(
                    ui::button("Find duplicates", move || {
                        store.dispatch(Message::Tabs(TabMessage::Open(Kind::Duplicates)));
                    })
                    .border_l_1()
                    .border_color(border),
                ),
        )
}

/// A folder: its path, `NOT FOUND` while it is not there (an unplugged
/// drive), and the cell that takes it out of the library.
fn folder_row(store: Store, folder: Folder) -> View {
    let Folder {
        id,
        path,
        available,
    } = folder;
    let border = move || theme().border;
    let mut shown = path.to_string_lossy().into_owned();
    if access::is_copy(&path) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        shown = format!("{name} (a copy in the app)");
    }

    view()
        .w_full()
        .h(px(FOLDER_ROW_HEIGHT))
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
                .tooltip(hint(shown.clone()))
                .child(
                    text(shown)
                        .text_size(px(FOLDER_TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || {
                            if available {
                                theme().foreground
                            } else {
                                theme().muted_foreground
                            }
                        }),
                ),
        )
        .when_some((!available).then_some(()), |row, ()| {
            row.child(
                view()
                    .h_full()
                    .flex_shrink_0()
                    .px(px(CELL_PADDING))
                    .justify_center()
                    .border_l_1()
                    .border_color(border)
                    .child(
                        caption("NOT FOUND", TAG_TEXT_SIZE)
                            .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
                            .text_color(tokens::warning),
                    ),
            )
        })
        .child(
            chrome_button(
                Icon::Close,
                REMOVE_ICON_SIZE,
                "Remove folder from library",
                Tone::Danger,
                move || store.dispatch(Message::RemoveFolderPressed(id)),
            )
            .w(px(FOLDER_ROW_HEIGHT))
            .border_l_1()
            .border_color(border),
        )
}
