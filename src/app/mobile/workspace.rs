//! The phone's workspace: the tab group over the Now Playing sheet, which
//! trade the room between the bars.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::folders::folders;
use super::now_playing::{self, now_playing};
use super::pages::Pages;
use super::playlists::playlists;
use super::settings::settings;
use super::song_information::song_information;
use super::split::Split;
use super::{BAR_ICON_SIZE, REGION_GAP};
use crate::app::selection;
use crate::app::store::{store, Store};
use crate::app::tabs::{Half, Kind, Message as TabMessage};
use crate::app::view::content;
use crate::app::Message;
use crate::ui::{bar_menu, chrome_button, chrome_glyph, menu_row, scroll, Icon, Tone};

/// The group's header: its cells are this tall, with its bottom line under.
const STRIP_HEIGHT: f32 = 44.0;
/// The group shut: the header between the group's lines.
const HEADER_HEIGHT: f32 = STRIP_HEIGHT + 2.0;
const TAB_PADDING: f32 = 14.0;
const TAB_TEXT_SIZE: f32 = 14.0;
/// A tab's close cell and the + cell: touch targets.
const CLOSE_WIDTH: f32 = 40.0;
const CLOSE_ICON_SIZE: f32 = 12.0;
const ADD_WIDTH: f32 = 48.0;
/// How far up or down a finger moves on a handle before it takes the
/// touches.
const DRAG_SLOP: f32 = 8.0;

/// What the two regions share: which of them has the room, and the page
/// each tab shows.
#[derive(Clone, Copy)]
struct Deck {
    store: Store,
    split: Signal<Split>,
    pages: Pages,
}

impl Deck {
    /// `half` was used: when it was shut it takes the room.
    fn reveal(self, half: Half) {
        self.split.update(|split| *split = split.revealing(half));
    }

    /// How tall `half` is shut; none when it has the room.
    fn height(self, half: Half) -> Option<f32> {
        (self.split.get().collapsed() == half).then_some(match half {
            Half::Upper => HEADER_HEIGHT,
            Half::Lower => now_playing::BAR_HEIGHT,
        })
    }

    /// The finger is `by` under where it took hold: far enough, the
    /// regions trade all the way.
    fn swipe(self, by: f32) {
        self.split.update(|split| *split = split.swiped(by));
    }
}

/// The tab group over the Now Playing sheet, each a bordered region. One
/// has the room and the other is shut (the group its header, the sheet its
/// bar) until it is used: then they trade. A swipe up on the gap between
/// them, the group's header or the sheet's bar opens the sheet all the
/// way; a swipe down on them, the top edge of the open sheet or its name
/// shuts it. Never both part open.
///
/// Every tab is in the group, which keeps its last; Now Playing is the
/// sheet, never a tab.
pub(super) fn workspace(split: Signal<Split>, pages: Pages) -> impl IntoElement {
    let deck = Deck {
        store: store(),
        split,
        pages,
    };

    let grip = resizer(
        view()
            .h(px(REGION_GAP))
            .flex_shrink_0()
            .cursor(Cursor::RowResize)
            .role(AccessibilityRole::Adjustable)
            .label("Open or close Now Playing")
            .claim_touches(TouchClaim::on_start()),
        deck,
    );

    view()
        .flex_1()
        .min_h(px(0.0))
        .child(group(deck))
        .child(grip)
        .child(sheet(deck))
}

/// `handle`, once it has the touches, trades the regions when they swipe.
fn resizer(handle: View, deck: Deck) -> View {
    handle
        .keep_touches(true)
        .on_responder_move(move |event: &ResponderEvent| deck.swipe(event.gesture.delta.y.0))
}

/// `handle` takes the touches of a finger that goes up or down on it, and
/// trades the regions when they swipe; a tap or a sideways move is its
/// own.
fn draggable(handle: View, deck: Deck) -> View {
    resizer(
        handle.claim_touches(TouchClaim::on_move().ask(|request: &ClaimRequest| {
            let moved = request.event.gesture.delta;
            if moved.y.0.abs() > DRAG_SLOP && moved.y.0.abs() > moved.x.0.abs() {
                request.claim();
            }
        })),
        deck,
    )
}

/// The frame of a region: on `background` with its line around it, as
/// tall as the split gives `half`.
fn region(deck: Deck, half: Half) -> View {
    view()
        .min_h(px(0.0))
        .overflow_hidden()
        .bg(move || theme().background)
        .border_1()
        .border_color(move || theme().border)
        .style_with(move |style| match deck.height(half) {
            Some(height) => style.h(px(height)).flex_shrink_0(),
            None => style.flex_1(),
        })
}

/// The Now Playing sheet: its bar while shut, a tap on which opens it;
/// else the open sheet.
fn sheet(deck: Deck) -> impl IntoElement {
    let shut = move || deck.split.get().collapsed() == Half::Lower;
    let drag = move |handle: View| draggable(handle, deck);
    region(deck, Half::Lower).child(
        when(shut, move || {
            now_playing::bar(drag, move || deck.reveal(Half::Lower)).into_element()
        })
        .otherwise(move || now_playing(drag).into_element()),
    )
}

