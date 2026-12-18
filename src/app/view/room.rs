//! The Room tab: floating pieces, as the Mornye tab's one. Outside a room,
//! that rooms are a beta and what one gives away, what one is, what this
//! player is called in one, the field that takes a
//! friend's invite and the cell that opens a room of one's own. Hosting,
//! the room's controls and no more: the invite beside the cell that copies
//! it, who asks to be let in and who is in, each beside what the host may
//! do with them. A guest has two pieces side by side, one under the other
//! where the tab is narrow: the room, with who is in it, and what played
//! there, the last first, which stays to look back in once the room is
//! left.

use nsh_base::{input, theme};
use nsh_core::prelude::*;

use super::mornye::{action, names, row};
use crate::app::room::{Message as RoomMessage, Person, Stage};
use crate::app::store::{store, Store};
use crate::app::Message;
use crate::platform::room::Song;
use crate::theme as tokens;
use crate::ui::{self, hint};

/// A piece: at most this wide and, beside another, at least this wide;
/// with this much around the pieces and between two.
const PIECE_MAX_WIDTH: f32 = 520.0;
const PIECE_MIN_WIDTH: f32 = 280.0;
const PIECE_MARGIN: f32 = 16.0;
const PIECE_GAP: f32 = 16.0;
/// A trailing cell (`Join`, `Copy`, `Accept`).
const ACTION_WIDTH: f32 = 60.0;
const CELL_PADDING: f32 = 10.0;
const TEXT_SIZE: f32 = 11.0;
/// A track's row under its top line, as the Mornye tab's.
const SONG_HEIGHT: f32 = 44.0;
/// A heading's row under its top line, and its tag: as a section's title.
const HEADING_HEIGHT: f32 = 28.0;
const HEADING_TEXT_SIZE: f32 = 10.0;
const HEADING_LETTER_SPACING: f32 = 0.8;
/// What the fields take: an invite and what a message put around it, and
/// a name as long as one is shown.
const INVITE_LENGTH: u32 = 256;
const NAME_LENGTH: u32 = 40;

/// What a room is not yet, and what it gives away: said before one is
/// opened or joined.
const BETA: &str = "Rooms are a beta. There is no audio yet: a room shows what plays, you do not \
                    hear it. And the people in a room can see each other's IP address.";
/// What to do with a room that does not work.
const REPORT: &str = "A room that does not work? Send its log to the developer.";

/// The Room tab: its pieces, across the top of the tab's middle; the tab
/// scrolls when they have more rows than room. What played shows beside the
/// room to a guest, and to who was one until it is cleared; a host, who
/// plays it, has no use for it.
pub(super) fn room() -> impl IntoElement {
    let store = store();
    let stage = store.select(|model| model.room.stage());
    let looks_back = store.select(|model| match model.room.stage() {
        Stage::Guest => true,
        Stage::Outside | Stage::Asking => !model.room.played().is_empty(),
        Stage::Opening | Stage::Hosting => false,
    });
    // What was pasted stays while its host is asked: an invite that reached
    // nobody is there to try again.
    let pasted = signal(String::new());
    let controls = move || {
        piece()
            .child(dynamic(move || match stage.get() {
                Stage::Outside => outside(store, pasted).into_element(),
                Stage::Opening => waiting(store, "Opening a room\u{2026}").into_element(),
                Stage::Hosting => hosting(store).into_element(),
                Stage::Asking => waiting(
                    store,
                    "Looking for the room and asking its host to let you in. That is up to \
                     them: it takes as long as they do\u{2026}",
                )
                .into_element(),
                Stage::Guest => guest(store).into_element(),
            }))
            .child(report())
    };

    scroll()
        .flex_1()
        .min_h(px(0.0))
        .child(dynamic(move || {
            let pieces = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .justify_center()
                .items_start()
                .gap(px(PIECE_GAP))
                .p(px(PIECE_MARGIN))
                .child(controls());
            if looks_back.get() {
                pieces.child(piece().child(played(store))).into_element()
            } else {
                pieces.into_element()
            }
        }))
}

