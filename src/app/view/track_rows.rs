//! How a list of tracks is laid out ([`Layout`]), and what a row of it is
//! in each [`Density`]: how tall, and the cover a detailed one starts
//! with. Shared by the listings and the queue, whose rows are the same
//! rows.

use std::rc::Rc;

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use super::columns::{self, Width};
use super::PLAYBACK_BAR_HEIGHT;
use crate::app::lists::{Column, Density, List};
use crate::app::store::Store;
use crate::app::thumbnails::Source;
use crate::app::{dates, mini, Layout as Screen, Model};
use crate::theme::CHROME_BORDER_WIDTH;

/// How a list is laid out, as the user chose: how much its rows show,
/// its columns in their order, and how its dates are written. Another
/// layout is another list: it is made again when this changes.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Layout {
    pub(super) density: Density,
    pub(super) columns: Rc<[Column]>,
    pub(super) dates: dates::Format,
    /// How large its text is beside that of the full window's lists.
    pub(super) text: f32,
    /// The column with the song's name and the least it takes, where some
    /// of the others may have to go for it ([`Self::within`]).
    name: Option<(Column, f32)>,
    /// The least each of the other columns takes.
    others: f32,
}

impl Layout {
    pub(super) fn of(model: &Model, list: List) -> Self {
        Self {
            density: model.list_preferences.density,
            columns: model.list_preferences.columns(list).into(),
            dates: model.dates,
            text: 1.0,
            name: None,
            others: 0.0,
        }
    }

    /// The mini player's list, whose text and covers are a choice of their
    /// own.
    pub(super) fn mini(model: &Model) -> Self {
        let mini::Preferences { text, covers, .. } = model.mini.preferences;
        let text = text.scale();
        let least = |column| columns::least(column, model.dates) * text;
        let layout = Self::of(model, List::MiniPlayer);
        let name = layout.known_by();
        Self {
            density: if covers { Density::Detailed } else { Density::Compact },
            text,
            name: Some((name, least(name))),
            others: least(Column::Title),
            ..layout
        }
    }

    /// The column that tells which song a row is: its title, else the first.
    fn known_by(&self) -> Column {
        if self.columns.contains(&Column::Title) { Column::Title } else { self.columns[0] }
    }

    /// As much of it as `room`, the width of a phone's list, has for text
    /// `scale` times its usual size: large, a song's name has half of its
    /// row, and beside it are the first of the other columns that fit
    /// there. At the usual size they are all there, as the user chose.
    fn fitted(self, room: f32, scale: f32) -> Self {
        if scale < LARGE_TEXT || room <= 0.0 {
            return self;
        }
        Self { name: Some((self.known_by(), room / 2.0)), ..self }.within(room, scale)
    }

    /// As much of it as `room` has for text `scale` times the usual size:
    /// the last of its columns are left out until the rest fits, the song's
    /// name never.
    pub(super) fn within(self, room: f32, scale: f32) -> Self {
        let mut columns = self.columns.to_vec();
        while self.width_of(&columns, scale) > room {
            let other = |&column: &Column| self.name.is_none_or(|(name, _)| name != column);
            let Some(last) = columns.iter().rposition(other) else {
                break;
            };
            columns.remove(last);
        }
        Self { columns: columns.into(), ..self }
    }

    /// The least its rows are wide, at its own text size.
    pub(super) fn least_width(&self) -> f32 {
        self.width_of(&self.columns, self.text)
    }

    /// The least a row with these of its columns is wide, its text `scale`
    /// times the usual size.
    fn width_of(&self, columns: &[Column], scale: f32) -> f32 {
        let cover = if has_covers(self.density) { COVER_SIZE } else { 0.0 };
        let least = |&column: &Column| match self.name {
            Some((name, least)) if name == column => least,
            _ => columns::least(column, self.dates) * scale,
        };
        let gaps = CELL_GAP * columns.len().saturating_sub(1) as f32;
        cover + 2.0 * HORIZONTAL_PADDING + gaps + columns.iter().map(least).sum::<f32>()
    }

    /// The least that `column` takes of a row where they share its room.
    pub(super) fn least(&self, column: Column) -> f32 {
        self.name
            .filter(|&(name, _)| name == column)
            .map_or(self.others, |(_, least)| least)
    }

    /// How wide `column` is at its text size.
    pub(super) fn width(&self, column: Column) -> Width {
        match columns::width(column, self.dates) {
            Width::Fixed(width) => Width::Fixed(width * self.text),
            share => share,
        }
    }
}

