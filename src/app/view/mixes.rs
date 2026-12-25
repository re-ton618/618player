//! The Mixes tab: the mixes made for the day as a grid of tiles, each the
//! covers of four of its tracks over its name and what it is made of,
//! under how far the analysis they wait for is. A press on one opens it
//! over the window, as the Albums tab opens an album: what it is, what to
//! do with it, and its tracks in its order.

use std::sync::Arc;

use nsh_base::{button, theme, ButtonElement};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use super::albums::{
    columns_in, overlay, side_in, tag, ARTISTS_TEXT_SIZE, HEADER_HEIGHT, HEADER_PADDING_X,
    INFO_GAP, INFO_PADDING, NAME_TEXT_SIZE, TITLE_TEXT_SIZE,
};
use super::BAR_ICON_SIZE;
use crate::app::listing::Listing;
use crate::app::mixes_tab::{Message as MixesMessage, Tile};
use crate::app::store::{store, Store};
use crate::app::thumbnails::Source;
use crate::app::Message;
use crate::library::{Activity, Awaited, Rule};
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{
    self, chrome_button, menu_divider, menu_row, progress_fill, progress_line, strip,
    subject_menu, Icon, Tone, ROW_HEIGHT,
};

/// The least a tile's side is: the grid has as many columns as fit at it.
const LEAST_SIDE: f32 = 172.0;
/// The block under a tile's covers: the mix's name over what it is made
/// of and how much of it there is, each a line.
const INFO_HEIGHT: f32 = 60.0;
const TILE_EXTRA: f32 = INFO_HEIGHT + CHROME_BORDER_WIDTH;
/// The covers a tile is made of when it has them all: two rows of two.
const COVERS: usize = 4;
/// The line of the analysis: inset 10 across, as a row's cells are.
const PROGRESS_PADDING_X: f32 = 10.0;
/// Each of the two rows beside the open mix's covers: as high as a cover.
const HEADER_ROW_HEIGHT: f32 = HEADER_HEIGHT / 2.0;
/// A line of what the tab waits for.
const AWAITED_TEXT_SIZE: f32 = 11.0;
const AWAITED_HEIGHT: f32 = 29.0;
const AWAITED_PADDING_X: f32 = 10.0;
const AWAITED_COUNT_WIDTH: f32 = 64.0;

/// The Mixes tab: how far the analysis is, then the day's mixes as a grid
/// that fills the tab's width, or what they wait for while there are none.
pub(super) fn mixes() -> impl IntoElement {
    let store = store();
    let count = store.select(|model| model.mixes.tiles().len());
    let made = store.select(|model| model.mixes.made());
    let width = signal(0.0f32);
    let measured = computed(move || width.get() > 0.0);
    let columns = computed(move || columns_in(width.get(), LEAST_SIDE));
    let side = computed(move || side_in(width.get(), columns.get()));

    view()
        .flex_1()
        .min_h(px(0.0))
        .on_layout(move |frame: &Bounds<Points>| width.set(frame.size.width.0))
        .child(analysis(store))
        .child(dynamic(move || match (made.get(), count.get()) {
            (false, _) => strip("Making today's mixes…")
                .border_b_1()
                .border_color(move || theme().border)
                .into_element(),
            (true, 0) => waiting(store).into_element(),
            (true, _) => view().into_element(),
        }))
        .child(when(
            move || measured.get() && count.get() > 0,
            move || {
                list(
                    move || count.get(),
                    move |at| tile(store, at, side, columns),
                )
                .columns(move || columns.get())
                .estimated_item_size(move || px(side.get() + TILE_EXTRA))
                .flex_1()
            },
        ))
}

/// The cell that has the analysis, and the scan for loudness with it, go
/// on though the phone is not charging.
pub(super) fn analyse_now(store: Store) -> nsh_base::ButtonElement {
    ui::button("Analyse Now", move || {
        store.dispatch(Message::Mixes(MixesMessage::AnalyseNowPressed));
    })
}

