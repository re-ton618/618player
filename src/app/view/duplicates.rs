//! The Duplicates tab: the songs the library has more than one file of,
//! a group each, with its copies under it. A copy's first cell says
//! whether it stays or goes, and a press on it changes that; the bar over
//! the list removes what is chosen to go.

use std::borrow::Cow;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use nsh_base::{button, theme, ButtonElement};
use nsh_core::prelude::*;

use super::format::{file_size, length, sample_rate};
use crate::app::duplicates::{copies, said, Key, Line, Message as DuplicatesMessage};
use crate::app::store::{store, Store};
use crate::app::{Message, Model};
use crate::library::{MatchLevel, Quality, Track};
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{self, caption, hint};

/// The bar over the list: 28 and its bottom line, as column titles are.
const BAR_HEIGHT: f32 = 28.0 + CHROME_BORDER_WIDTH;
/// A line of the list, whatever it shows, and its bottom line: two lines
/// of text, as a track's row in the Mornye tab.
const LINE_HEIGHT: f32 = 44.0 + CHROME_BORDER_WIDTH;
const CELL_PADDING: f32 = 10.0;
const TEXT_SIZE: f32 = 11.0;
const TITLE_TEXT_SIZE: f32 = 12.0;
const TAG_TEXT_SIZE: f32 = 10.0;
const TAG_LETTER_SPACING: f32 = 0.8;
const NAMES_GAP: f32 = 2.0;
/// The cell that says whether a copy stays or goes.
const CHOICE_WIDTH: f32 = 76.0;
/// The fill of a copy that goes: 8% of the destructive color.
const GOES_TINT: f32 = 0.08;

/// What a line of the list is written from, as the model has it. It is
/// read at every change of the model, so it borrows what it reads: a line
/// owns it, and writes its text of it, only once it is another.
#[derive(Debug, Clone, PartialEq, Default)]
enum Facts<'a> {
    #[default]
    Nothing,
    Section {
        possible: bool,
        groups: usize,
        listed: bool,
    },
    Group {
        key: Key,
        /// Of its best copy, as who it is by.
        title: Cow<'a, str>,
        artist: Option<Cow<'a, str>>,
        level: MatchLevel,
        copies: usize,
        chosen: bool,
    },
    Copy {
        key: Key,
        track: i64,
        goes: bool,
        /// None while the library has no such track.
        file: Option<File<'a>>,
    },
}

/// What a copy's two lines tell of its file.
#[derive(Debug, Clone, PartialEq)]
struct File<'a> {
    format: Option<Cow<'a, str>>,
    quality: Option<Quality>,
    /// Of a lossless file alone: a lossy file's rate tells little beside
    /// its bitrate.
    rate: Option<u32>,
    size: u64,
    duration_ms: Option<u64>,
    play_count: u32,
    album: Option<Cow<'a, str>>,
    folder: Option<Cow<'a, Path>>,
}

/// What is lent, owned.
fn own<T: ToOwned + ?Sized + 'static>(lent: Cow<'_, T>) -> Cow<'static, T> {
    Cow::Owned(lent.into_owned())
}

impl<'a> File<'a> {
    fn of(track: &'a Track) -> Self {
        Self {
            format: track.format(),
            quality: track.quality(),
            rate: track.bit_depth.and(track.sample_rate),
            size: track.size,
            duration_ms: track.duration_ms,
            play_count: track.play_count,
            album: track.album.as_deref().map(Cow::Borrowed),
            folder: track.path.parent().map(Cow::Borrowed),
        }
    }

    fn kept(self) -> File<'static> {
        File {
            format: self.format.map(own),
            quality: self.quality,
            rate: self.rate,
            size: self.size,
            duration_ms: self.duration_ms,
            play_count: self.play_count,
            album: self.album.map(own),
            folder: self.folder.map(own),
        }
    }
}

impl<'a> Facts<'a> {
    fn of(model: &'a Model, index: usize) -> Self {
        let state = &model.duplicates;
        let Some((line, found)) = state.lines().get(index).zip(state.found()) else {
            return Self::Nothing;
        };
        let track = |id: i64| {
            model
                .track_positions
                .get(&id)
                .and_then(|&position| model.tracks.get(position))
        };
        match *line {
            Line::Section { possible } => Self::Section {
                possible,
                groups: if possible {
                    found.possible.len()
                } else {
                    found.sure.len()
                },
                listed: !possible || state.possible_shown(),
            },
            Line::Group(key) => {
                let Some(group) = state.group(key) else {
                    return Self::Nothing;
                };
                let best = group.tracks.first().and_then(|&best| track(best));
                Self::Group {
                    key,
                    title: Cow::Borrowed(best.map_or("", |track| &track.title)),
                    artist: best
                        .and_then(|track| track.artist.as_deref())
                        .map(Cow::Borrowed),
                    level: group.level,
                    copies: group.tracks.len(),
                    chosen: group.tracks.iter().any(|&copy| state.goes(key, group, copy)),
                }
            }
            Line::Copy(key, at) => {
                let copy = state
                    .group(key)
                    .and_then(|group| Some((group, *group.tracks.get(at)?)));
                let Some((group, id)) = copy else {
                    return Self::Nothing;
                };
                Self::Copy {
                    key,
                    track: id,
                    goes: state.goes(key, group, id),
                    file: track(id).map(File::of),
                }
            }
        }
    }

