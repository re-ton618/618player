//! The phone's Playlists tab, in two pages (`super::pages`): the
//! playlists, each its name in full over how many tracks it holds; then
//! the one chosen, its artwork beside its name, the figures of what it
//! holds in a row of cells, over its tracks.

use nsh_base::theme;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use super::pages::{back_bar, index_row, Pages, BAR_HEIGHT};
use crate::app::listing::Listing;
use crate::app::playlists::{Message as PlaylistsMessage, Summary};
use crate::app::store::{store, Store};
use crate::app::tabs::Kind;
use crate::app::view::{
    add_menu, confirm_delete, kind_tag, no_songs, smart_rows, total_duration, track_count,
    track_list, year_span, EXPORT,
};
use crate::app::Message;
use crate::theme as tokens;
use crate::ui::{bar_menu, caption, chrome_glyph, menu_row, strip, subject_menu};
use crate::ui::{Icon, Tone};

const KIND: Kind = Kind::Playlists;
/// The index's title: inset as its rows are, and its tag.
const TITLE_PADDING: f32 = 16.0;
const TAG_TEXT_SIZE: f32 = 10.0;
const TAG_LETTER_SPACING: f32 = 0.8;
/// Icons in the bars: the + of the index and the ⋯ of the page.
const ICON_SIZE: f32 = 18.0;
const MENU_ROW_HEIGHT: f32 = 44.0;
/// The header: the artwork square, its right line outside; the block
/// beside it inset 16 across and 14 down, the name in up to three lines.
const ARTWORK_SIZE: f32 = 128.0;
const HEADER_PADDING_X: f32 = 16.0;
const HEADER_PADDING_Y: f32 = 14.0;
const HEADER_GAP: f32 = 6.0;
const NAME_TEXT_SIZE: f32 = 20.0;
const NAME_LINES: u32 = 3;
const PLACEHOLDER_TEXT_SIZE: f32 = 12.0;
/// A figure: a cell this tall inside the row's bottom line, its tag over
/// its value, inset as the header is.
const FIGURE_HEIGHT: f32 = 60.0;
const FIGURE_GAP: f32 = 4.0;
const FIGURE_TEXT_SIZE: f32 = 15.0;

/// A playlist of the index: what its row shows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Entry {
    id: i64,
    name: SharedString,
    count: usize,
    /// It fills itself.
    smart: bool,
}

/// The Playlists tab: its page while it shows one and there is one to
/// show, else its index.
pub(super) fn playlists(pages: Pages) -> impl IntoElement {
    let store = store();
    let any = store.select(|model| !model.playlists.list().is_empty());
    view().flex_1().min_h(px(0.0)).child(dynamic(move || {
        if any.get() && pages.shows_page(KIND) {
            playlist(store, pages).into_element()
        } else {
            index(store, pages).into_element()
        }
    }))
}

/// A strip with the stack's line under it.
fn line(strip: View) -> View {
    strip.border_b_1().border_color(move || theme().border)
}

