//! What MusicBrainz knows of a song or an album: a panel over the window,
//! as the tag editor is. Under its title it says what is sent where, and
//! how far the lookup is; then come the release the songs are compared
//! with, the others that were found while they are asked for, and what the
//! release would change, a line a change: what the file says, and what
//! MusicBrainz does. Every change is taken until a press leaves it out,
//! and Save writes them; a save that did not write every song stays, to say
//! which and why. Escape, a press outside it and the closing cell close it, and nothing
//! more is asked then.

use nsh_base::{ButtonElement, button, theme};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use super::BAR_ICON_SIZE;
use super::format::length;
use crate::app::musicbrainz::{Candidate, Line, Look, Message as LookMessage, Status};
use crate::app::store::{Store, store};
use crate::app::{Message, Model};
use crate::library::musicbrainz::changes::{Field, Line as Changed, Stays, count};
use crate::library::musicbrainz::cover::Picture;
use crate::library::musicbrainz::matching::Sureness;
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{
    self, caption, chrome_accent_button, Edge, hint, Icon, list, PanelFit, sign_button, strip,
    tick_cell, Tone, warning_strip, window_panel,
};

const LABEL: &str = "Look up on MusicBrainz";
/// What is sent, said for as long as the panel is open.
const SENT: &str = "The title, artist, album and MusicBrainz ids of what is looked up, and how \
                    many tracks an album has, are sent to musicbrainz.org. The id of the release \
                    is sent to coverartarchive.org for its cover, which comes from archive.org.";
/// The panel: as wide and as tall as this, where the window has room.
const PANEL_WIDTH: f32 = 860.0;
const PANEL_HEIGHT: f32 = 720.0;
/// The title and the titles over the parts, 28 and the bottom line.
const TITLE_CELL: f32 = 28.0;
const TITLE_HEIGHT: f32 = TITLE_CELL + CHROME_BORDER_WIDTH;
const TITLE_TEXT_SIZE: f32 = 10.0;
const TITLE_LETTER_SPACING: f32 = 0.8;
/// A release, two lines of text; a song; a change; the cover. Each and its
/// bottom line.
const RELEASE_HEIGHT: f32 = 44.0 + CHROME_BORDER_WIDTH;
const SONG_HEIGHT: f32 = 32.0 + CHROME_BORDER_WIDTH;
const CHANGE_HEIGHT: f32 = 28.0 + CHROME_BORDER_WIDTH;
const COVER_HEIGHT: f32 = 56.0 + CHROME_BORDER_WIDTH;
const PICTURE_SIDE: f32 = 40.0;
const PADDING: f32 = 10.0;
const TEXT_SIZE: f32 = 11.0;
const NAME_TEXT_SIZE: f32 = 12.0;
const TAG_TEXT_SIZE: f32 = 10.0;
const NAMES_GAP: f32 = 2.0;
/// The cell with the tick of what is taken, and the name of the field.
const LABEL_END: f32 = 128.0;
/// The cell at the end of a change that shows it under each song: every
/// row leaves its room, so that what is there now and what would be stand
/// under their titles.
const SPLIT_WIDTH: f32 = 76.0;
/// What is left out is drawn this faint.
const LEFT_OPACITY: f32 = 0.45;
const LEFT_PADDING_Y: f32 = 6.0;
/// The row that says how much is taken, with Save at its end.
const SUMMARY_HEIGHT: f32 = 32.0 + CHROME_BORDER_WIDTH;

/// The lookup, while the model has one.
pub(in crate::app) fn musicbrainz() -> impl IntoElement {
    let store = store();
    let open = store.select(|model| model.musicbrainz.look().is_some());
    when(open, move || panel(store))
}

fn send(store: Store, message: LookMessage) {
    store.dispatch(Message::MusicBrainz(message));
}

/// Something of the lookup, or `otherwise` once it is closed.
fn of<T: Clone + PartialEq + 'static>(
    store: Store,
    otherwise: T,
    read: impl Fn(&Look) -> T + 'static,
) -> Memo<T> {
    store.select(move |model| {
        let look = model.musicbrainz.look();
        look.map_or_else(|| otherwise.clone(), &read)
    })
}