    fn kept(self) -> Facts<'static> {
        match self {
            Self::Nothing => Facts::Nothing,
            Self::Section {
                possible,
                groups,
                listed,
            } => Facts::Section {
                possible,
                groups,
                listed,
            },
            Self::Group {
                key,
                title,
                artist,
                level,
                copies,
                chosen,
            } => Facts::Group {
                key,
                title: own(title),
                artist: artist.map(own),
                level,
                copies,
                chosen,
            },
            Self::Copy {
                key,
                track,
                goes,
                file,
            } => Facts::Copy {
                key,
                track,
                goes,
                file: file.map(File::kept),
            },
        }
    }
}

/// What a line of the list shows.
#[derive(Debug, Clone, PartialEq, Default)]
enum Row {
    #[default]
    Nothing,
    Section {
        possible: bool,
        groups: usize,
        /// Its groups are listed under it.
        listed: bool,
    },
    Group {
        key: Key,
        title: String,
        /// Who it is by, how sure the match is, and how many copies.
        byline: String,
        /// A copy of it is chosen to go.
        chosen: bool,
    },
    Copy {
        key: Key,
        track: i64,
        goes: bool,
        /// Its format, how good it is, how large and how long.
        file: String,
        /// Its album, and the folder it is in.
        place: String,
    },
}

impl Row {
    fn of(facts: &Facts<'_>) -> Self {
        match facts {
            Facts::Nothing => Self::Nothing,
            &Facts::Section {
                possible,
                groups,
                listed,
            } => Self::Section {
                possible,
                groups,
                listed,
            },
            Facts::Group {
                key,
                title,
                artist,
                level,
                copies: count,
                chosen,
            } => {
                let byline = artist
                    .as_deref()
                    .map(str::to_owned)
                    .into_iter()
                    .chain([said(*level).to_owned(), copies(*count)])
                    .collect::<Vec<_>>()
                    .join(" \u{b7} ");
                Self::Group {
                    key: *key,
                    title: title.to_string(),
                    byline,
                    chosen: *chosen,
                }
            }
            Facts::Copy {
                key,
                track,
                goes,
                file,
            } => {
                let (file, place) = file.as_ref().map(described).unwrap_or_default();
                Self::Copy {
                    key: *key,
                    track: *track,
                    goes: *goes,
                    file,
                    place,
                }
            }
        }
    }
}

/// A copy's two lines: "FLAC · 24-bit · 96 kHz · 34.2 MB · 3:05 · 4
/// plays", and its album with the folder it is in.
fn described(file: &File<'_>) -> (String, String) {
    let plays = match file.play_count {
        0 => None,
        1 => Some("1 play".to_owned()),
        count => Some(format!("{count} plays")),
    };
    let folder = file
        .folder
        .as_deref()
        .map(|folder| folder.display().to_string());
    let place = [file.album.as_deref().map(str::to_owned), folder];
    let file = [
        file.format.as_deref().map(str::to_uppercase),
        file.quality.map(|quality| quality.to_string()),
        file.rate.map(sample_rate),
        Some(file_size(file.size)),
        file.duration_ms.map(length),
        plays,
    ];
    let joined = |parts: &[Option<String>], with: &str| {
        parts.iter().flatten().cloned().collect::<Vec<_>>().join(with)
    };
    (joined(&file, " \u{b7} "), joined(&place, " \u{2014} "))
}

