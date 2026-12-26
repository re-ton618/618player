//! The Listen Together tab: floating pieces, as the Mornye tab's one. In no
//! room, Listen Together: the cell that opens a room and the cell that joins
//! one, which gives way to the row a friend's join code is pasted in, over
//! what this player is called in a room and whether the guests of the one
//! it opens may keep its tracks. Hosting, what plays, the room's join code
//! beside the cell that copies it and the cell that closes the room, and in
//! a second piece the room's participants: who asks to be let in and who
//! is in, each beside what the host may do with them, and what it lets
//! them do about the queue. What the guests it lets ask to have queued is
//! a piece of its own under the room's: a row a request, beside the cells
//! that turn it down and take it. A guest has the
//! participants over how the room is heard here, when that is not simply
//! the room, and the cell that leaves; and in a second piece what played
//! in the room, the last first, which stays to look back in once the room
//! is left. A track of it has a menu of what can be done with it: its file
//! kept, in the room it came in, as what is not kept goes with the room; or
//! the song had from the user's own Mornye; and what everybody makes of it,
//! which lies over its row. A guest its host
//! lets has, over what played, the cells that ask for a track of its own
//! or a playlist to be queued, and a row for each thing it asked for,
//! which says what became of it and goes a moment after the host's last
//! word.
//!
//! Over all of it are the friends with a room open, each beside the cell
//! that joins it. Who in the room is a trusted friend is said under their
//! name, and the menu of their row is where the user says whom they trust,
//! and a host who is to host the room in its place. While nobody hosts it,
//! its guests see whom it waits for, and the one who is asked to host
//! answers there.
//!
//! Two pieces are side by side, one under the other where the tab is
//! narrow, and no taller than the tab leaves them room for: a list that is
//! longer scrolls in its piece.

use nsh_base::{button, menu_item, theme, ButtonElement};
use nsh_core::prelude::*;

use super::mornye::{action, names, row};
use crate::app::room::{
    hosted, rows, Answer, Badge, Cell, Message as RoomMessage, Offer, Own, Person, Picking, Queueing, Remark,
    Request, Row, Stage, Standing, State, Threshold, Trust,
};
use crate::app::friends::Message as FriendsMessage;
use crate::app::links::Message as LinksMessage;
use crate::app::room::handing::asked_to_host;
use crate::app::room::getting::{Got, Message as GetMessage};
use crate::app::store::{store, Store};
use crate::app::{Layout, Message};
use crate::platform::room::friends::{Friend, FriendId, Word};
use crate::platform::room::{Reaction, Song, Tally, HOST_PEER};
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{self, hint, scroll, Edge, Icon, Tone};

/// A piece: at most this wide and, beside another, at least this wide;
/// with this much around the pieces and between two.
const PIECE_MAX_WIDTH: f32 = 520.0;
const PIECE_MIN_WIDTH: f32 = 280.0;
pub(super) const PIECE_MARGIN: f32 = 16.0;
pub(super) const PIECE_GAP: f32 = 16.0;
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
/// The cell that opens a song's menu: a square and its line.
const SONG_MENU_WIDTH: f32 = SONG_HEIGHT + CHROME_BORDER_WIDTH;
/// A song's reactions over its row, each a square with an emoji and, small in
/// its corner, how many have it: half the row, under the line that says how it
/// stands; a finger may press a little over them. They are faint until they are pointed at, or for a while
/// after a tap. The tint of the user's own: 12% of the accent.
const BADGE_SIZE: f32 = 22.0;
const BADGE_REACH: f32 = 12.0;
const BADGE_EMOJI_SIZE: f32 = 10.0;
const BADGE_COUNT_SIZE: f32 = 8.0;
const BADGE_COUNT_INSET: f32 = 2.0;
const BADGES_OPACITY: f32 = 0.3;
const BADGES_AWAKE: std::time::Duration = std::time::Duration::from_secs(4);
const MINE_TINT: f32 = 0.12;
/// The two lines at the end of a song's row, as those of its name.
const STANDING_GAP: f32 = 4.0;
/// The line of a song's menu that says who has a reaction.
const WHO_EMOJI_SIZE: f32 = 13.0;
const WHO_PADDING: f32 = 5.0;
/// The reactions in a song's menu, and the lines there of who has one.
const REACT_HEIGHT: f32 = 32.0;
const REACT_EMOJI_SIZE: f32 = 15.0;
const WHO_LINES: u32 = 3;
/// The glyph of a request's cell, and the mark that says a guest's cell
/// opens a menu, in a square at its end.
const REQUEST_ICON_SIZE: f32 = 12.0;
/// The mark of a trusted friend under their name, and what is above and
/// below the two.
const FRIEND_MARK_SIZE: f32 = 9.0;
const FRIEND_TEXT_SIZE: f32 = 10.0;
const FRIEND_GAP: f32 = 3.0;
/// A cell that says yes, until it takes a press.
const UNREADY_OPACITY: f32 = 0.35;
const NAME_PADDING: f32 = 5.0;
const MENU_MARK_SIZE: f32 = 10.0;
/// The tint of a row whose request failed: 12% of the destructive color.
const FAILED_TINT: f32 = 0.12;
/// What the fields take: a join code and what a message put around it, and
/// a name as long as one is shown.
const CODE_LENGTH: u32 = 4096;
const NAME_LENGTH: u32 = 40;
/// What the choice of [`guests_keep`] is called, here and in Settings.
pub(super) const GUESTS_KEEP: &str = "Guests keep tracks";
/// And that of [`votes_to_skip`].
pub(super) const VOTES_TO_SKIP: &str = "Votes to skip";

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
/// has no use for that. What a host's guests asked to have queued is a
/// piece under the room's own, while there is any of it.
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
    let asked = store.select(|model| model.room.has_requests());
    // What was pasted stays while its host is asked, and the row it was
    // pasted in open: a code that reached nobody is there to try again.
    let pasted = signal(String::new());
    let joining = signal(false);
    effect(move || {
        // Let in, what it is to is done with.
        if stage.get() == Stage::Guest {
            pasted.set(String::new());
        }
    });
    let width = signal(0.0_f32);
    let wide = computed(move || {
        width.get() >= 2.0 * PIECE_MIN_WIDTH + PIECE_GAP + 2.0 * PIECE_MARGIN
    });

    // The friends' rooms this player is not in.
    let open = store.select(|model| {
        let friends = model.friends.open().filter(|friend| {
            model.friends.invite(friend.id).is_some_and(|invite| !model.room.is_in(invite))
        });
        let named = friends.filter_map(|friend| Some((friend.id, model.friends.called(friend.id)?)));
        named.collect::<Vec<_>>()
    });
    let any_open = computed(move || open.with(|open| !open.is_empty()));
    let unwritten = store.select(|model| friends_unwritten(model.friends.unwritten()));
    let any_unwritten = computed(move || unwritten.with(Option::is_some));
    let still = move || SharedString::from(unwritten.get().unwrap_or_default());

    view()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .child(when(any_unwritten, move || {
            ui::warning_strip(still).border_b_1().border_color(move || theme().border)
        }))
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
                .w_full()
                .flex_1()
                .min_h(px(0.0))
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
            // The room's piece and the requests under it take one piece's
            // place: the room's keeps its rows, the requests scroll.
            let first = if asked.get() {
                let both = view()
                    .max_w(px(PIECE_MAX_WIDTH))
                    .gap(px(PIECE_GAP))
                    .child(piece(false, false).child(own))
                    .child(piece(false, true).child(requests(store)));
                if beside {
                    both.flex_1().min_w(px(0.0)).max_h(relative(1.0))
                } else {
                    both.w_full().flex_shrink(1.0).min_h(px(0.0))
                }
            } else {
                piece(beside, false).child(own)
            };
            let pieces = pieces.child(first);
            let pieces = match second {
                Some(Beside::Participants) => {
                    pieces.child(piece(beside, true).child(participants(store)))
                }
                Some(Beside::Played) => pieces.child(piece(beside, true).child(played(store))),
                None => pieces,
            };
            let friends = any_open.get().then(|| {
                view()
                    .w_full()
                    .flex_shrink_0()
                    .items_center()
                    .px(px(PIECE_MARGIN))
                    .pt(px(PIECE_MARGIN))
                    .child(piece(false, false).child(friends_rooms(store, open)))
            });
            view().size_full().children(friends).child(pieces).into_element()
        }))
}

