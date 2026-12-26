use std::time::Duration;

use nsh_core::element::desktop::current_window;
use nsh_core::prelude::*;

use super::top::head_width;
use crate::app::dates;
use crate::app::jump::playing_row;
use crate::app::listing::Listing;
use crate::app::lists::Density;
use crate::app::mini::Preferences;
use crate::app::store::{store, Store};
use crate::app::view::track_list::{listed, noticed, track_row};
use crate::app::view::track_rows::Layout;

/// How long after the window first shows the desktop may still be giving it
/// its size.
const PLACED: Duration = Duration::from_millis(500);

/// The least the mini player is wide with what the user has its rows tell.
pub(super) fn least_width(preferences: &Preferences, dates: dates::Format) -> f32 {
    let row = Layout::mini(preferences, dates).least_width().ceil();
    row.max(head_width(preferences.text))
}

/// The library as its tab has it, found and sorted, in rows of its own. It
/// opens at the song that plays and stays where the user scrolls it. In a
/// window that is narrower than it may be, as where the desktop tiles it,
/// the rows leave out the columns they have no room for, and stay in place.
pub(super) fn list() -> impl IntoElement {
    let store = store();
    // Chosen in the Settings of the full window, which this one hides.
    let layout = store.peek(|model| Layout::mini(&model.mini.preferences, model.dates));
    let density = layout.density;
    // As wide as it needs until it is laid out.
    let width = signal(f32::INFINITY);
    let fitted = computed(move || layout.clone().within(width.get(), layout.text));
    // A desktop that tiles gives the window its size only as it shows it, the
    // focus before or after that or not at all: the song is kept in the
    // middle for a moment, and what is scrolled to after it stays.
    let window = current_window();
    let shows = computed(move || window.state().is_some_and(|state| state.visible));
    let placed = stored(false);
    effect(move || {
        if shows.get() {
            set_timeout(PLACED, move || {
                placed.replace(true);
            });
        }
    });
    view()
        .flex_1()
        .min_h(px(0.0))
        .on_layout(move |frame: &Bounds<Points>| {
            width.set(frame.size.width.0);
            if !placed.get() {
                show_playing(store);
            }
        })
        .child(noticed(store, Listing::Library))
        .child(rows(store, density, fitted))
}

fn rows(store: Store, density: Density, layout: Memo<Layout>) -> impl IntoElement {
    listed(store, Listing::Library, density, move |at| {
        view()
            .w_full()
            .child(dynamic(move || {
                let layout = layout.get();
                untracked(|| track_row(store, Listing::Library, layout, at))
            }))
            .into_element()
    })
    .initial_scroll_index(store.peek(playing_row).unwrap_or_default())
    .element_ref(&store.mini_list())
}

/// Has the song that plays in the middle of the list, where that can be.
fn show_playing(store: Store) {
    if let Some(row) = store.peek(playing_row) {
        store.mini_list().scroll_to_index(row as u32, percentage(0.5), px(0.0), false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::mini::TextSize;

    /// Every mini player there can be with the first columns that are
    /// offered, from none of them to all.
    fn each_width() -> impl Iterator<Item = Vec<Preferences>> {
        let looks = [TextSize::Small, TextSize::Normal]
            .into_iter()
            .flat_map(|text| [false, true].map(|covers| (text, covers)));
        looks.map(|(text, covers)| {
            let shown = 0..=Preferences::OFFERED.len();
            shown
                .map(|shown| Preferences {
                    text,
                    covers,
                    columns: Preferences::OFFERED[..shown].to_vec(),
                    ..Preferences::default()
                })
                .collect()
        })
    }

    #[test]
    fn each_column_makes_the_least_width_larger_once_the_head_has_room() {
        let dates = dates::Format::default();
        for looks in each_width() {
            let head = head_width(looks[0].text);
            let widths: Vec<_> = looks.iter().map(|look| least_width(look, dates)).collect();
            assert_eq!(widths[0], head);
            assert!(widths.is_sorted_by(|less, more| less < more || *more == head), "{widths:?}");
            assert!(widths.last() > Some(&head));
        }
    }

    #[test]
    fn a_window_narrower_than_the_columns_leaves_out_the_last_of_them() {
        let dates = dates::Format::default();
        for looks in each_width() {
            let all = Layout::mini(looks.last().unwrap(), dates);
            for look in &looks {
                let fits = Layout::mini(look, dates);
                // As wide as these columns need: these, and no more of all.
                let within = |room: f32| all.clone().within(room, all.text).columns;
                let least = fits.least_width().ceil();
                assert_eq!(within(least), fits.columns);
                assert_eq!(within(least - 1.0)[..], fits.columns[..fits.columns.len() - 1]);
            }
            // The title stays in a window with no room for that.
            assert_eq!(all.clone().within(1.0, all.text).columns.len(), 1);
        }
    }
}
