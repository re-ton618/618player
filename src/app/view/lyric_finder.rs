//! The Lyric Finder tab: floating pieces under each other, as Listen
//! Together's, a little wider as a line of a song needs the room. The first
//! has the search, the second how far reading and looking up lyrics are, and
//! the third the songs that were found, which scroll in it: a row a song,
//! its cover, its title over its album, and the line with what was typed in
//! the accent. Where the tab is narrow the line is under the names.

use std::ops::RangeInclusive;

use nsh_base::{button, theme};
use nsh_core::prelude::*;
use nsh_core::LineHeight;

use super::format::count;
use super::mornye::{
    cover_frame, local_cover, names, open_settings, row, CELL_PADDING, TEXT_SIZE, TRACK_HEIGHT,
};
use super::room::{label_cell, piece, title, PIECE_GAP, PIECE_MARGIN};
use super::track_menu::song_menu;
use super::BAR_ICON_SIZE;
use crate::app::lyric_finder::{bar, Bar, Message as FinderMessage};
use crate::app::lyrics_lookup::Rests;
use crate::app::store::{store, Store};
use crate::app::sync::songs_of;
use crate::app::thumbnails::Source;
use crate::app::{Layout, Message, Model};
use crate::library::lyric_index::Hit;
use crate::library::{Phrase, Track};
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{self, hint, put_keyboard_away, Edge, Icon, Tone};

/// The pieces: at most this wide.
const PIECE_MAX_WIDTH: f32 = 640.0;
/// A tab at least this wide has the line beside the names, at the usual
/// text size.
const WIDE_FROM: f32 = 480.0;
/// The room of the line beside that of the names.
const LINE_SHARE: f32 = 1.5;
/// The two rows of text of a line under the names, and what is under them.
const LINE_HEIGHT: f32 = 36.0;
/// Between what is going on and its bar.
const BAR_GAP: f32 = 6.0;
const TYPED_LENGTH: u32 = 200;
/// A line whose phrase ends further in than this, in bytes, may be cut
/// before it where its room is the least: beside the names of an untimed
/// song, in a tab just wide enough for that. It is then quoted from this
/// much before the phrase.
const SEEN: usize = 60;
const LEAD: usize = 40;

/// The Lyric Finder tab. `opened` is told when its cell opened the settings.
pub(in crate::app) fn lyric_finder(opened: impl Fn() + Clone + 'static) -> impl IntoElement {
    let store = store();
    let width = signal(f32::INFINITY);
    let wide = computed(move || width.get() >= WIDE_FROM * font_scale());
    let bar = store.select(bar);

    view()
        .flex_1()
        .min_h(px(0.0))
        .items_center()
        .overflow_hidden()
        .p(px(PIECE_MARGIN))
        .gap(px(PIECE_GAP))
        .on_layout(move |frame: &Bounds<Points>| width.set(frame.size.width.0))
        .child(search(store))
        .child(progress(store, bar, opened))
        .child(found(store, bar, wide))
}

/// The first piece: the search, which has the keyboard as the tab opens,
/// and at its end the cell that empties it while something is typed. On a
/// phone, whose keyboard covers the songs, it is not brought up over those
/// that were found when the tab shows again.
fn search(store: Store) -> View {
    let typed = signal(store.peek(|model| model.lyric_finder.typed().to_owned()));
    let at = store.lyric_search();
    let any = computed(move || typed.with(|typed| !typed.is_empty()));
    let search = move |typed: &str| {
        store.dispatch(Message::LyricFinder(FinderMessage::Typed(typed.to_owned())));
    };
    let field = ui::Field {
        typed,
        placeholder: "A few words of the song",
        most: TYPED_LENGTH,
        auto_focus: Layout::current() == Layout::Desktop || !any.get_untracked(),
        select_on_focus: true,
        edged: false,
        digits: false,
    };
    let clear = when(any, move || {
        ui::sign_button(Icon::Close, BAR_ICON_SIZE, "Clear search", Tone::Quiet, Edge::Left, move || {
            typed.set(String::new());
            search("");
            // What is typed next is not for the player.
            at.focus();
        })
    });
    let entry = row(TRACK_HEIGHT)
        .items_center()
        .pl(px(CELL_PADDING))
        .focus_within(|s| s.bg(move || theme().background))
        .style_when(move || any.get(), |s| s.bg(move || theme().background))
        .child(Icon::Search.view(BAR_ICON_SIZE).text_color(tokens::text_faint))
        .child(ui::field_at(at, field, search, put_keyboard_away))
        .child(clear);

    piece(false, false)
        .max_w(px(PIECE_MAX_WIDTH))
        .child(title("Search for a song by its lyrics"))
        .child(entry)
}