/// The index: its title, whose cell adds a playlist, over the playlists,
/// which scroll.
fn index(store: Store, pages: Pages) -> View {
    let border = move || theme().border;
    let entries = store.select(|model| {
        model
            .playlists
            .list()
            .iter()
            .map(|playlist| Entry {
                id: playlist.id,
                name: playlist.name.clone().into(),
                count: playlist.tracks.len(),
                smart: playlist.smart.is_some(),
            })
            .collect::<Vec<_>>()
    });
    let any = computed(move || entries.with(|entries| !entries.is_empty()));

    let title = view()
        .w_full()
        .h(px(BAR_HEIGHT + 1.0))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_b_1()
        .border_color(border)
        .role(AccessibilityRole::Header)
        .label("Playlists")
        .child(
            view()
                .flex_1()
                .h_full()
                .px(px(TITLE_PADDING))
                .justify_center()
                .child(
                    caption("PLAYLISTS", TAG_TEXT_SIZE)
                        .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            add_menu(
                store,
                chrome_glyph(Icon::Add, ICON_SIZE, "Add playlist", Tone::Quiet)
                    .w(px(BAR_HEIGHT))
                    .h(px(BAR_HEIGHT))
                    .border_l_1()
                    .border_color(border),
                MENU_ROW_HEIGHT,
            ),
        );

    view()
        .flex_1()
        .min_h(px(0.0))
        .child(title)
        .child(dynamic(move || {
            if !any.get() {
                return line(strip(
                    "No playlists yet. Press + to make or import one, or hold a track and choose Add to Playlist.",
                ))
                .into_element();
            }
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .child(
                    view()
                        .w_full()
                        .role(AccessibilityRole::List)
                        .label("Playlists")
                        .child(each(
                            entries,
                            |entry: &Entry| entry.clone(),
                            move |entry, _| row(store, pages, entry.get_untracked()),
                        )),
                )
                .into_element()
        }))
}

/// A playlist of the index: a press opens it; held, its menu renames,
/// exports or deletes it.
fn row(store: Store, pages: Pages, entry: Entry) -> impl IntoElement {
    let Entry { id, name, count, smart } = entry;
    let held = match count {
        1 => "1 track".to_owned(),
        count => format!("{count} tracks"),
    };
    let held = if smart { format!("Smart playlist \u{b7} {held}") } else { held };
    let open = index_row(name.clone(), held.into(), move || {
        store.dispatch(Message::PlaylistChosen(id));
        pages.open(KIND);
    });

    subject_menu(open, move |menu| {
        let name = name.clone();
        menu.child(smart_rows(store, move || Some(id), MENU_ROW_HEIGHT))
            .child(
                menu_row("Rename\u{2026}", move || {
                    store.dispatch(Message::RenamePlaylistPressed(id));
                })
                .h(px(MENU_ROW_HEIGHT)),
            )
            .child(
                menu_row(EXPORT, move || {
                    store.dispatch(Message::Playlists(PlaylistsMessage::ExportPressed(id)));
                })
                .h(px(MENU_ROW_HEIGHT)),
            )
            .child(
                menu_row("Delete\u{2026}", move || {
                    confirm_delete(store, id, name.clone(), || ());
                })
                .h(px(MENU_ROW_HEIGHT)),
            )
    })
}

/// The chosen playlist's page: the bar back to the index, whose ⋯ renames,
/// exports or deletes it, over its header and its tracks.
fn playlist(store: Store, pages: Pages) -> View {
    let border = move || theme().border;
    let chosen = store.select(|model| {
        model
            .playlists
            .chosen()
            .map(|playlist| (playlist.id, SharedString::from(playlist.name.clone())))
    });
    // Which one it is, too: each says why it is empty.
    let empty = store.select(|model| {
        let empty = model.playlists.chosen().filter(|playlist| playlist.tracks.is_empty());
        empty.map(|playlist| (playlist.id, playlist.smart.clone()))
    });

    let menu = bar_menu(
        chrome_glyph(Icon::More, ICON_SIZE, "Playlist menu", Tone::Quiet)
            .w(px(BAR_HEIGHT))
            .h(px(BAR_HEIGHT))
            .border_l_1()
            .border_color(border),
    )
    .child(smart_rows(
        store,
        move || chosen.get().map(|(id, _)| id),
        MENU_ROW_HEIGHT,
    ))
    .child(
        menu_row("Rename\u{2026}", move || {
            if let Some((id, _)) = chosen.get_untracked() {
                store.dispatch(Message::RenamePlaylistPressed(id));
            }
        })
        .h(px(MENU_ROW_HEIGHT)),
    )
    .child(
        menu_row(EXPORT, move || {
            if let Some((id, _)) = chosen.get_untracked() {
                store.dispatch(Message::Playlists(PlaylistsMessage::ExportPressed(id)));
            }
        })
        .h(px(MENU_ROW_HEIGHT)),
    )
    .child(
        menu_row("Delete\u{2026}", move || {
            if let Some((id, name)) = chosen.get_untracked() {
                confirm_delete(store, id, name, move || {
                    pages.back(KIND);
                });
            }
        })
        .h(px(MENU_ROW_HEIGHT)),
    );

    view()
        .flex_1()
        .min_h(px(0.0))
        .child(back_bar(pages, KIND, "Playlists").child(menu))
        .child(header(store))
        .child(dynamic(move || {
            if empty.with(Option::is_some) {
                line(no_songs(
                    store,
                    "This playlist is empty. Hold a track and choose Add to Playlist to put it here.",
                ))
                .into_element()
            } else {
                track_list(Listing::Playlist).into_element()
            }
        }))
}

/// The artwork of the playlist's first track beside its name, over the
/// row of what it holds: how many tracks, the years they span and how long
/// they play. Each with its bottom line.
fn header(store: Store) -> View {
    let border = move || theme().border;
    let summary = store.select(|model| model.playlist_summary());
    let artwork = store.select(|model| model.playlists.art().cloned().unwrap_or_default());
    let shown = computed(move || artwork.with(|uri| !uri.is_empty()));
    let read = move |of: fn(&Summary) -> SharedString| {
        move || summary.with(|summary| summary.as_ref().map(of).unwrap_or_default())
    };

    let art = view()
        .w(px(ARTWORK_SIZE + 1.0))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .border_r_1()
        .border_color(border)
        .child(
            when(shown, move || {
                image(move || ImageSrc::from(artwork.get()))
                    .w(px(ARTWORK_SIZE))
                    .h(px(ARTWORK_SIZE))
                    .object_fit(ResizeMode::Cover)
                    .label("Playlist artwork")
                    .into_element()
            })
            .otherwise(move || {
                text("No artwork")
                    .text_size(px(PLACEHOLDER_TEXT_SIZE))
                    .text_color(tokens::text_faint)
                    .into_element()
            }),
        );
    let identity = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .px(px(HEADER_PADDING_X))
        .py(px(HEADER_PADDING_Y))
        .gap(px(HEADER_GAP))
        .justify_center()
        .selectable(true)
        .child(tag(kind_tag(store)))
        .child(
            text(read(|summary| summary.name.clone()))
                .text_size(px(NAME_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .number_of_lines(NAME_LINES)
                .text_color(move || theme().foreground),
        );
    let figures = view()
        .w_full()
        .h(px(FIGURE_HEIGHT + 1.0))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .child(figure(
            "TRACKS",
            read(|summary| track_count(summary).into()),
        ))
        .child(
            figure("YEARS", read(|summary| year_span(summary).into()))
                .border_l_1()
                .border_color(border),
        )
        .child(
            figure(
                "DURATION",
                read(|summary| total_duration(summary.duration_ms).into()),
            )
            .border_l_1()
            .border_color(border),
        );

    view()
        .w_full()
        .flex_shrink_0()
        .child(
            view()
                .w_full()
                .h(px(ARTWORK_SIZE + 1.0))
                .flex_row()
                .border_b_1()
                .border_color(border)
                .child(art)
                .child(identity),
        )
        .child(figures)
}

/// A spaced, semibold tag, muted.
fn tag(label: impl IntoReactive<SharedString>) -> Text {
    caption(label, TAG_TEXT_SIZE)
        .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
        .text_color(move || theme().muted_foreground)
}

/// A figure of the header, one of a row of equal cells: its tag over it.
fn figure(label: &'static str, value: impl Fn() -> SharedString + 'static) -> View {
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .px(px(HEADER_PADDING_X))
        .gap(px(FIGURE_GAP))
        .justify_center()
        .role(AccessibilityRole::Text)
        .child(tag(label))
        .child(
            text(value)
                .text_size(px(FIGURE_TEXT_SIZE))
                .number_of_lines(1)
                .tabular_nums()
                .text_color(move || theme().foreground),
        )
}