fn panel(store: Store) -> impl IntoElement {
    let border = move || theme().border;
    let close = move || send(store, LookMessage::Closed);
    let title = store.peek(|model| model.musicbrainz.look().map(Look::title).unwrap_or_default());
    let status = of(store, None, |look| Some(look.status()));
    let cover = of(store, None, Look::cover_said);
    let rows = of(store, 0, |look| look.lines().len());
    let taken = of(store, None, |look| {
        look.comparison().filter(|_| !look.over()).map(|_| {
            let accepted = look.accepted();
            let changes: usize = accepted.iter().map(|song| count(&song.edit)).sum();
            (changes, accepted.len())
        })
    });
    let summary = computed(move || {
        SharedString::from(match taken.get() {
            None => String::new(),
            Some((0, _)) => "Nothing to change".to_owned(),
            Some((changes, songs)) => format!(
                "{} in {}",
                counted(changes, "change", "changes"),
                counted(songs, "song", "songs")
            ),
        })
    });
    let compared = computed(move || taken.with(Option::is_some));
    let unsavable = of(store, true, |look| !look.open() || look.accepted().is_empty());

    let content = move |PanelFit { width, height, .. }: PanelFit| {
        view()
            .w(move || px(width.get()))
            .h(move || px(height.get()))
            .bg(move || theme().popover)
            .border_1()
            .border_color(border)
            .child(
                view()
                    .h(px(TITLE_HEIGHT))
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
                            .justify_center()
                            .px(px(PADDING))
                            .role(AccessibilityRole::Header)
                            .tooltip(hint(SharedString::from(title.clone())))
                            .child(heading(title.to_uppercase())),
                    )
                    .child(
                        sign_button(
                            Icon::Close,
                            BAR_ICON_SIZE,
                            "Close",
                            Tone::Danger,
                            Edge::Left,
                            close,
                        ),
                    ),
            )
            .child(strip(SENT).border_b_1().border_color(border))
            .child(dynamic(move || {
                status.get().map(|status| said(store, status, || LookMessage::RetryPressed))
            }))
            .child(dynamic(move || {
                cover.get().map(|status| said(store, status, || LookMessage::CoverRetryPressed))
            }))
            .child(
                list(move || rows.get(), move |at| line(store, at))
                    .estimated_item_size(px(CHANGE_HEIGHT))
                    .flex_1(),
            )
            .child(when(compared, move || {
                view()
                    .w_full()
                    .h(px(SUMMARY_HEIGHT))
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .bg(move || theme().card)
                    .border_t_1()
                    .border_color(border)
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(PADDING))
                            .role(AccessibilityRole::Text)
                            .child(
                                text(summary)
                                    .text_size(px(TEXT_SIZE))
                                    .number_of_lines(1)
                                    .tabular_nums()
                                    .text_color(move || theme().muted_foreground),
                            ),
                    )
                    .child(
                        chrome_accent_button("Save", move || {
                            send(store, LookMessage::SavePressed);
                        })
                        .h_full()
                        .flex_shrink_0()
                        .disabled(unsavable)
                        .style_when(unsavable, |s| s.opacity(LEFT_OPACITY))
                        .border_l_1()
                        .border_color(border),
                    )
            }))
    };
    window_panel((LABEL, "Close"), close, (PANEL_WIDTH, PANEL_HEIGHT), content)
}

/// "1 change", "3 changes".
fn counted(count: usize, one: &str, more: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { more })
}

fn heading(says: impl Into<SharedString>) -> Text {
    let says: SharedString = says.into();
    caption(says, TITLE_TEXT_SIZE)
        .letter_spacing(AbsoluteLength::from(px(TITLE_LETTER_SPACING)))
        .text_color(move || theme().muted_foreground)
}

/// How far the lookup is, or its cover; with the cell that asks `again`
/// when a question failed.
fn said(
    store: Store,
    Status { said, warning, failed }: Status,
    again: fn() -> LookMessage,
) -> View {
    let border = move || theme().border;
    let said = SharedString::from(said);
    let line = if warning { warning_strip(said) } else { strip(said) };
    let row = view().w_full().flex_shrink_0().flex_row().border_b_1().border_color(border);
    row.child(line.flex_1().min_w(px(0.0))).when_some(failed.then_some(()), |row, ()| {
        row.child(
            ui::button("Try again", move || send(store, again()))
                .border_l_1()
                .border_color(border),
        )
    })
}