/// How far reading or looking up is, as the second piece shows it.
#[derive(Debug, Clone, PartialEq)]
struct Going {
    what: &'static str,
    /// None while it rests: nothing counts then, and the words need the
    /// room.
    figures: Option<String>,
    share: f32,
}

impl Going {
    /// None once it is done.
    fn of(bar: &Bar) -> Option<Self> {
        let (what, done, of) = match *bar {
            Bar::Reading { read, of } => ("Reading lyrics", read, of),
            Bar::Fetching { asked, of, rests } => (
                match rests {
                    None => "Fetching lyrics from LRCLIB",
                    Some(Rests::Asked) => "LRCLIB asks for a break. This goes on by itself.",
                    Some(Rests::Unreached) => "LRCLIB can\u{2019}t be reached. This goes on by itself.",
                },
                asked,
                of,
            ),
            Bar::Done { .. } => return None,
        };
        let rests = matches!(bar, Bar::Fetching { rests: Some(_), .. });
        Some(Self {
            what,
            figures: (!rests).then(|| format!("{} of {}", count(done), count(of))),
            share: done as f32 / of.max(1) as f32,
        })
    }
}

/// The second piece: how far reading and looking up are over their bar, and
/// once they are done how many songs have lyrics. It is as tall for either,
/// so that the songs under it stay where they are.
fn progress(
    store: Store,
    bar: Memo<Option<Bar>>,
    opened: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    let going = computed(move || bar.with(|bar| bar.as_ref().and_then(Going::of)));
    let done = computed(move || match bar.get()? {
        Bar::Done { with, without } => Some((with, without)),
        _ => None,
    });
    let goes = computed(move || going.with(Option::is_some));
    let counts = computed(move || {
        going.with(|going| going.as_ref().is_some_and(|going| going.figures.is_some()))
    });
    let shown = computed(move || bar.with(Option::is_some));
    let told = move |of: fn(&Going) -> SharedString| {
        move || going.with(|going| going.as_ref().map(of).unwrap_or_default())
    };
    let strip = move || {
        view()
            .w_full()
            .role(AccessibilityRole::Progressbar)
            .px(px(CELL_PADDING))
            .py(px(BAR_GAP))
            .gap(px(BAR_GAP))
            .child(
                when(counts, move || {
                    ui::progress_line(
                        told(|going| going.what.into()),
                        told(|going| going.figures.clone().unwrap_or_default().into()),
                        String::new,
                    )
                    .into_element()
                })
                // Why it rests is read whole, on the lines it needs.
                .otherwise(move || {
                    text(told(|going| going.what.into()))
                        .text_size(px(TEXT_SIZE))
                        .line_height(LineHeight::Multiple(1.5))
                        .text_color(move || theme().foreground)
                        .into_element()
                }),
            )
            .child(
                ui::share_bar(move || going.with(|going| going.as_ref().map_or(0.0, |going| going.share)))
                    .w_full(),
            )
    };
    when(shown, move || {
        let opened = opened.clone();
        piece(false, false)
            .max_w(px(PIECE_MAX_WIDTH))
            .min_h(px(TRACK_HEIGHT + 2.0 * CHROME_BORDER_WIDTH))
            .justify_center()
            .child(when(goes, strip))
            .child(dynamic(move || {
                let (with, without) = done.get()?;
                let line = view().w_full().flex_row().items_center().child(
                    ui::strip(SharedString::from(counted(with, without))).flex_1().min_w(px(0.0)),
                );
                Some(line.when(without.is_some_and(|without| without > 0), |line| {
                    line.child(
                        open_settings(store, opened.clone())
                            .self_stretch()
                            .min_h(px(TRACK_HEIGHT))
                            .border_l_1()
                            .border_color(move || theme().border),
                    )
                }))
            }))
    })
}

/// How many songs have lyrics and, with the lookup off, how many have none
/// and what can be done about it.
fn counted(with: usize, without: Option<usize>) -> String {
    let with = songs_of(with);
    match without {
        None | Some(0) => format!("{with} with lyrics"),
        Some(without) => format!(
            "{with} with lyrics, {} without. Looking for them online can be turned on in Settings.",
            count(without)
        ),
    }
}

/// The song in row `at` of those found.
fn song(model: &Model, at: usize) -> Option<(&Track, &Hit)> {
    let (_, hits) = model.lyric_finder.found()?;
    let hit = hits.get(at)?;
    Some((model.track(hit.track)?, hit))
}