/// The Duplicates tab.
pub(super) fn duplicates() -> impl IntoElement {
    let store = store();
    let border = move || theme().border;
    let known = store.select(|model| model.duplicates.found().is_some());
    let count = store.select(|model| model.duplicates.lines().len());
    // Still being read: what is found may not be all there is. How many of
    // how many files are read, while some are not.
    let reading = store.select(|model| {
        let found = model.duplicates.found()?;
        (found.unread > 0).then(|| (found.files.saturating_sub(found.unread), found.files))
    });
    // What was last said, kept: it is owned again only once the model says
    // something else.
    let last_said = RefCell::new(None::<SharedString>);
    let result = store.select(move |model| {
        let said = model.duplicates.said();
        let mut last = last_said.borrow_mut();
        if last.as_ref().map(SharedString::as_str) != said {
            *last = said.map(|said| SharedString::from(said.to_owned()));
        }
        last.clone()
    });
    // How many groups are dismissed, while none is left.
    let none = store.select(|model| {
        let found = model.duplicates.found()?;
        let none = found.sure.is_empty() && found.possible.is_empty();
        none.then_some(found.dismissed)
    });

    let list = list(move || count.get(), move |at| line(store, at))
        .estimated_item_size(px(LINE_HEIGHT))
        .flex_1();

    view()
        .flex_1()
        .min_h(px(0.0))
        .child(bar(store))
        .child(dynamic(move || match reading.get() {
            Some((read, files)) => ui::warning_strip(SharedString::from(format!(
                "The library is still reading its files: {read} of {files} read. Until it is \
                 done, this may not be every duplicate."
            )))
            .border_b_1()
            .border_color(border)
            .into_element(),
            None => view().into_element(),
        }))
        .child(dynamic(move || match result.get() {
            Some(said) => ui::strip(said)
                .border_b_1()
                .border_color(border)
                .into_element(),
            None => view().into_element(),
        }))
        .child(when(
            move || !known.get(),
            move || {
                ui::strip("Looking for duplicates\u{2026}")
                    .border_b_1()
                    .border_color(border)
            },
        ))
        .child(dynamic(move || match none.get() {
            Some(dismissed) => ui::strip(SharedString::from(match dismissed {
                0 => "No duplicates: no song is in the library more than once.".to_owned(),
                1 => "No duplicates but the one group you said is not one.".to_owned(),
                dismissed => {
                    format!("No duplicates but the {dismissed} groups you said are not.")
                }
            }))
            .border_b_1()
            .border_color(border)
            .into_element(),
            None => view().into_element(),
        }))
        .child(list)
}

/// The bar over the list: what is chosen to go, the cell that brings the
/// dismissed groups back while there are any, and the cell that removes.
fn bar(store: Store) -> View {
    let border = move || theme().border;
    let chosen = store.select(|model| model.duplicates.chosen());
    let removing = store.select(|model| model.duplicates.removing());
    let dismissed = store.select(|model| {
        model
            .duplicates
            .found()
            .map_or(0, |found| found.dismissed)
    });
    let summary = move || {
        SharedString::from(match (removing.get(), chosen.get()) {
            (true, _) => "Removing\u{2026}".to_owned(),
            (false, (0, _)) => "No copy is chosen to be removed".to_owned(),
            (false, (count, bytes)) => {
                format!("{} to remove \u{b7} {}", copies(count), file_size(bytes))
            }
        })
    };
    let idle = move || removing.get() || chosen.get().0 == 0;
    let remove = bar_cell("Remove\u{2026}", true, move || {
        store.dispatch(Message::Duplicates(DuplicatesMessage::RemovePressed));
    })
    .disabled(idle)
    .style_when(idle, |s| s.opacity(0.4));

    view()
        .w_full()
        .h(px(BAR_HEIGHT))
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
                .px(px(CELL_PADDING))
                .justify_center()
                .child(
                    text(summary)
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(1)
                        .tabular_nums()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(when(
            move || dismissed.get() > 0,
            move || {
                bar_cell("Bring back dismissed", false, move || {
                    store.dispatch(Message::Duplicates(
                        DuplicatesMessage::RestoreDismissedPressed,
                    ));
                })
                .tooltip(hint(
                    "Finds again the groups you said are not duplicates",
                ))
            },
        ))
        .child(remove)
}

/// A text cell at the right of the bar or of a line, with its left edge:
/// in the destructive color when it removes.
fn bar_cell(
    says: &'static str,
    removes: bool,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .h_full()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .px(px(CELL_PADDING))
        .border_l_1()
        .border_color(move || theme().border)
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
                    if removes {
                        theme().destructive
                    } else {
                        theme().foreground
                    }
                }),
        )
}

/// A cell of the list: it shows whichever line it is given, made again
/// when that is another.
fn line(store: Store, at: Position) -> impl IntoElement {
    // What the line was last written from: a change of the model that
    // leaves it as it is costs a comparison, and no text.
    let last = RefCell::new(Rc::new(Facts::Nothing));
    let facts = store.select(move |model| {
        let read = Facts::of(model, at.index());
        let mut last = last.borrow_mut();
        if **last != read {
            *last = Rc::new(read.kept());
        }
        Rc::clone(&last)
    });
    let row = computed(move || facts.with(|facts| Row::of(facts)));
    view()
        .w_full()
        .h(px(LINE_HEIGHT))
        .flex_row()
        .border_b_1()
        .border_color(move || theme().border)
        .child(dynamic(move || {
            let row = row.get();
            untracked(move || match row {
                Row::Nothing => view().into_element(),
                Row::Section {
                    possible,
                    groups,
                    listed,
                } => section(store, possible, groups, listed).into_element(),
                Row::Group {
                    key,
                    title,
                    byline,
                    chosen,
                } => group(store, key, title, byline, chosen).into_element(),
                Row::Copy {
                    key,
                    track,
                    goes,
                    file,
                    place,
                } => copy(store, key, track, goes, file, place).into_element(),
            })
        }))
}