/// The tab group: its header, then every tab's body, the shown one's
/// showing.
fn group(deck: Deck) -> impl IntoElement {
    let tabs = deck.store.select(|model| model.tabs.half(Half::Upper));
    region(deck, Half::Upper)
        .child(strip(deck, tabs))
        .child(each(
            tabs,
            |kind: &Kind| *kind,
            move |kind, _| body(deck, kind.get_untracked()),
        ))
}

/// The group's header on `card` with its bottom line: its tabs, which
/// scroll sideways when they do not fit, the + that opens more, and the
/// rest of it. A press anywhere in it gives the group the room when it was
/// shut; a finger that swipes up or down on it trades the regions.
fn strip(deck: Deck, tabs: Memo<Vec<Kind>>) -> impl IntoElement {
    let cells = scroll()
        .horizontal()
        .scrollbar(false)
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .h_full()
        .child(view().flex_row().h_full().child(each(
            tabs,
            |kind: &Kind| *kind,
            move |kind, _| tab(deck, kind.get_untracked()),
        )));

    let rest = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .on_press(move || deck.reveal(Half::Upper));

    draggable(
        view()
            .h(px(STRIP_HEIGHT + 1.0))
            .flex_shrink_0()
            .flex_row()
            .min_w(px(0.0))
            .overflow_hidden()
            .bg(move || theme().card)
            .border_b_1()
            .border_color(move || theme().border)
            .child(cells)
            .child(add_menu(deck, tabs))
            .child(rest),
        deck,
    )
}

/// A tab, as wide as its name, with its right edge: the one the group
/// shows on the body's `background` in the text color, the rest on `card`
/// and muted. A press shows it; its × closes it, unless it is the last.
fn tab(deck: Deck, kind: Kind) -> impl IntoElement {
    let store = deck.store;
    let shown = store.select(move |model| model.tabs.shows(kind));
    let fixed = store.select(move |model| model.tabs.fixed(kind));

    // The strip scrolls to the tab that comes to show, which one opened
    // just then is only on the next frame.
    let cell = element_ref();
    effect(move || {
        if shown.get() {
            request_animation_frame(move |_| {
                cell.reveal(RevealOptions::default().vertical(ScrollAlignment::Nearest));
            });
        }
    });

    let label = view()
        .h_full()
        .px(px(TAB_PADDING))
        .justify_center()
        .role(AccessibilityRole::Tab)
        .label(kind.label())
        .on_press(move || {
            store.dispatch(Message::Tabs(TabMessage::Open(kind)));
            deck.reveal(Half::Upper);
        })
        .child(
            text(kind.label())
                .text_size(px(TAB_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || {
                    if shown.get() {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        );
    let close = when(
        move || !fixed.get(),
        move || {
            chrome_button(
                Icon::Close,
                CLOSE_ICON_SIZE,
                "Close tab",
                Tone::Danger,
                move || {
                    store.dispatch(Message::Tabs(TabMessage::Close(kind)));
                    deck.pages.back(kind);
                },
            )
            .w(px(CLOSE_WIDTH))
        },
    );

    view()
        .element_ref(&cell)
        .h(px(STRIP_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .bg(move || {
            if shown.get() {
                theme().background
            } else {
                theme().card
            }
        })
        .border_r_1()
        .border_color(move || theme().border)
        .child(label)
        .child(close)
}

/// The + cell with its right edge, and its menu of the tabs to open: all
/// but Now Playing, which is the sheet.
fn add_menu(deck: Deck, tabs: Memo<Vec<Kind>>) -> impl IntoElement {
    let store = deck.store;
    let row = move |kind: Kind| {
        menu_row(kind.label(), move || {
            let beside = tabs.with_untracked(|tabs| tabs.first().copied());
            store.dispatch(Message::Tabs(match beside {
                Some(beside) => TabMessage::OpenBeside { kind, beside },
                None => TabMessage::Open(kind),
            }));
            deck.reveal(Half::Upper);
        })
    };
    let offered = Kind::ALL
        .into_iter()
        .filter(|&kind| kind != Kind::NowPlaying && kind.offered());

    bar_menu(
        chrome_glyph(Icon::Add, BAR_ICON_SIZE, "Open tab", Tone::Quiet)
            .w(px(ADD_WIDTH))
            .h(px(STRIP_HEIGHT))
            .border_r_1()
            .border_color(move || theme().border),
    )
    .children(offered.map(row))
}

/// The body of the tab of `kind` under the group's header, showing while
/// its tab does. The library stays made while hidden, keeping its place;
/// the rest are made when their tab shows, on the page they were left on
/// (`super::pages`).
fn body(deck: Deck, kind: Kind) -> impl IntoElement {
    let shown = deck.store.select(move |model| model.tabs.shows(kind));
    // Back lets go of what is selected in the list that shows.
    on_back_press(move || {
        deck.split.get_untracked() == Split::Upper
            && shown.get_untracked()
            && selection::leave(deck.store, kind)
    });
    let body = view()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .overflow_hidden()
        .style_when(move || !shown.get(), |style| style.hidden());
    let pages = deck.pages;
    let made = move || match kind {
        Kind::Playlists => playlists(pages).into_element(),
        Kind::Settings => settings(pages).into_element(),
        Kind::Folders => folders(pages).into_element(),
        Kind::SongInformation => song_information().into_element(),
        _ => content(kind),
    };
    match kind {
        Kind::Library => body.child(content(kind)),
        _ => body.child(when(move || shown.get(), made)),
    }
}
