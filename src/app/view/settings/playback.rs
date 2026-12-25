//! Playback: what the queue does (shuffle, repeat), the output device (a
//! computer's), the volume, whether songs play as loud as each other, when
//! a track counts as listened to, and whether it shows on Discord.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::CELL_PADDING;
use crate::app::{crossfade, leveling};
use crate::app::queue::Repeat;
use crate::app::store::Store;
use crate::app::view::mixes::analyse_now;
use crate::app::view::room::{guests_keep, votes_to_skip, GUESTS_KEEP, VOTES_TO_SKIP};
use crate::app::Message;
use crate::library::Leveling;
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{self, label_column_row, progress_fill, section_title};

const VOLUME_TEXT_SIZE: f32 = 11.0;
/// A − or + that does nothing for now.
const UNREADY_OPACITY: f32 = 0.35;
/// A − or + cell of the volume: square to its row.
const STEPPER_WIDTH: f32 = ui::ROW_HEIGHT + CHROME_BORDER_WIDTH;
/// How far a press of − or + moves the volume, in percent.
const VOLUME_STEP: u8 = 5;
const MAX_VOLUME: u8 = 100;
/// How far a press of − or + moves the listening threshold, in percent.
const LISTEN_STEP: u8 = 5;
const MIN_LISTEN_PERCENT: u8 = 5;
const MAX_LISTEN_PERCENT: u8 = 100;

/// What songs are played as loud as.
fn replay_gain(store: Store) -> View {
    let chosen = store.select(|model| model.playback.leveling.chosen());
    Leveling::ALL.into_iter().fold(label_column_row("ReplayGain"), |row, leveling| {
        row.child(
            ui::choice(
                leveling.label(),
                move || chosen.get() == leveling,
                move || {
                    let chosen = leveling::Message::Chosen(leveling);
                    store.dispatch(Message::Leveling(chosen));
                },
            )
            .border_l_1()
            .border_color(move || theme().border),
        )
    })
}

/// How far the scan for the songs' loudness is, or what it waits for: a
/// strip under the choice while songs are evened out. A phone that is not
/// charging has the cell of the Mixes tab that has it go on anyway.
fn loudness_scan(store: Store) -> impl IntoElement {
    let said = store.select(|model| model.playback.leveling.said().map(SharedString::from));
    let share = store.select(|model| model.playback.leveling.share());
    let waits = store.select(|model| model.playback.leveling.waits());
    let shown = computed(move || said.get().is_some());
    let border = move || theme().border;

    when(shown, move || {
        view()
            .w_full()
            .min_h(px(ui::ROW_HEIGHT + CHROME_BORDER_WIDTH))
            .flex_shrink_0()
            .flex_row()
            .border_b_1()
            .border_color(border)
            .child(
                view()
                    .relative()
                    .flex_1()
                    .min_w(px(0.0))
                    .justify_center()
                    .child(progress_fill(move || share.get()))
                    .child(ui::strip(move || said.get().unwrap_or_default())),
            )
            .child(when(waits, move || {
                analyse_now(store).border_l_1().border_color(border)
            }))
    })
}

