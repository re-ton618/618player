//! The Mornye tab: one piece, as the forms that fetch are in the 618 apps.
//! Its first row takes a search or a link; under it, what is being asked,
//! then a row for each track Mornye is fetching (its cover once there is
//! one, its name over who it is by, and how far it is, which becomes the
//! cells that open the library and play it), then what a search
//! found, each with the cell that has Mornye fetch it. Mornye does the
//! fetching: this tab asks and watches.

use nsh_base::{ButtonElement, button, input, theme};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use crate::app::Message;
use crate::app::mornye::{Shown, is_link};
use crate::app::settings_tab::Category;
use crate::app::store::{Store, store};
use crate::app::tabs::{Kind, Message as TabMessage};
use crate::app::thumbnails::Source;
use crate::platform::mornye::{Found, Stage};
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{self, hint};

/// The piece: at most this wide, with this much around it.
const PIECE_MAX_WIDTH: f32 = 520.0;
const PIECE_MARGIN: f32 = 16.0;
/// A trailing cell (`Search`, `Fetch`, `Play`), and what tells how far a
/// track is: as wide as the two cells it becomes.
const ACTION_WIDTH: f32 = 60.0;
const STAGE_WIDTH: f32 = 2.0 * ACTION_WIDTH;
const CELL_PADDING: f32 = 10.0;
const TEXT_SIZE: f32 = 11.0;
/// A track's row under its top line, the field's row, which is as tall,
/// and the cover that is square to a track's.
const TRACK_HEIGHT: f32 = 44.0;
/// A track's name and who it is by, as the playback bar writes them.
const TITLE_TEXT_SIZE: f32 = 12.0;
const BYLINE_TEXT_SIZE: f32 = 11.0;
const NAMES_GAP: f32 = 2.0;
/// The fill of a row as far as its track is: 10% of the accent.
const PROGRESS_TINT: f32 = 0.1;
const ENTRY_LENGTH: u32 = 2048;

/// The Mornye tab: the piece, across the top of the tab's middle; the tab
/// scrolls when it has more rows than room.
pub(super) fn mornye() -> impl IntoElement {
    let store = store();
    let paired = store.select(|model| model.mornye.paired().is_some());
    let piece = view()
        .w_full()
        .max_w(px(PIECE_MAX_WIDTH))
        .bg(move || theme().card)
        .border_1()
        .border_color(move || theme().border)
        .child(dynamic(move || {
            if paired.get() {
                manager(store).into_element()
            } else {
                unpaired(store).into_element()
            }
        }));

    scroll().flex_1().min_h(px(0.0)).child(
        view()
            .w_full()
            .items_center()
            .p(px(PIECE_MARGIN))
            .child(piece),
    )
}

/// No Mornye is paired with: what one is for, and the row that opens the
/// settings that pair with one (a phone pairs with none).
fn unpaired(store: Store) -> View {
    let said = if cfg!(target_os = "android") {
        "Mornye fetches music on a computer, where 618 Player pairs with it."
    } else {
        "Mornye fetches music; this tab asks it to, and shows how far it is. Pair with the \
         Mornye on a computer first, in Settings, Library."
    };
    let piece = view().w_full().child(ui::strip(said));
    if cfg!(target_os = "android") {
        return piece;
    }
    piece.child(
        row(ui::ROW_HEIGHT).child(
            action("Open Settings", true, move || {
                store.dispatch(Message::SettingsCategoryPressed(Category::Library));
                store.dispatch(Message::Tabs(TabMessage::Open(Kind::Settings)));
            })
            .flex_1()
            .h_full(),
        ),
    )
}