/// A floating piece: it takes the room there is up to its most, and goes
/// under the one before it where two do not fit side by side. Alone on its
/// line it is as narrow as the tab is: a piece wider than its tab would
/// have its two ends cut off.
fn piece() -> View {
    view()
        .flex_grow(1.0)
        .flex_shrink(1.0)
        .basis(px(PIECE_MIN_WIDTH))
        .min_w(px(0.0))
        .max_w(px(PIECE_MAX_WIDTH))
        .bg(move || theme().card)
        .border_1()
        .border_color(move || theme().border)
}

/// In no room: what one is, what this player is called in one, the field
/// for a friend's invite beside the cell that joins its room, the cell
/// that opens a room of one's own, and why the last room was not opened or
/// joined, or ended.
fn outside(store: Store, pasted: Signal<String>) -> View {
    let border = move || theme().border;
    let name = store.select(|model| model.room.name().to_owned());
    let name = signal(name.get_untracked());
    let unready = computed(move || pasted.with(|pasted| pasted.trim().is_empty()));
    let join = move || {
        if !unready.get_untracked() {
            store.dispatch(Message::Room(RoomMessage::JoinPressed(
                pasted.get_untracked(),
            )));
        }
    };

    let named = row(ui::ROW_HEIGHT)
        .child(
            view()
                .w(px(ui::LABEL_COLUMN_WIDTH))
                .h_full()
                .flex_shrink_0()
                .px(px(CELL_PADDING))
                .justify_center()
                .border_r_1()
                .border_color(border)
                .child(
                    text("Your name")
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(field(
            name,
            "What friends see you as",
            NAME_LENGTH,
            move |typed| store.dispatch(Message::Room(RoomMessage::Named(typed.to_owned()))),
            || {},
        ));
    let entry = row(ui::ROW_HEIGHT)
        .child(field(
            pasted,
            "Paste a friend's invite",
            INVITE_LENGTH,
            |_| {},
            join,
        ))
        .child(
            action("Join", true, join)
                .w(px(ACTION_WIDTH))
                .h_full()
                .border_l_1()
                .border_color(border)
                .disabled(unready),
        );
    let create = row(ui::ROW_HEIGHT).child(
        action("Open a room", true, move || {
            store.dispatch(Message::Room(RoomMessage::CreatePressed));
        })
        .flex_1()
        .h_full(),
    );

    let said = store.select(|model| model.room.said().map(str::to_owned));
    let wrong = computed(move || said.with(Option::is_some));
    let why = move || SharedString::from(said.get().unwrap_or_default());

    view()
        .w_full()
        .child(ui::warning_strip(BETA))
        .child(
            ui::strip(
                "A room shows the friends you let in who is there and what plays, as it plays; \
                 what played stays with them to look back in. Open one and send its invite, or \
                 paste the invite a friend sent you.",
            )
            .border_t_1()
            .border_color(border),
        )
        .child(named)
        .child(entry)
        .child(create)
        .child(when(wrong, move || {
            ui::warning_strip(why).border_t_1().border_color(border)
        }))
}

/// A field cell of a row: it fills what the row has left, on `background`
/// while it is typed in. `on_change` is told what was typed, which `value`
/// then holds.
fn field(
    value: Signal<String>,
    placeholder: &'static str,
    most: u32,
    on_change: impl Fn(&str) + 'static,
    on_submit: impl Fn() + 'static,
) -> View {
    let typed = input()
        .value(value)
        .on_change(move |text: &str| {
            value.set(text.to_owned());
            on_change(text);
        })
        .on_submit(move |_: &str| on_submit())
        .select_text_on_focus(true)
        .max_length(most)
        .placeholder(placeholder)
        .placeholder_color(|| color(tokens::text_faint()))
        .caret_color(|| color(theme().primary))
        .selection_color(|| color(theme().card).blend(color(theme().primary.opacity(0.35))))
        .flex_1()
        .min_w(px(0.0))
        .text_size(px(TEXT_SIZE))
        .text_color(move || theme().foreground);

    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .px(px(CELL_PADDING))
        .focus_within(|s| s.bg(move || theme().background))
        .child(typed)
}

/// A room is being opened, or its host asked: what is waited for, and the
/// cell that gives it up.
fn waiting(store: Store, said: &'static str) -> View {
    view().w_full().child(ui::warning_strip(said)).child(
        row(ui::ROW_HEIGHT).child(
            action("Cancel", false, move || {
                store.dispatch(Message::Room(RoomMessage::LeavePressed));
            })
            .flex_1()
            .h_full(),
        ),
    )
}

/// The last row of the room's piece, wherever this player is: what to do
/// with a room that does not work, beside the cell that copies the link's
/// log ([`crate::platform::room::log`]). A tester has no console to read
/// it in.
fn report() -> View {
    let border = move || theme().border;
    let copied = signal(false);
    let copy = row(ui::ROW_HEIGHT)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(CELL_PADDING))
                .justify_center()
                .tooltip(hint(REPORT))
                .child(
                    text(REPORT)
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            action("Copy log", false, move || {
                let written = set_clipboard_text(crate::platform::room::log());
                spawn(async move {
                    if !matches!(written.await, nsh_core::element::ClipboardWrite::Failed) {
                        copied.set(true);
                    }
                });
            })
            .h_full()
            .border_l_1()
            .border_color(border),
        );

    view().w_full().child(copy).child(when(copied, move || {
        ui::strip("The log is on the clipboard: paste it into a message to the developer.")
            .border_t_1()
            .border_color(border)
    }))
}

/// Hosting: what to do with the invite, the invite (whole on hover) beside
/// the cell that copies it, who asks and who is in, and the cell that
/// closes the room.
fn hosting(store: Store) -> View {
    let border = move || theme().border;
    let invite = store.select(|model| {
        let invite = model.room.invite();
        invite.map(ToString::to_string).unwrap_or_default()
    });
    let written = move || SharedString::from(invite.get());
    let copied = signal(false);

    let shown = row(ui::ROW_HEIGHT)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(CELL_PADDING))
                .justify_center()
                .tooltip(hint(written))
                .child(
                    text(written)
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || theme().foreground),
                ),
        )
        .child(
            action("Copy", true, move || {
                let written = set_clipboard_text(invite.get_untracked());
                spawn(async move {
                    if !matches!(written.await, nsh_core::element::ClipboardWrite::Failed) {
                        copied.set(true);
                    }
                });
            })
            .w(px(ACTION_WIDTH))
            .h_full()
            .border_l_1()
            .border_color(border),
        );
    let close = row(ui::ROW_HEIGHT).child(
        action("Close the room", false, move || {
            store.dispatch(Message::Room(RoomMessage::LeavePressed));
        })
        .flex_1()
        .h_full(),
    );

    view()
        .w_full()
        .child(ui::strip(
            "Your room is open. Send its invite to a friend: whoever has it may ask to be let \
             in, and is in once you accept. Keep it between you; it is of no use once the room \
             is closed.",
        ))
        .child(shown)
        .child(when(copied, move || {
            ui::strip("The invite is on the clipboard.")
                .border_t_1()
                .border_color(border)
        }))
        .child(people(store))
        .child(close)
}