/// A floating piece. `beside` another, it has an equal share of the tab's
/// width and is no taller than the tab leaves room for. One under the
/// other, each is as wide as the tab: the upper one keeps its rows, and
/// the lower one, which `yields`, has what height the tab has left. A
/// list that is longer than its piece scrolls in it ([`listing`]).
pub(super) fn piece(beside: bool, yields: bool) -> View {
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
/// this player is called in a room; unless one is being joined, whether
/// the guests of the one that is opened may keep its tracks; and why the
/// last room was not opened or joined, or ended.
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
        .child(when(computed(move || !joining.get()), move || {
            let cells = guests_keep(store);
            if narrow() {
                return ui::wrap(GUESTS_KEEP, cells.map(|cell| cell.border_l_1()));
            }
            let [off, on] = cells;
            row(ui::ROW_HEIGHT)
                .child(label(GUESTS_KEEP))
                .child(off)
                .child(on.border_l_1().border_color(border))
        }))
        .child(when(computed(move || !joining.get()), move || {
            let votes = votes_to_skip(store).map(|cell| cell.border_l_1().border_color(border));
            if narrow() {
                return ui::wrap(VOTES_TO_SKIP, votes);
            }
            row(ui::ROW_HEIGHT).child(label(VOTES_TO_SKIP)).children(votes)
        }))
        .child(when(wrong, move || {
            ui::warning_strip(why).border_t_1().border_color(border)
        }))
}

/// On a phone, whose choices take the lines they need.
fn narrow() -> bool {
    Layout::current() == Layout::Mobile
}

/// The cells that choose how many guests it takes to skip what plays in
/// this player's rooms.
pub(super) fn votes_to_skip(store: Store) -> [ButtonElement; 5] {
    let chosen = store.select(|model| model.room.threshold());
    Threshold::ALL.map(|threshold| {
        ui::choice(
            threshold.label(),
            move || chosen.get() == threshold,
            move || store.dispatch(Message::Room(RoomMessage::VotesChosen(threshold))),
        )
    })
}

/// The cells that choose whether the guests of this player's rooms only
/// listen to what plays or keep it: a room's files are its host's to give.
pub(super) fn guests_keep(store: Store) -> [ButtonElement; 2] {
    let keeping = store.select(|model| model.room.keeping());
    [("Off", false), ("On", true)].map(|(label, on)| {
        ui::choice(
            label,
            move || keeping.get() == on,
            move || store.dispatch(Message::Room(RoomMessage::KeepingChosen(on))),
        )
    })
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
                    "Paste a friend's join link or code",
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
                action("Back", false, move || {
                    store.dispatch(Message::Room(RoomMessage::JoinBackPressed));
                    joining.set(false);
                })
                    .flex_1()
                    .h_full(),
            ),
        )
}

/// The cell that names what the rest of its row holds, as wide as a
/// setting's label, wider when the name needs it, with its right edge.
fn label(says: &'static str) -> View {
    view()
        .min_w(px(ui::LABEL_COLUMN_WIDTH))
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
    let field = ui::Field {
        typed: value,
        placeholder,
        most,
        auto_focus: false,
        select_on_focus: true,
        edged: false,
        digits: false,
    };
    ui::field(field, on_change, on_submit)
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

/// What a host shares of its room, whole on hover, beside the cell that
/// copies it.
fn shared(name: &'static str, written: Memo<String>) -> View {
    let copied = signal(false);
    let shown = move || SharedString::from(written.get());
    row(ui::ROW_HEIGHT)
        .child(label(name))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(CELL_PADDING))
                .justify_center()
                .tooltip(hint(shown))
                .child(
                    text(shown)
                        .text_size(px(TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || theme().foreground),
                ),
        )
        .child(copy(move || written.get_untracked(), copied, || false))
}

