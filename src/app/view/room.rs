//! The Listen Together tab: floating pieces, as the Mornye tab's one. In no
//! room, Listen Together: the cell that opens a room and the cell that joins
//! one, which gives way to the row a friend's join code is pasted in, over
//! what this player is called in a room. Hosting, the room's join code
//! beside the cell that copies it and the cell that closes the room, and in
//! a second piece the room's participants: who asks to be let in and who
//! is in, each beside what the host may do with them. A guest has the
//! participants over how the room is heard here, when that is not simply
//! the room, and the cell that leaves; and in a second piece what played
//! in the room, the last first, which stays to look back in once the room
//! is left. A track of the room the guest is in has the cell that keeps
//! its file there: what is not kept goes with the room.
//!
//! Two pieces are side by side, one under the other where the tab is
//! narrow, and no taller than the tab leaves them room for: a list that is
//! longer scrolls in its piece.

use nsh_base::{input, theme};
use nsh_core::prelude::*;

use super::mornye::{action, names, row};
use crate::app::room::{Cell, Message as RoomMessage, Person, Stage};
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
/// The rows of a guest's participants that show over what played, where
/// the two are one under the other: the rest scroll, and the half row says
/// so.
const PEOPLE_OVER: f32 = 4.5;
/// A trailing cell (`Join`, `Copy`, `Accept`).
const ACTION_WIDTH: f32 = 60.0;
const CELL_PADDING: f32 = 10.0;
const TEXT_SIZE: f32 = 11.0;
/// A track's row under its top line, as the Mornye tab's.
const SONG_HEIGHT: f32 = 44.0;
/// A piece's title row, and its tag: as a section's title.
const TITLE_HEIGHT: f32 = 28.0;
const TITLE_TEXT_SIZE: f32 = 10.0;
const TITLE_LETTER_SPACING: f32 = 0.8;
/// What the fields take: a join code and what a message put around it, and
/// a name as long as one is shown.
const CODE_LENGTH: u32 = 256;
const NAME_LENGTH: u32 = 40;

/// What the second piece shows, beside the room's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Beside {
    /// A host's: who asks and who is in.
    Participants,
    /// A guest's, and who was one until it is cleared: what played.
    Played,
}

/// The Listen Together tab: the room's piece and, to a host or a guest, a
/// second one beside it, across the top of the tab's middle; under it where
/// the tab has no room for two. A host has its room's participants there; a guest,
/// and who was one until it is cleared, what played. A host, who plays it,
/// has no use for that.
pub(super) fn room() -> impl IntoElement {
    let store = store();
    let stage = store.select(|model| model.room.stage());
    let second = store.select(|model| match model.room.stage() {
        Stage::Hosting => Some(Beside::Participants),
        Stage::Guest => Some(Beside::Played),
        Stage::Outside | Stage::Asking => {
            (!model.room.played().is_empty()).then_some(Beside::Played)
        }
        Stage::Opening => None,
    });
    // What was pasted stays while its host is asked, and the row it was
    // pasted in open: a code that reached nobody is there to try again.
    let pasted = signal(String::new());
    let joining = signal(false);
    let width = signal(0.0_f32);
    let wide = computed(move || {
        width.get() >= 2.0 * PIECE_MIN_WIDTH + PIECE_GAP + 2.0 * PIECE_MARGIN
    });

    view()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .on_layout(move |frame: &Bounds<Points>| {
            let now = frame.size.width.0;
            if width.get_untracked() != now {
                width.set(now);
            }
        })
        .child(dynamic(move || {
            let (stage, second) = (stage.get(), second.get());
            let beside = second.is_some() && wide.get();
            let pieces = view()
                .size_full()
                .p(px(PIECE_MARGIN))
                .gap(px(PIECE_GAP));
            let pieces = if beside {
                pieces.flex_row().justify_center().items_start()
            } else {
                pieces.items_center()
            };
            let own = match stage {
                Stage::Outside => outside(store, pasted, joining),
                Stage::Opening => waiting(store, "Opening a room\u{2026}"),
                Stage::Hosting => hosting(store),
                Stage::Asking => waiting(
                    store,
                    "Looking for the room and asking its host to let you in\u{2026}",
                ),
                Stage::Guest => guest(store, joining, beside),
            };
            let pieces = pieces.child(piece(beside, false).child(own));
            match second {
                Some(Beside::Participants) => {
                    pieces.child(piece(beside, true).child(participants(store)))
                }
                Some(Beside::Played) => pieces.child(piece(beside, true).child(played(store))),
                None => pieces,
            }
            .into_element()
        }))
}