/// How far the analysis of the tracks is, with the cell that pauses it or
/// lets it go on; nothing once every track is analysed. A phone that is
/// not charging says that it waits, with the cell that has it go on anyway.
fn analysis(store: Store) -> impl IntoElement {
    let progress = store.select(|model| model.mixes.progress());
    let activity = computed(move || progress.get().map(|progress| progress.activity));
    let shown = computed(move || activity.get().is_some_and(|activity| activity != Activity::Done));
    let border = move || theme().border;
    let share = move || {
        progress
            .get()
            .filter(|progress| progress.total > 0)
            .map(|progress| progress.analysed as f32 / progress.total as f32)
    };

    when(shown, move || {
        let what = move || {
            SharedString::from(match activity.get() {
                Some(Activity::Paused) => "Analysis of your music is paused",
                Some(Activity::Waiting) => "Analysis of your music waits for the charger",
                _ => "Analysing your music for mixes by sound",
            })
        };
        let figures = move || {
            SharedString::from(progress.get().map_or_else(String::new, |progress| {
                format!("{} of {}", progress.analysed, progress.total)
            }))
        };
        let percent = move || share().map_or_else(String::new, |share| format!("{:.0}%", share * 100.0));
        let cell = dynamic(move || {
            let cell = match activity.get() {
                Some(Activity::Paused) => ui::button("Resume", move || {
                    store.dispatch(Message::Mixes(MixesMessage::AnalysisPausePressed(false)));
                }),
                Some(Activity::Waiting) => analyse_now(store),
                _ => ui::button("Pause", move || {
                    store.dispatch(Message::Mixes(MixesMessage::AnalysisPausePressed(true)));
                }),
            };
            cell.h_full().border_l_1().border_color(border).into_element()
        });
        view()
            .w_full()
            .h(px(ROW_HEIGHT + CHROME_BORDER_WIDTH))
            .flex_shrink_0()
            .flex_row()
            .border_b_1()
            .border_color(border)
            .child(
                view()
                    .relative()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .justify_center()
                    .child(progress_fill(share))
                    .child(
                        view()
                            .px(px(PROGRESS_PADDING_X))
                            .child(progress_line(what, figures, percent)),
                    ),
            )
            .child(cell)
    })
}

/// What the tab says while the day has no mix: that there are none, and
/// what each of them has of what it needs, the nearest first.
fn waiting(store: Store) -> impl IntoElement {
    let awaited = store.select(|model| Arc::clone(model.mixes.awaited()));
    let analysing = store.select(|model| {
        model
            .mixes
            .progress()
            .is_some_and(|progress| progress.activity != Activity::Done)
    });
    let border = move || theme().border;
    scroll().flex_1().min_h(px(0.0)).child(dynamic(move || {
        let said = if analysing.get() {
            "No mixes yet. They are made of what you listen to and of how your music sounds, \
             which is still being analysed. Each shows once it has enough to be made of:"
        } else {
            "No mixes yet. They are made of what you listen to and of how your music sounds. \
             Each shows once it has enough to be made of:"
        };
        view()
            .w_full()
            .child(strip(said).border_b_1().border_color(border))
            .children(awaited.get().iter().map(awaited_line))
    }))
}