/// The third piece: the songs that were found, or that there is none.
fn found(store: Store, bar: Memo<Option<Bar>>, wide: Memo<bool>) -> impl IntoElement {
    let phrase = store.select(|model| model.lyric_finder.found().map(|(phrase, _)| phrase.clone()));
    let songs = store.select(|model| model.lyric_finder.found().map(|(_, hits)| hits.len()));
    let shown = computed(move || songs.with(Option::is_some));
    let none = computed(move || songs.get() == Some(0));
    let goes = computed(move || bar.with(|bar| !matches!(bar, Some(Bar::Done { .. }))));

    when(shown, move || {
        piece(false, true)
            .max_w(px(PIECE_MAX_WIDTH))
            .child(when(none, move || {
                ui::strip(move || {
                    SharedString::from(if goes.get() {
                        "No song so far has these words in its lyrics."
                    } else {
                        "No song has these words in its lyrics."
                    })
                })
            }))
            .child(dynamic(move || {
                let wide = wide.get();
                untracked(move || rows(store, phrase, songs, wide))
            }))
    })
}

/// The songs, which scroll in their piece: from the first for a phrase that
/// is another, and staying where they are as more come behind them.
fn rows(
    store: Store,
    phrase: Memo<Option<Phrase>>,
    songs: Memo<Option<usize>>,
    wide: bool,
) -> impl IntoElement {
    let songs = move || songs.get().unwrap_or_default();
    let tall = move || tall(if wide { TRACK_HEIGHT } else { TRACK_HEIGHT + LINE_HEIGHT });
    let list = element_ref();
    effect(move || {
        phrase.with(|_| ());
        list.scroll_to_offset(px(0.0), false);
    });
    ui::list(songs, move |at| song_row(store, phrase, at, wide).h(move || px(tall())))
        .separator(|| view().w_full().h(px(CHROME_BORDER_WIDTH)).bg(move || theme().border))
        .estimated_item_size(move || px(tall()))
        .on_prefetch(move |rows: &RangeInclusive<usize>| {
            store.prefetch_covers(|model| {
                rows.clone()
                    .filter_map(|at| song(model, at))
                    .map(|(track, _)| Source::of(track))
                    .collect()
            });
        })
        .element_ref(&list)
        .w_full()
        // As tall as its rows and the lines between them, where the tab has
        // the room.
        .h(move || px((songs() as f32 * (tall() + CHROME_BORDER_WIDTH) - CHROME_BORDER_WIDTH).max(0.0)))
        .flex_shrink(1.0)
        .min_h(px(0.0))
}

/// As tall as `usual` is made by the system's text size.
fn tall(usual: f32) -> f32 {
    usual * font_scale().max(1.0)
}

/// What a row says of its song, but for the line.
#[derive(Debug, Clone, PartialEq)]
struct Named {
    id: i64,
    title: String,
    album: String,
    timed: bool,
}

/// A row of the songs, whichever it is given: one button, which plays the
/// song from its line. The secondary button opens the song's menu.
fn song_row(store: Store, phrase: Memo<Option<Phrase>>, at: Position, wide: bool) -> View {
    let named = store.select(move |model| {
        song(model, at.index()).map(|(track, hit)| Named {
            id: track.id,
            title: track.title.clone(),
            album: track.album.clone().unwrap_or_default(),
            timed: hit.at_ms.is_some(),
        })
    });
    let id = move || named.with(|named| named.as_ref().map(|named| named.id));
    let said = store.select(move |model| song(model, at.index()).map(|(_, hit)| hit.said.clone()));
    let quote = computed(move || {
        phrase.with(|phrase| said.with(|said| Some(quoted(phrase.as_ref()?, said.as_ref()?)))).unwrap_or_default()
    });
    let part = move |at: usize| text(move || quote.with(|quote| quote[at].clone()));
    let line = view()
        .flex_1()
        .min_w(px(0.0))
        .justify_center()
        .px(px(CELL_PADDING))
        .child(
            part(0)
                .text_size(px(TEXT_SIZE))
                .number_of_lines(2)
                .text_color(move || theme().muted_foreground)
                .child(part(1).text_color(move || theme().primary))
                .child(part(2)),
        );

    let cover = local_cover(store.cover(store.select(move |model| {
        song(model, at.index()).map(|(track, _)| Source::of(track))
    })));
    let names = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .child(cover_frame().justify_center().child(cover))
        .child(dynamic(move || {
            let Named { title, album, .. } = named.get()?;
            Some(names(title, album))
        }));
    let untimed = when(
        move || named.with(|named| named.as_ref().is_some_and(|named| !named.timed)),
        || {
            label_cell("Not timed")
                .tooltip(hint("The lyrics of this song have no times, so it plays from its start."))
        },
    );

    let pressed = button()
        .size_full()
        .transition_colors()
        .hover(|s| s.bg(move || theme().background))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .accessibility_label(move || {
            let said = |Named { title, album, .. }: &Named| {
                format!("{title}, {album}, {}", quote.with(|quote| quote.concat()))
            };
            SharedString::from(named.with(|named| named.as_ref().map(said).unwrap_or_default()))
        })
        .on_press(move || {
            if let Some(id) = untracked(id) {
                put_keyboard_away();
                store.dispatch(Message::LyricFinder(FinderMessage::Pressed(id)));
            }
        });
    let pressed = if wide {
        let line = view()
            .flex_1()
            .flex_grow(LINE_SHARE)
            .min_w(px(0.0))
            .flex_row()
            .border_l_1()
            .border_color(move || theme().border)
            .child(line)
            .child(untimed);
        pressed.flex_row().child(names).child(line)
    } else {
        let names = view()
            .w_full()
            .h(move || px(tall(TRACK_HEIGHT)))
            .flex_row()
            .child(names)
            .child(untimed);
        pressed.child(names).child(line)
    };
    view().w_full().child(song_menu(pressed, store, id))
}