/// What a line of the list shows.
#[derive(Debug, Clone, PartialEq, Default)]
enum Row {
    #[default]
    Nothing,
    Releases {
        /// How many beside the one that is picked.
        others: usize,
        /// They are listed; and whether the user can have them listed or
        /// not.
        listed: bool,
        foldable: bool,
        /// More can be looked for.
        more: bool,
    },
    Release {
        id: String,
        name: String,
        details: String,
        /// How sure it is, or what speaks against it.
        said: String,
        doubt: bool,
        picked: bool,
    },
    Changes,
    /// A song that was not saved, and why.
    Left {
        title: String,
        why: String,
    },
    Cover {
        line: Changed,
        /// What the song has and the release does: each its picture and
        /// what is said of it.
        was: (Option<Picture>, String),
        now: (Option<Picture>, String),
        taken: bool,
        split: Option<Field>,
    },
    Song {
        line: Changed,
        title: String,
        /// The track it is and both lengths, or why it stays as it is.
        said: String,
        /// Whether it is taken; none when it cannot be.
        taken: Option<bool>,
    },
    Change {
        line: Changed,
        label: &'static str,
        was: String,
        now: String,
        taken: bool,
        /// It is every song's, and can be shown under each.
        split: Option<Field>,
        /// Why it is not written though it is taken.
        withheld: Option<&'static str>,
    },
}

impl Row {
    fn of(model: &Model, index: usize) -> Self {
        let look = model.musicbrainz.look();
        let Some((look, line)) = look.and_then(|look| Some((look, look.lines().get(index)?)))
        else {
            return Self::Nothing;
        };
        match line {
            Line::Releases => Self::Releases {
                others: look.others(),
                listed: look.others_listed(),
                foldable: look.foldable(),
                more: look.offers_more(),
            },
            Line::Release(place) => {
                let candidate = look.candidate(*place);
                candidate.map_or(Self::Nothing, |found| release_row(look, found))
            }
            Line::Changes => Self::Changes,
            Line::Left(place) => {
                look.left(*place).map_or(Self::Nothing, |(title, why)| Self::Left {
                    title: title.clone(),
                    why: why.clone(),
                })
            }
            Line::Changed(line) => changed_row(look, *line).unwrap_or_default(),
        }
    }
}

fn release_row(look: &Look, candidate: &Candidate) -> Row {
    let Candidate { release, matched } = candidate;
    let formats: Vec<&str> = {
        let mut formats: Vec<&str> =
            release.discs.iter().filter_map(|disc| disc.format.as_deref()).collect();
        formats.dedup();
        formats
    };
    let discs = release.discs.len();
    let format = match (discs, formats.join(" + ")) {
        (_, formats) if formats.is_empty() => None,
        (0 | 1, formats) => Some(formats),
        (discs, formats) => Some(format!("{discs} \u{d7} {formats}")),
    };
    let kind = release.kind.iter().chain(&release.also).cloned().collect::<Vec<_>>().join(", ");
    let details = [
        release.date.clone(),
        release.country.clone(),
        format,
        Some(counted(release.track_count as usize, "track", "tracks")),
        Some(kind).filter(|kind| !kind.is_empty()),
        // What is official goes without saying.
        release.status.clone().filter(|status| status != "Official"),
        Some(release.note.clone()).filter(|note| !note.is_empty()),
    ];
    let name = match release.artist.as_str() {
        "" => release.title.clone(),
        artist => format!("{} \u{2014} {artist}", release.title),
    };
    let doubt = !matched.against.is_empty();
    let said = if doubt {
        matched.against.join(", ")
    } else if !release.whole {
        String::new()
    } else {
        match matched.sureness {
            Sureness::Sure => "Fits",
            Sureness::Likely => "Probably fits",
            Sureness::Unsure => "May not fit",
        }
        .to_owned()
    };
    Row::Release {
        id: release.id.clone(),
        name,
        details: details.into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} "),
        said,
        doubt,
        picked: look.is_picked(candidate),
    }
}

