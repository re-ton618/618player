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

/// The least the mini player is wide with what the user has its rows tell.
#[allow(dead_code)]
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
    let chosen = store.select(|model| Layout::mini(&model.mini.preferences, model.dates));
    // As wide as it needs until it is laid out.
    let width = signal(f32::INFINITY);
    let fitted = computed(move || {
        let layout = chosen.get();
        let scale = layout.text;
        layout.within(width.get(), scale)
    });
    // A desktop that tiles gives the window its size once it is open, and the
    // focus after that: until then the song is kept in the middle.
    let window = current_window();
    let placed = stored(false);
    effect(move || {
        if window.state().is_some_and(|state| state.focused) {
            placed.replace(true);
        }
    });
    let density = computed(move || chosen.with(|layout| layout.density));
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
        .child(dynamic(move || {
            let density = density.get();
            untracked(move || rows(store, density, fitted).into_element())
        }))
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