/// The line `said` in quotes: what is before the phrase in it, the phrase as
/// it is written there, and what is after it. Of a line so long that the
/// phrase would be cut off, what is well before it is left out.
fn quoted(phrase: &Phrase, said: &str) -> [SharedString; 3] {
    let part = phrase.part_of(said).unwrap_or_default();
    let from = match part.end {
        ..=SEEN => 0,
        _ => said.floor_char_boundary(part.start.saturating_sub(LEAD)),
    };
    let near = &said[from..part.start];
    let before = match from {
        0 => format!("\u{201c}{near}"),
        // From a word on, in a script that parts them.
        _ => format!("\u{201c}\u{2026}{}", near.split_once(' ').map_or(near, |(_, words)| words)),
    };
    [before.into(), said[part.clone()].to_owned().into(), format!("{}\u{201d}", &said[part.end..]).into()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rest_is_told_in_place_of_the_figures_and_the_bar_stays_where_it_was() {
        let fetching = |rests| Going::of(&Bar::Fetching { asked: 578, of: 2_312, rests }).unwrap();
        assert_eq!(
            fetching(None),
            Going { what: "Fetching lyrics from LRCLIB", figures: Some("578 of 2,312".to_owned()), share: 0.25 }
        );
        for (rests, why) in [(Rests::Asked, "a break"), (Rests::Unreached, "reached")] {
            let Going { what, figures, share } = fetching(Some(rests));
            assert!(what.contains(why) && what.contains("goes on by itself"), "{what}");
            assert_eq!((figures, share), (None, 0.25));
        }
        assert_eq!(Going::of(&Bar::Done { with: 3, without: None }), None);
    }

    #[test]
    fn songs_without_lyrics_are_told_with_the_setting_that_helps_and_only_when_there_are_some() {
        assert_eq!(counted(2_104, None), "2,104 songs with lyrics");
        assert_eq!(counted(1, Some(0)), "1 song with lyrics");
        let told = counted(2_104, Some(1_206));
        assert!(told.starts_with("2,104 songs with lyrics, 1,206 without.") && told.contains("Settings"), "{told}");
    }

    #[test]
    fn the_phrase_shows_however_far_into_its_line_it_is() {
        let said = |typed: &str, line: &str| {
            let [before, part, after] = quoted(&Phrase::of(typed).unwrap(), line);
            assert_eq!(part.to_lowercase(), typed);
            (before.to_string(), after.to_string())
        };
        let boats = |before: &str, after: &str| (before.to_owned(), after.to_owned());
        assert_eq!(
            said("paper boats", "The Paper Boats go down the river"),
            boats("\u{201c}The ", " go down the river\u{201d}")
        );
        let far = "a lantern on every post along the quay and nobody awake to see it when the paper boats go";
        assert_eq!(said("paper boats", far), boats("\u{201c}\u{2026}and nobody awake to see it when the ", " go\u{201d}"));
        // A long phrase from the start of its line on has nothing before it.
        let long = &far[..SEEN + 5];
        assert_eq!(said(long.trim(), far).0, "\u{201c}");
        // Without spaces to begin at, between two letters.
        let boat = format!("{}ab", "\u{821f}".repeat(40));
        assert_eq!(said("ab", &boat).0, format!("\u{201c}\u{2026}{}", "\u{821f}".repeat(14)));
    }
}
