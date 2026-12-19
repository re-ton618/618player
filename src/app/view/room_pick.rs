//! What a room's guest picks from to ask its host to queue something,
//! over the window as an open album is: a track of its own library, listed
//! as the library is under a search of its own, or one of its playlists.
//! A press picks, and closes it: nothing is asked twice. Escape, a press
//! outside it and its close cell close it with nothing picked.

use nsh_base::{button, dialog, input, theme};
use nsh_core::prelude::*;

use super::track_list::track_list;
use super::BAR_ICON_SIZE;
use crate::app::listing::Listing;
use crate::app::room::{Message as RoomMessage, Picking};
use crate::app::store::{store, Store};
use crate::app::Message;
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{caption, chrome_button, strip, Icon, Tone};

const SONG_TITLE: &str = "Choose a song to have the host queue";
const PLAYLIST_TITLE: &str = "Choose a playlist to share with the host";
/// The panel a track is picked from: at most this wide and this tall, and
/// clear of the window's edges by its margin (less in a window as narrow
/// as a phone's).
const PANEL_MAX_WIDTH: f32 = 920.0;
const PANEL_MAX_HEIGHT: f32 = 720.0;
const PANEL_MARGIN: f32 = 32.0;
const NARROW_PANEL_MARGIN: f32 = 8.0;
/// A window narrower than this has no room for the search beside the
/// title: it goes under it.
const NARROW_WINDOW: f32 = 600.0;
/// The panel a playlist is picked from: at most this wide.
const LIST_MAX_WIDTH: f32 = 420.0;
/// What the window shows through the backdrop.
const BACKDROP_OPACITY: f32 = 0.6;
/// A row of the header under its bottom line: the title's, and the
/// search's where it has one of its own.
const HEADER_HEIGHT: f32 = 40.0;
const HEADER_PADDING: f32 = 12.0;
const TITLE_TEXT_SIZE: f32 = 12.0;
/// The search cell beside the title, its right edge included; its inset,
/// and the room between its icon and its field.
const SEARCH_WIDTH: f32 = 300.0;
const SEARCH_PADDING: f32 = 10.0;
const SEARCH_ICON_GAP: f32 = 6.0;
const SEARCH_TEXT_SIZE: f32 = 12.0;
const SEARCH_LENGTH: u32 = 200;
/// A playlist's row under its bottom line, as tall as a finger presses.
const ROW_HEIGHT: f32 = 44.0;
const ROW_PADDING: f32 = 12.0;
const ROW_GAP: f32 = 12.0;
const ROW_TEXT_SIZE: f32 = 12.0;
const COUNT_TEXT_SIZE: f32 = 11.0;

/// What a track is picked from, while the model has it open.
pub(in crate::app) fn pick_song() -> impl IntoElement {
    let store = store();
    let open = store.select(|model| model.room.picking() == Some(Picking::Song));
    when(open, move || songs(store))
}

/// What a playlist is picked from, while the model has it open.
pub(in crate::app) fn pick_playlist() -> impl IntoElement {
    let store = store();
    let open = store.select(|model| model.room.picking() == Some(Picking::Playlist));
    when(open, move || playlists(store))
}

fn close(store: Store) -> impl Fn() + Copy + 'static {
    move || store.dispatch(Message::Room(RoomMessage::PickClosed))
}

/// How far a panel stays from the edges of a window this wide.
fn margin(width: f32) -> f32 {
    if width < NARROW_WINDOW {
        NARROW_PANEL_MARGIN
    } else {
        PANEL_MARGIN
    }
}

/// The library over the window, to pick a track from: its header, the
/// search at its left edge, the title and the cell that closes it, over
/// the tracks, listed as the library's are. In a narrow window the search
/// is a row of its own under the title. The panel is as tall as the
/// window has room for: a library is longer than any.
fn songs(store: Store) -> impl IntoElement {
    let border = move || theme().border;
    // The room the window has, once it is laid out.
    let room = signal((0.0f32, 0.0f32));
    let narrow = computed(move || {
        let (width, _) = room.get();
        width > 0.0 && width < NARROW_WINDOW
    });
    let width = computed(move || {
        let (room, _) = room.get();
        if room <= 0.0 {
            return PANEL_MAX_WIDTH;
        }
        (room - 2.0 * margin(room)).clamp(0.0, PANEL_MAX_WIDTH)
    });
    let height = computed(move || {
        let (across, room) = room.get();
        if room <= 0.0 {
            return PANEL_MAX_HEIGHT;
        }
        (room - 2.0 * margin(across)).clamp(0.0, PANEL_MAX_HEIGHT)
    });

    let query = store.select(|model| model.room.pick_query().to_owned());
    let search = move || {
        let field = input()
            .value(query)
            .on_change(move |text: &str| {
                store.dispatch(Message::Room(RoomMessage::PickSearched(text.to_owned())));
            })
            .auto_focus(true)
            .max_length(SEARCH_LENGTH)
            .placeholder("Search tracks, artists, albums")
            .placeholder_color(|| color(tokens::text_faint()))
            .caret_color(|| color(theme().primary))
            .selection_color(|| color(theme().popover).blend(color(theme().primary.opacity(0.35))))
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(SEARCH_TEXT_SIZE))
            .text_color(move || theme().foreground);
        view()
            .h_full()
            .flex_row()
            .items_center()
            .gap(px(SEARCH_ICON_GAP))
            .px(px(SEARCH_PADDING))
            .focus_within(|s| s.bg(move || theme().popover))
            .child(
                Icon::Search
                    .view(BAR_ICON_SIZE)
                    .text_color(tokens::text_faint),
            )
            .child(field)
    };
    let header = dynamic(move || {
        if narrow.get() {
            view()
                .w_full()
                .flex_shrink_0()
                .child(bar().child(titled(SONG_TITLE)).child(closing(store)))
                .child(bar().child(search().flex_1().min_w(px(0.0))))
                .into_element()
        } else {
            let search = search()
                .w(px(SEARCH_WIDTH))
                .flex_shrink_0()
                .border_r_1()
                .border_color(border);
            bar()
                .child(search)
                .child(titled(SONG_TITLE))
                .child(closing(store))
                .into_element()
        }
    });
    let none = store.select(|model| model.rows(Listing::Request).is_empty());
    let tracks = dynamic(move || {
        if none.get() {
            strip("No track of your library matches.").into_element()
        } else {
            track_list(Listing::Request).into_element()
        }
    });

    let panel = view()
        .w(move || px(width.get()))
        .h(move || px(height.get()))
        .bg(move || theme().background)
        .border_1()
        .border_color(border)
        .child(header)
        .child(tracks);
    over(store, SONG_TITLE, room, panel)
}