/// Playback: what the queue does (shuffle, repeat), the volume, and when
/// a track counts as listened to.
pub(super) fn page(store: Store) -> View {
    let border = move || theme().border;
    let shuffled = store.select(|model| model.queue.shuffled());
    let repeat = store.select(|model| model.queue.repeat());
    let volume = store.select(|model| model.playback.volume());
    let shown_volume =
        store.select(|model| SharedString::from(format!("{}%", model.playback.volume())));
    let listen_percent = store.select(|model| model.playback.listen_percent());
    let shown_listen_percent = store.select(|model| {
        SharedString::from(format!("{}% of the track", model.playback.listen_percent()))
    });

    let shuffle = move |label, on: bool| {
        ui::choice(
            label,
            move || shuffled.get() == on,
            move || store.dispatch(Message::ShuffleChosen(on)),
        )
        .border_l_1()
        .border_color(border)
    };
    let mode = move |label, mode: Repeat| {
        ui::choice(
            label,
            move || repeat.get() == mode,
            move || store.dispatch(Message::RepeatChosen(mode)),
        )
        .border_l_1()
        .border_color(border)
    };
    let step = move |label, change: fn(u8) -> u8| {
        ui::button(label, move || {
            store.dispatch(Message::VolumeChanged(change(volume.get_untracked())))
        })
        .w(px(STEPPER_WIDTH))
        .justify_center()
        .border_l_1()
        .border_color(border)
    };
    #[cfg(not(target_os = "android"))]
    let discord_presence = store.select(|model| model.discord_presence);
    #[cfg(not(target_os = "android"))]
    let presence = move |label, on: bool| {
        ui::choice(
            label,
            move || discord_presence.get() == on,
            move || store.dispatch(Message::DiscordPresenceChosen(on)),
        )
        .border_l_1()
        .border_color(border)
    };
    let crossfade = store.select(|model| model.crossfade);
    let shown_crossfade = store.select(|model| SharedString::from(crossfade::said(model)));
    let in_a_room = store.select(crossfade::off_in_a_room);
    let crossfade_step = move |label, change: fn(u8) -> u8| {
        ui::button(label, move || {
            let seconds = change(crossfade.get_untracked());
            store.dispatch(Message::CrossfadeChosen(seconds));
        })
        .disabled(in_a_room)
        .style_when(in_a_room, |s| s.opacity(UNREADY_OPACITY))
        .w(px(STEPPER_WIDTH))
        .justify_center()
        .border_l_1()
        .border_color(border)
    };
    let listen_step = move |label, change: fn(u8) -> u8| {
        ui::button(label, move || {
            store.dispatch(Message::ListenPercentChosen(change(
                listen_percent.get_untracked(),
            )))
        })
        .w(px(STEPPER_WIDTH))
        .justify_center()
        .border_l_1()
        .border_color(border)
    };
    let value = move |shown: Memo<SharedString>| {
        view()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .px(px(CELL_PADDING))
            .justify_center()
            .border_l_1()
            .border_color(border)
            .child(text(shown).text_size(px(VOLUME_TEXT_SIZE)).tabular_nums())
    };

    let page = view()
        .w_full()
        .child(section_title("Queue"))
        .child(
            label_column_row("Shuffle")
                .child(shuffle("Off", false))
                .child(shuffle("On", true)),
        )
        .child(
            label_column_row("Repeat")
                .child(mode("Off", Repeat::Off))
                .child(mode("All", Repeat::All))
                .child(mode("One", Repeat::One)),
        )
        .child(section_title("Output"));
    #[cfg(not(target_os = "android"))]
    let page = page.child(super::output_device::device(store));
    let page = page
        .child(
            label_column_row("Volume")
                .child(value(shown_volume))
                .child(step("\u{2212}", |volume| {
                    volume.saturating_sub(VOLUME_STEP)
                }))
                .child(step("+", |volume| {
                    volume.saturating_add(VOLUME_STEP).min(MAX_VOLUME)
                })),
        )
        .child(replay_gain(store))
        .child(loudness_scan(store))
        .child(
            label_column_row("Crossfade")
                .child(value(shown_crossfade))
                .child(crossfade_step("\u{2212}", |seconds| seconds.saturating_sub(1)))
                .child(crossfade_step("+", |seconds| {
                    seconds.saturating_add(1).min(crossfade::MAX_SECONDS)
                })),
        )
        .child(section_title("Play count"))
        .child(
            label_column_row("Counts as played")
                .child(value(shown_listen_percent))
                .child(listen_step("\u{2212}", |percent| {
                    percent.saturating_sub(LISTEN_STEP).max(MIN_LISTEN_PERCENT)
                }))
                .child(listen_step("+", |percent| {
                    percent.saturating_add(LISTEN_STEP).min(MAX_LISTEN_PERCENT)
                })),
        );
    // In another player's room, a track this library has is played from
    // here, or the host's file of it is taken all the same.
    let plays_own = store.select(|model| model.room.plays_own());
    let own = move |label, on: bool| {
        ui::choice(
            label,
            move || plays_own.get() == on,
            move || {
                let chosen = crate::app::room::Message::OwnChosen(on);
                store.dispatch(Message::Room(chosen));
            },
        )
        .border_l_1()
        .border_color(border)
    };
    let page = page
        .child(section_title("Listen Together"))
        .child(
            label_column_row(GUESTS_KEEP)
                .children(guests_keep(store).map(|cell| cell.border_l_1().border_color(border))),
        )
        .child(
            label_column_row(VOTES_TO_SKIP)
                .children(votes_to_skip(store).map(|cell| cell.border_l_1().border_color(border))),
        )
        .child(
            label_column_row("Play my own copy of a room's track")
                .child(own("Off", false))
                .child(own("On", true)),
        )
        .child(super::friends::friends(store));
    #[cfg(not(target_os = "android"))]
    let page = page.child(section_title("Discord")).child(
        label_column_row("Show what plays")
            .child(presence("Off", false))
            .child(presence("On", true)),
    );
    page
}