/// How `list` is laid out, now and as the user changes it: on a phone, as
/// much of it as its width and the system's text size leave room for.
pub(super) fn layout_of(store: Store, list: List) -> Memo<Layout> {
    let chosen = store.select(move |model| Layout::of(model, list));
    if Screen::current() == Screen::Desktop {
        return chosen;
    }
    computed(move || chosen.get().fitted(window().width.0 - SCREEN_EDGES, font_scale()))
}

/// How much larger than usual the system's text is before a phone's lists
/// leave columns out for it.
pub(in crate::app) const LARGE_TEXT: f32 = 1.15;
/// What is beside a phone's list: the screen's padding and its frame.
const SCREEN_EDGES: f32 = 14.0;
pub(super) const CELL_GAP: f32 = 12.0;
pub(super) const HORIZONTAL_PADDING: f32 = 10.0;

/// A compact row, its bottom line included.
const COMPACT_ROW_HEIGHT: f32 = 32.0;
/// A detailed row's cover: as large as the playback bar's.
const COVER_SIZE: f32 = PLAYBACK_BAR_HEIGHT - 2.0 * CHROME_BORDER_WIDTH;
/// A detailed row: its cover over its bottom line.
const DETAILED_ROW_HEIGHT: f32 = COVER_SIZE + CHROME_BORDER_WIDTH;

/// A row, its bottom line included.
pub(super) const fn row_height(density: Density) -> f32 {
    match density {
        Density::Compact => COMPACT_ROW_HEIGHT,
        Density::Detailed => DETAILED_ROW_HEIGHT,
    }
}

/// Whether the rows of `density` start with their track's cover.
pub(super) fn has_covers(density: Density) -> bool {
    density == Density::Detailed
}

/// The room at the start of a row that its cover takes, which the column
/// titles leave too: none where the rows have no cover.
pub(super) fn cover_room(density: Density) -> Option<View> {
    has_covers(density).then(|| view().w(px(COVER_SIZE)).h_full().flex_shrink_0())
}

/// The cover a detailed row starts with: that of the track `source`
/// names, filling the row's height over its line; empty until it is read,
/// and for a track that has none. None where the rows have no cover.
pub(super) fn cover(
    store: Store,
    density: Density,
    source: impl Fn(&Model) -> Option<Source> + 'static,
) -> Option<View> {
    let room = cover_room(density)?;
    let cover = store.cover(store.select(source));
    let shown = computed(move || cover.with(Option::is_some));
    Some(room.child(when(shown, move || {
        image(move || cover.get().unwrap_or_else(|| ImageSrc::from("")))
            .w(px(COVER_SIZE))
            .h(px(COVER_SIZE))
            .object_fit(ResizeMode::Cover)
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(columns: &[Column]) -> Layout {
        Layout {
            density: Density::Detailed,
            columns: columns.into(),
            dates: dates::Format::default(),
            text: 1.0,
            name: None,
            others: 0.0,
        }
    }

    #[test]
    fn large_text_leaves_a_songs_name_half_its_row_and_the_columns_that_fit_beside_it() {
        use Column::{Added, Album, Artist, Time, Title, Track};
        let chosen = layout(&[Track, Title, Artist, Album, Added, Time]);
        let shown = |scale| chosen.clone().fitted(398.0, scale);

        // As the user chose, at the usual size and near it.
        assert_eq!(shown(1.0), chosen);
        assert_eq!(shown(1.1).columns, chosen.columns);

        for scale in [1.3, 1.5, 2.0] {
            let fitted = shown(scale);
            assert!(fitted.columns.contains(&Title), "{scale}");
            assert_eq!(fitted.least(Title), 199.0);
            assert_eq!(fitted.least(Artist), 0.0);
            let beside: f32 = fitted
                .columns
                .iter()
                .filter(|&&column| column != Title)
                .map(|&column| CELL_GAP + columns::least(column, chosen.dates) * scale)
                .sum();
            assert!(199.0 + COVER_SIZE + 2.0 * HORIZONTAL_PADDING + beside <= 398.0);
        }
        // The first of them stay, and none after one that is left out.
        assert_eq!(*shown(1.3).columns, [Track, Title]);
        let songs = layout(&[Title, Artist, Album, Time]);
        assert_eq!(*songs.clone().fitted(398.0, 2.0).columns, [Title, Artist]);
        // Without a title, the first column is what a row is known by.
        assert_eq!(layout(&[Artist, Album]).fitted(398.0, 2.0).least(Artist), 199.0);
    }
}