fn changed_row(look: &Look, line: Changed) -> Option<Row> {
    let comparison = look.comparison()?;
    Some(match line {
        Changed::Shared(Field::Cover) => {
            let shared = comparison.shared(Field::Cover)?;
            let (was, now) = comparison.pictures(None)?;
            Row::Cover {
                line,
                was: (was.cloned(), shared.was.to_owned()),
                now: (Some(now.clone()), shared.now.to_owned()),
                taken: shared.taken,
                split: Some(Field::Cover),
            }
        }
        Changed::Change(index, Field::Cover) => {
            let song = comparison.songs.get(index)?;
            let change = song.changes.iter().find(|change| change.field == Field::Cover)?;
            let (was, now) = comparison.pictures(Some(index))?;
            Row::Cover {
                line,
                was: (was.cloned(), change.was.clone()),
                now: (Some(now.clone()), change.now.clone()),
                taken: change.taken && song.accepted(),
                split: None,
            }
        }
        Changed::Shared(field) => {
            let shared = comparison.shared(field)?;
            Row::Change {
                line,
                label: field.label(),
                was: shared.was.to_owned(),
                now: shared.now.to_owned(),
                taken: shared.taken,
                split: Some(field),
                withheld: comparison.withheld(field),
            }
        }
        Changed::Release => {
            let (was, now) = comparison.release_change()?;
            Row::Change {
                line,
                label: "Release ID",
                was: was.unwrap_or_default().to_owned(),
                now: now.to_owned(),
                taken: comparison.release_taken,
                split: None,
                withheld: comparison.release_withheld(),
            }
        }
        Changed::Song(index) => {
            let song = comparison.songs.get(index)?;
            let said = match (&song.stays, &song.counterpart) {
                _ if song.refused.is_some() => {
                    format!("Stays as it is. {}", song.refused.unwrap_or_default())
                }
                (Some(Stays::Unwritable(why)), _) => format!("Stays as it is. {why}"),
                (Some(Stays::NoCounterpart), _) | (None, None) => {
                    "Stays as it is: the release has no such track".to_owned()
                }
                (None, Some((name, theirs))) => {
                    let lengths = [look.length(index), *theirs];
                    let lengths: Vec<_> = lengths.into_iter().flatten().map(length).collect();
                    let same = song.changes.is_empty().then_some("nothing to change");
                    [Some(name.clone()), Some(lengths.join(" / ")), same.map(str::to_owned)]
                        .into_iter()
                        .flatten()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" \u{b7} ")
                }
            };
            Row::Song {
                line,
                title: song.title.clone(),
                said,
                taken: (song.stays.is_none() && song.refused.is_none()).then_some(!song.left),
            }
        }
        Changed::Change(index, field) => {
            let song = comparison.songs.get(index)?;
            let change = song.changes.iter().find(|change| change.field == field)?;
            Row::Change {
                line,
                label: field.label(),
                was: change.was.clone(),
                now: change.now.clone(),
                taken: change.taken && song.accepted(),
                split: None,
                withheld: comparison.withheld(field),
            }
        }
    })
}

/// A cell of the list: it shows whichever line it is given, made again
/// when that is another.
fn line(store: Store, at: Position) -> impl IntoElement {
    let row = store.select(move |model| Row::of(model, at.index()));
    view().w_full().child(dynamic(move || {
        let row = row.get();
        untracked(move || match row {
            Row::Nothing => view().into_element(),
            Row::Releases {
                others,
                listed,
                foldable,
                more,
            } => releases(store, others, listed, foldable, more).into_element(),
            Row::Release {
                id,
                name,
                details,
                said,
                doubt,
                picked,
            } => release(store, id, [name, details, said], doubt, picked).into_element(),
            Row::Changes => changes().into_element(),
            Row::Left { title, why } => left(title, why).into_element(),
            Row::Cover {
                line,
                was,
                now,
                taken,
                split,
            } => framed(COVER_HEIGHT)
                .child(cover(store, line, was, now, taken))
                .child(split_cell(store, split))
                .into_element(),
            Row::Song {
                line,
                title,
                said,
                taken,
            } => song(store, line, title, said, taken).into_element(),
            Row::Change {
                line,
                label,
                was,
                now,
                taken,
                split,
                withheld,
            } => {
                let pressed = change(store, line, label, [was, now], taken, withheld);
                framed(CHANGE_HEIGHT)
                    .child(pressed)
                    .child(split_cell(store, split))
                    .into_element()
            }
        })
    }))
}

/// The cell that shows a change all songs share under each of them.
fn split_cell(store: Store, split: Option<Field>) -> AnyElement {
    let Some(field) = split else {
        return no_split().into_element();
    };
    ui::button("Each song", move || send(store, LookMessage::SplitPressed(field)))
        .w(px(SPLIT_WIDTH))
        .justify_center()
        .tooltip(hint("Shows this change under each song"))
        .border_l_1()
        .border_color(move || theme().border)
        .into_element()
}

/// The room of [`SPLIT_WIDTH`] in a row that has no such cell.
fn no_split() -> View {
    view().w(px(SPLIT_WIDTH)).flex_shrink_0()
}