/// Hosting: that the room is open, what plays there, its link and its join
/// code, and the cell that closes the room.
fn hosting(store: Store) -> View {
    let invite = store.select(|model| {
        let invite = model.room.invite();
        invite.map(ToString::to_string).unwrap_or_default()
    });
    let link = store.select(|model| model.room.link().map(|link| link.to_string()).unwrap_or_default());
    // The link opens the app at a friend's; the code can be pasted into it
    // where a chat makes no link of that.
    let code = view()
        .w_full()
        .child(shared("Join link", link))
        .child(shared("Join code", invite));
    // What plays, as the guests see it.
    let hosted = store.select(hosted);
    let play = computed(move || hosted.with(|row| row.iter().map(|row| row.key).collect::<Vec<_>>()));
    let playing = each(play, |key: &u64| *key, move |_, _| song_row(store, hosted));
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
    // What kept the last request that failed from being queued, while its
    // row is there.
    let unqueued = store.select(|model| model.room.unqueued());
    let failed = computed(move || unqueued.with(Option::is_some));
    let why = move || SharedString::from(unqueued.get().unwrap_or_default());

    // Who hosts it next, and whether it goes on.
    let standing = store.select(|model| model.room.standing_note());
    let stood = computed(move || standing.with(Option::is_some));
    let stands = move || SharedString::from(standing.get().unwrap_or_default());
    let may_go_on = store.select(|model| model.room.may_go_on());
    let go_on = move || {
        row(ui::ROW_HEIGHT).child(
            action("Go on without them", true, move || {
                store.dispatch(Message::Room(RoomMessage::GoOnPressed));
            })
            .flex_1()
            .h_full(),
        )
    };

    view()
        .w_full()
        .child(title("Room open for other listeners"))
        .child(when(stood, move || said_over(ui::strip(stands))))
        .child(when(may_go_on, go_on))
        .child(when(noted, move || said_over(ui::warning_strip(said))))
        .child(when(failed, move || said_over(ui::warning_strip(why))))
        .child(playing)
        .child(code)
        .child(close)
}

/// What there is to know of a room, right under the heading of its piece, and
/// as tall as that where it is a line.
fn said_over(strip: View) -> View {
    strip
        .min_h(px(TITLE_HEIGHT + 1.0))
        .justify_center()
        .border_t_1()
        .border_color(move || theme().border)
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

/// The friends with a room open that this player is not in, each beside the
/// cell that joins it.
fn friends_rooms(store: Store, open: Memo<Vec<(FriendId, String)>>) -> View {
    let rows = dynamic(move || {
        open.get()
            .into_iter()
            .fold(view().w_full(), |list, (id, called)| {
                list.child(somebody(format!("{called} has a room open"), false).child(cell("Join", true, move || {
                    store.dispatch(Message::Links(LinksMessage::FriendPressed(id)));
                })))
            })
            .into_element()
    });
    listing()
        .child(title("Trusted friends"))
        .child(list(rows, Some(PEOPLE_OVER)))
}

/// What the user is to know while who they trust no more is on the list on
/// disk still; none when nobody is.
pub(super) fn friends_unwritten(unwritten: &[Friend]) -> Option<String> {
    let who = match unwritten {
        [] => return None,
        [friend] if friend.name.is_empty() => "Someone is no longer a trusted friend".to_owned(),
        [friend] => format!("{} is no longer a trusted friend", friend.name),
        _ => "Some friends are no longer trusted".to_owned(),
    };
    Some(format!(
        "{who}, but this could not be saved. 618player keeps trying: leave it open until this message \
         is gone."
    ))
}

/// A host's room participants: who asks to be let in, each beside the
/// cells that accept and decline, then who is in, each beside the cell
/// that says what they are let do about the queue, the cell that removes
/// and the menu of what the user may say to them; one line that says so
/// while there is nobody.
fn participants(store: Store) -> View {
    let people = store.select(|model| {
        let asking = model.room.asking().iter();
        let asking = asking.map(|person| (person.clone(), model.room.asks_again(person)));
        let guests = model.room.guests().iter();
        let guests = guests.map(|person| (person.clone(), hosting_offer(&model.room, person)));
        (asking.collect::<Vec<_>>(), guests.collect::<Vec<_>>())
    });
    let rows = dynamic(move || {
        let (asking, guests) = people.get();
        if asking.is_empty() && guests.is_empty() {
            return nothing("Nobody is in the room yet.").into_element();
        }
        let list = asking.into_iter().fold(view().w_full(), |list, (person, again)| {
            let id = person.id;
            let name = person.called();
            let asks = match again {
                true => format!("{name} is already in the room and asks again"),
                false => format!("{name} asks to be let in"),
            };
            list.child(
                somebody(asks, person.trust.is_friend())
                    .child(yes_cell(store, id, "Accept", move || {
                        store.dispatch(Message::Room(RoomMessage::AcceptPressed(id)));
                    }))
                    .child(cell("Decline", false, move || {
                        store.dispatch(Message::Room(RoomMessage::DeclinePressed(id)));
                    })),
            )
            .children(remarks(&person.trust, name))
        });
        let list = guests.into_iter().fold(list, |list, (person, offer)| {
            let Person { id, sound, queueing, .. } = person;
            let name = person.called().to_owned();
            let shown = somebody(name.clone(), person.trust.is_friend());
            // A player from before rooms had sound sees what plays, and
            // asks for nothing.
            let shown = if sound {
                shown.child(queueing_cell(store, id, queueing))
            } else {
                shown.child(label_cell("No sound: older version"))
            };
            let shown = shown
                .child(cell("Remove", false, move || {
                    store.dispatch(Message::Room(RoomMessage::RemovePressed(id)));
                }))
                .children(person_menu(store, id, &person.trust, offer));
            list.child(shown)
                .children(remarks(&person.trust, &name))
                .children(wish(store, id, &person.trust, &name))
        });
        list.into_element()
    });

    listing()
        .child(title("Room participants"))
        .child(list(rows, None))
}

/// The row of somebody in the room: what they are called, all of it, as
/// the end of a friend's name may be what warns of it, and under it that
/// they are a trusted friend, which no name can say. The caller adds its
/// cells.
fn somebody(said: String, friend: bool) -> View {
    let mark = friend.then(|| {
        view()
            .flex_row()
            .items_center()
            .gap(px(FRIEND_GAP))
            .child(Icon::Check.view(FRIEND_MARK_SIZE).text_color(move || theme().primary))
            .child(
                text("Trusted friend")
                    .text_size(px(FRIEND_TEXT_SIZE))
                    .number_of_lines(1)
                    .text_color(move || theme().primary),
            )
    });
    let least = if friend { SONG_HEIGHT } else { ui::ROW_HEIGHT };
    view()
        .w_full()
        .min_h(px(least + 1.0))
        .flex_shrink_0()
        .flex_row()
        .border_t_1()
        .border_color(move || theme().border)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .px(px(CELL_PADDING))
                .py(px(NAME_PADDING))
                .gap(px(FRIEND_GAP))
                .justify_center()
                .child(
                    text(said)
                        .text_size(px(TEXT_SIZE))
                        .text_color(move || theme().foreground),
                )
                .children(mark),
        )
}

