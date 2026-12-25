//! The queue in one column, where its columns have no room side by side: a
//! phone's Queue tab, and a computer's in a narrow pane. How much is queued
//! and the cell that clears it, over a row a song: its cover, its name over
//! who it is by (and, in a room, which guest asked for it), and the cells
//! that move it and take it out.

use nsh_base::theme;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use super::queue_list::{opens_at_current, EMPTY};
use super::selected;
use super::track_menu::track_menu;
use crate::app::lists::Density;
use crate::app::selection::{Item, Message as SelectionMessage, Place, Press};
use crate::app::store::Store;
use crate::app::thumbnails::Source;
use crate::app::{Layout, Message, Model};
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{caption, chrome_button, hint, list, put_keyboard_away, strip, Icon, Tone};

/// How large its parts are: as a finger presses them, or a pointer.
#[derive(Debug, Clone, Copy)]
struct Look {
    /// The title over the rows, and the cell that clears them, square to
    /// it.
    title: f32,
    title_padding: f32,
    /// A row's cover, square to a row at the usual text size, which is no
    /// lower.
    cover: f32,
    name: f32,
    byline: f32,
    /// A cell that moves a row or takes it out.
    action: f32,
}

impl Look {
    const TOUCHED: Self = Self {
        title: 48.0,
        title_padding: 16.0,
        cover: 56.0,
        name: 14.0,
        byline: 12.0,
        action: 40.0,
    };
    const POINTED: Self = Self {
        title: 28.0,
        title_padding: 10.0,
        cover: 42.0,
        name: 12.0,
        byline: 11.0,
        action: 32.0,
    };

    fn current() -> Self {
        match Layout::current() {
            Layout::Mobile => Self::TOUCHED,
            Layout::Desktop => Self::POINTED,
        }
    }

    /// Whether a pane `room` wide has the cells that move a row beside its
    /// name: while that keeps half of the row. The cell that takes a row
    /// out is always there.
    fn moves(self, room: f32) -> bool {
        self.name_width(room, 3.0) >= room / 2.0
    }

    /// What a row's name has beside `actions` cells.
    fn name_width(self, room: f32, actions: f32) -> f32 {
        room - self.cover - 2.0 * NAMES_PADDING - actions * self.action
    }
}

const TAG_TEXT_SIZE: f32 = 10.0;
const TAG_LETTER_SPACING: f32 = 0.8;
const ACTION_ICON_SIZE: f32 = 12.0;
const ROW_PADDING_Y: f32 = 5.0;
const NAMES_PADDING: f32 = 10.0;
const LINE_GAP: f32 = 2.0;

/// What a row shows of its entry.
#[derive(Debug, Clone, PartialEq, Default)]
struct Row {
    key: u64,
    index: usize,
    title: SharedString,
    /// Who it is by, and which guest of the room asked for it.
    byline: SharedString,
    /// The entry that plays, or would.
    current: bool,
    /// The library knows its track.
    known: bool,
    /// Its file is there: it will be played rather than stepped over.
    present: bool,
}

impl Row {
    fn of(model: &Model, index: usize) -> Option<Self> {
        let (entry, track, current) = model.queued_track(index)?;
        let artist = track.and_then(|track| track.artist.clone());
        let adder = model.room.added(entry.key).map(|by| format!("Added by {by}"));
        let byline = [artist, adder].into_iter().flatten().collect::<Vec<_>>();
        Some(Self {
            key: entry.key,
            index,
            // A track the library does not know has no name to show.
            title: track
                .map_or_else(|| "Unknown track".to_owned(), |track| track.title.clone())
                .into(),
            byline: byline.join(" \u{b7} ").into(),
            current,
            known: track.is_some(),
            present: track.is_some_and(|track| track.present),
        })
    }
}