/// The half of a row that says what is there now, after its tick and its
/// name. The tick is in it, so that the halves meet at one place however
/// tall the rows are, and their ticks wide.
fn now_half(tick: impl IntoElement, label: impl IntoElement, was: View) -> View {
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .child(tick)
        .child(label)
        .child(was)
}

/// A row of the list, `height` tall with the line under it.
fn framed(height: f32) -> View {
    view()
        .w_full()
        .h(px(height))
        .flex_row()
        .border_b_1()
        .border_color(move || theme().border)
}

/// The title over the releases, with the cells that list the others and
/// that look for more.
fn releases(store: Store, others: usize, listed: bool, foldable: bool, more: bool) -> View {
    let border = move || theme().border;
    let title = match (foldable, others) {
        (true, 1) => "RELEASE \u{b7} 1 OTHER".to_owned(),
        (true, others) => format!("RELEASE \u{b7} {others} OTHERS"),
        (false, 0) => "RELEASE".to_owned(),
        (false, _) => "RELEASES".to_owned(),
    };
    let says = if listed { "Hide others" } else { "Show others" };
    framed(TITLE_HEIGHT)
        .bg(move || theme().card)
        .items_center()
        .child(view().flex_1().min_w(px(0.0)).px(px(PADDING)).child(heading(title)))
        .when_some(more.then_some(()), |row, ()| {
            row.child(
                ui::button("Look for more", move || send(store, LookMessage::MorePressed))
                    .border_l_1()
                    .border_color(border),
            )
        })
        .when_some(foldable.then_some(()), |row, ()| {
            row.child(
                ui::button(says, move || send(store, LookMessage::OthersShown(!listed)))
                    .border_l_1()
                    .border_color(border),
            )
        })
}

/// A pressable row, `card` on hover.
fn pressable(label: String, on_press: impl Fn() + 'static) -> ButtonElement {
    button()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .accessibility_label(SharedString::from(label))
        .on_press(on_press)
}

/// One line of text that fills what its row leaves it, told whole on
/// hover.
fn cell(says: String, size: f32, tone: impl Fn() -> AdaptiveColor + 'static) -> View {
    view()
        .flex_1()
        .min_w(px(0.0))
        .px(px(PADDING))
        .tooltip(hint(says.clone()))
        .child(text(says).text_size(px(size)).number_of_lines(1).text_color(tone))
}

