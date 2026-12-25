//! The Sync tab. With no sync under way: the user's other devices, how to
//! pair a new one, where songs that come are put, and what came of the last
//! sync. Then, on the device the user chooses on, what may go either way,
//! a tick each; and on both, how far it is.

use nsh_base::{button, theme, ButtonElement};
use nsh_core::prelude::*;

use super::format::file_size;
use crate::app::store::{store, Store};
use crate::app::sync::{
    called, into, songs_of, Line, Message as SyncMessage, Over, Progress, Shown, Ticked,
};
use crate::app::{Message, Model};
use crate::platform::sync::{Device, DeviceId, Way};
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{self, caption, hint, section_title, Icon};

/// A line of a list, and its bottom line: two lines of text, as tall as a
/// finger needs.
const LINE_HEIGHT: f32 = 44.0 + CHROME_BORDER_WIDTH;
const CELL_PADDING: f32 = 10.0;
const TEXT_SIZE: f32 = 11.0;
const TITLE_TEXT_SIZE: f32 = 12.0;
const TAG_TEXT_SIZE: f32 = 10.0;
const TAG_LETTER_SPACING: f32 = 0.8;
const NAMES_GAP: f32 = 2.0;
/// The cell a line is ticked in, the box in it and its mark; a song is as
/// far in as its album's cell is wide.
const TICK_WIDTH: f32 = 40.0;
const TICK_SIZE: f32 = 14.0;
const TICK_MARK_SIZE: f32 = 10.0;
const SONG_INSET: f32 = 20.0;
/// The fill of the chosen way: 10% of the accent.
const CHOSEN_TINT: f32 = 0.1;
/// The digits of a code, as they are read from across a desk.
const CODE_TEXT_SIZE: f32 = 28.0;
const CODE_LETTER_SPACING: f32 = 4.0;
const CODE_LENGTH: u32 = 7;

/// Which page the tab shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Devices,
    Busy,
    Choosing,
    Going,
}

fn send(store: Store, message: SyncMessage) {
    store.dispatch(Message::Sync(message));
}

fn border() -> AdaptiveColor {
    theme().border
}

/// The Sync tab.
pub(super) fn sync() -> impl IntoElement {
    let store = store();
    let page = store.select(|model| match model.sync.shows() {
        Shown::Devices => Page::Devices,
        Shown::Busy(_) => Page::Busy,
        Shown::Choosing => Page::Choosing,
        Shown::Going { .. } => Page::Going,
    });
    view().flex_1().min_h(px(0.0)).child(dynamic(move || {
        let page = page.get();
        untracked(move || match page {
            Page::Devices => devices(store).into_element(),
            Page::Busy => busy(store).into_element(),
            Page::Choosing => choosing(store).into_element(),
            Page::Going => going(store).into_element(),
        })
    }))
}

/// A strip with its bottom line.
fn strip(said: impl IntoReactive<SharedString>) -> View {
    ui::strip(said).border_b_1().border_color(border)
}

fn warning(said: impl IntoReactive<SharedString>) -> View {
    ui::warning_strip(said).border_b_1().border_color(border)
}