/// Paired: the field and its cell, what is being asked, what Mornye
/// fetches, and what the last search found.
fn manager(store: Store) -> View {
    let busy = store.select(|model| model.mornye.busy());
    let typed = signal(String::new());
    let unready = computed(move || busy.get() || typed.with(|typed| typed.trim().is_empty()));
    let enter = move || {
        if !unready.get_untracked() {
            let entered = typed.get_untracked();
            // A link is Mornye's from here on; what was searched for stays,
            // over what it found.
            if is_link(entered.trim()) {
                typed.set(String::new());
            }
            store.dispatch(Message::MornyeEntered(entered));
        }
    };

    let field = input()
        .value(typed)
        .on_change(move |text: &str| typed.set(text.to_owned()))
        .on_submit(move |_: &str| enter())
        .auto_focus(true)
        .select_text_on_focus(true)
        .max_length(ENTRY_LENGTH)
        .placeholder("Search for a track, or paste a link")
        .placeholder_color(|| color(tokens::text_faint()))
        .caret_color(|| color(theme().primary))
        .selection_color(|| color(theme().card).blend(color(theme().primary.opacity(0.35))))
        .flex_1()
        .min_w(px(0.0))
        .text_size(px(TEXT_SIZE))
        .text_color(move || theme().foreground);
    // As tall as a track's row, its cell as wide as a row's last: the
    // piece's right edge is one column of cells.
    let entry = view()
        .w_full()
        .h(px(TRACK_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_row()
                .items_center()
                .px(px(CELL_PADDING))
                .focus_within(|s| s.bg(move || theme().background))
                .child(field),
        )
        .child(
            action("Search", true, enter)
                .w(px(ACTION_WIDTH))
                .h_full()
                .border_l_1()
                .border_color(move || theme().border)
                .disabled(unready),
        );

    view()
        .w_full()
        .child(entry)
        .child(status(store))
        .child(silent(store))
        .child(downloads(store))
        .child(found(store))
}

/// What is being asked, or what came of the last thing that was: a plain
/// strip, or a warning one for what went wrong. Nothing otherwise.
fn status(store: Store) -> View {
    let border = move || theme().border;
    let line = store.select(|model| model.mornye.line());
    let plain = computed(move || line.with(|line| matches!(line, Some((_, false)))));
    let wrong = computed(move || line.with(|line| matches!(line, Some((_, true)))));
    let said = move || SharedString::from(line.get().map(|(said, _)| said).unwrap_or_default());

    view()
        .w_full()
        .flex_shrink_0()
        .child(when(plain, move || {
            ui::strip(said).border_t_1().border_color(border)
        }))
        .child(when(wrong, move || {
            ui::warning_strip(said).border_t_1().border_color(border)
        }))
}

/// Why Mornye does not tell how far it is, while it does not, beside the
/// cell that opens it.
fn silent(store: Store) -> View {
    let border = move || theme().border;
    let why = store.select(|model| model.mornye.silent().map(str::to_owned));
    let is_silent = computed(move || why.with(Option::is_some));
    let said = move || SharedString::from(why.get().unwrap_or_default());

    view()
        .w_full()
        .flex_shrink_0()
        .child(when(is_silent, move || {
            view()
                .w_full()
                .flex_row()
                .border_t_1()
                .border_color(border)
                .child(ui::warning_strip(said).flex_1().min_w(px(0.0)))
                .child(
                    action("Open Mornye", true, move || {
                        store.dispatch(Message::MornyeOpenPressed)
                    })
                    .border_l_1()
                    .border_color(border),
                )
        }))
}

/// What Mornye fetches and fetched since the tab first looked, the newest
/// first: a row a track.
fn downloads(store: Store) -> impl IntoElement {
    let ids = store.select(|model| {
        let downloads = model.mornye.downloads().iter();
        downloads
            .map(|shown| shown.download.id.clone())
            .collect::<Vec<_>>()
    });
    each(
        ids,
        |id: &String| id.clone(),
        move |id, _| download_row(store, id.get_untracked()),
    )
}

/// A track Mornye fetches: its cover (the library's, once the library has
/// the track; before that the one a search found for a track called the
/// same), its name over who it is by, and how far it is, which the row
/// fills up to while it downloads. Once the library has it, the cells
/// that open the library and play it.
fn download_row(store: Store, id: String) -> View {
    let of = id.clone();
    let shown = store.select(move |model| {
        let mut downloads = model.mornye.downloads().iter();
        downloads.find(|shown| shown.download.id == of).cloned()
    });
    let of = id.clone();
    let local = store.cover(store.select(move |model| {
        let mut downloads = model.mornye.downloads().iter();
        let track = downloads.find(|shown| shown.download.id == of)?.track?;
        let position = *model.track_positions.get(&track)?;
        Some(Source::of(&model.tracks[position]))
    }));
    let remote = store.select(move |model| {
        let mut downloads = model.mornye.downloads().iter();
        let title = &downloads
            .find(|shown| shown.download.id == id)?
            .download
            .title;
        let mut found = model.mornye.found().iter();
        found
            .find(|found| found.title.eq_ignore_ascii_case(title))?
            .thumb
            .clone()
    });
    let has_local = computed(move || local.with(Option::is_some));
    let cover = cover_frame()
        .child(when(has_local, move || {
            cover_image(move || local.get().unwrap_or_else(|| ImageSrc::from("")))
        }))
        .child(dynamic(move || {
            let url = (!has_local.get()).then(|| remote.get()).flatten()?;
            let url = SharedString::from(url);
            Some(cover_image(move || ImageSrc::from(url.clone())))
        }));

    let (title, artist) = shown
        .with_untracked(|shown| {
            let download = &shown.as_ref()?.download;
            Some((download.title.clone(), download.artist.clone()))
        })
        .unwrap_or_default();
    let fraction = computed(move || {
        shown.with(|shown| match shown.as_ref().map(|shown| &shown.download) {
            Some(download) if download.stage == Stage::Downloading => {
                f32::from(download.percent.min(100)) / 100.0
            }
            Some(download) if download.stage == Stage::Finalizing => 1.0,
            _ => 0.0,
        })
    });
    let trailing = dynamic(move || {
        let Shown { download, track } = shown.get()?;
        Some(match (download.stage, track) {
            (Stage::Completed, Some(track)) => view()
                .h_full()
                .flex_shrink_0()
                .flex_row()
                .child(
                    action("Library", false, move || {
                        store.dispatch(Message::Tabs(TabMessage::Open(Kind::Library)))
                    })
                    .w(px(ACTION_WIDTH))
                    .h_full()
                    .border_l_1()
                    .border_color(move || theme().border),
                )
                .child(
                    action("Play", true, move || {
                        store.dispatch(Message::MornyeTrackPressed(track))
                    })
                    .w(px(ACTION_WIDTH))
                    .h_full()
                    .border_l_1()
                    .border_color(move || theme().border),
                ),
            (stage, _) => stage_cell(
                match stage {
                    Stage::Queued => "Waiting".to_owned(),
                    Stage::Downloading => format!("{}%", download.percent.min(100)),
                    Stage::Finalizing => "Finishing".to_owned(),
                    Stage::Completed => "Fetched".to_owned(),
                    Stage::Failed => "Failed".to_owned(),
                    Stage::Skipped => "Had it already".to_owned(),
                },
                stage == Stage::Failed,
            ),
        })
    });

    row(TRACK_HEIGHT)
        .relative()
        .role(AccessibilityRole::Progressbar)
        .child(
            view()
                .absolute()
                .top(px(0.0))
                .bottom(px(0.0))
                .left(px(0.0))
                .w(move || relative(fraction.get()))
                .bg(move || theme().primary.opacity(PROGRESS_TINT)),
        )
        .child(cover)
        .child(names(title, artist))
        .child(trailing)
}

/// What the last search found, while it found something: a row a track,
/// with the cell that has Mornye fetch it.
fn found(store: Store) -> impl IntoElement {
    let tracks = store.select(|model| model.mornye.found().to_vec());
    let busy = store.select(|model| model.mornye.busy());
    each(
        tracks,
        |found: &Found| found.id.clone(),
        move |found, _| found_row(store, found.get_untracked(), busy),
    )
}

/// A found track: its cover, its name over who it is by and the album it
/// is on, how long it is, and the cell that has Mornye fetch it.
fn found_row(store: Store, found: Found, busy: Memo<bool>) -> View {
    let Found {
        id,
        title,
        artist,
        album,
        seconds,
        thumb,
        ..
    } = found;
    let byline = if album.is_empty() {
        artist
    } else {
        format!("{artist} \u{b7} {album}")
    };
    let cover = cover_frame().children(thumb.map(|url| {
        let url = SharedString::from(url);
        cover_image(move || ImageSrc::from(url.clone()))
    }));

    row(TRACK_HEIGHT)
        .child(cover)
        .child(names(title, byline))
        .child(
            view()
                .h_full()
                .flex_shrink_0()
                .px(px(CELL_PADDING))
                .justify_center()
                .child(
                    text(length(seconds))
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(1)
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            action("Fetch", true, move || {
                store.dispatch(Message::MornyeFetchPressed(id.clone()));
            })
            .w(px(ACTION_WIDTH))
            .h_full()
            .border_l_1()
            .border_color(move || theme().border)
            .disabled(busy),
        )
}

/// A row of the piece after its first, `height` under its top line.
pub(super) fn row(height: f32) -> View {
    view()
        .w_full()
        .h(px(height + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .border_t_1()
        .border_color(move || theme().border)
}

/// Where a track's cover goes: square to its row on `background`, with
/// its right edge; empty while there is none.
fn cover_frame() -> View {
    view()
        .w(px(TRACK_HEIGHT + CHROME_BORDER_WIDTH))
        .h_full()
        .flex_shrink_0()
        .bg(move || theme().background)
        .border_r_1()
        .border_color(move || theme().border)
}

fn cover_image(source: impl Fn() -> ImageSrc + 'static) -> impl IntoElement {
    image(source)
        .w(px(TRACK_HEIGHT))
        .h(px(TRACK_HEIGHT))
        .object_fit(ResizeMode::Cover)
        .label("Album artwork")
}

/// A track's name, semibold, over who it is by, muted: each one line, told
/// whole on hover.
pub(super) fn names(title: String, byline: String) -> View {
    let whole = if byline.is_empty() {
        title.clone()
    } else {
        format!("{title} \u{2014} {byline}")
    };
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .px(px(CELL_PADDING))
        .justify_center()
        .gap(px(NAMES_GAP))
        .tooltip(hint(whole))
        .child(
            text(title)
                .text_size(px(TITLE_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .child(
            text(byline)
                .text_size(px(BYLINE_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        )
}

/// How far a track is, at the right of its row: muted, or in the warning
/// color for one that failed.
fn stage_cell(said: String, failed: bool) -> View {
    let said = text(said)
        .text_size(px(TEXT_SIZE))
        .number_of_lines(1)
        .text_right()
        .tabular_nums();
    let said = if failed {
        said.text_color(tokens::warning)
    } else {
        said.text_color(move || theme().muted_foreground)
    };
    view()
        .w(px(STAGE_WIDTH))
        .h_full()
        .flex_shrink_0()
        .px(px(CELL_PADDING))
        .justify_center()
        .child(said)
}

/// A text cell of the piece, which is on `card`: `background` on hover,
/// `border` while pressed, a ring on keyboard focus; in the accent for the
/// main thing a row does. The caller sets its size and its edge.
pub(super) fn action(
    says: &'static str,
    accent: bool,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .px(px(CELL_PADDING))
        .transition_colors()
        .hover(|s| s.bg(move || theme().background))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .accessibility_label(says)
        .on_press(on_press)
        .child(
            text(says)
                .text_size(px(TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || {
                    if accent {
                        theme().primary
                    } else {
                        theme().foreground
                    }
                }),
        )
}

/// "3:44", or "1:02:03" from an hour on; nothing for a length not told.
fn length(seconds: u32) -> String {
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, 0) => String::new(),
        (0, minutes, seconds) => format!("{minutes}:{seconds:02}"),
        (hours, minutes, seconds) => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_is_minutes_and_seconds_and_hours_from_one_on() {
        assert_eq!(length(0), "");
        assert_eq!(length(7), "0:07");
        assert_eq!(length(224), "3:44");
        assert_eq!(length(3599), "59:59");
        assert_eq!(length(3723), "1:02:03");
    }
}