/// A release: a press compares the songs with it.
fn release(
    store: Store,
    id: String,
    [name, details, said]: [String; 3],
    doubt: bool,
    picked: bool,
) -> View {
    let whole = format!("{name}\n{details}");
    let label = if picked {
        format!("{name}, compared")
    } else {
        format!("Compare with {name}, {details}")
    };
    let names = view()
        .flex_1()
        .min_w(px(0.0))
        .px(px(PADDING))
        .gap(px(NAMES_GAP))
        .tooltip(hint(whole))
        .child(
            text(name)
                .text_size(px(NAME_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || if picked { theme().primary } else { theme().foreground }),
        )
        .child(
            text(details)
                .text_size(px(TEXT_SIZE))
                .number_of_lines(1)
                .tabular_nums()
                .text_color(move || theme().muted_foreground),
        );
    let tone = move || if doubt { color(tokens::warning()) } else { color(theme().muted_foreground) };
    let said = view().flex_shrink_0().px(px(PADDING)).child(
        text(said).text_size(px(TAG_TEXT_SIZE)).number_of_lines(1).text_color(tone),
    );
    let row = pressable(label, move || {
        send(store, LookMessage::ReleasePressed(id.clone()));
    });
    framed(RELEASE_HEIGHT).child(row.child(tick_cell(move || picked.into())).child(names).child(said))
}

/// A song that was not saved: its title over the reason, which wraps.
fn left(title: String, why: String) -> View {
    view()
        .w_full()
        .px(px(PADDING))
        .py(px(LEFT_PADDING_Y))
        .border_b_1()
        .border_color(move || theme().border)
        .role(AccessibilityRole::Text)
        .child(
            text(title)
                .text_size(px(NAME_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .child(
            text(why)
                .text_size(px(TEXT_SIZE))
                .line_height(nsh_core::LineHeight::Multiple(1.5))
                .text_color(tokens::warning),
        )
}

/// The titles over the changes: what the files say, and what MusicBrainz
/// does.
fn changes() -> View {
    let title = |says: &'static str| view().flex_1().min_w(px(0.0)).px(px(PADDING)).child(heading(says));
    framed(TITLE_HEIGHT)
        .bg(move || theme().card)
        .items_center()
        .child(now_half(
            beside_ticks(CHANGE_HEIGHT),
            view().w(px(LABEL_END - CHANGE_HEIGHT)).flex_shrink_0().px(px(PADDING)).child(heading("CHANGES")),
            title("NOW"),
        ))
        .child(title("MUSICBRAINZ"))
        .child(no_split())
}

/// The room of the tick of a row `height` tall, in one that has none.
fn beside_ticks(height: f32) -> View {
    view().w(px(height)).flex_shrink_0()
}

/// The name of what a row `height` tall changes, behind its tick.
fn label_cell(says: &'static str, height: f32) -> View {
    view().w(px(LABEL_END - height)).flex_shrink_0().px(px(PADDING)).child(
        text(says)
            .text_size(px(TEXT_SIZE))
            .number_of_lines(1)
            .text_color(move || theme().muted_foreground),
    )
}

/// How strongly what would be there is drawn: faint once it is left out.
fn strength(taken: bool) -> f32 {
    if taken { 1.0 } else { LEFT_OPACITY }
}

/// A change: a press leaves it out, or takes it again.
fn change(
    store: Store,
    line: Changed,
    label: &'static str,
    [was, now]: [String; 2],
    taken: bool,
    withheld: Option<&'static str>,
) -> ButtonElement {
    let was = if was.is_empty() { "None".to_owned() } else { was };
    let does = if taken { "taken; press to leave it out" } else { "left out; press to take it" };
    let said = format!("{label}: {was}, to {now}: {does}");
    let row = pressable(said, move || send(store, LookMessage::ChangePressed(line)));
    let now = match withheld {
        Some(why) if taken => cell(why.to_owned(), TEXT_SIZE, move || theme().muted_foreground),
        _ => cell(now, TEXT_SIZE, move || theme().foreground),
    };
    let taken_up = taken && withheld.is_none();
    row.child(now_half(
            tick_cell(move || taken_up.into()),
            label_cell(label, CHANGE_HEIGHT),
            cell(was, TEXT_SIZE, move || theme().muted_foreground),
        ))
        .child(now.opacity(strength(taken)))
}

/// A song, over its changes: a press leaves all of it as it is.
fn song(store: Store, line: Changed, title: String, said: String, taken: Option<bool>) -> View {
    let row = framed(SONG_HEIGHT).bg(move || theme().card.opacity(0.5));
    let name = cell(title.clone(), NAME_TEXT_SIZE, move || theme().foreground);
    let about = cell(said, TEXT_SIZE, move || theme().muted_foreground);
    let Some(taken) = taken else {
        return row
            .items_center()
            .child(now_half(beside_ticks(SONG_HEIGHT), view(), name))
            .child(about)
            .child(no_split());
    };
    let does = if taken { "press to leave it as it is" } else { "left as it is; press to change it" };
    row.child(
        pressable(format!("{title}: {does}"), move || {
            send(store, LookMessage::ChangePressed(line));
        })
        .child(now_half(tick_cell(move || taken.into()), view(), name.opacity(strength(taken))))
        .child(about)
        .child(no_split()),
    )
}

/// A cover: the one that is there, and the release's.
fn cover(
    store: Store,
    line: Changed,
    was: (Option<Picture>, String),
    now: (Option<Picture>, String),
    taken: bool,
) -> ButtonElement {
    let shown = |(picture, said): (Option<Picture>, String)| {
        let said = if said.is_empty() { "None".to_owned() } else { said };
        view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .px(px(PADDING))
            .gap(px(PADDING))
            .when_some(picture.and_then(|picture| picture.uri), |cell, uri| {
                cell.child(
                    image(move || ImageSrc::from(uri.to_string()))
                        .w(px(PICTURE_SIDE))
                        .h(px(PICTURE_SIDE))
                        .flex_shrink_0()
                        .object_fit(ResizeMode::Cover),
                )
            })
            .child(
                text(said)
                    .text_size(px(TEXT_SIZE))
                    .number_of_lines(1)
                    .tabular_nums()
                    .text_color(move || theme().muted_foreground),
            )
    };
    let does = if taken { "taken; press to leave it out" } else { "left out; press to take it" };
    let row = pressable(format!("Cover: {does}"), move || {
        send(store, LookMessage::ChangePressed(line));
    });
    row.child(now_half(tick_cell(move || taken.into()), label_cell("Cover", COVER_HEIGHT), shown(was)))
        .child(shown(now).opacity(strength(taken)))
}