/// Who asks to be let in, each beside the cells that accept and decline,
/// then who is in, each beside the cell that removes; one line that says
/// so while there is nobody.
fn people(store: Store) -> impl IntoElement {
    let people = store.select(|model| (model.room.asking().to_vec(), model.room.guests().to_vec()));
    dynamic(move || {
        let (asking, guests) = people.get();
        let list = view().w_full().child(heading("People"));
        if asking.is_empty() && guests.is_empty() {
            return list
                .child(nothing("Nobody is in the room yet."))
                .into_element();
        }
        let list = asking.into_iter().fold(list, |list, person| {
            let Person { id, name } = person;
            list.child(
                person_row(format!("{name} asks to be let in"))
                    .child(cell("Accept", true, move || {
                        store.dispatch(Message::Room(RoomMessage::AcceptPressed(id)));
                    }))
                    .child(cell("Decline", false, move || {
                        store.dispatch(Message::Room(RoomMessage::DeclinePressed(id)));
                    })),
            )
        });
        let list = guests.into_iter().fold(list, |list, person| {
            let Person { id, name } = person;
            list.child(person_row(name).child(cell("Remove", false, move || {
                store.dispatch(Message::Room(RoomMessage::RemovePressed(id)));
            })))
        });
        list.into_element()
    })
}

