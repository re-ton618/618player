//! The menu of a song, wherever a row shows one: a listing, and the
//! queue. The secondary button opens it, a held finger on a phone.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::columns;
use crate::app::store::Store;
use crate::app::{opinions, tag_editor, Message};
use crate::library::Rating;
use crate::ui::{
    menu_choice, menu_divider, menu_row, menu_submenu, menu_submenu_showing, subject_menu, Icon,
    MenuRows, MENU_ROW_HEIGHT, SHOW_IN_FOLDER,
};

/// What ends a row that is chosen.
const MARK_SIZE: f32 = 10.0;

/// The menu about the song `subject` shows, whose id `track` reads: it
/// queues it, puts it in a playlist or takes it out of the one listed
/// (`in_playlist`), says what the user thinks of it, shows its file in its
/// folder, edits its tags or deletes it. It is about the song that was
/// there when it opened, whichever the row shows by the time one of its
/// rows is chosen. A row that shows none the library knows has no menu.
pub(super) fn track_menu(
    subject: impl IntoElement,
    store: Store,
    in_playlist: bool,
    track: impl Fn() -> Option<i64> + Copy + 'static,
) -> impl IntoElement {
    let known = store.select(move |model| track().is_some_and(|id| model.track(id).is_some()));
    subject_menu(subject, move |menu| match track() {
        Some(id) => rows(menu, store, in_playlist, id),
        None => menu,
    })
    .disabled(move || !known.get())
}

fn rows(menu: MenuRows, store: Store, in_playlist: bool, id: i64) -> MenuRows {
    let send = move |message: fn(i64) -> Message| move || store.dispatch(message(id));
    // A file that is gone, which the queue still names, can be thought of
    // and kept in a playlist, but not played or shown.
    let present = store.peek(|model| model.track(id).is_some_and(|track| track.present));

    menu.when(present, |menu| {
        menu.child(menu_row("Play Next", send(Message::PlayNextPressed)))
            .child(menu_row("Add to Queue", send(Message::AddToQueuePressed)))
            .child(menu_divider())
    })
    .child(add_to_playlist(store, id))
    .when(in_playlist, |menu| {
        menu.child(menu_row(
            "Remove from Playlist",
            send(Message::RemoveFromPlaylistPressed),
        ))
    })
    .child(menu_divider())
    .child(favourite(store, id, MENU_ROW_HEIGHT))
    .child(rating(store, id, MENU_ROW_HEIGHT))
    .when_some(SHOW_IN_FOLDER.filter(|_| present), |menu, label| {
        menu.child(menu_divider())
            .child(menu_row(label, send(Message::ShowTrackInFolderPressed)))
    })
    // Not for a file that is gone or one a room put here, and not on a
    // phone, whose music this player cannot write.
    .when(tag_editor::OFFERED, |menu| {
        let editable = store.select(move |model| model.track(id).is_some_and(tag_editor::offered));
        menu.child(when(editable, move || {
            menu_row(
                "Edit Tags\u{2026}",
                send(|id| Message::TagEditor(tag_editor::Message::TrackPressed(id))),
            )
        }))
    })
    .when(present, |menu| delete(menu, store, id))
}

/// Last, as it is the one that cannot be taken back. Its label follows
/// the choice in Settings.
#[cfg(not(target_os = "android"))]
fn delete(menu: MenuRows, store: Store, id: i64) -> MenuRows {
    let deletion = store.select(|model| model.deletion);
    menu.child(dynamic(move || {
        menu_row(deletion.get().action(), move || {
            store.dispatch(Message::DeleteFilePressed(id))
        })
        .into_element()
    }))
}

/// A phone deletes no files.
#[cfg(target_os = "android")]
fn delete(menu: MenuRows, _: Store, _: i64) -> MenuRows {
    menu
}

fn add_to_playlist(store: Store, id: i64) -> impl IntoElement {
    let playlists = store.select(|model| {
        model
            .playlists
            .list()
            .iter()
            .map(|playlist| (playlist.id, SharedString::from(playlist.name.clone())))
            .collect::<Vec<_>>()
    });
    menu_submenu("Add to Playlist")
        .child(menu_row("New Playlist\u{2026}", move || {
            store.dispatch(Message::NewPlaylistPressed(vec![id]))
        }))
        .child(when(
            move || playlists.with(|list| !list.is_empty()),
            menu_divider,
        ))
        .child(each(
            playlists,
            |entry: &(i64, SharedString)| entry.clone(),
            move |entry, _| {
                let (playlist, name) = entry.get_untracked();
                menu_row(name, move || {
                    store.dispatch(Message::AddToPlaylistPressed {
                        playlist,
                        track: id,
                    })
                })
            },
        ))
}

/// The row that makes the song a favourite, or no longer: it ends with
/// the favourites' mark while it is one. `height` tall, as the menu's
/// other rows are.
pub(in crate::app) fn favourite(store: Store, id: i64, height: f32) -> impl IntoElement {
    let chosen = store.select(move |model| {
        model
            .track(id)
            .is_some_and(|track| track.opinion.favourite.value)
    });
    menu_choice(
        "Favourite",
        Icon::Favourite,
        MARK_SIZE,
        move || chosen.get(),
        move || {
            store.dispatch(Message::Opinions(opinions::Message::FavouriteChosen {
                tracks: vec![id],
                favourite: !chosen.get_untracked(),
            }))
        },
    )
    .h(px(height))
}

/// The row that ends with the song's stars, and the menu beside it that
/// gives it others, or none; the rows of both `height` tall.
pub(in crate::app) fn rating(store: Store, id: i64, height: f32) -> impl IntoElement {
    let chosen = store.select(move |model| {
        model
            .track(id)
            .and_then(|track| track.opinion.rating.value)
    });
    let choice = move |label: &'static str, rating: Option<Rating>| {
        menu_choice(
            label,
            Icon::Check,
            MARK_SIZE,
            move || chosen.get() == rating,
            move || {
                store.dispatch(Message::Opinions(opinions::Message::RatingChosen {
                    tracks: vec![id],
                    rating,
                }))
            },
        )
        .role(AccessibilityRole::MenuItemRadio)
        .h(px(height))
    };
    let stars = Rating::ALL.map(|rating| {
        let label = match rating.stars() {
            1 => "1 Star",
            2 => "2 Stars",
            3 => "3 Stars",
            4 => "4 Stars",
            _ => "5 Stars",
        };
        choice(label, Some(rating)).into_element()
    });
    let given = columns::stars(move || chosen.get(), move || theme().muted_foreground);
    menu_submenu_showing("Rating", height, given)
        .children(stars)
        .child(menu_divider())
        .child(choice("No Rating", None))
}