/// What is said of the person called `name` under their row, where there is
/// something their row does not say.
fn remarks(trust: &Trust, name: &str) -> Vec<View> {
    let strip = |remark| match remark {
        Remark::Beware(said) => ui::warning_strip(said),
        Remark::Says(said) => ui::strip(said),
    };
    trust.remarks(name).into_iter().map(strip).collect()
}

/// A trailing cell of `peer`'s row that says yes to them: muted, and taking
/// no press, for a moment after the row came or moved.
fn yes_cell(store: Store, peer: u64, says: &'static str, on_press: impl Fn() + 'static) -> impl IntoElement {
    let settled = store.select(move |model| model.room.is_settled(peer));
    action(says, true, on_press)
        .w(px(ACTION_WIDTH))
        .self_stretch()
        .border_l_1()
        .border_color(move || theme().border)
        .disabled(move || !settled.get())
        .opacity(move || if settled.get() { 1.0 } else { UNREADY_OPACITY })
}

/// The row under a person's who wants the two to trust each other: that,
/// beside the cells that say no and yes.
fn wish(store: Store, peer: u64, trust: &Trust, name: &str) -> Option<View> {
    let say = move |word| {
        move || store.dispatch(Message::Room(RoomMessage::TrustPressed(peer, word)))
    };
    Some(
        somebody(trust.asks(name)?, false)
            .child(cell("No", false, say(Word::No)))
            .child(yes_cell(store, peer, "Trust", say(Word::Trust))),
    )
}