/// A mix the tab waits for: its name, what it counts, and how many of
/// them it has of those it needs.
fn awaited_line(awaited: &Awaited) -> View {
    let Awaited {
        title,
        counted,
        has,
        needs,
    } = awaited;
    view()
        .w_full()
        .h(px(AWAITED_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(AWAITED_PADDING_X))
        .px(px(AWAITED_PADDING_X))
        .border_b_1()
        .border_color(move || theme().border)
        .role(AccessibilityRole::Text)
        .child(
            text(title.clone())
                .text_size(px(AWAITED_TEXT_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .number_of_lines(1)
                .flex_shrink_0()
                .text_color(move || theme().foreground),
        )
        .child(
            text(format!("needs {needs} {counted}"))
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(AWAITED_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        )
        .child(
            text(format!("{has} of {needs}"))
                .w(px(AWAITED_COUNT_WIDTH))
                .flex_shrink_0()
                .text_right()
                .tabular_nums()
                .text_size(px(AWAITED_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().muted_foreground),
        )
}

/// The covers `covers` reads, filling their container: two rows of two
/// while there are four, else the first of them alone; `card` where a
/// cover is not read yet or there is none.
fn collage(
    store: Store,
    covers: impl Fn(&crate::app::Model) -> Option<&Arc<[Source]>> + 'static,
) -> View {
    // The one reader of the model here: the rest follows it, and runs only
    // when the covers are others.
    let covers = store.select(move |model| covers(model).cloned());
    let whole = computed(move || {
        covers.with(|covers| covers.as_ref().is_some_and(|covers| covers.len() >= COVERS))
    });
    let cover = move |place: usize| {
        let source = computed(move || {
            covers.with(|covers| covers.as_ref().and_then(|covers| covers.get(place).cloned()))
        });
        let cover = store.album_cover(source);
        let read = computed(move || cover.with(Option::is_some));
        view()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .overflow_hidden()
            .child(when(read, move || {
                image(move || cover.get().unwrap_or_else(|| ImageSrc::from("")))
                    .w_full()
                    .h_full()
                    .object_fit(ResizeMode::Cover)
            }))
    };
    view()
        .w_full()
        .h_full()
        .overflow_hidden()
        .bg(move || theme().card)
        .child(dynamic(move || {
            if !whole.get() {
                return view().flex_1().child(cover(0)).into_element();
            }
            let row = move |first: usize| {
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex_row()
                    .child(cover(first))
                    .child(cover(first + 1))
            };
            view().flex_1().child(row(0)).child(row(2)).into_element()
        }))
}

/// A cell of the grid, as an album's is: the covers of four of the mix's
/// tracks, square, over its name and, in smaller muted text, what it is
/// made of and how much of it there is. The mix the open one is has its
/// name in the accent. A press opens it; the secondary button opens the
/// menu that plays, queues or keeps it.
fn tile(store: Store, at: Position, side: Memo<f32>, columns: Memo<u32>) -> impl IntoElement {
    let shown = store.select(move |model| model.mixes.tiles().get(at.index()).map(Shown::of));
    let read = move |of: fn(&Shown) -> SharedString| {
        move || shown.with(|mix| mix.as_ref().map(of).unwrap_or_default())
    };
    // The mix the cell shows when it is asked about, not when it was made.
    let ask = move |message: &dyn Fn(Rule) -> MixesMessage| {
        let rule = shown.with_untracked(|mix| mix.as_ref().map(|mix| Rule::clone(&mix.rule)));
        if let Some(rule) = rule {
            store.dispatch(Message::Mixes(message(rule)));
        }
    };
    let border = move || theme().border;
    let line = move |of: fn(&Shown) -> SharedString| {
        text(read(of))
            .text_size(px(ARTISTS_TEXT_SIZE))
            .number_of_lines(1)
            .text_color(move || theme().muted_foreground)
    };

    let art = view()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .child(collage(store, move |model| {
            model.mixes.tiles().get(at.index()).map(|mix| &mix.covers)
        }));
    let info = view()
        .w_full()
        .h(px(INFO_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .px(px(INFO_PADDING))
        .justify_center()
        .gap(px(INFO_GAP))
        .border_t_1()
        .border_color(border)
        .child(
            text(read(|mix| mix.title.clone()))
                .text_size(px(TITLE_TEXT_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .child(line(|mix| mix.about.clone()))
        .child(line(|mix| mix.detail.clone()));

    // The last tile of a row meets the tab's own edge.
    let right_line = move || {
        let last = (at.index() as u32 + 1).is_multiple_of(columns.get().max(1));
        AbsoluteLength::from(px(if last { 0.0 } else { CHROME_BORDER_WIDTH }))
    };
    let face = button()
        .w_full()
        .h(move || px(side.get() + TILE_EXTRA))
        .border_r(right_line)
        .border_b_1()
        .border_color(border)
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
        .accessibility_label(read(|mix| {
            SharedString::from(format!("{}, {}, {}", mix.title, mix.about, mix.detail))
        }))
        .on_press(move || ask(&MixesMessage::Pressed))
        .child(art)
        .child(info);

    subject_menu(face, move |menu| {
        menu
            .child(menu_row("Open", move || ask(&MixesMessage::Pressed)))
            .child(menu_divider())
            .child(menu_row("Play", move || {
                ask(&|rule| MixesMessage::PlayPressed {
                    rule,
                    shuffled: false,
                })
            }))
            .child(menu_row("Shuffle", move || {
                ask(&|rule| MixesMessage::PlayPressed {
                    rule,
                    shuffled: true,
                })
            }))
            .child(menu_row("Play Next", move || {
                ask(&|rule| MixesMessage::QueuePressed { rule, next: true })
            }))
            .child(menu_row("Add to Queue", move || {
                ask(&|rule| MixesMessage::QueuePressed { rule, next: false })
            }))
            .child(menu_divider())
            .child(menu_row("Save as Playlist…", move || {
                ask(&MixesMessage::SavePressed)
            }))
    })
}

/// What a tile says of its mix, and the rule a press on it asks by: all a
/// tile follows of the model, and nothing that is copied to be read.
#[derive(Clone, PartialEq)]
struct Shown {
    rule: Arc<Rule>,
    title: SharedString,
    about: SharedString,
    detail: SharedString,
}

impl Shown {
    fn of(mix: &Tile) -> Self {
        Self {
            rule: Arc::clone(&mix.rule),
            title: mix.title.clone(),
            about: mix.about.clone(),
            detail: mix.detail.clone(),
        }
    }
}

/// The open mix, while the model has one.
pub(in crate::app) fn mix_view() -> impl IntoElement {
    let store = store();
    let open = store.select(|model| model.mixes.opened().is_some());
    when(open, move || {
        let close = move || store.dispatch(Message::Mixes(MixesMessage::Closed));
        overlay(
            store,
            Listing::Mix,
            ("Mix", "Close mix"),
            close,
            header(store, close),
        )
    })
}

/// What the open mix tells of itself, on `card` with its bottom line: its
/// covers, two rows of two, and beside them two rows as high as the
/// covers'. The upper has its name and, at its end, the cell that closes
/// it; the lower is the cells that play it, shuffle it, queue it and keep
/// it as a playlist, sharing the row's width.
fn header(store: Store, close: impl Fn() + Copy + 'static) -> View {
    let border = move || theme().border;
    // Its rule and its name: all the header says of it but its covers.
    let opened = store.select(|model| {
        model
            .mixes
            .opened()
            .map(|mix| (Arc::clone(&mix.rule), mix.title.clone()))
    });
    let title =
        move || opened.with(|mix| mix.as_ref().map(|(_, title)| title.clone()).unwrap_or_default());
    let ask = move |message: &dyn Fn(Rule) -> MixesMessage| {
        let rule = opened.with_untracked(|mix| mix.as_ref().map(|(rule, _)| Rule::clone(rule)));
        if let Some(rule) = rule {
            store.dispatch(Message::Mixes(message(rule)));
        }
    };
    let action = move |cell: ButtonElement| cell.flex_1().min_w(px(0.0)).h_full().justify_center();
    let after = move |cell: ButtonElement| action(cell).border_l_1().border_color(border);

    let identity = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .px(px(HEADER_PADDING_X))
        .justify_center()
        .gap(px(4.0))
        .child(tag("MIX OF THE DAY"))
        .child(
            text(title)
                .text_size(px(NAME_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        );
    let named = view()
        .w_full()
        .h(px(HEADER_ROW_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .child(identity)
        .child(
            chrome_button(Icon::Close, BAR_ICON_SIZE, "Close mix", Tone::Danger, close)
                .w(px(HEADER_ROW_HEIGHT))
                .h_full()
                .flex_shrink_0()
                .border_l_1()
                .border_color(border),
        );
    let actions = view()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .flex_row()
        .child(action(ui::accent_button("Play", move || {
            ask(&|rule| MixesMessage::PlayPressed {
                rule,
                shuffled: false,
            });
        })))
        .child(after(ui::button("Shuffle", move || {
            ask(&|rule| MixesMessage::PlayPressed {
                rule,
                shuffled: true,
            });
        })))
        .child(after(ui::button("Play Next", move || {
            ask(&|rule| MixesMessage::QueuePressed { rule, next: true });
        })))
        .child(after(ui::button("Add to Queue", move || {
            ask(&|rule| MixesMessage::QueuePressed { rule, next: false });
        })))
        .child(after(ui::button("Save as Playlist", move || {
            ask(&MixesMessage::SavePressed);
        })));

    view()
        .w_full()
        .h(px(HEADER_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_b_1()
        .border_color(border)
        .child(
            view()
                .w(px(HEADER_HEIGHT + CHROME_BORDER_WIDTH))
                .h_full()
                .flex_shrink_0()
                .border_r_1()
                .border_color(border)
                .child(collage(store, |model| {
                    model.mixes.opened().map(|mix| &mix.covers)
                })),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .child(named)
                .child(actions),
        )
}