/// A floating piece. `beside` another, it has an equal share of the tab's
/// width and is no taller than the tab leaves room for. One under the
/// other, each is as wide as the tab: the upper one keeps its rows, and
/// the lower one, which `yields`, has what height the tab has left. A
/// list that is longer than its piece scrolls in it ([`listing`]).
fn piece(beside: bool, yields: bool) -> View {
    let piece = view()
        .max_w(px(PIECE_MAX_WIDTH))
        .bg(move || theme().card)
        .border_1()
        .border_color(move || theme().border);
    if beside {
        piece
            .flex_1()
            .min_w(px(0.0))
            .max_h(relative(1.0))
            .overflow_hidden()
    } else if yields {
        piece
            .w_full()
            .flex_shrink(1.0)
            .min_h(px(0.0))
            .overflow_hidden()
    } else {
        piece.w_full().flex_shrink_0()
    }
}

/// What a piece with a list is made of, its rows one under another: the
/// piece's height is its own, so that its list ([`list`]) scrolls in it.
fn listing() -> View {
    view().w_full().flex_shrink(1.0).min_h(px(0.0))
}

/// The rows of a piece, which scroll in it when they are more than it has
/// room for, or than `most` of the height of a person's row when that is
/// given.
fn list(rows: impl IntoElement, most: Option<f32>) -> impl IntoElement {
    let list = scroll().w_full().flex_shrink(1.0).min_h(px(0.0));
    let list = match most {
        Some(most) => list.max_h(px(most * (ui::ROW_HEIGHT + 1.0))),
        None => list,
    };
    list.child(rows)
}

/// In no room: Listen Together, the cells that open a room and that join
/// one, or the row a join code is pasted in once that one is pressed; what
/// this player is called in a room; and why the last room was not opened
/// or joined, or ended.
fn outside(store: Store, pasted: Signal<String>, joining: Signal<bool>) -> View {
    let border = move || theme().border;
    let name = store.select(|model| model.room.name().to_owned());
    let name = signal(name.get_untracked());

    let choices = move || {
        row(ui::ROW_HEIGHT)
            .child(
                action("Open a room", true, move || {
                    store.dispatch(Message::Room(RoomMessage::CreatePressed));
                })
                .flex_1()
                .h_full(),
            )
            .child(
                action("Join a room", true, move || joining.set(true))
                    .flex_1()
                    .h_full()
                    .border_l_1()
                    .border_color(border),
            )
    };
    let named = row(ui::ROW_HEIGHT)
        .child(label("Your name"))
        .child(field(
            name,
            "What friends see you as",
            NAME_LENGTH,
            move |typed| store.dispatch(Message::Room(RoomMessage::Named(typed.to_owned()))),
            || {},
        ));

    let said = store.select(|model| model.room.said().map(str::to_owned));
    let wrong = computed(move || said.with(Option::is_some));
    let why = move || SharedString::from(said.get().unwrap_or_default());

    view()
        .w_full()
        .child(title("Listen Together"))
        .child(dynamic(move || {
            if joining.get() {
                entry(store, pasted, joining).into_element()
            } else {
                choices().into_element()
            }
        }))
        .child(named)
        .child(when(wrong, move || {
            ui::warning_strip(why).border_t_1().border_color(border)
        }))
}