/// Two lines of text that fill what is left of a line of the list, each
/// cut short and told whole on hover.
fn two_lines(first: Text, second: String, whole: String) -> View {
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .px(px(CELL_PADDING))
        .justify_center()
        .gap(px(NAMES_GAP))
        .tooltip(hint(whole))
        .child(first)
        .child(
            text(second)
                .text_size(px(TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        )
}

/// The title over the groups of a kind, and what they are. The possible
/// ones are listed only once the user asks for them, and say why.
fn section(store: Store, possible: bool, groups: usize, listed: bool) -> View {
    let (title, about) = if possible {
        (
            "POSSIBLE DUPLICATES",
            "Same title and artist, but lengths or albums differ or are not known: they may be \
             other versions. None is chosen to be removed unless you choose it.",
        )
    } else {
        (
            "DUPLICATES",
            "The same song more than once. The best copy of each stays; press a copy to change \
             whether it stays or goes.",
        )
    };
    let tag = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            caption(title, TAG_TEXT_SIZE)
                .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
                .text_color(move || theme().muted_foreground),
        )
        .child(
            caption(groups.to_string(), TAG_TEXT_SIZE)
                .tabular_nums()
                .text_color(tokens::text_faint),
        );
    let row = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .bg(move || theme().card)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(CELL_PADDING))
                .justify_center()
                .gap(px(NAMES_GAP))
                .tooltip(hint(about))
                .child(tag)
                .child(
                    text(about)
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(tokens::text_faint),
                ),
        );
    if !possible {
        return row;
    }
    let says = if listed { "Hide" } else { "Show" };
    row.child(bar_cell(says, false, move || {
        store.dispatch(Message::Duplicates(DuplicatesMessage::PossibleShown(
            !listed,
        )));
    }))
}

/// A group: the song, how sure it is that its copies are that song, and
/// the cells that keep every copy and that say they are not duplicates.
fn group(store: Store, key: Key, title: String, byline: String, chosen: bool) -> View {
    let whole = format!("{title} \u{2014} {byline}");
    let name = text(title)
        .text_size(px(TITLE_TEXT_SIZE))
        .font_weight(FontWeight::SEMIBOLD)
        .number_of_lines(1)
        .text_color(move || theme().foreground);
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .child(two_lines(name, byline, whole))
        .when_some(chosen.then_some(()), |row, ()| {
            row.child(
                bar_cell("Keep all", false, move || {
                    store.dispatch(Message::Duplicates(DuplicatesMessage::KeepAllPressed(key)));
                })
                .tooltip(hint("Removes no copy of this song")),
            )
        })
        .child(
            bar_cell("Not duplicates", false, move || {
                store.dispatch(Message::Duplicates(
                    DuplicatesMessage::NotDuplicatesPressed(key),
                ));
            })
            .tooltip(hint(
                "These are different songs: do not show this group again",
            )),
        )
}

/// A copy: whether it stays or goes, which a press changes, then what
/// its file is and where, and the cell that shows it in its folder.
fn copy(store: Store, key: Key, track: i64, goes: bool, file: String, place: String) -> View {
    let border = move || theme().border;
    let tone = move || {
        if goes {
            theme().destructive
        } else {
            tokens::success()
        }
    };
    let choice = view()
        .w(px(CHOICE_WIDTH))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .border_r_1()
        .border_color(border)
        .child(
            caption(if goes { "REMOVE" } else { "KEEP" }, TAG_TEXT_SIZE)
                .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
                .text_color(tone),
        );
    let whole = format!("{file}\n{place}");
    let what = text(file)
        .text_size(px(TEXT_SIZE))
        .number_of_lines(1)
        .tabular_nums()
        .text_color(move || theme().foreground);
    let pressed = button()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .accessibility_label(if goes {
            "This copy is removed; press to keep it"
        } else {
            "This copy is kept; press to remove it"
        })
        .on_press(move || {
            store.dispatch(Message::Duplicates(DuplicatesMessage::CopyPressed(
                key, track,
            )));
        })
        .child(choice)
        .child(two_lines(what, place, whole));
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .style_when(move || goes, |s| {
            s.bg(move || theme().destructive.opacity(GOES_TINT))
        })
        .child(pressed)
        .child(
            bar_cell("Show", false, move || {
                store.dispatch(Message::ShowTrackInFolderPressed(track));
            })
            .tooltip(hint("Shows the file in its folder")),
        )
}
