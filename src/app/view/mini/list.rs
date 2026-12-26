use std::time::Duration;

use nsh_core::element::desktop::current_window;
use nsh_core::prelude::*;

use super::top::head_width;
use crate::app::jump::playing_row;
use crate::app::listing::Listing;
use crate::app::lists::Density;
use crate::app::mini::TextSize;
use crate::app::store::{store, Store};
use crate::app::view::track_list::{listed, noticed, track_row};
use crate::app::view::track_rows::Layout;

/// How long after the window first shows the desktop may still be giving it
/// its size.
const PLACED: Duration = Duration::from_millis(500);

/// The least the mini player is wide, whose rows are laid out by `layout`.
pub(super) fn least_width(layout: &Layout, text: TextSize) -> f32 {
    layout.least_width().ceil().max(head_width(text))
}

/// The library as its tab has it, found and sorted, in rows of its own. It
/// opens at the song that plays and stays where the user scrolls it. In a
/// window that is narrower than it may be, as where the desktop tiles it,
/// the rows leave out the columns they have no room for, and stay in place.
pub(super) fn list() -> impl IntoElement {
    let store = store();
    // Chosen in the Settings of the full window, which this one hides.
    let layout = store.peek(Layout::mini);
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
    use crate::app::lists::{Column, List};
    use crate::app::mini::Preferences;
    use crate::app::Model;

    /// Every mini player there can be, with the title and the artist as at
    /// first, and then with one more column each until it has them all.
    fn each_width() -> impl Iterator<Item = (TextSize, Vec<Layout>)> {
        let looks = TextSize::ALL
            .into_iter()
            .flat_map(|text| [false, true].map(|covers| (text, covers)));
        looks.map(|(text, covers)| {
            let mut model = Model::default();
            model.mini.preferences = Preferences { text, covers, ..Preferences::default() };
            let mut layouts = vec![Layout::mini(&model)];
            layouts.extend(Column::ALL[2..].iter().map(|&column| {
                model.list_preferences.toggle(List::MiniPlayer, column);
                Layout::mini(&model)
            }));
            (text, layouts)
        })
    }

    #[test]
    fn each_column_makes_the_least_width_larger_once_the_head_has_room() {
        for (text, layouts) in each_width() {
            let head = head_width(text);
            let widths: Vec<_> = layouts.iter().map(|layout| least_width(layout, text)).collect();
            assert_eq!(widths[0], head);
            assert!(widths.is_sorted_by(|less, more| less < more || *more == head), "{widths:?}");
            assert!(widths.last() > Some(&head));
        }
    }

    #[test]
    fn a_window_narrower_than_the_columns_leaves_out_the_last_of_them() {
        for (_, layouts) in each_width() {
            let all = layouts.last().unwrap();
            for fits in &layouts {
                // As wide as these columns need: these, and no more of all.
                let within = |room: f32| all.clone().within(room, all.text).columns;
                let least = fits.least_width().ceil();
                assert_eq!(within(least), fits.columns);
                assert_eq!(within(least - 1.0)[..], fits.columns[..fits.columns.len() - 1]);
            }
        }
    }

    #[test]
    fn a_window_with_no_room_keeps_the_title_wherever_it_is_and_without_one_the_first_column() {
        let mut model = Model::default();
        let kept = |model: &Model| Layout::mini(model).within(1.0, 1.0).columns;
        assert!(model.list_preferences.shift(List::MiniPlayer, Column::Title, false));
        assert_eq!(*Layout::mini(&model).columns, [Column::Artist, Column::Title]);
        assert_eq!(*kept(&model), [Column::Title]);

        for column in [Column::Title, Column::Time] {
            assert!(model.list_preferences.toggle(List::MiniPlayer, column));
        }
        assert_eq!(*kept(&model), [Column::Artist]);
    }
}
