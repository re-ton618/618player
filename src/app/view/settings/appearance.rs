//! Appearance: the theme the app is drawn in, whether it follows the
//! album art, and how the playback bar shows the position and the volume.

use nsh_base::{select, theme, SelectEntry, SelectItem};
use nsh_core::prelude::*;

use super::{CELL_PADDING, CHOSEN_TINT};
use crate::app::store::Store;
use crate::app::Message;
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{self, label_column_row, section_title};

/// A ‹ or › cell: square to its row.
const STEPPER_WIDTH: f32 = ui::ROW_HEIGHT + CHROME_BORDER_WIDTH;
/// The list's trigger between them: fixed, wide enough for the longest
/// name, so the steps stay put as the themes change.
const PICKER_WIDTH: f32 = 180.0;
const THEME_TEXT_SIZE: f32 = 11.0;
/// The list of themes: its rows, its inset above and below them, and the
/// most of it shown before it scrolls.
const LIST_ROW_HEIGHT: f32 = 30.0;
const LIST_PADDING: f32 = 4.0;
const LIST_MAX_HEIGHT: f32 = 360.0;
/// Clears the row's line under the trigger.
const LIST_OFFSET: f32 = 1.0;

/// Appearance: the theme, and how the playback bar shows the position
/// and (a computer's) the volume and the quality.
pub(super) fn page(store: Store) -> View {
    let page = view()
        .w_full()
        .child(section_title("Theme"))
        .child(theme_row(store))
        .child(adaptive_row(store));
    let page = page
        .child(section_title("Playback bar"))
        .child(seek_bars(store));
    #[cfg(not(target_os = "android"))]
    let page = page
        .child(volume_styles(store))
        .child(quality_box(store));
    page
}

/// How the playback bar shows where the track is: a line, or the shape of
/// the track's sound, which is read of its file the first time it plays.
fn seek_bars(store: Store) -> View {
    let border = move || theme().border;
    let waveform = store.select(|model| model.waveform);
    let bar = move |label, shown: bool| {
        ui::choice(
            label,
            move || waveform.get() == shown,
            move || store.dispatch(Message::WaveformChosen(shown)),
        )
        .border_l_1()
        .border_color(border)
    };
    label_column_row("Seek bar")
        .child(bar("Line", false))
        .child(bar("Waveform", true))
}

/// Whether the playback bar has the box that tells how fine what plays is.
/// A computer's: a phone's bar has badges for that.
#[cfg(not(target_os = "android"))]
fn quality_box(store: Store) -> View {
    let border = move || theme().border;
    let shown = store.select(|model| model.quality.shown);
    let choice = move |label, on: bool| {
        ui::choice(
            label,
            move || shown.get() == on,
            move || store.dispatch(Message::QualityBoxChosen(on)),
        )
        .border_l_1()
        .border_color(border)
    };
    label_column_row("Quality box")
        .child(choice("Off", false))
        .child(choice("On", true))
}