/// This player's playlists over the window, to pick one from: the title
/// and the cell that closes it over a row a playlist, its name and how
/// many tracks it holds. The panel is as tall as its rows need and no
/// taller than the window has room for.
fn playlists(store: Store) -> impl IntoElement {
    let border = move || theme().border;
    let room = signal((0.0f32, 0.0f32));
    let width = computed(move || {
        let (room, _) = room.get();
        if room <= 0.0 {
            return LIST_MAX_WIDTH;
        }
        (room - 2.0 * margin(room)).clamp(0.0, LIST_MAX_WIDTH)
    });
    let height = computed(move || {
        let (across, room) = room.get();
        if room <= 0.0 {
            return PANEL_MAX_HEIGHT;
        }
        (room - 2.0 * margin(across)).clamp(0.0, PANEL_MAX_HEIGHT)
    });
    let entries = store.select(|model| {
        model
            .playlists
            .list()
            .iter()
            .map(|playlist| (playlist.id, playlist.name.clone(), playlist.tracks.len()))
            .collect::<Vec<_>>()
    });
    let rows = dynamic(move || {
        let entries = entries.get();
        if entries.is_empty() {
            return strip("You have no playlists yet.").into_element();
        }
        entries
            .into_iter()
            .fold(view().w_full(), |list, (id, name, count)| {
                list.child(playlist_row(store, id, name, count))
            })
            .into_element()
    });

    let panel = view()
        .w(move || px(width.get()))
        .max_h(move || px(height.get()))
        .bg(move || theme().background)
        .border_1()
        .border_color(border)
        .child(bar().child(titled(PLAYLIST_TITLE)).child(closing(store)))
        .child(
            scroll()
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .child(rows),
        );
    over(store, PLAYLIST_TITLE, room, panel)
}

/// A playlist to pick: its name, and at the row's end how many tracks it
/// holds. A press asks the host to queue it.
fn playlist_row(store: Store, id: i64, name: String, count: usize) -> impl IntoElement {
    button()
        .group()
        .w_full()
        .h(px(ROW_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(ROW_GAP))
        .px(px(ROW_PADDING))
        .border_b_1()
        .border_color(move || theme().border)
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .accessibility_label(format!("{name}, {}", holds(count)))
        .on_press(move || {
            store.dispatch(Message::Room(RoomMessage::PlaylistPicked(id)));
        })
        .child(
            text(name)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(ROW_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .child(
            text(holds(count))
                .text_size(px(COUNT_TEXT_SIZE))
                .number_of_lines(1)
                .tabular_nums()
                .text_color(move || theme().muted_foreground),
        )
}

/// How many tracks a playlist holds, as its row says it.
fn holds(count: usize) -> String {
    match count {
        1 => "1 track".to_owned(),
        count => format!("{count} tracks"),
    }
}

/// A row of a panel's header, on `card` with its bottom line; the caller
/// adds its cells.
fn bar() -> View {
    view()
        .w_full()
        .h(px(HEADER_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_b_1()
        .border_color(move || theme().border)
}

/// What a panel is for: it fills what its row has left.
fn titled(says: &'static str) -> View {
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .px(px(HEADER_PADDING))
        .justify_center()
        .role(AccessibilityRole::Header)
        .label(says)
        .child(caption(says, TITLE_TEXT_SIZE).text_color(move || theme().foreground))
}

/// The cell that closes a panel with nothing picked: square, at its
/// header's end.
fn closing(store: Store) -> impl IntoElement {
    chrome_button(
        Icon::Close,
        BAR_ICON_SIZE,
        "Close",
        Tone::Danger,
        close(store),
    )
    .w(px(HEADER_HEIGHT))
    .border_l_1()
    .border_color(move || theme().border)
}

/// `panel` in the window's middle, over a backdrop: Escape and a press
/// outside it close it. `room` is told the room the window has, once it
/// is laid out; `label` names the dialog.
fn over(
    store: Store,
    label: &'static str,
    room: Signal<(f32, f32)>,
    panel: View,
) -> impl IntoElement {
    let close = close(store);
    dialog()
        .animation(ModalAnimation::Fade)
        .label(label)
        .on_cancel(close)
        .child(
            view()
                .flex_1()
                .w_full()
                .h_full()
                .items_center()
                .justify_center()
                .on_layout(move |frame: &Bounds<Points>| {
                    room.set((frame.size.width.0, frame.size.height.0));
                })
                .child(
                    button()
                        .absolute()
                        .top(px(0.0))
                        .bottom(px(0.0))
                        .left(px(0.0))
                        .right(px(0.0))
                        .bg(move || theme().background.opacity(BACKDROP_OPACITY))
                        .accessibility_label("Close")
                        .on_press(close),
                )
                .child(panel),
        )
}