/// The queue in a pane `width` wide.
pub(super) fn stack(store: Store, width: Signal<f32>) -> View {
    let look = Look::current();
    let count = store.select(|model| model.queue.entries().len());
    let empty = computed(move || count.get() == 0);
    let covers = store.select(|model| model.list_preferences.density == Density::Detailed);
    // A phone has no other way to move a song.
    let phone = Layout::current() == Layout::Mobile;
    let moves = computed(move || phone || look.moves(width.get()));

    view()
        .flex_1()
        .min_h(px(0.0))
        .child(title(store, look, count))
        .child(when(empty, move || {
            strip(EMPTY).border_b_1().border_color(move || theme().border)
        }))
        // Rows without covers are other rows.
        .child(dynamic(move || {
            let covers = covers.get();
            untracked(move || {
                let list = list(move || count.get(), move |at| row(store, look, covers, moves, at));
                opens_at_current(store, list)
                    .estimated_item_size(px(look.cover + CHROME_BORDER_WIDTH))
                    .flex_1()
                    .into_element()
            })
        }))
}

/// "12 SONGS" on `card` with its bottom line, and the cell that clears
/// them; while rows are selected, how many, and what ends that.
fn title(store: Store, look: Look, count: Memo<usize>) -> View {
    let border = move || theme().border;
    let queued = move || {
        SharedString::from(match count.get() {
            0 => "QUEUE".to_owned(),
            1 => "1 SONG".to_owned(),
            count => format!("{count} SONGS"),
        })
    };
    let clear = when(move || count.get() > 0, move || {
        chrome_button(
            Icon::Close,
            ACTION_ICON_SIZE,
            "Clear queue",
            Tone::Danger,
            move || store.dispatch(Message::QueueClearPressed),
        )
        .w(px(look.title))
        .border_l_1()
        .border_color(border)
    });
    view()
        .w_full()
        .h(px(look.title + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_b_1()
        .border_color(border)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(look.title_padding))
                .justify_center()
                .role(AccessibilityRole::Header)
                .child(
                    caption(queued, TAG_TEXT_SIZE)
                        .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(clear)
        .children(selected::count(store, Place::Queue).map(|count| {
            view().h_full().justify_center().pr(px(look.title_padding)).child(count)
        }))
        .children(selected::done(store, Place::Queue))
}

/// A row: it shows whichever entry it is given. The current one is `card`
/// with its name in the accent; one whose file is gone is faint. A press
/// plays it, or selects it while rows are; held, its menu opens.
fn row(
    store: Store,
    look: Look,
    covers: bool,
    moves: Memo<bool>,
    at: Position,
) -> impl IntoElement {
    let border = move || theme().border;
    let row = store.select(move |model| Row::of(model, at.index()));
    let place = move || row.with_untracked(|row| row.as_ref().map(|row| (row.key, row.index)));
    // One of a track the library does not know cannot be acted on.
    let item = move || {
        row.with(|row| {
            let known = row.as_ref().filter(|row| row.known);
            known.map(|row| Item::Queued(row.key))
        })
    };
    let is_selected = selected::is_selected(store, item);
    let current = move || row.with(|row| row.as_ref().is_some_and(|row| row.current));
    let present = move || row.with(|row| row.as_ref().is_none_or(|row| row.present));
    let read = move |of: fn(&Row) -> SharedString| {
        move || row.with(|row| row.as_ref().map(of).unwrap_or_default())
    };

    // The whole of what a narrow pane cuts.
    let whole = computed(move || {
        row.with(|row| {
            let row = row.as_ref();
            row.map(|row| match &*row.byline {
                "" => row.title.clone(),
                byline => format!("{} \u{2014} {byline}", row.title).into(),
            })
            .unwrap_or_default()
        })
    });

    let cover = covers.then(|| {
        let cover = store.cover(store.select(move |model| {
            let (_, track, _) = model.queued_track(at.index())?;
            track.map(Source::of)
        }));
        let shown = computed(move || cover.with(Option::is_some));
        view().w(px(look.cover)).flex_shrink_0().child(when(shown, move || {
            image(move || cover.get().unwrap_or_else(|| ImageSrc::from("")))
                .w(px(look.cover))
                .flex_1()
                .object_fit(ResizeMode::Cover)
        }))
    });
    let byline = read(|row| row.byline.clone());
    let bylined = computed(move || !byline().is_empty());
    let names = view()
        .flex_1()
        .min_w(px(0.0))
        .justify_center()
        .gap(px(LINE_GAP))
        .px(px(NAMES_PADDING))
        .py(px(ROW_PADDING_Y))
        .child(
            text(read(|row| row.title.clone()))
                .text_size(px(look.name))
                .number_of_lines(1)
                .text_color(move || {
                    if !present() {
                        tokens::text_faint()
                    } else if current() {
                        theme().primary
                    } else {
                        theme().foreground
                    }
                }),
        )
        .child(when(bylined, move || {
            text(byline)
                .text_size(px(look.byline))
                .number_of_lines(1)
                .text_color(move || {
                    if present() {
                        theme().muted_foreground
                    } else {
                        tokens::text_faint()
                    }
                })
        }));
    let entry = view()
        .role(AccessibilityRole::Button)
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .transition_colors()
        .hover(move |s| {
            s.bg(move || {
                if is_selected.get() {
                    selected::ground(false)
                } else {
                    theme().card
                }
            })
        })
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .tooltip(hint(move || whole.get()))
        .active(|s| s.bg(move || theme().border))
        .accessibility_state(move || AccessibilityState {
            selected: is_selected.get(),
            ..AccessibilityState::default()
        })
        .on_press(move |event: &PressEvent| {
            if let Some((key, _)) = place() {
                put_keyboard_away();
                store.dispatch(Message::Selection(SelectionMessage::Pressed(
                    Item::Queued(key),
                    Press::with(event),
                )));
            }
        })
        .children(cover)
        .child(names);

    let action = move |icon, label, tone, message: fn(u64, usize) -> Message| {
        chrome_button(icon, ACTION_ICON_SIZE, label, tone, move || {
            if let Some((key, index)) = place() {
                store.dispatch(message(key, index));
            }
        })
        .h(Length::Auto)
        .w(px(look.action))
        .border_l_1()
        .border_color(border)
    };
    let line = view()
        .w_full()
        .min_h(px(look.cover + CHROME_BORDER_WIDTH))
        .flex_row()
        .border_b_1()
        .border_color(border)
        .style_when(current, |s| s.bg(move || theme().card))
        .style_when(move || is_selected.get(), |s| s.bg(move || selected::ground(false)))
        .child(entry)
        .child(when(moves, move || {
            [
                action(
                    Icon::SortAscending,
                    "Move up",
                    Tone::Quiet,
                    |key, index| Message::QueueMovePressed {
                        key,
                        to: index.saturating_sub(1),
                    },
                ),
                action(
                    Icon::SortDescending,
                    "Move down",
                    Tone::Quiet,
                    |key, index| Message::QueueMovePressed { key, to: index + 1 },
                ),
            ]
        }))
        .child(action(
            Icon::Close,
            "Remove from queue",
            Tone::Danger,
            |key, _| Message::QueueRemovePressed(key),
        ));
    track_menu(line, store, item)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::listing::Listing;
    use crate::app::update;
    use crate::library::{test_track, LibraryEvent};

    #[test]
    fn a_row_names_its_song_and_who_it_is_by_and_says_when_its_file_is_gone() {
        let mut app = Model::default();
        let mut songs: Vec<_> = (1..=2)
            .map(|id| test_track(id, format!("/music/{id}.flac").into(), None))
            .collect();
        songs[0].artist = Some("Adele".to_owned());
        let told = |app: &mut Model, songs| {
            let _ = update(app, Message::LibraryEvent(LibraryEvent::Changed(songs)));
        };
        told(&mut app, songs.clone());
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let _ = update(&mut app, Message::AddToQueuePressed(vec![1, 2]));
        songs[1].present = false;
        told(&mut app, songs);

        let count = app.queue.entries().len();
        let rows: Vec<Row> = (0..count).filter_map(|at| Row::of(&app, at)).collect();
        let named = |title: &str| rows.iter().find(|row| &*row.title == title).unwrap();
        assert_eq!(&*named("Track 001").byline, "Adele");
        assert!(named("Track 001").present);
        assert_eq!(&*named("Track 002").byline, "");
        assert!(!named("Track 002").present);
        assert_eq!(rows.iter().filter(|row| row.current).count(), 1);
        assert_eq!(Row::of(&app, count), None);
    }

    #[test]
    fn a_songs_name_is_readable_however_narrow_the_pane() {
        // A phone's has half its row beside every cell.
        assert!(Look::TOUCHED.moves(398.0));
        // A computer's gives up the cells that move a row for it.
        let look = Look::POINTED;
        assert!(look.moves(330.0));
        assert!(!look.moves(300.0));
        assert!(look.name_width(230.0, 1.0) >= 230.0 / 2.0);
    }
}