/// A row of cells, as tall as a line of a list, with its bottom line.
fn row() -> View {
    view()
        .w_full()
        .h(px(LINE_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
}

/// Two lines of text that fill what is left of a row, each cut short and
/// told whole on hover.
fn two_lines(title: String, detail: String) -> View {
    let whole = format!("{title}\n{detail}");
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
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .child(
            text(detail)
                .text_size(px(TEXT_SIZE))
                .number_of_lines(1)
                .tabular_nums()
                .text_color(move || theme().muted_foreground),
        )
}

/// A cell at the right of a row, with its left edge.
fn cell(label: &'static str, on_press: impl Fn() + 'static) -> ButtonElement {
    ui::button(label, on_press).justify_center().border_l_1().border_color(border)
}

/// The cell a row is for.
fn main_cell(label: &'static str, on_press: impl Fn() + 'static) -> ButtonElement {
    ui::accent_button(label, on_press).justify_center().border_l_1().border_color(border)
}

// No sync under way.

fn devices(store: Store) -> impl IntoElement {
    let over = store.select(|model| model.sync.over().cloned());
    let said = store.select(|model| model.sync.said().cloned());
    let looks = store.select(|model| {
        (model.sync.looks(), model.sync.broken().map(str::to_owned))
    });
    let listed = store.select(|model| model.sync.devices().to_vec());
    let none = store.select(|model| model.sync.devices().is_empty() && model.sync.looks());
    // The device whose code is being typed.
    let typing: Signal<Option<DeviceId>> = signal(None);

    // A press on a cell is one also while the keyboard is up.
    scroll().keyboard_taps(KeyboardTaps::Handled).flex_1().min_h(px(0.0)).child(
        view()
            .w_full()
            .child(dynamic(move || match over.get() {
                Some(over) => untracked(move || summary(store, &over)).into_element(),
                None => view().into_element(),
            }))
            .child(section_title("Sync with another device"))
            .child(strip(
                "Songs, playlists, favourites and ratings go between this device and another of \
                 yours, straight over your own network. Nothing is deleted or replaced on either. \
                 Open Sync on your other device as well.",
            ))
            .child(dynamic(move || match said.get() {
                Some((said, true)) => warning(said).into_element(),
                Some((said, false)) => strip(said).into_element(),
                None => view().into_element(),
            }))
            .child(section_title("Devices"))
            .child(dynamic(move || match looks.get() {
                (true, _) => view().into_element(),
                (false, broken) => {
                    let said = broken.unwrap_or_else(|| {
                        "Nothing was found for a while, so other devices are not looked for any more."
                            .to_owned()
                    });
                    view()
                        .w_full()
                        .child(warning(said))
                        .child(row().child(wide_cell("Look again", move || {
                            send(store, SyncMessage::LookPressed)
                        })))
                        .into_element()
                }
            }))
            .child(when(none, || {
                strip(
                    "Looking for devices\u{2026} They show up here once Sync is open on them, on \
                     the same network.",
                )
            }))
            .child(each(
                listed,
                |device: &Device| (device.id, called(device), device.paired, device.near, device.ready.is_some()),
                move |device, _| device_row(store, device.get_untracked(), typing),
            ))
            .child(pairing(store))
            .child(folder(store)),
    )
}

/// A cell that takes its whole row.
fn wide_cell(label: &'static str, on_press: impl Fn() + 'static) -> ButtonElement {
    ui::button(label, on_press).flex_1().justify_center()
}

/// A device: what it is called, how it is with it, and what can be done.
/// Under one that is to be paired, the row its code is typed in.
fn device_row(store: Store, device: Device, typing: Signal<Option<DeviceId>>) -> View {
    let id = device.id;
    let state = match (device.paired, device.near, device.ready.is_some()) {
        (true, _, true) => "Paired \u{b7} Ready to sync",
        (true, true, false) => "Paired \u{b7} Connecting\u{2026}",
        (true, false, false) => "Paired \u{b7} Not found. Open Sync on it, on the same network.",
        (false, ..) => "Not paired yet",
    };
    let pairs = store.select(move |model| model.sync.pairing() == Some(id));
    let is_typing = computed(move || typing.get() == Some(id));
    let line = row().child(two_lines(called(&device), state.to_owned()));
    let line = if device.paired {
        let forget = cell("Forget", move || send(store, SyncMessage::ForgetPressed(id)))
            .tooltip(hint("The two are to be paired again before they sync"));
        let line = line.child(forget);
        match device.ready {
            Some(_) => line.child(main_cell("Sync", move || send(store, SyncMessage::SyncPressed(id)))),
            None => line,
        }
    } else {
        // The row its code is typed in has the cell from then on.
        line.child(when(
            move || !pairs.get() && !is_typing.get(),
            move || main_cell("Pair", move || typing.set(Some(id))),
        ))
    };
    view().w_full().child(line).child(dynamic(move || {
        if device.paired {
            view().into_element()
        } else if pairs.get() {
            view()
                .w_full()
                .child(warning("Pairing\u{2026}"))
                .child(row().child(wide_cell("Cancel", move || {
                    send(store, SyncMessage::CancelPairPressed)
                })))
                .into_element()
        } else if is_typing.get() {
            untracked(move || entry(store, id, typing)).into_element()
        } else {
            view().into_element()
        }
    }))
}

/// The row a code is typed in, under how to get it.
fn entry(store: Store, device: DeviceId, typing: Signal<Option<DeviceId>>) -> View {
    let typed = signal(String::new());
    let unready = computed(move || typed.with(|typed| typed.chars().filter(char::is_ascii_digit).count() != 6));
    let pair = move || {
        if !unready.get_untracked() {
            let code = typed.with_untracked(|typed| typed.chars().filter(char::is_ascii_digit).collect());
            send(store, SyncMessage::PairPressed { device, code });
        }
    };
    let field = ui::Field {
        typed,
        placeholder: "The six digits it shows",
        most: CODE_LENGTH,
        auto_focus: true,
        select_on_focus: true,
        edged: false,
        digits: true,
    };
    view()
        .w_full()
        .child(strip("Press \u{201c}Show a code\u{201d} in Sync on the other device, and type here what it shows."))
        .child(
            row()
                .child(ui::field(field, |_| {}, pair))
                .child(cell("Cancel", move || typing.set(None)))
                .child(main_cell("Pair", pair).disabled(unready)),
        )
}

/// The code for another device to be typed, or the cell that shows one.
fn pairing(store: Store) -> View {
    let code = store.select(|model| model.sync.code().cloned());
    let looks = store.select(|model| model.sync.looks());
    view().w_full().child(section_title("Pair a new device")).child(dynamic(move || match code.get() {
        Some(code) => {
            let digits: Vec<char> = code.digits.chars().collect();
            let shown = digits.chunks(3).map(|part| part.iter().collect::<String>()).collect::<Vec<_>>();
            view()
                .w_full()
                .child(
                    view()
                        .w_full()
                        .items_center()
                        .py(px(CELL_PADDING))
                        .border_b_1()
                        .border_color(border)
                        .child(
                            caption(shown.join(" "), CODE_TEXT_SIZE)
                                .letter_spacing(AbsoluteLength::from(px(CODE_LETTER_SPACING)))
                                .tabular_nums()
                                .text_color(move || theme().foreground),
                        ),
                )
                .child(strip(format!(
                    "On your other device press \u{201c}Pair\u{201d} beside this one's name and type \
                     this. It works once, for {} minutes.",
                    code.minutes
                )))
                .child(row().child(wide_cell("Hide the code", move || {
                    send(store, SyncMessage::HideCodePressed)
                })))
                .into_element()
        }
        None => view()
            .w_full()
            .child(strip(
                "You pair two devices once: one shows a code, you type it on the other.",
            ))
            .child(
                row().child(
                    wide_cell("Show a code", move || send(store, SyncMessage::ShowCodePressed))
                        .disabled(move || !looks.get()),
                ),
            )
            .into_element(),
    }))
}

/// Where songs that come are put: a choice where the library has several
/// folders.
fn folder(store: Store) -> View {
    let folders = store.select(|model: &Model| {
        let there = model.folders.iter().filter(|folder| folder.available);
        there.map(|folder| folder.path.clone()).collect::<Vec<_>>()
    });
    let chosen = store.select(into);
    view().w_full().child(section_title("Where new songs go")).child(dynamic(move || {
        let folders = folders.get();
        if !crate::platform::takes_songs() {
            return strip(
                "This version of Android lets no app put songs in the Music folder, so this phone \
                 can only send. Android 11 and later take them.",
            )
            .into_element();
        }
        if folders.is_empty() {
            return warning("Add a folder to the library first: there is nowhere to put songs yet.")
                .into_element();
        }
        let is_choice = folders.len() > 1;
        let rows = folders.into_iter().map(move |path| {
            let name = path.display().to_string();
            let own = path.clone();
            let is_chosen = computed(move || chosen.with(|chosen| chosen.as_ref() == Some(&own)));
            let line = row().child(two_lines(
                name,
                "Songs are put in the same folders under it as on the other device".to_owned(),
            ));
            if is_choice {
                line.child(
                    ui::choice(
                        "Put songs here",
                        move || is_chosen.get(),
                        move || send(store, SyncMessage::FolderChosen(path.clone())),
                    )
                    .flex_grow(0.0)
                    .flex_shrink_0()
                    .border_l_1()
                    .border_color(border),
                )
            } else {
                line
            }
        });
        view().w_full().children(rows).into_element()
    }))
}

/// What came of the last sync, until it is closed.
fn summary(store: Store, over: &Over) -> View {
    let title = if over.ended.is_some() { "Sync ended early" } else { "Sync done" };
    let lines = over.lines.iter().map(|line| row_line(line.clone()));
    let failed = over.failed.iter().map(|(name, why)| row().child(two_lines(name.clone(), why.to_string())));
    let count = over.failed.len() + over.more;
    let more = (over.more > 0 && !over.failed.is_empty()).then(|| strip(format!("And {} more.", songs_of(over.more))));
    let device = over.device.clone();
    let ended = over.ended.is_some();
    view()
        .w_full()
        .child(section_title(title).child(
            ui::chrome_text_button("Close", move || send(store, SyncMessage::OverClosed))
                .border_l_1()
                .border_color(border),
        ))
        .when_some(over.ended.clone(), |view, ended| view.child(warning(ended)))
        .children(lines)
        .when(count > 0, |view| {
            view.child(warning(format!(
                "{} did not make it between this device and {device}.{}",
                songs_of(count),
                if ended { "" } else { " Everything else did." }
            )))
        })
        .children(failed)
        .when_some(more, |view, more| view.child(more))
}

fn row_line(said: String) -> View {
    row().child(
        view().flex_1().min_w(px(0.0)).px(px(CELL_PADDING)).justify_center().child(
            text(said)
                .text_size(px(TITLE_TEXT_SIZE))
                .tabular_nums()
                .text_color(move || theme().foreground),
        ),
    )
}

// Something is waited for.

fn busy(store: Store) -> impl IntoElement {
    let said = store.select(|model| match model.sync.shows() {
        Shown::Busy(said) => said,
        _ => String::new(),
    });
    let title = store.select(|model| format!("Sync with {}", model.sync.with()));
    view()
        .flex_1()
        .min_h(px(0.0))
        .child(heading(title))
        .child(strip(move || SharedString::from(said.get())))
        .child(row().child(wide_cell("Cancel", move || send(store, SyncMessage::LeavePressed))))
}

/// The title of a page about one device: its name is not known beforehand.
fn heading(title: Memo<String>) -> View {
    view()
        .w_full()
        .flex_shrink_0()
        .px(px(CELL_PADDING))
        .py(px(CELL_PADDING))
        .bg(move || theme().card)
        .border_b_1()
        .border_color(border)
        .role(AccessibilityRole::Header)
        .child(
            text(move || SharedString::from(title.get()))
                .text_size(px(TITLE_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
}

// Choosing.

fn choosing(store: Store) -> impl IntoElement {
    let way = store.select(|model| model.sync.choice().map_or(Way::To, |choice| choice.shown()));
    let count = store.select(|model| {
        model.sync.choice().map_or(0, |choice| choice.lines(choice.shown()).len())
    });
    let room = store.select(|model| room(model, model.sync.choice()?.shown()));
    let nothing = store.select(|model| {
        let choice = model.sync.choice()?;
        let (way, name) = (choice.shown(), model.sync.with());
        if !choice.takes(way) {
            return Some(match way {
                Way::To => format!(
                    "{name} has an Android that lets no app put songs in the Music folder (10 or \
                     older), so it can only send songs."
                ),
                Way::From => "This device can put songs nowhere, so it can only send them.".to_owned(),
            });
        }
        choice.lines(way).is_empty().then(|| match way {
            Way::To => format!("{name} has everything there is on this device."),
            Way::From => format!("This device has everything there is on {name}."),
        })
    });
    let left_out = store.select(|model| {
        let choice = model.sync.choice()?;
        choice.left_out(choice.shown(), model.sync.with())
    });
    let list = list(move || count.get(), move |at| line(store, at))
        .estimated_item_size(px(LINE_HEIGHT))
        .flex_1();
    let is_ready = store.select(|model| model.sync.is_ready());
    let has_any = store.select(|model| model.sync.choice().is_some_and(|choice| choice.has_any()));
    let unready = move || !is_ready.get() || !has_any.get();
    let away = store.select(|model| {
        (!model.sync.is_ready())
            .then(|| format!("{} is not there. Open Sync on it to go on.", model.sync.with()))
    });

    view()
        .flex_1()
        .min_h(px(0.0))
        .child(
            row()
                .child(way_cell(store, Way::To, way))
                .child(way_cell(store, Way::From, way).border_l_1().border_color(border)),
        )
        .child(dynamic(move || match away.get() {
            Some(said) => warning(said).into_element(),
            None => view().into_element(),
        }))
        .child(dynamic(move || match room.get() {
            Some((said, true)) => warning(said).into_element(),
            Some((said, false)) => strip(said).into_element(),
            None => view().into_element(),
        }))
        .child(dynamic(move || match nothing.get() {
            Some(said) => strip(said).into_element(),
            None => view().into_element(),
        }))
        .child(dynamic(move || match left_out.get() {
            Some(said) => strip(said).into_element(),
            None => view().into_element(),
        }))
        .child(list)
        .child(
            view()
                .w_full()
                .h(px(LINE_HEIGHT))
                .flex_shrink_0()
                .flex_row()
                .border_t_1()
                .border_color(border)
                .bg(move || theme().card)
                .child(wide_cell("Cancel", move || send(store, SyncMessage::LeavePressed)))
                .child(
                    main_cell("Start sync", move || send(store, SyncMessage::StartPressed))
                        .flex_1()
                        .disabled(unready)
                        .style_when(unready, |s| s.opacity(0.4)),
                ),
        )
}

/// How much goes this way beside how much room there is for it, and whether
/// that is too little; none while no song goes.
fn room(model: &Model, way: Way) -> Option<(String, bool)> {
    let choice = model.sync.choice()?;
    let (songs, bytes) = choice.sum(way);
    let free = choice.free(way).filter(|_| songs > 0)?;
    let name = match way {
        Way::To => model.sync.with(),
        Way::From => "This device",
    };
    let (size, room) = (file_size(bytes), file_size(free));
    Some(if bytes > free {
        (
            format!(
                "{name} has {room} free, and {size} are ticked. The songs there is no room for will \
                 not go."
            ),
            true,
        )
    } else {
        (format!("{name} has {room} free for {size}."), false)
    })
}

/// A cell that shows what goes one way, and says how much is ticked.
fn way_cell(store: Store, way: Way, shown: Memo<Way>) -> ButtonElement {
    let chosen = move || shown.get() == way;
    let title = store.select(move |model| match way {
        Way::To => format!("Send to {}", model.sync.with()),
        Way::From => format!("Get from {}", model.sync.with()),
    });
    let sum = store.select(move |model| {
        let (songs, bytes) = model.sync.choice().map_or((0, 0), |choice| choice.sum(way));
        match songs {
            0 => "No songs".to_owned(),
            songs => format!("{} \u{b7} {}", songs_of(songs), file_size(bytes)),
        }
    });
    button()
        .flex_1()
        .min_w(px(0.0))
        .px(px(CELL_PADDING))
        .justify_center()
        .gap(px(NAMES_GAP))
        .transition_colors()
        .style_when(chosen, |s| s.bg(move || theme().primary.opacity(CHOSEN_TINT)))
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .selected(chosen)
        .on_press(move || send(store, SyncMessage::WayShown(way)))
        .child(
            text(move || SharedString::from(title.get()))
                .text_size(px(TITLE_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .number_of_lines(1)
                .text_color(move || if chosen() { theme().primary } else { theme().foreground }),
        )
        .child(
            text(move || SharedString::from(sum.get()))
                .text_size(px(TEXT_SIZE))
                .number_of_lines(1)
                .tabular_nums()
                .text_color(move || theme().muted_foreground),
        )
}

/// What a line of the list shows.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    way: Way,
    line: Line,
    title: String,
    detail: String,
    ticked: Ticked,
    /// Of an album: its songs are listed under it.
    is_open: Option<bool>,
}

impl Entry {
    fn of(model: &Model, at: usize) -> Option<Self> {
        let choice = model.sync.choice()?;
        let way = choice.shown();
        let line = *choice.lines(way).get(at)?;
        let there = match way {
            Way::To => format!("on {}", model.sync.with()),
            Way::From => "here".to_owned(),
        };
        let row = choice.row(way, line, &there);
        Some(Self {
            way,
            line,
            title: row.title,
            detail: row.detail,
            ticked: row.ticked,
            is_open: match line {
                Line::Album(album) => Some(choice.is_open(way, album)),
                _ => None,
            },
        })
    }
}

/// A line of the list, made again when it is another.
fn line(store: Store, at: Position) -> impl IntoElement {
    let entry = store.select(move |model| Entry::of(model, at.index()));
    view().w_full().child(dynamic(move || {
        let entry = entry.get();
        untracked(move || match entry {
            Some(entry) => entry_row(store, entry).into_element(),
            None => view().into_element(),
        })
    }))
}

fn entry_row(store: Store, entry: Entry) -> View {
    let Entry {
        way,
        line,
        title,
        detail,
        ticked,
        is_open,
    } = entry;
    let press = move || send(store, SyncMessage::TickPressed(way, line));
    let says = if ticked == Ticked::All { "Ticked; press to leave it out" } else { "Press to tick" };
    let ticks = button()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .accessibility_label(format!("{title}. {detail}. {says}"))
        .on_press(press);
    if matches!(line, Line::Section(_)) {
        // As tall as what it says, however narrow the tab: it says why.
        let line = view()
            .w_full()
            .min_h(px(LINE_HEIGHT))
            .flex_row()
            .border_b_1()
            .border_color(border)
            .bg(move || theme().card);
        return line.child(
            ticks.child(tick(ticked)).child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .px(px(CELL_PADDING))
                    .py(px(CELL_PADDING / 2.0))
                    .justify_center()
                    .gap(px(NAMES_GAP))
                    .child(
                        caption(title, TAG_TEXT_SIZE)
                            .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
                            .text_color(move || theme().muted_foreground),
                    )
                    .child(text(detail).text_size(px(TEXT_SIZE)).text_color(tokens::text_faint)),
            ),
        );
    }
    let inset = if matches!(line, Line::Song(_)) { SONG_INSET } else { 0.0 };
    let line_row = row().child(ticks.pl(px(inset)).child(tick(ticked)).child(two_lines(title, detail)));
    match (is_open, line) {
        (Some(is_open), Line::Album(album)) => {
            line_row.child(cell(if is_open { "Hide songs" } else { "Show songs" }, move || {
                send(store, SyncMessage::AlbumPressed(way, album));
            }))
        }
        _ => line_row,
    }
}

/// The cell of a tick: a box, with a mark in it when what it is of goes, and
/// a line when some of it does.
fn tick(ticked: Ticked) -> View {
    let is_on = ticked != Ticked::None;
    let mark = match ticked {
        Ticked::All => Some(Icon::Check),
        Ticked::Some => Some(Icon::Mixed),
        Ticked::None => None,
    };
    let filled = view()
        .w(px(TICK_SIZE))
        .h(px(TICK_SIZE))
        .items_center()
        .justify_center()
        .border_1()
        .border_color(move || if is_on { theme().primary } else { theme().muted_foreground })
        .when_some(mark, |filled, mark| {
            filled.child(mark.view(TICK_MARK_SIZE).text_color(move || theme().primary))
        });
    view()
        .w(px(TICK_WIDTH))
        .h(px(LINE_HEIGHT - CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(filled)
}

// Under way.

fn going(store: Store) -> impl IntoElement {
    let title = store.select(|model| format!("Sync with {}", model.sync.with()));
    let away = store.select(|model| match model.sync.shows() {
        Shown::Going { is_away: true, .. } => Some(format!(
            "{} is not there. The sync goes on by itself once it is back, from where it was.",
            model.sync.with()
        )),
        _ => None,
    });
    let progress = move |way: Way| {
        store.select(move |model| match (model.sync.shows(), way) {
            (Shown::Going { to, .. }, Way::To) => to,
            (Shown::Going { from, .. }, Way::From) => from,
            _ => None,
        })
    };
    view()
        .flex_1()
        .min_h(px(0.0))
        .child(heading(title))
        .child(dynamic(move || match away.get() {
            Some(said) => warning(said).into_element(),
            None => view().into_element(),
        }))
        .child(progress_of(store, Way::To, progress(Way::To)))
        .child(progress_of(store, Way::From, progress(Way::From)))
        .child(row().child(wide_cell("Stop", move || send(store, SyncMessage::LeavePressed))))
        .child(strip(
            "It goes on with this tab closed. You can stop it at any time: songs that already \
             arrived stay, and the next sync continues with the rest.",
        ))
}

/// How far one way is, as its fill and in figures; nothing when no song goes
/// that way.
fn progress_of(store: Store, way: Way, progress: Memo<Option<Progress>>) -> impl IntoElement {
    let shows = computed(move || progress.with(Option::is_some));
    let name = store.select(move |model| match way {
        Way::To => format!("To {}", model.sync.with()),
        Way::From => format!("From {}", model.sync.with()),
    });
    let told = move |of: fn(&Progress) -> String| {
        move || SharedString::from(progress.with(|progress| progress.as_ref().map(of).unwrap_or_default()))
    };
    let share = move || progress.with(|progress| progress.as_ref().map(|progress| progress.share));
    when(shows, move || {
        view()
            .w_full()
            .flex_shrink_0()
            .border_b_1()
            .border_color(border)
            .child(ui::progress_fill(share))
            .child(
                view()
                    .w_full()
                    .px(px(CELL_PADDING))
                    .py(px(CELL_PADDING))
                    .gap(px(NAMES_GAP))
                    .child(ui::progress_line(
                        move || SharedString::from(name.get()),
                        told(|progress| progress.figures.clone()),
                        move || share().map(|share| format!("{:.0}%", (share * 100.0).floor())).unwrap_or_default(),
                    ))
                    .child(
                        text(told(|progress| progress.what.clone()))
                            .text_size(px(TEXT_SIZE))
                            .number_of_lines(1)
                            .tabular_nums()
                            .text_color(move || theme().muted_foreground),
                    ),
            )
    })
}