/// What the host may do about `person` hosting the room, as the menu of
/// their row says it, and whom the room is offered to then.
type HostingOffer = (&'static str, Option<u64>);

fn hosting_offer(room: &State, person: &Person) -> Option<HostingOffer> {
    if room.is_offered(person) {
        Some(("Take back the offer to host", None))
    } else {
        room.may_host(person).then_some(("Make host", Some(person.id)))
    }
}

/// The menu at the end of a person's row: that they host the room, and what
/// the user may say to them about trust; none where there is nothing.
fn person_menu(store: Store, peer: u64, trust: &Trust, offer: Option<HostingOffer>) -> Option<View> {
    let offers = trust.offers();
    if offers.is_empty() && offer.is_none() {
        return None;
    }
    let trigger =
        ui::sign_glyph(Icon::SortDescending, REQUEST_ICON_SIZE, "More about this person", Tone::Quiet, Edge::Left);
    let menu = ui::bar_menu(trigger).children(offer.map(|(says, to)| {
        ui::menu_row(says, move || store.dispatch(Message::Room(RoomMessage::OfferPressed(to))))
    }));
    let menu = offers.into_iter().fold(menu, |menu, offer| {
        menu.child(ui::menu_row(offer.label(), move || {
            store.dispatch(match offer {
                Offer::Say(word) => Message::Room(RoomMessage::TrustPressed(peer, word)),
                Offer::Remove(friend) => Message::Friends(FriendsMessage::RemovePressed(friend)),
            });
        }))
    });
    // A row, for the trigger to be as tall as it.
    Some(view().self_stretch().flex_row().flex_shrink_0().child(menu))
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
        .self_stretch()
        .border_l_1()
        .border_color(move || theme().border)
}

/// The cell of a guest's row that says what the host lets the guest do
/// about the queue, in the accent while that is anything: pressed, the
/// menu that chooses it.
fn queueing_cell(store: Store, id: u64, queueing: Queueing) -> impl IntoElement {
    let lets = queueing != Queueing::No;
    let trigger = view()
        .h_full()
        .flex_row()
        .items_center()
        .border_l_1()
        .border_color(move || theme().border)
        .transition_colors()
        .hover(|s| s.bg(move || theme().background))
        .active(|s| s.bg(move || theme().border))
        .role(AccessibilityRole::Button)
        .label("What this guest may queue")
        .child(
            text(queueing.label())
                .px(px(CELL_PADDING))
                .text_size(px(TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || {
                    if lets {
                        theme().primary
                    } else {
                        theme().foreground
                    }
                }),
        )
        .child(
            ui::sign_cell(Edge::Left).child(
                Icon::SortDescending
                    .view(MENU_MARK_SIZE)
                    .text_color(move || theme().muted_foreground),
            ),
        );
    let menu = Queueing::ALL
        .into_iter()
        .fold(ui::bar_menu(trigger), |menu, choice| {
            menu.child(ui::menu_row(choice.label(), move || {
                store.dispatch(Message::Room(RoomMessage::QueueingChosen(id, choice)));
            }))
        });
    view().self_stretch().flex_shrink_0().child(menu)
}

/// What the guests of this player's room asked to have queued, the first
/// first: a row a request, a track's name over who it is by and who asked
/// for it, or a playlist's over what it holds, which a press opens into
/// its tracks. At the row's end, the cells that turn the request down and
/// take it; once it is taken, how far it is, beside the cell that gives it
/// up. One that was not queued is tinted and stays, saying why on hover,
/// until its cell is pressed.
fn requests(store: Store) -> View {
    let asked = store.select(|model| model.room.requests());
    // The playlists whose tracks show.
    let open = signal(Vec::<u64>::new());
    let rows = dynamic(move || {
        let (asked, shown) = (asked.get(), open.get());
        asked
            .into_iter()
            .fold(view().w_full(), |list, request| {
                let Request {
                    key,
                    title,
                    byline,
                    tracks,
                    standing,
                } = request;
                let dismiss = move || {
                    store.dispatch(Message::Room(RoomMessage::RequestDismissed(key)));
                };
                let accept = move || {
                    store.dispatch(Message::Room(RoomMessage::RequestAccepted(key)));
                };
                let toggle = move || {
                    open.update(|open| match open.iter().position(|&shown| shown == key) {
                        Some(index) => drop(open.remove(index)),
                        None => open.push(key),
                    });
                };
                let line = row(SONG_HEIGHT);
                let line = if tracks.is_empty() {
                    line.child(names(title, byline))
                } else {
                    line.child(
                        button()
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .flex_row()
                            .transition_colors()
                            .hover(|s| s.bg(move || theme().background))
                            .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
                            .accessibility_label("Show or hide the playlist's tracks")
                            .on_press(toggle)
                            .child(names(title, byline)),
                    )
                };
                let line = match standing {
                    Standing::Asked => line
                        .child(icon_cell(Icon::Close, "Deny", Tone::Danger, dismiss))
                        .child(icon_cell(Icon::Check, "Accept", Tone::Accent, accept)),
                    Standing::Coming(said) => line
                        .child(label_cell(said))
                        .child(icon_cell(Icon::Close, "Cancel", Tone::Danger, dismiss)),
                    Standing::Failed(why) => line
                        .bg(move || theme().destructive.opacity(FAILED_TINT))
                        .child(label_cell("Not queued").tooltip(hint(why)))
                        .child(icon_cell(Icon::Close, "Dismiss", Tone::Danger, dismiss)),
                };
                let list = list.child(line);
                if !shown.contains(&key) {
                    return list;
                }
                tracks.into_iter().fold(list, |list, track| {
                    list.child(person_row(track).bg(move || theme().background))
                })
            })
            .into_element()
    });

    listing()
        .child(title("Requests"))
        .child(list(rows, None))
}

/// A trailing cell of a request's row that shows `icon`: as wide as the
/// row is tall.
fn icon_cell(
    icon: Icon,
    label: &'static str,
    tone: Tone,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    ui::sign_button(icon, REQUEST_ICON_SIZE, label, tone, Edge::Left, on_press)
}

/// What is said of someone, or of a track, at the end of their row: muted,
/// as wide as it is.
pub(super) fn label_cell(says: impl Into<SharedString>) -> View {
    let says: SharedString = says.into();
    view()
        .self_stretch()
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
        let trust = model.room.host_trust().cloned().unwrap_or_default();
        (host, trust, model.room.listeners())
    });
    let rows = dynamic(move || {
        let (host, trust, listeners) = people.get();
        let list = view()
            .w_full()
            .child(
                somebody(host.clone(), trust.is_friend())
                    .child(label_cell("Host"))
                    .children(person_menu(store, HOST_PEER, &trust, None)),
            )
            .children(remarks(&trust, &host))
            .children(wish(store, HOST_PEER, &trust, &host));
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
    let elsewhere = store.select(|model| model.room.can_listen());
    let listen = move || {
        row(ui::ROW_HEIGHT).child(
            action("Listen to the room", true, move || {
                store.dispatch(Message::Room(RoomMessage::ListenPressed));
            })
            .flex_1()
            .h_full(),
        )
    };

    // The friend this was to be the room of, when it is another's.
    let not_of = store.select(|model| model.friends.called(model.room.not_of()?));
    let is_not = computed(move || not_of.with(Option::is_some));
    let whose = move || {
        let friend = not_of.get().unwrap_or_default();
        SharedString::from(format!(
            "You joined the room {friend} has open, but its host is not recognized as {friend}. It \
             may be somebody else's room."
        ))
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
    let nudge = move |icon, says, by: i32| {
        ui::sign_button(icon, REQUEST_ICON_SIZE, says, Tone::Quiet, Edge::Left, move || {
            store.dispatch(Message::Room(RoomMessage::DelayNudged(by)));
        })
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
            .child(nudge(Icon::Less, "Less delay", -step))
            .child(nudge(Icon::Add, "More delay", step))
    };

    // That there is no host, and what the user is asked then: over the
    // others, where no row of theirs moves it.
    let away = store.select(|model| model.room.host_away());
    let is_away = computed(move || away.with(Option::is_some));
    let waits = move || SharedString::from(away.get().unwrap_or_default());
    let question = store.select(asked_to_host);
    let asks = dynamic(move || {
        let answer = move |yes| move || store.dispatch(Message::Room(RoomMessage::HostAnswered(yes)));
        let asked = question.get().map(|asked| {
            somebody(asked, false)
                .child(cell("No", false, answer(false)))
                .child(yes_cell(store, HOST_PEER, "Host", answer(true)))
        });
        view().w_full().flex_shrink_0().children(asked).into_element()
    });

    listing()
        .child(title("Room participants"))
        .child(when(is_away, move || said_over(ui::warning_strip(waits))))
        .child(when(noted, move || said_over(ui::warning_strip(said))))
        .child(asks)
        .child(when(is_not, move || {
            said_over(ui::warning_strip(whose))
        }))
        .child(list(rows, (!beside).then_some(PEOPLE_OVER)))
        .child(when(hears, delayed))
        .child(when(elsewhere, listen))
        .child(leave)
}

/// What played in the rooms this player was a guest of, the last first: a
/// row a track ([`played_row`]). Under the title, a
/// guest its host lets has the cells that ask for a track of its own, or a
/// playlist, to be queued; and over what played, a row for each thing it
/// asked for, with what became of it. A line says so where the host lets
/// nothing be kept. The title has the cells that keep every track, copy
/// the list and clear it.
fn played(store: Store) -> View {
    let songs = store.select(rows);
    let keeps = store.select(|model| model.room.keeps());
    let may_ask = store.select(|model| model.room.may_ask());
    let own = store.select(|model| model.room.asked_for().to_vec());
    let keepable = computed(move || {
        songs.with(|rows| rows.iter().any(|row| matches!(row.cell, Cell::Keep(_))))
    });
    let empty = move || songs.with(Vec::is_empty);
    // What is on the clipboard is the list as it was: no longer, once it
    // changed.
    let copied = signal(false);
    let list_written = computed(move || songs.with(|played| written(played)));
    effect(move || {
        list_written.with(|_| ());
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
            move || list_written.get_untracked(),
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
    // What this player asked for, over what played: each row of that stays
    // the one it is as it changes, and as others come over it, so that the
    // menu open on it does.
    let asked = dynamic(move || {
        let own = own.get();
        if own.is_empty() && empty() {
            return nothing("Nothing has played yet.").into_element();
        }
        let rows = own.into_iter().fold(view().w_full(), |list, own| list.child(own_row(own)));
        rows.into_element()
    });
    let keys = computed(move || songs.with(|rows| rows.iter().map(|row| row.key).collect::<Vec<_>>()));
    let rows = view().w_full().child(asked).child(each(
        keys,
        |key: &u64| *key,
        move |key, _| played_row(store, songs, key.get_untracked()),
    ));
    // What a guest its host lets asks for: a track of its own, or a
    // playlist, each picked over the window.
    let pick = move |picking: Picking| {
        move || store.dispatch(Message::Room(RoomMessage::PickPressed(picking)))
    };
    let asking = move || {
        row(SONG_HEIGHT)
            .child(
                action("Queue a song", true, pick(Picking::Song))
                    .flex_1()
                    .h_full(),
            )
            .child(
                action("Share a playlist", true, pick(Picking::Playlist))
                    .flex_1()
                    .h_full()
                    .border_l_1()
                    .border_color(move || theme().border),
            )
    };
    // That nothing of the room is kept, where its host lets nothing be.
    let unkept = computed(move || keeps.get() == Some(false));

    listing()
        .child(heading)
        .child(when(may_ask, asking))
        .child(when(unkept, || {
            nothing("The host does not let this room's tracks be kept.")
        }))
        .child(list(rows, None))
}

/// A track that played, of the rows there are ([`song_row`]).
fn played_row(store: Store, songs: Memo<Vec<Row>>, key: u64) -> View {
    let shown = computed(move || songs.with(|rows| rows.iter().find(|row| row.key == key).cloned()));
    song_row(store, shown)
}

/// A track a room plays or played: its name over its tags and the guest who
/// asked for it, whether it plays now, what became of its file or how far
/// it is on its way from Mornye, over how many want it skipped, and at the end
/// the menu of what can be done with it. The reactions lie over it.
fn song_row(store: Store, shown: Memo<Option<Row>>) -> View {
    let said = computed(move || {
        let named = |row: &Row| (row.song.title.clone(), byline(&row.song, row.by.as_deref()));
        shown.with(|row| row.as_ref().map(named).unwrap_or_default())
    });
    let stood = computed(move || shown.with(|row| row.as_ref().map(standing).unwrap_or_default()));
    let votes = computed(move || shown.with(|row| row.as_ref().and_then(to_skip)));
    let badges = computed(move || shown.with(|row| row.as_ref().map_or(0, |row| row.badges.len())));
    let of_it = row(SONG_HEIGHT)
        .child(dynamic(move || {
            let (title, byline) = said.get();
            names(title, byline).into_element()
        }))
        .child(dynamic(move || {
            let (stood, votes) = (stood.get(), votes.get());
            if stood.is_empty() && votes.is_none() {
                return view().into_element();
            }
            let labels = stood.into_iter().map(|(says, why)| {
                let label = small(says);
                match why {
                    Some(why) => view().tooltip(hint(why)).child(label),
                    None => view().child(label),
                }
            });
            // Left of the reactions, which would lie over it.
            let beside = BADGE_SIZE * badges.get() as f32;
            view()
                .h_full()
                .flex_shrink_0()
                .px(px(CELL_PADDING))
                .items_end()
                .justify_center()
                .gap(px(STANDING_GAP))
                .child(view().flex_row().gap(px(2.0 * CELL_PADDING)).children(labels.collect::<Vec<_>>()))
                .child(view().mr(px(beside)).children(votes.map(small).or_else(|| Some(small("")))))
                .into_element()
        }))
        .child(song_menu(store, shown));
    let named = narrow();
    let menu = computed(move || shown.with(|row| row.as_ref().is_some_and(|row| has_menu(row, named))));
    let over = view()
        .absolute()
        .bottom(px(0.0))
        .right(move || px(if menu.get() { SONG_MENU_WIDTH } else { 0.0 }))
        .child(reactions(store, shown));
    view().w_full().flex_shrink_0().relative().child(of_it).child(over)
}

/// What is said at the end of a song's row, on one line.
fn small(says: impl Into<SharedString>) -> Text {
    let says: SharedString = says.into();
    text(says)
        .text_size(px(TEXT_SIZE))
        .number_of_lines(1)
        .text_color(move || theme().muted_foreground)
}

/// What everybody makes of a track: its reactions, a square each, joined, with
/// how many have it, tinted where the user is among them. Who reacted shows on
/// hover; a press adds the same reaction, or takes it back, while the room
/// takes them. They are faint, as they lie over the row, until the mouse or
/// the keyboard is at any of them. On a phone a first tap only brings them
/// out, for a while.
fn reactions(store: Store, shown: Memo<Option<Row>>) -> impl IntoElement {
    let reacted = computed(move || {
        shown.with(|row| {
            let badges = row.iter().flat_map(|row| &row.badges);
            badges.map(|badge| badge.reaction).collect::<Vec<_>>()
        })
    });
    let touched = narrow();
    // Until when they are out, by the number of the last tap.
    let taps = signal(0_u64);
    let awake = signal(false);
    let wake = move || {
        taps.update(|taps| *taps += 1);
        awake.set(true);
        let tap = taps.get_untracked();
        set_timeout(BADGES_AWAKE, move || {
            if taps.get_untracked() == tap {
                awake.set(false);
            }
        });
    };
    let press = move |reaction: Reaction| {
        let was_awake = awake.get_untracked();
        if touched {
            wake();
            if !was_awake {
                return;
            }
        }
        if let Some(play) = shown.with_untracked(|row| row.as_ref()?.reacts) {
            store.dispatch(Message::Room(RoomMessage::ReactPressed { play, reaction }));
        }
    };
    view()
        .flex_row()
        .opacity(move || if awake.get() { 1.0 } else { BADGES_OPACITY })
        .transition_opacity()
        .hover(|s| s.opacity(1.0))
        .focus_within(|s| s.opacity(1.0))
        .child(each(
            reacted,
            |reaction: &Reaction| *reaction,
            move |reaction, _| badge_cell(shown, reaction.get_untracked(), press),
        ))
}

/// How many want a track skipped, once anybody does.
fn to_skip(row: &Row) -> Option<String> {
    let Tally { has, needs } = row.votes.filter(|votes| votes.has > 0)?;
    Some(format!("{has} of {needs} to skip"))
}

fn badge_cell(
    shown: Memo<Option<Row>>,
    reaction: Reaction,
    press: impl Fn(Reaction) + Copy + 'static,
) -> impl IntoElement {
    let of = move |row: &Option<Row>| {
        let badge = row.as_ref()?.badges.iter().find(|badge| badge.reaction == reaction)?;
        Some((badge.count(), badge.mine, badge.says()))
    };
    let badge = computed(move || shown.with(of).unwrap_or_default());
    let mine = move || badge.with(|(_, mine, _)| *mine);
    let count = move || badge.with(|(count, ..)| SharedString::from(count.to_string()));
    let reach = if narrow() { BADGE_REACH } else { 0.0 };
    button()
        .group()
        .w(px(BADGE_SIZE))
        .pt(px(reach))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .accessibility_label(move || SharedString::from(format!("{}, {}", reaction.label(), count())))
        .on_press(move || press(reaction))
        .tooltip(hint(move || badge.with(|(.., says)| SharedString::from(says.clone()))))
        .child(
            view()
                .w(px(BADGE_SIZE))
                .h(px(BADGE_SIZE))
                .border_l_1()
                .border_t_1()
                .border_color(move || theme().border)
                .bg(move || theme().card)
                .group_hover(|s| s.bg(move || theme().background))
                .child(
                    view()
                        .size_full()
                        .style_when(mine, |s| s.bg(move || theme().primary.opacity(MINE_TINT)))
                        // The two beside each other, neither over the other.
                        .child(
                            text(reaction.emoji())
                                .absolute()
                                .left(px(BADGE_COUNT_INSET))
                                .top(px(BADGE_COUNT_INSET / 2.0))
                                .text_size(px(BADGE_EMOJI_SIZE)),
                        )
                        .child(
                            text(count)
                                .absolute()
                                .right(px(BADGE_COUNT_INSET))
                                .bottom(px(0.0))
                                .text_size(px(BADGE_COUNT_SIZE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(move || if mine() { theme().primary } else { theme().foreground }),
                        ),
                ),
        )
}

/// What the end of a row says became of its track: each in a word or two,
/// with why it went wrong when it did.
fn standing(row: &Row) -> Vec<(String, Option<String>)> {
    let says = |says: &str| Some((says.to_owned(), None));
    let got = row.got.as_ref().map(|got| match got {
        Got::Coming(far) => (far.clone(), None),
        Got::Sent => ("Sent to Mornye".to_owned(), None),
        Got::Fetched => ("Fetched".to_owned(), None),
        Got::Had => ("Had it already".to_owned(), None),
        Got::Failed(why) => ("Not fetched".to_owned(), Some(why.clone())),
    });
    let own = row.cell == Cell::Own;
    let kept = match &row.cell {
        Cell::None | Cell::Keep(_) => None,
        // Its way from Mornye is what the user asked for.
        Cell::Receiving if got.is_some() => None,
        Cell::Receiving => says("Receiving"),
        // Said with that it plays.
        Cell::Own if row.plays => None,
        Cell::Own => says("From your library"),
        Cell::Keeping => says("Keeping"),
        Cell::Kept => says("Kept"),
        Cell::Failed(_, why) => Some(("Not kept".to_owned(), Some(why.clone()))),
    };
    let plays = row.plays.then_some(if own { "Playing from your library" } else { "Playing" }).and_then(says);
    plays.into_iter().chain(kept).chain(got).collect()
}

/// The cell at the end of a track's row: pressed, the menu of what can be
/// done with the track. There is none where nothing can.
fn song_menu(store: Store, shown: Memo<Option<Row>>) -> impl IntoElement {
    let keeps = computed(move || {
        shown.with(|row| match row.as_ref()?.cell {
            Cell::Keep(track) | Cell::Failed(track, _) => Some(track),
            _ => None,
        })
    });
    let gets = computed(move || shown.with(|row| row.as_ref().filter(|row| row.gets).map(|row| row.key)));
    let reacts = computed(move || shown.with(|row| row.as_ref()?.reacts));
    let skips = computed(move || shown.with(|row| row.as_ref()?.skips));
    let named = narrow();
    let any = computed(move || shown.with(|row| row.as_ref().is_some_and(|row| has_menu(row, named))));
    when(any, move || {
        let trigger =
            ui::sign_glyph(Icon::SortDescending, REQUEST_ICON_SIZE, "Song actions", Tone::Quiet, Edge::Left);
        // The reactions side by side, over the rest; and on a phone, which
        // has nothing to hover with, who has each.
        let react = move |reaction: Reaction| {
            let mine = computed(move || {
                let has = |badge: &Badge| badge.reaction == reaction && badge.mine;
                shown.with(|row| row.as_ref().is_some_and(|row| row.badges.iter().any(has)))
            });
            menu_item()
                .on_select(move || {
                    if let Some(play) = reacts.get_untracked() {
                        store.dispatch(Message::Room(RoomMessage::ReactPressed { play, reaction }));
                    }
                })
                .flex_1()
                .h(px(REACT_HEIGHT))
                .items_center()
                .justify_center()
                .style_when(move || mine.get(), |s| s.bg(move || theme().primary.opacity(MINE_TINT)))
                .hover(|s| s.bg(move || theme().card))
                .focus_visible(|s| s.bg(move || theme().card))
                .active(|s| s.bg(move || theme().border))
                .accessibility_label(reaction.label())
                .child(text(reaction.emoji()).text_size(px(REACT_EMOJI_SIZE)))
        };
        // What there is beside the reactions.
        let others = computed(move || {
            skips.get().is_some() || keeps.get().is_some() || gets.get().is_some()
        });
        let who = computed(move || {
            let badges = shown.with(|row| row.as_ref().map(|row| row.badges.clone()));
            badges.filter(|_| named).unwrap_or_default()
        });
        let acts = computed(move || reacts.get().is_some() || others.get());
        let menu = ui::bar_menu(trigger)
            .child(when(move || reacts.get().is_some(), move || {
                view().w_full().flex_row().children(Reaction::ALL.map(react))
            }))
            .child(when(move || reacts.get().is_some() && others.get(), ui::menu_divider))
            .child(when(move || skips.get().is_some(), move || {
                let says = if skips.get().is_some_and(|(_, voted)| voted) {
                    "Take back your vote to skip"
                } else {
                    "Vote to skip"
                };
                ui::menu_row(says, move || {
                    if let Some((play, voted)) = skips.get_untracked() {
                        let vote = RoomMessage::VotePressed { play, skip: !voted };
                        store.dispatch(Message::Room(vote));
                    }
                })
            }))
            .child(when(move || keeps.get().is_some(), move || {
                ui::menu_row("Keep", move || {
                    if let Some(track) = keeps.get_untracked() {
                        store.dispatch(Message::Room(RoomMessage::KeepPressed(track)));
                    }
                })
            }))
            .child(when(move || gets.get().is_some(), move || {
                ui::menu_row("Get from Mornye", move || {
                    if let Some(row) = gets.get_untracked() {
                        let get = RoomMessage::Get(GetMessage::Pressed(row));
                        store.dispatch(Message::Room(get));
                    }
                })
            }))
            .child(when(move || who.with(|who| !who.is_empty()), move || {
                view().child(when(acts, ui::menu_divider)).child(dynamic(move || {
                    let lines = who.get().into_iter().map(|badge| who_line(&badge));
                    view().children(lines.collect::<Vec<_>>()).into_element()
                }))
            }));
        // A row, for the trigger to be as tall as it.
        view().h_full().flex_row().flex_shrink_0().child(menu)
    })
}

/// Whether there is anything in the menu of a song's row: something to do
/// with it, or, where the menu is what says so (`named`), who reacted.
fn has_menu(row: &Row, named: bool) -> bool {
    let keeps = matches!(row.cell, Cell::Keep(_) | Cell::Failed(..));
    let acts = keeps || row.gets || row.reacts.is_some() || row.skips.is_some();
    acts || (named && !row.badges.is_empty())
}

/// The line of a song's menu that says who has a reaction.
fn who_line(badge: &Badge) -> View {
    view()
        .flex_row()
        .gap(px(CELL_PADDING))
        .px(px(CELL_PADDING))
        .py(px(WHO_PADDING))
        .child(text(badge.reaction.emoji()).text_size(px(WHO_EMOJI_SIZE)))
        .child(
            text(badge.says())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(TEXT_SIZE))
                .number_of_lines(WHO_LINES)
                .text_color(move || theme().muted_foreground),
        )
}

/// What this player asked its host to queue: its name over who it is by,
/// or what it holds, and at the end of its row what became of it. One
/// that failed is tinted, and says why under its name. A row goes a
/// moment after the host's last word on it.
fn own_row(own: Own) -> View {
    let says = own.says();
    match own.answer {
        Answer::Failed(why) => row(SONG_HEIGHT)
            .bg(move || theme().destructive.opacity(FAILED_TINT))
            .child(names(own.title, why))
            .child(label_cell(says)),
        _ => row(SONG_HEIGHT)
            .child(names(own.title, own.byline))
            .child(label_cell(says)),
    }
}

/// A track's tags under its name: who it is by, its album and its year,
/// those it has; and the guest who asked for it, ahead of what a narrow
/// row leaves out first.
fn byline(song: &Song, by: Option<&str>) -> String {
    let year = song.year.map(|year| year.to_string());
    let by = by.map(|by| format!("added by {by}"));
    let tags = [Some(&song.artist), by.as_ref(), Some(&song.album), year.as_ref()];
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
fn written(played: &[Row]) -> String {
    let line = |Row { song, .. }: &Row| {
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
pub(super) fn title(says: &'static str) -> View {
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

    fn song(title: &str, artist: &str, album: &str, year: Option<u32>) -> Row {
        let song = Song {
            title: title.to_owned(),
            artist: artist.to_owned(),
            album: album.to_owned(),
            year,
        };
        Row {
            key: 1,
            song,
            by: None,
            plays: false,
            reacts: None,
            badges: Vec::new(),
            votes: None,
            skips: None,
            cell: Cell::None,
            got: None,
            gets: false,
        }
    }

    fn byline(row: &Row) -> String {
        super::byline(&row.song, row.by.as_deref())
    }

    #[test]
    fn a_removal_that_is_not_written_is_told_whoever_ended_it() {
        let ada = crate::platform::room::friends::test_friend(1, "Ada");
        let said = friends_unwritten(&[ada]).unwrap();
        assert!(said.starts_with("Ada is no longer a trusted friend, but"), "{said}");
        assert_eq!(friends_unwritten(&[]), None);
    }

    #[test]
    fn a_song_with_reactions_has_a_menu_where_only_that_says_whose_they_are() {
        let bare = song("One", "Someone", "", None);
        let badges = crate::app::room::test_badges();
        let reacted = Row {
            badges,
            ..song("One", "Someone", "", None)
        };
        assert!(!has_menu(&bare, true) && !has_menu(&reacted, false));
        assert!(has_menu(&reacted, true));
        let keeps = Row {
            cell: Cell::Keep(1),
            ..bare
        };
        assert!(has_menu(&keeps, false));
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

        // Who asked for it is shown, and is no part of the copied list.
        let added = |played: Row| Row {
            by: Some("Ada".to_owned()),
            ..played
        };
        let whole = added(song("One", "Someone", "Songs", Some(1997)));
        assert_eq!(byline(&whole), "Someone \u{b7} added by Ada \u{b7} Songs \u{b7} 1997");
        assert_eq!(byline(&added(song("Two", "", "", None))), "added by Ada");
        assert_eq!(written(&[whole]), "One \u{2014} Someone \u{2014} Songs (1997)");
    }

    #[test]
    fn a_row_says_what_became_of_its_track_and_why_when_it_went_wrong() {
        let says = |cell: Cell, got: Option<Got>| {
            let row = Row {
                cell,
                got,
                ..song("One", "Someone", "", None)
            };
            standing(&row)
        };
        let said = |said: &str| (said.to_owned(), None);
        assert_eq!(says(Cell::None, None), []);
        assert_eq!(says(Cell::Keep(1), None), []);
        assert_eq!(says(Cell::Receiving, None), [said("Receiving")]);
        let playing = Row {
            plays: true,
            votes: Some(Tally { has: 0, needs: 2 }),
            cell: Cell::Kept,
            ..song("One", "Someone", "", None)
        };
        assert_eq!(standing(&playing), [said("Playing"), said("Kept")]);
        // The two in one, and nothing of one that is paused, which is said
        // over the list.
        let of_own = Row { cell: Cell::Own, ..song("One", "Someone", "", None) };
        assert_eq!(standing(&of_own), [said("From your library")]);
        assert_eq!(standing(&Row { plays: true, ..of_own }), [said("Playing from your library")]);
        // How many want it skipped is not among them, which would leave its
        // name no room: it is under them.
        assert_eq!(to_skip(&playing), None);
        let voted = Row {
            votes: Some(Tally { has: 1, needs: 2 }),
            ..playing
        };
        assert_eq!(standing(&voted), [said("Playing"), said("Kept")]);
        assert_eq!(to_skip(&voted).as_deref(), Some("1 of 2 to skip"));
        // What was asked for says how far it is, and what was kept stays
        // said.
        let coming = || Some(Got::Coming("Getting 42%".to_owned()));
        assert_eq!(says(Cell::Receiving, coming()), [said("Getting 42%")]);
        assert_eq!(says(Cell::Kept, coming()), [said("Kept"), said("Getting 42%")]);
        let failed = says(
            Cell::Failed(1, "disk full".to_owned()),
            Some(Got::Failed("no provider".to_owned())),
        );
        let why = |said: &str, why: &str| (said.to_owned(), Some(why.to_owned()));
        assert_eq!(failed, [why("Not kept", "disk full"), why("Not fetched", "no provider")]);
    }
}