/// A person's row: what is said of them, on one line and whole on hover;
/// the caller adds its cells.
fn person_row(said: String) -> View {
    row(ui::ROW_HEIGHT).child(
        view()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .px(px(CELL_PADDING))
            .justify_center()
            .tooltip(hint(said.clone()))
            .child(
                text(said)
                    .text_size(px(TEXT_SIZE))
                    .number_of_lines(1)
                    .text_color(move || theme().foreground),
            ),
    )
}

/// A trailing cell of a person's row.
fn cell(says: &'static str, accent: bool, on_press: impl Fn() + 'static) -> impl IntoElement {
    action(says, accent, on_press)
        .w(px(ACTION_WIDTH))
        .h_full()
        .border_l_1()
        .border_color(move || theme().border)
}

/// What is said of someone at the end of their row: muted, as wide as it
/// is.
fn label_cell(says: &'static str) -> View {
    view()
        .h_full()
        .flex_shrink_0()
        .px(px(CELL_PADDING))
        .justify_center()
        .child(
            text(says)
                .text_size(px(TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        )
}

/// In a friend's room: whose it is, who is in it, and the cell that
/// leaves.
fn guest(store: Store) -> View {
    let host = store.select(|model| model.room.host().unwrap_or_default().to_owned());
    let whose = move || SharedString::from(format!("You are in the room of {}.", host.get()));
    let leave = row(ui::ROW_HEIGHT).child(
        action("Leave the room", false, move || {
            store.dispatch(Message::Room(RoomMessage::LeavePressed));
        })
        .flex_1()
        .h_full(),
    );

    view()
        .w_full()
        .child(ui::strip(whose))
        .child(listeners(store))
        .child(leave)
}

/// Who is in the room this player is a guest of: its host, then everyone
/// the host let in, this player among them.
fn listeners(store: Store) -> impl IntoElement {
    let people = store.select(|model| {
        let host = model.room.host().unwrap_or_default().to_owned();
        (host, model.room.listeners().to_vec())
    });
    dynamic(move || {
        let (host, listeners) = people.get();
        let list = view()
            .w_full()
            .child(heading("People"))
            .child(person_row(host).child(label_cell("Host")));
        listeners
            .into_iter()
            .fold(list, |list, name| list.child(person_row(name)))
            .into_element()
    })
}

/// What played in the rooms this player was a guest of, the last first: a
/// row a track, its name over its tags, the one that plays now marked.
/// Its title has the cells that copy the list and clear it.
fn played(store: Store) -> View {
    let border = move || theme().border;
    let songs = store.select(|model| (model.room.played().to_vec(), model.room.playing().cloned()));
    let empty = computed(move || songs.with(|(played, _)| played.is_empty()));
    let copied = signal(false);

    // The piece's first row: under the piece's own edge, it has no line.
    let title = view()
        .w_full()
        .h(px(HEADING_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(CELL_PADDING))
                .justify_center()
                .child(tag("Played")),
        )
        .child(
            action("Copy", true, move || {
                let (played, _) = songs.get_untracked();
                let written = set_clipboard_text(written(&played));
                spawn(async move {
                    if !matches!(written.await, nsh_core::element::ClipboardWrite::Failed) {
                        copied.set(true);
                    }
                });
            })
            .h_full()
            .border_l_1()
            .border_color(border)
            .disabled(empty),
        )
        .child(
            action("Clear", false, move || {
                copied.set(false);
                store.dispatch(Message::Room(RoomMessage::ClearPlayedPressed));
            })
            .h_full()
            .border_l_1()
            .border_color(border)
            .disabled(empty),
        );
    let list = dynamic(move || {
        let (played, playing) = songs.get();
        if played.is_empty() {
            return nothing("Nothing has played yet.").into_element();
        }
        let rows = played.into_iter().enumerate();
        rows.fold(view().w_full(), |list, (index, song)| {
            let now = index == 0 && playing.as_ref() == Some(&song);
            let shown = row(SONG_HEIGHT).child(names(song.title.clone(), byline(&song)));
            if now {
                list.child(shown.child(label_cell("Playing")))
            } else {
                list.child(shown)
            }
        })
        .into_element()
    });

    view()
        .w_full()
        .child(title)
        .child(when(copied, move || {
            ui::strip("What played is on the clipboard.")
                .border_t_1()
                .border_color(border)
        }))
        .child(list)
}

/// A track's tags under its name: who it is by, its album and its year,
/// those it has.
fn byline(song: &Song) -> String {
    let year = song.year.map(|year| year.to_string());
    let tags = [Some(&song.artist), Some(&song.album), year.as_ref()];
    let told: Vec<&str> = tags
        .into_iter()
        .flatten()
        .map(String::as_str)
        .filter(|tag| !tag.is_empty())
        .collect();
    told.join(" \u{b7} ")
}

/// What played, as it is copied: a line a track, the last first, its name
/// and then the tags it has.
fn written(played: &[Song]) -> String {
    let line = |song: &Song| {
        let mut line = song.title.clone();
        for tag in [&song.artist, &song.album] {
            if !tag.is_empty() {
                line.push_str(" \u{2014} ");
                line.push_str(tag);
            }
        }
        if let Some(year) = song.year {
            line.push_str(&format!(" ({year})"));
        }
        line
    };
    played.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// The tag over a part of the piece: a row of its own, in a section
/// title's letters.
fn heading(says: &'static str) -> View {
    row(HEADING_HEIGHT)
        .items_center()
        .px(px(CELL_PADDING))
        .child(tag(says))
}

/// A section title's letters.
fn tag(says: &'static str) -> Text {
    ui::caption(says.to_uppercase(), HEADING_TEXT_SIZE)
        .letter_spacing(AbsoluteLength::from(px(HEADING_LETTER_SPACING)))
        .text_color(move || theme().muted_foreground)
}

/// The line that says a part of the piece has nothing in it.
fn nothing(said: &'static str) -> View {
    ui::strip(said)
        .border_t_1()
        .border_color(move || theme().border)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(artist: &str, album: &str, year: Option<u32>) -> Song {
        Song {
            title: "One".to_owned(),
            artist: artist.to_owned(),
            album: album.to_owned(),
            year,
        }
    }

    #[test]
    fn a_track_is_shown_and_copied_with_the_tags_it_has() {
        let whole = song("Someone", "Songs", Some(1997));
        let bare = song("", "", None);
        let some = song("", "Songs", Some(1997));

        assert_eq!(byline(&whole), "Someone \u{b7} Songs \u{b7} 1997");
        assert_eq!(byline(&bare), "");
        assert_eq!(byline(&some), "Songs \u{b7} 1997");

        assert_eq!(written(&[]), "");
        assert_eq!(
            written(&[whole, bare, some]),
            "One \u{2014} Someone \u{2014} Songs (1997)\nOne\nOne \u{2014} Songs (1997)"
        );
    }
}