/// "Theme", then at the right end, fixed in size: the previous theme, the
/// list of every theme showing the chosen one's name, and the next theme.
/// The steps go round at either end of the list.
fn theme_row(store: Store) -> View {
    let border = move || theme().border;
    let chosen = store.select(|model| model.theme);
    let step = move |glyph: &'static str, label: &'static str, by: isize| {
        ui::button(glyph, move || {
            let at = tokens::Id::ALL
                .iter()
                .position(|id| *id == chosen.get_untracked())
                .unwrap_or(0);
            let next = stepped(at, by, tokens::Id::ALL.len());
            store.dispatch(Message::ThemeChosen(tokens::Id::ALL[next]));
        })
        .accessibility_label(label)
        .w(px(STEPPER_WIDTH))
        .justify_center()
        .border_l_1()
        .border_color(border)
    };

    let trigger = view()
        .size_full()
        .flex_row()
        .items_center()
        .justify_center()
        .px(px(CELL_PADDING))
        .transition_colors()
        .hover(|s| s.bg(move || theme().card))
        .active(|s| s.bg(move || theme().border))
        .child(
            text(move || SharedString::from(chosen.get().label()))
                .min_w(px(0.0))
                .text_size(px(THEME_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        );
    let items: Vec<SelectItem> = tokens::Id::ALL
        .into_iter()
        .map(|id| SelectItem::new(id.slug(), id.label()))
        .collect();
    let list = select()
        .items(items)
        .value(move || SharedString::from(chosen.get().slug()))
        .on_change(move |slug: &Option<SharedString>| {
            if let Some(id) = slug.as_deref().and_then(tokens::Id::from_slug) {
                store.dispatch(Message::ThemeChosen(id));
            }
        })
        .accessibility_label("Theme")
        .trigger(trigger)
        .offset(px(LIST_OFFSET))
        .popup_style(|s| {
            s.py(px(LIST_PADDING))
                .max_h(px(LIST_MAX_HEIGHT))
                .bg(move || theme().popover)
                .border_1()
                .border_color(move || theme().border)
        })
        .item_style(|s| s.h(px(LIST_ROW_HEIGHT)).flex_row().items_center())
        .item_class("focus:bg-card")
        .render_item(move |entry: &SelectEntry| {
            let id = tokens::Id::ALL[entry.index as usize];
            let current = store.select(move |model| model.theme == id);
            list_row(id, move || current.get())
        })
        .w(px(PICKER_WIDTH))
        .flex_shrink_0()
        .h_full()
        .border_l_1()
        .border_color(border);

    label_column_row("Theme")
        .child(view().flex_1().min_w(px(0.0)))
        .child(step("\u{2039}", "Previous theme", -1))
        .child(list)
        .child(step("\u{203a}", "Next theme", 1))
}

/// "Match album art": Off, or On, where what plays with a cover draws the
/// app in the theme that suits its colors, and the theme above is drawn
/// for what has none.
fn adaptive_row(store: Store) -> View {
    let border = move || theme().border;
    let adaptive = store.select(|model| model.adaptive_theme);
    let choice = move |label, on: bool| {
        ui::choice(
            label,
            move || adaptive.get() == on,
            move || store.dispatch(Message::AdaptiveThemeChosen(on)),
        )
        .border_l_1()
        .border_color(border)
    };
    label_column_row("Match album art")
        .child(choice("Off", false))
        .child(choice("On", true))
}

/// `at` moved `by` along a list of `count`, going round at its ends.
fn stepped(at: usize, by: isize, count: usize) -> usize {
    (at as isize + by).rem_euclid(count as isize) as usize
}

/// A theme in the list: its name; the `chosen` one's in the accent on a
/// tint of it.
fn list_row(id: tokens::Id, chosen: impl Fn() -> bool + Copy + 'static) -> View {
    view()
        .size_full()
        .flex_row()
        .items_center()
        .px(px(CELL_PADDING))
        .style_when(chosen, |s| {
            s.bg(move || theme().primary.opacity(CHOSEN_TINT))
        })
        .child(
            text(id.label())
                .text_size(px(THEME_TEXT_SIZE))
                .number_of_lines(1)
                .text_color(move || {
                    if chosen() {
                        theme().primary
                    } else {
                        theme().popover_foreground
                    }
                }),
        )
}

/// How the playback bar shows the volume: a speaker and a slider, a cell
/// that opens one, a ring, or a slider alone. A computer's: a phone's bar
/// has no volume.
#[cfg(not(target_os = "android"))]
fn volume_styles(store: Store) -> View {
    use crate::app::volume_style::Style;

    let border = move || theme().border;
    let chosen = store.select(|model| model.volume_style);
    let style = move |choice: Style| {
        ui::choice(
            choice.label(),
            move || chosen.get() == choice,
            move || store.dispatch(Message::VolumeStyleChosen(choice)),
        )
        .border_l_1()
        .border_color(border)
    };
    Style::ALL
        .into_iter()
        .fold(label_column_row("Volume control"), |row, choice| {
            row.child(style(choice))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_steps_go_round_at_either_end() {
        assert_eq!(stepped(0, -1, 5), 4);
        assert_eq!(stepped(4, 1, 5), 0);
        assert_eq!(stepped(2, 1, 5), 3);
        assert_eq!(stepped(2, -1, 5), 1);
    }
}