/// The row a friend's join code is pasted in, beside the cell that joins
/// its room, over the cell that goes back to the two choices.
fn entry(store: Store, pasted: Signal<String>, joining: Signal<bool>) -> View {
    let unready = computed(move || pasted.with(|pasted| pasted.trim().is_empty()));
    let join = move || {
        if !unready.get_untracked() {
            store.dispatch(Message::Room(RoomMessage::JoinPressed(
                pasted.get_untracked(),
            )));
        }
    };

    view()
        .w_full()
        .child(
            row(ui::ROW_HEIGHT)
                .child(label("Join code"))
                .child(field(
                    pasted,
                    "Paste a friend's join code",
                    CODE_LENGTH,
                    |_| {},
                    join,
                ))
                .child(
                    action("Join", true, join)
                        .w(px(ACTION_WIDTH))
                        .h_full()
                        .border_l_1()
                        .border_color(move || theme().border)
                        .disabled(unready),
                ),
        )
        .child(
            row(ui::ROW_HEIGHT).child(
                action("Back", false, move || joining.set(false))
                    .flex_1()
                    .h_full(),
            ),
        )
}

/// The cell that names what the rest of its row holds, as wide as a
/// setting's label, with its right edge.
fn label(says: &'static str) -> View {
    view()
        .w(px(ui::LABEL_COLUMN_WIDTH))
        .h_full()
        .flex_shrink_0()
        .px(px(CELL_PADDING))
        .justify_center()
        .border_r_1()
        .border_color(move || theme().border)
        .child(
            text(says)
                .text_size(px(TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        )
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

/// Hosting: that the room is open, its join code (whole on hover) beside
/// the cell that copies it, and the cell that closes the room.
fn hosting(store: Store) -> View {
    let invite = store.select(|model| {
        let invite = model.room.invite();
        invite.map(ToString::to_string).unwrap_or_default()
    });
    let written = move || SharedString::from(invite.get());
    let copied = signal(false);

    let code = row(ui::ROW_HEIGHT)
        .child(label("Join code"))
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
        .child(copy(move || invite.get_untracked(), copied, || false));
    let close = row(ui::ROW_HEIGHT).child(
        action("Close the room", false, move || {
            store.dispatch(Message::Room(RoomMessage::LeavePressed));
        })
        .flex_1()
        .h_full(),
    );

    // What the guests are not sent of what plays, when they are not.
    let note = store.select(|model| model.room.host_note());
    let noted = computed(move || note.with(Option::is_some));
    let said = move || SharedString::from(note.get().unwrap_or_default());

    view()
        .w_full()
        .child(title("Room open for other listeners"))
        .child(code)
        .child(close)
        .child(when(noted, move || {
            ui::warning_strip(said)
                .border_t_1()
                .border_color(move || theme().border)
        }))
}

/// The cell that puts what `written` gives on the clipboard, and says so
/// once it is there (`copied`); it takes no press while `unready`.
fn copy(
    written: impl Fn() -> String + Copy + 'static,
    copied: Signal<bool>,
    unready: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let press = move || {
        let wrote = set_clipboard_text(written());
        spawn(async move {
            if !matches!(wrote.await, nsh_core::element::ClipboardWrite::Failed) {
                copied.set(true);
            }
        });
    };
    dynamic(move || {
        let (says, accent) = if copied.get() {
            ("Copied", false)
        } else {
            ("Copy", true)
        };
        action(says, accent, press)
            .w(px(ACTION_WIDTH))
            .h_full()
            .border_l_1()
            .border_color(move || theme().border)
            .disabled(unready)
            .into_element()
    })
}

/// A host's room participants: who asks to be let in, each beside the
/// cells that accept and decline, then who is in, each beside the cell
/// that removes; one line that says so while there is nobody.
fn participants(store: Store) -> View {
    let people = store.select(|model| (model.room.asking().to_vec(), model.room.guests().to_vec()));
    let rows = dynamic(move || {
        let (asking, guests) = people.get();
        if asking.is_empty() && guests.is_empty() {
            return nothing("Nobody is in the room yet.").into_element();
        }
        let list = asking.into_iter().fold(view().w_full(), |list, person| {
            let Person { id, name, .. } = person;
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
            let Person { id, name, sound } = person;
            let shown = person_row(name);
            // A player from before rooms had sound sees what plays.
            let shown = if sound {
                shown
            } else {
                shown.child(label_cell("No sound: older version"))
            };
            list.child(shown.child(cell("Remove", false, move || {
                store.dispatch(Message::Room(RoomMessage::RemovePressed(id)));
            })))
        });
        list.into_element()
    });

    listing()
        .child(title("Room participants"))
        .child(list(rows, None))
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

/// In a friend's room: its participants, the host first and then everyone
/// the host let in, this player among them, over the cell that leaves.
/// Leaving is back to the two choices, not to the join code's row. `beside`
/// what played the piece has the tab's height for its participants; over
/// it, [`PEOPLE_OVER`] rows of them.
fn guest(store: Store, joining: Signal<bool>, beside: bool) -> View {
    let people = store.select(|model| {
        let host = model.room.host().unwrap_or_default().to_owned();
        (host, model.room.listeners().to_vec())
    });
    let rows = dynamic(move || {
        let (host, listeners) = people.get();
        let list = view()
            .w_full()
            .child(person_row(host).child(label_cell("Host")));
        listeners
            .into_iter()
            .fold(list, |list, name| list.child(person_row(name)))
            .into_element()
    });
    let leave = row(ui::ROW_HEIGHT).child(
        action("Leave the room", false, move || {
            joining.set(false);
            store.dispatch(Message::Room(RoomMessage::LeavePressed));
        })
        .flex_1()
        .h_full(),
    );

    // How the room is heard here, when that is not simply the room; and
    // the cell that listens to it again, for who went on to its own music.
    let note = store.select(|model| model.room.note());
    let noted = computed(move || note.with(Option::is_some));
    let said = move || SharedString::from(note.get().unwrap_or_default());
    let away = store.select(|model| model.room.can_listen());
    let listen = move || {
        row(ui::ROW_HEIGHT).child(
            action("Listen to the room", true, move || {
                store.dispatch(Message::Room(RoomMessage::ListenPressed));
            })
            .flex_1()
            .h_full(),
        )
    };

    // How late this device's output is, for who hears the room: wireless
    // headphones take a moment no player knows of.
    let hears = store.select(|model| model.room.keeps().is_some());
    let delay = store.select(|model| {
        let delay = model.room.delay_ms();
        SharedString::from(match delay {
            0 => "None".to_owned(),
            delay => format!("{delay} ms"),
        })
    });
    let nudge = move |says, by: i32| {
        action(says, false, move || {
            store.dispatch(Message::Room(RoomMessage::DelayNudged(by)));
        })
        .w(px(ui::ROW_HEIGHT))
        .h_full()
        .border_l_1()
        .border_color(move || theme().border)
    };
    let delayed = move || {
        let step = crate::app::room::DELAY_STEP;
        row(ui::ROW_HEIGHT)
            .child(label("Delay"))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .px(px(CELL_PADDING))
                    .justify_center()
                    .tooltip(hint(
                        "How late this device plays, as wireless headphones do: the room's                          track is played that much sooner.",
                    ))
                    .child(
                        text(move || delay.get())
                            .text_size(px(TEXT_SIZE))
                            .number_of_lines(1)
                            .tabular_nums()
                            .text_color(move || theme().foreground),
                    ),
            )
            .child(nudge("−", -step))
            .child(nudge("+", step))
    };

    listing()
        .child(title("Room participants"))
        .child(list(rows, (!beside).then_some(PEOPLE_OVER)))
        .child(when(hears, delayed))
        .child(when(noted, move || {
            ui::warning_strip(said)
                .border_t_1()
                .border_color(move || theme().border)
        }))
        .child(when(away, listen))
        .child(leave)
}

/// What played in the rooms this player was a guest of, the last first: a
/// row a track, its name over its tags, the one that plays now marked.
/// A track of the room this player is in has, at the end of its row, the
/// cell that keeps its file, or what became of it; a line under the title
/// says that what is not kept goes with the room. The title has the cells
/// that keep every track, copy the list and clear it.
fn played(store: Store) -> View {
    let songs = store.select(|model| (model.room.played().to_vec(), model.room.playing().cloned()));
    let cells = store.select(|model| model.room.cells());
    let keeps = store.select(|model| model.room.keeps());
    let keepable = computed(move || {
        cells.with(|cells| cells.iter().any(|cell| matches!(cell, Cell::Keep(_))))
    });
    let empty = move || songs.with(|(played, _)| played.is_empty());
    // What is on the clipboard is the list as it was: no longer, once it
    // changed.
    let copied = signal(false);
    effect(move || {
        songs.with(|_| ());
        copied.set(false);
    });

    let heading = title("Played")
        .child(when(keepable, move || {
            action("Keep all", true, move || {
                store.dispatch(Message::Room(RoomMessage::KeepAllPressed));
            })
            .w(px(ACTION_WIDTH))
            .h_full()
            .border_l_1()
            .border_color(move || theme().border)
        }))
        .child(copy(
            move || songs.with_untracked(|(played, _)| written(played)),
            copied,
            empty,
        ))
        .child(
            action("Clear", false, move || {
                store.dispatch(Message::Room(RoomMessage::ClearPlayedPressed));
            })
            .w(px(ACTION_WIDTH))
            .h_full()
            .border_l_1()
            .border_color(move || theme().border)
            .disabled(empty),
        );
    let rows = dynamic(move || {
        let (played, playing) = songs.get();
        if played.is_empty() {
            return nothing("Nothing has played yet.").into_element();
        }
        let cells = cells.get();
        let rows = played.into_iter().enumerate();
        rows.fold(view().w_full(), |list, (index, song)| {
            let now = index == 0 && playing.as_ref() == Some(&song);
            let shown = row(SONG_HEIGHT).child(names(song.title.clone(), byline(&song)));
            let shown = if now {
                shown.child(label_cell("Playing"))
            } else {
                shown
            };
            let keep = |track: u32| {
                move || store.dispatch(Message::Room(RoomMessage::KeepPressed(track)))
            };
            list.child(match cells.get(index).cloned().unwrap_or(Cell::None) {
                Cell::None => shown,
                Cell::Receiving => shown.child(label_cell("Receiving")),
                Cell::Keep(track) => shown.child(cell("Keep", true, keep(track))),
                Cell::Keeping => shown.child(label_cell("Keeping")),
                Cell::Kept => shown.child(label_cell("Kept")),
                Cell::Failed(track, why) => shown.child(
                    view()
                        .h_full()
                        .flex_shrink_0()
                        .tooltip(hint(why))
                        .child(cell("Retry", false, keep(track))),
                ),
            })
        })
        .into_element()
    });
    // What becomes of the room's tracks, to who is in a room with sound.
    let fate = dynamic(move || match keeps.get() {
        Some(true) => nothing("Tracks you do not keep are removed when you leave.").into_element(),
        Some(false) => nothing("The host does not let this room's tracks be kept.").into_element(),
        None => view().into_element(),
    });

    listing().child(heading).child(fate).child(list(rows, None))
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

/// A piece's title: its first row, which has no line under the piece's
/// own edge, in a section title's letters. The caller adds its cells.
fn title(says: &'static str) -> View {
    let tag = ui::caption(says.to_uppercase(), TITLE_TEXT_SIZE)
        .letter_spacing(AbsoluteLength::from(px(TITLE_LETTER_SPACING)))
        .text_color(move || theme().muted_foreground);
    view()
        .w_full()
        .h(px(TITLE_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(CELL_PADDING))
                .justify_center()
                .child(tag),
        )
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

    fn song(title: &str, artist: &str, album: &str, year: Option<u32>) -> Song {
        Song {
            title: title.to_owned(),
            artist: artist.to_owned(),
            album: album.to_owned(),
            year,
        }
    }

    #[test]
    fn a_track_is_shown_and_copied_with_the_tags_it_has() {
        let whole = song("One", "Someone", "Songs", Some(1997));
        let bare = song("Two", "", "", None);
        let some = song("Three", "", "Songs", Some(2001));

        assert_eq!(byline(&whole), "Someone \u{b7} Songs \u{b7} 1997");
        assert_eq!(byline(&bare), "");
        assert_eq!(byline(&some), "Songs \u{b7} 2001");
        assert_eq!(
            written(&[whole, bare, some]),
            "One \u{2014} Someone \u{2014} Songs (1997)\nTwo\nThree \u{2014} Songs (2001)"
        );
        assert_eq!(written(&[]), "");
    }
}
