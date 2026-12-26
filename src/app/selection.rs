//! Which rows of the lists of songs are selected, for their menu to act on
//! together: a selection of its own for each listing and for the queue.
//!
//! On a computer Ctrl (Command on a Mac) with a press selects a row or lets
//! it go, Shift with one selects every row from the last one pressed,
//! Ctrl+A every row, and Escape lets them all go; a plain press plays, as
//! ever. On a phone "Select" in a row's menu has every tap select or let go
//! until Back or Done, so that none plays by accident.
//!
//! What is selected is a song, or an entry of the queue, which may have a
//! song twice; never a row. So it stays through another order and a search.
//! What a list no longer shows stays selected and is not acted on, until
//! it shows again; a list that becomes another one (another playlist, album,
//! artist) starts with none.

use std::collections::HashSet;
use std::rc::Rc;

use nsh_core::keymap::Keystroke;
use nsh_core::prelude::*;

use super::keybinds::{self, APPLE};
use super::listing::Listing;
use super::store::Store;
use super::tabs::Kind;
use super::{folders, tag_editor, Effect, Message as AppMessage, Model};
use crate::library::Rating;
use crate::ui::dialog_open;

/// A row that can be selected, named by what it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Item {
    /// The track of this id in the listing.
    Listed(Listing, i64),
    /// The entry of this key in the queue.
    Queued(u64),
}

/// A list with a selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Listing(Listing),
    Queue,
}

impl Place {
    const COUNT: usize = Listing::COUNT + 1;

    /// Every one, by [`Self::index`].
    fn all() -> impl Iterator<Item = Self> {
        Listing::ALL
            .into_iter()
            .map(Self::Listing)
            .chain([Self::Queue])
    }

    const fn index(self) -> usize {
        match self {
            Self::Listing(listing) => listing.index(),
            Self::Queue => Listing::COUNT,
        }
    }

    /// The list the tab of `kind` shows; none for a tab of anything else.
    pub(super) fn of(kind: Kind) -> Option<Self> {
        if kind == Kind::Queue {
            return Some(Self::Queue);
        }
        Listing::ALL
            .into_iter()
            .find(|listing| listing.tab() == Some(kind))
            .map(Self::Listing)
    }
}

impl Item {
    pub(super) const fn place(self) -> Place {
        match self {
            Self::Listed(listing, _) => Place::Listing(listing),
            Self::Queued(_) => Place::Queue,
        }
    }

    /// What names it in its place: an id is as good a name as the bits of
    /// it are.
    const fn key(self) -> u64 {
        match self {
            Self::Listed(_, track) => track as u64,
            Self::Queued(key) => key,
        }
    }
}

/// How a row was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Press {
    /// With nothing held: it plays, or on a phone that selects, is selected
    /// or let go. The clicks it is of: a second one may be a double click
    /// on what the row came up under.
    Plain { clicks: u32 },
    /// It alone is selected, or let go; the others stay as they are.
    Toggle,
    /// Every row from the last one pressed to it is selected: in place of
    /// what was, or with it (`add`).
    Extend { add: bool },
}

impl Press {
    pub(super) fn with(event: &PressEvent) -> Self {
        let held = event.modifiers;
        let toggle = if APPLE { held.cmd } else { held.ctrl };
        match (held.shift, toggle) {
            (true, add) => Self::Extend { add },
            (false, true) => Self::Toggle,
            (false, false) => Self::Plain {
                clicks: event.clicks,
            },
        }
    }
}

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// A row was pressed.
    Pressed(Item, Press),
    /// "Select" in a row's menu: it is, and taps select from here on.
    SelectPressed(Item),
    /// Every row of the list the keys work is to be selected.
    AllPressed,
    /// Escape: what is selected is let go.
    Escaped,
    /// The list is left as it was before anything of it was selected: Done,
    /// and a phone's Back.
    Left(Place),
    /// The tags these tracks share are to be edited.
    EditTagsPressed(Vec<i64>),
}

/// What is selected of one list.
#[derive(Debug, Clone, Default)]
struct Selection {
    keys: HashSet<u64>,
    /// The row pressed last: where a range starts.
    anchor: Option<u64>,
    /// Taps select until the list is left (a phone).
    picking: bool,
    /// What the list was of when this began, where it can be of another
    /// thing ([`subject`]).
    subject: Option<String>,
    /// How many of the rows shown are selected, as of when they were last
    /// counted; `None` while that is behind.
    shown: Option<usize>,
}

impl Selection {
    /// Nothing is selected, nor about to be.
    fn is_idle(&self) -> bool {
        self.keys.is_empty() && self.anchor.is_none() && !self.picking
    }

    fn is_active(&self) -> bool {
        !self.keys.is_empty() || self.picking
    }

    /// The list has these rows and no others, for good: what else was
    /// selected is let go. With nothing left of it, this was of another
    /// list, and selecting ends with it.
    fn keep_only(&mut self, rows: impl Iterator<Item = u64>) {
        let rows: HashSet<u64> = rows.collect();
        let any = !self.keys.is_empty();
        self.keys.retain(|key| rows.contains(key));
        self.anchor = self.anchor.filter(|key| rows.contains(key));
        self.shown = None;
        if self.keys.is_empty() && (any || self.anchor.is_none()) {
            *self = Self::default();
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    places: [Selection; Place::COUNT],
    /// The queue as it was when its selected entries were last counted.
    queue_revision: u64,
}

impl State {
    pub(super) fn holds(&self, item: Item) -> bool {
        self.places[item.place().index()].keys.contains(&item.key())
    }

    /// How many of the rows `place` shows are selected.
    pub(super) fn shown(&self, place: Place) -> usize {
        self.places[place.index()].shown.unwrap_or_default()
    }

    /// Whether taps on the rows of `place` select them.
    pub(super) fn picking(&self, place: Place) -> bool {
        self.places[place.index()].picking
    }

    /// The rows of `listing` were made again.
    pub(super) fn listed(&mut self, listing: Listing) {
        self.places[listing.index()].shown = None;
    }

    /// The tracks left `listing` for good: back in it, they are not found
    /// selected.
    pub(super) fn left(&mut self, listing: Listing, tracks: &[i64]) {
        let selection = &mut self.places[listing.index()];
        if selection.is_idle() {
            return;
        }
        for track in tracks {
            selection.keys.remove(&Item::Listed(listing, *track).key());
        }
        selection.shown = None;
    }

    fn any_active(&self) -> bool {
        self.places.iter().any(Selection::is_active)
    }
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::Pressed(item, press) => return pressed(model, item, press),
        Message::SelectPressed(item) => {
            let selection = begin(model, item.place());
            selection.picking = true;
            selection.keys.insert(item.key());
            selection.anchor = Some(item.key());
        }
        Message::AllPressed => {
            if let Some(place) = worked(model) {
                let every: Vec<u64> = rows(model, place).map(|(key, _)| key).collect();
                begin(model, place).keys.extend(every);
            }
        }
        Message::Escaped => {
            // The list that is pointed at, else whichever has any: the
            // user sees rows selected, not which pane has the keys.
            let worked = worked(model)
                .map(Place::index)
                .filter(|&index| model.selection.places[index].is_active());
            match worked {
                Some(index) => model.selection.places[index] = Selection::default(),
                None => model.selection.places = Default::default(),
            }
        }
        Message::Left(place) => {
            model.selection.places[place.index()] = Selection::default();
        }
        Message::EditTagsPressed(tracks) => {
            // They are of no one thing to be named by; the editor counts them.
            return tag_editor::open(model, None, tracks, true);
        }
    }
    Vec::new()
}

fn pressed(model: &mut Model, item: Item, press: Press) -> Vec<Effect> {
    let (place, key) = (item.place(), item.key());
    let press = match press {
        Press::Plain { .. } if model.selection.picking(place) => Press::Toggle,
        // The mini player's list plays, whatever is held.
        _ if model.mini.shows() => Press::Plain { clicks: 1 },
        press => press,
    };
    match press {
        Press::Plain { clicks } => {
            begin(model, place).anchor = Some(key);
            return model.handle(match item {
                Item::Listed(Listing::Folder, track) => {
                    AppMessage::Folders(folders::Message::SongPressed { track, clicks })
                }
                Item::Listed(listing, track) => AppMessage::TrackPressed(listing, track),
                Item::Queued(key) => AppMessage::QueueEntryPressed(key),
            });
        }
        Press::Toggle => {
            let selection = begin(model, place);
            if !selection.keys.remove(&key) {
                selection.keys.insert(key);
            }
            selection.anchor = Some(key);
        }
        Press::Extend { add } => {
            let range = range(model, place, key);
            let selection = begin(model, place);
            if !add {
                selection.keys.clear();
            }
            // One that starts here is where the next one starts too.
            if range.len() == 1 {
                selection.anchor = Some(key);
            }
            selection.keys.extend(range);
        }
    }
    Vec::new()
}

/// The rows of `place` from the one pressed last to `key`; `key` alone when
/// that one is not shown.
fn range(model: &Model, place: Place, key: u64) -> Vec<u64> {
    let anchor = model.selection.places[place.index()].anchor.unwrap_or(key);
    let mut within = Vec::new();
    let mut ends = 0;
    for (row, _) in rows(model, place) {
        let end = usize::from(row == anchor) + usize::from(row == key);
        if ends > 0 || end > 0 {
            within.push(row);
        }
        ends += end;
        if ends == 2 {
            return within;
        }
    }
    vec![key]
}

/// The selection of `place`, which is about to change.
fn begin(model: &mut Model, place: Place) -> &mut Selection {
    if model.selection.places[place.index()].is_idle() {
        let subject = subject(model, place);
        model.selection.places[place.index()].subject = subject;
    }
    let selection = &mut model.selection.places[place.index()];
    selection.shown = None;
    selection
}

/// The rows of `place` in the order it shows them: what names each, and the
/// track it is of. Not an entry of the queue whose track the library does
/// not know: nothing can be done with it.
fn rows(model: &Model, place: Place) -> Box<dyn Iterator<Item = (u64, i64)> + '_> {
    match place {
        Place::Listing(listing) => Box::new(model.rows(listing).iter().map(move |&position| {
            let track = model.tracks[position].id;
            (Item::Listed(listing, track).key(), track)
        })),
        Place::Queue => Box::new(
            model
                .queue
                .entries()
                .iter()
                .filter(|entry| model.track(entry.track_id).is_some())
                .map(|entry| (entry.key, entry.track_id)),
        ),
    }
}

/// What `place` lists, where that can become something else: a selection is
/// of that alone.
fn subject(model: &Model, place: Place) -> Option<String> {
    let Place::Listing(listing) = place else {
        return None;
    };
    match listing {
        Listing::Library | Listing::RecentlyAdded | Listing::MostPlayed | Listing::Request => None,
        Listing::Playlist => model
            .playlists
            .chosen()
            .map(|playlist| playlist.id.to_string()),
        Listing::Album => model.albums.opened().map(ToString::to_string),
        Listing::Artist => model.artists.opened().map(ToString::to_string),
        Listing::Genre => model.genres.opened().map(ToString::to_string),
        Listing::Folder => model
            .folder_tab
            .opened()
            .map(|folder| folder.to_string_lossy().into_owned()),
        Listing::Mix => model.mixes.opened().map(|mix| format!("{:?}", mix.rule)),
    }
}

/// The list open over the window, which has the keys while it is: the one
/// in front, where an album or an artist was gone to from another.
pub(super) fn over_the_window(model: &Model) -> Option<Listing> {
    [Listing::Mix, Listing::Genre, Listing::Artist, Listing::Album]
        .into_iter()
        .filter(|&listing| model.lists(listing))
        .max_by_key(|listing| model.layers[listing.index()])
}

/// The list the keys work: the one over the window, else that of the
/// focused pane.
fn worked(model: &Model) -> Option<Place> {
    over_the_window(model)
        .map(Place::Listing)
        .or_else(|| Place::of(model.tabs.focus()?))
}

/// Brings the selections up to the lists as they are after an update: one
/// of a list that became another goes, and the rest are counted where
/// their rows changed.
pub(super) fn sync(model: &mut Model) {
    if model.selection.queue_revision != model.queue.revision() {
        model.selection.queue_revision = model.queue.revision();
        let selection = &mut model.selection.places[Place::Queue.index()];
        if !selection.is_idle() {
            selection.keep_only(model.queue.entries().iter().map(|entry| entry.key));
        }
    }
    for place in Place::all() {
        let selection = &model.selection.places[place.index()];
        if selection.is_idle() {
            continue;
        }
        if selection.subject != subject(model, place) {
            model.selection.places[place.index()] = Selection::default();
        } else if selection.shown.is_none() {
            let shown = if selection.keys.is_empty() {
                0
            } else {
                rows(model, place)
                    .filter(|(key, _)| selection.keys.contains(key))
                    .count()
            };
            model.selection.places[place.index()].shown = Some(shown);
        }
    }
}

/// How many of some songs something holds for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Of {
    None,
    Some,
    All,
}

/// The songs a menu is about, as they were when it opened: every selected
/// row the list shows, in the order it shows them, when it was opened on
/// one of them; else the one it was opened on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct About {
    /// How many rows that is.
    pub(super) rows: usize,
    /// Each song once.
    pub(super) songs: Rc<[i64]>,
    /// Those whose files are there, as often as they are selected.
    pub(super) playable: Rc<[i64]>,
    /// Those whose files are there, once each.
    pub(super) files: Rc<[i64]>,
    /// Those whose tags can be edited.
    pub(super) editable: Rc<[i64]>,
    /// How many of them are favourites.
    pub(super) favourites: Of,
    /// The rating they all have, or `None` when they differ.
    pub(super) rating: Option<Option<Rating>>,
}

/// Whether the row of `item` is a selected one where the user sees it: what
/// is selected in the full window has no say in the mini player.
pub(super) fn is_selected(model: &Model, item: Item) -> bool {
    !model.mini.shows() && model.selection.holds(item)
}

impl About {
    pub(super) fn of(model: &Model, item: Item) -> Self {
        let place = item.place();
        let tracks = if is_selected(model, item) {
            let selected = &model.selection.places[place.index()].keys;
            rows(model, place)
                .filter(|(key, _)| selected.contains(key))
                .map(|(_, track)| track)
                .collect()
        } else {
            match item {
                Item::Listed(_, track) => vec![track],
                Item::Queued(key) => rows(model, place)
                    .find(|(row, _)| *row == key)
                    .map(|(_, track)| track)
                    .into_iter()
                    .collect(),
            }
        };
        Self::of_tracks(model, tracks)
    }

    /// These tracks, whatever is selected.
    pub(super) fn of_tracks(model: &Model, tracks: Vec<i64>) -> Self {
        let mut met = HashSet::with_capacity(tracks.len());
        let (mut songs, mut playable) = (Vec::new(), Vec::new());
        let (mut files, mut editable) = (Vec::new(), Vec::new());
        let mut favourites = 0;
        let mut rating = None;
        let mut rated_alike = true;
        for &id in &tracks {
            let Some(track) = model.track(id) else {
                continue;
            };
            if track.present {
                playable.push(id);
            }
            if !met.insert(id) {
                continue;
            }
            songs.push(id);
            if track.present {
                files.push(id);
            }
            if tag_editor::offered(track) {
                editable.push(id);
            }
            favourites += usize::from(track.opinion.favourite.value);
            let its = track.opinion.rating.value;
            rated_alike &= *rating.get_or_insert(its) == its;
        }
        Self {
            rows: tracks.len(),
            favourites: match favourites {
                0 => Of::None,
                count if count == songs.len() => Of::All,
                _ => Of::Some,
            },
            rating: rating.filter(|_| rated_alike),
            songs: songs.into(),
            playable: playable.into(),
            files: files.into(),
            editable: editable.into(),
        }
    }
}

/// Lets go of what is selected in the tab of `kind`; false when nothing is.
/// A phone's Back does this before it goes anywhere.
pub(super) fn leave(store: Store, kind: Kind) -> bool {
    let left = Place::of(kind).filter(|place| {
        store.peek(|model| model.selection.places[place.index()].is_active())
    });
    if let Some(place) = left {
        store.dispatch(AppMessage::Selection(Message::Left(place)));
    }
    left.is_some()
}

/// Lets go of what is selected in `listing`, which is open over the
/// window, else closes it: what Escape, and a phone's Back, do there.
pub(super) fn leave_or(store: Store, listing: Listing, close: impl Fn()) {
    let place = Place::Listing(listing);
    if store.peek(|model| model.selection.places[place.index()].is_active()) {
        store.dispatch(AppMessage::Selection(Message::Left(place)));
    } else {
        close();
    }
}

/// Binds the keys of the selection for as long as the calling owner lives:
/// all of a list, while the keys work one, and Escape, while anything is
/// selected. Neither while a dialog is open, which has the keyboard to
/// itself, or the mini player hides the lists; and neither that the user
/// gave to an action.
pub(super) fn bind(store: Store) {
    let dialog = dialog_open();
    let keys = store.select(move |model| bound(model, dialog()));
    effect(move || {
        let (all, escape) = keys.get();
        if all {
            on_key(ALL_KEY, move |_| {
                store.dispatch(AppMessage::Selection(Message::AllPressed));
            });
        }
        if escape {
            on_key(ESCAPE_KEY, move |_| {
                store.dispatch(AppMessage::Selection(Message::Escaped));
            });
        }
    });
}

/// Whether the key for all of a list and Escape do anything here, while
/// a `dialog` is open or not.
fn bound(model: &Model, dialog: bool) -> (bool, bool) {
    let busy = dialog || model.rebinding().is_some() || model.mini.shows();
    let free = |keystroke: &str| !busy && !taken(&model.keybinds, keystroke);
    (
        free(ALL_KEY) && worked(model).is_some(),
        // The panel over the window hears its own Escape.
        free(ESCAPE_KEY) && model.selection.any_active() && over_the_window(model).is_none(),
    )
}

const ALL_KEY: &str = "mod+a";
const ESCAPE_KEY: &str = "escape";

/// Whether the user's keys have `keystroke` do something.
fn taken(keybinds: &keybinds::Keybinds, keystroke: &str) -> bool {
    let keystroke = Keystroke::parse_with(keystroke, APPLE).ok();
    keybinds::Action::ALL
        .iter()
        .any(|&action| keystroke.is_some() && keybinds.keystroke(action) == keystroke)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::{mini, opinions, playlists, queue, tabs, update as app_update};
    use super::*;
    use crate::library::{
        test_track, LibraryCommand, LibraryEvent, Playlist, SortColumn, Track,
    };

    const LIBRARY: Place = Place::Listing(Listing::Library);

    fn app(count: i64) -> Model {
        let mut app = Model::default();
        let tracks = (1..=count).map(track).collect();
        app_send(&mut app, AppMessage::LibraryEvent(LibraryEvent::Loaded(tracks)));
        app_send(&mut app, AppMessage::SortChanged(SortColumn::Title));
        let _ = app.tabs.update(tabs::Message::Focus(Kind::Library));
        app
    }

    fn track(id: i64) -> Track {
        test_track(id, PathBuf::from(format!("/music/{id}.flac")), Some("Album"))
    }

    fn app_send(app: &mut Model, message: AppMessage) -> Vec<Effect> {
        app_update(app, message)
    }

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        app_send(app, AppMessage::Selection(message))
    }

    fn in_library(track: i64) -> Item {
        Item::Listed(Listing::Library, track)
    }

    fn press(app: &mut Model, track: i64, press: Press) -> Vec<Effect> {
        send(app, Message::Pressed(in_library(track), press))
    }

    /// The songs a menu opened on `track` of the library is about.
    fn about(app: &Model, track: i64) -> Vec<i64> {
        About::of(app, in_library(track)).songs.to_vec()
    }

    const PLAIN: Press = Press::Plain { clicks: 1 };
    const RANGE: Press = Press::Extend { add: false };

    #[test]
    fn a_press_with_control_selects_one_with_shift_a_range_and_a_plain_one_plays() {
        let mut app = app(9);
        press(&mut app, 2, Press::Toggle);
        press(&mut app, 5, Press::Toggle);
        assert_eq!(about(&app, 5), [2, 5]);
        press(&mut app, 2, Press::Toggle);
        assert_eq!(about(&app, 5), [5]);

        // From the last one pressed, whichever way, in place of the rest.
        press(&mut app, 5, Press::Toggle);
        press(&mut app, 5, Press::Toggle);
        press(&mut app, 8, RANGE);
        assert_eq!(about(&app, 6), [5, 6, 7, 8]);
        press(&mut app, 3, RANGE);
        assert_eq!(about(&app, 4), [3, 4, 5]);
        press(&mut app, 1, Press::Toggle);
        press(&mut app, 2, Press::Extend { add: true });
        assert_eq!(about(&app, 1), [1, 2, 3, 4, 5]);
        assert_eq!(app.selection.shown(LIBRARY), 5);
        assert!(app.queue.is_empty(), "nothing was played");

        // A plain press plays, and is where the next range starts.
        press(&mut app, 7, PLAIN);
        assert_eq!(app.queue.current().unwrap().track_id, 7);
        press(&mut app, 9, RANGE);
        assert_eq!(about(&app, 9), [7, 8, 9]);

        send(&mut app, Message::Escaped);
        assert_eq!(app.selection.shown(LIBRARY), 0);
        assert_eq!(about(&app, 9), [9]);
        // With nothing pressed before, a range is the row alone.
        press(&mut app, 4, RANGE);
        assert_eq!(about(&app, 4), [4]);
        press(&mut app, 6, RANGE);
        assert_eq!(about(&app, 4), [4, 5, 6]);
    }

    #[test]
    fn a_press_in_the_mini_player_plays_whatever_is_held_and_leaves_the_selection() {
        let mut app = app(9);
        for track in [2, 3] {
            press(&mut app, track, Press::Toggle);
        }
        let toggled = || AppMessage::Mini(crate::app::mini::Message::Toggled);
        app_send(&mut app, toggled());
        for (track, held) in [(4, Press::Toggle), (6, RANGE), (8, PLAIN)] {
            press(&mut app, track, held);
            assert_eq!(app.queue.current().unwrap().track_id, track);
            assert_eq!(app.selection.shown(LIBRARY), 2);
        }
        // Nor is a menu there about what is selected behind it.
        assert_eq!(about(&app, 2), [2]);
        app_send(&mut app, toggled());
        assert_eq!(about(&app, 2), [2, 3]);
    }

    #[test]
    fn a_menu_is_about_the_selection_only_when_it_is_opened_on_it() {
        let mut app = app(5);
        press(&mut app, 4, Press::Toggle);
        press(&mut app, 2, Press::Toggle);
        // In the order shown, not the one they were pressed in.
        assert_eq!(about(&app, 4), [2, 4]);
        assert_eq!(about(&app, 3), [3]);
        assert_eq!(app.selection.shown(LIBRARY), 2);
    }

    #[test]
    fn a_selection_stays_through_an_order_and_a_search_and_acts_on_what_shows() {
        let mut app = app(12);
        for track in [1, 2, 11] {
            press(&mut app, track, Press::Toggle);
        }
        app_send(&mut app, AppMessage::SortChanged(SortColumn::Title));
        assert_eq!(about(&app, 1), [11, 2, 1]);

        app_send(&mut app, AppMessage::SearchChanged("Track 01".into()));
        assert_eq!(app.selection.shown(LIBRARY), 1);
        assert_eq!(about(&app, 11), [11]);
        app_send(&mut app, AppMessage::SearchChanged(String::new()));
        assert_eq!(app.selection.shown(LIBRARY), 3);

        // A song whose file is gone shows no more, and is acted on no more.
        let mut gone = track(2);
        gone.present = false;
        app_send(&mut app, AppMessage::LibraryEvent(LibraryEvent::Changed(vec![gone])));
        assert_eq!(about(&app, 1), [11, 1]);
        assert_eq!(app.selection.shown(LIBRARY), 2);
    }

    /// What a menu asks for holds of the songs it was opened on, whatever
    /// the list shows where they were by the time a row of it is chosen.
    #[test]
    fn a_menu_acts_on_the_songs_it_was_opened_on_though_the_rows_move_under_it() {
        let mut app = app(4);
        for track in app.tracks.iter_mut() {
            track.title = format!("m{}", track.id);
        }
        let deleted = |effects: Vec<Effect>| {
            effects.into_iter().find_map(|effect| match effect {
                Effect::DeleteFiles { files, .. } => {
                    Some(files.into_iter().map(|file| file.track).collect::<Vec<_>>())
                }
                _ => None,
            })
        };
        let row_of = |app: &Model, track: i64| {
            (0..app.rows(Listing::Library).len())
                .find(|&row| app.listed_track(Listing::Library, row).unwrap().id == track)
        };
        let one = About::of(&app, in_library(2));
        press(&mut app, 3, Press::Toggle);
        press(&mut app, 4, Press::Toggle);
        let several = About::of(&app, in_library(4));
        let row = row_of(&app, 2);

        // A scan finds songs that come before them all.
        let found = (10..14).map(|id| {
            let mut track = track(id);
            track.apply(crate::library::test_update(id, "a"));
            track
        });
        let found = LibraryEvent::Changed(found.collect());
        app_send(&mut app, AppMessage::LibraryEvent(found));
        assert_ne!(row_of(&app, 2), row, "the rows moved");

        let files = one.files.to_vec();
        assert_eq!(
            deleted(app_send(&mut app, AppMessage::DeleteFilesPressed(files))),
            Some(vec![2])
        );
        let files = several.files.to_vec();
        assert_eq!(
            deleted(app_send(&mut app, AppMessage::DeleteFilesPressed(files))),
            Some(vec![3, 4])
        );
        assert_eq!(several.songs[..], [3, 4]);
    }

    fn playlists(app: &mut Model, list: &[(i64, &[i64])]) {
        let list = list
            .iter()
            .map(|(id, tracks)| Playlist {
                id: *id,
                name: id.to_string(),
                tracks: tracks.to_vec(),
                smart: None,
            })
            .collect();
        app_send(app, AppMessage::LibraryEvent(LibraryEvent::Playlists(list)));
    }

    #[test]
    fn another_playlist_or_album_starts_with_nothing_selected() {
        let mut app = app(4);
        let _ = app.tabs.update(tabs::Message::Open(Kind::Playlists));
        playlists(&mut app, &[(7, &[3, 1, 2]), (8, &[1, 2])]);
        let item = |track| Item::Listed(Listing::Playlist, track);
        app_send(&mut app, AppMessage::PlaylistChosen(7));
        send(&mut app, Message::Pressed(item(3), Press::Toggle));
        send(&mut app, Message::Pressed(item(1), RANGE));
        assert_eq!(About::of(&app, item(1)).songs[..], [3, 1]);
        // The library's is its own.
        assert_eq!(app.selection.shown(LIBRARY), 0);

        // Taken out of the playlist, they are not selected when they are
        // put back.
        let effects = app_send(&mut app, AppMessage::RemoveFromPlaylistPressed(vec![3, 1]));
        assert!(effects.contains(&Effect::Library(LibraryCommand::RemoveFromPlaylist {
            playlist: 7,
            tracks: vec![3, 1],
        })));
        assert_eq!(app.selection.shown(item(1).place()), 0);

        send(&mut app, Message::Pressed(item(2), Press::Toggle));
        assert_eq!(app.selection.shown(item(2).place()), 1);
        app_send(&mut app, AppMessage::PlaylistChosen(8));
        assert_eq!(app.selection.shown(item(2).place()), 0);
        app_send(&mut app, AppMessage::PlaylistChosen(7));
        assert!(!app.selection.holds(item(2)));
    }

    #[test]
    fn the_queue_is_selected_by_its_entries_as_a_song_may_be_in_it_twice() {
        let mut app = app(3);
        app.queue = queue::State::default();
        for track in [1, 2, 1, 3] {
            app.queue.add(track);
        }
        let keys: Vec<u64> = app.queue.entries().iter().map(|entry| entry.key).collect();
        send(&mut app, Message::Pressed(Item::Queued(keys[2]), Press::Toggle));
        assert!(!app.selection.holds(Item::Queued(keys[0])));
        assert_eq!(app.selection.shown(Place::Queue), 1);

        send(&mut app, Message::Pressed(Item::Queued(keys[0]), RANGE));
        let about = About::of(&app, Item::Queued(keys[1]));
        assert_eq!((about.rows, &about.playable[..]), (3, &[1, 2, 1][..]));
        assert_eq!((&about.songs[..], &about.files[..]), (&[1, 2][..], &[1, 2][..]));

        // An entry that left the queue is counted no more.
        app_send(&mut app, AppMessage::QueueRemovePressed(keys[0]));
        assert_eq!(app.selection.shown(Place::Queue), 2);
    }

    #[test]
    fn another_queue_starts_with_nothing_selected_and_plays_what_is_pressed() {
        let mut app = app(4);
        press(&mut app, 1, PLAIN);
        let entries = |app: &Model| -> Vec<Item> {
            app.queue.entries().iter().map(|entry| Item::Queued(entry.key)).collect()
        };
        let queued = entries(&app);
        send(&mut app, Message::SelectPressed(queued[1]));
        send(&mut app, Message::Pressed(queued[2], PLAIN));
        // One leaves the queue, one is added: what is left stays selected.
        let Item::Queued(gone) = queued[1] else { unreachable!() };
        app_send(&mut app, AppMessage::QueueRemovePressed(gone));
        app_send(&mut app, AppMessage::AddToQueuePressed(vec![1]));
        assert!(app.selection.picking(Place::Queue));
        assert_eq!(app.selection.shown(Place::Queue), 1);

        // Played from the library, the queue is another one.
        press(&mut app, 3, PLAIN);
        assert!(!app.selection.any_active());
        let pressed = entries(&app)[0];
        send(&mut app, Message::Pressed(pressed, PLAIN));
        assert_eq!(app.queue.current_index(), Some(0));

        // So it is where every tap was taken back before.
        send(&mut app, Message::SelectPressed(pressed));
        send(&mut app, Message::Pressed(pressed, PLAIN));
        assert!(app.selection.picking(Place::Queue));
        press(&mut app, 2, PLAIN);
        assert!(!app.selection.picking(Place::Queue));
    }

    #[test]
    fn the_keys_are_left_to_a_dialog_over_the_window_and_off_in_the_mini_player() {
        let mut app = app(2);
        press(&mut app, 1, Press::Toggle);
        assert_eq!(bound(&app, false), (true, true));
        assert_eq!(bound(&app, true), (false, false));
        app_send(&mut app, AppMessage::Mini(mini::Message::Toggled));
        assert_eq!(bound(&app, false), (false, false));
    }

    #[test]
    fn a_phone_selects_with_taps_and_plays_nothing_until_it_is_left() {
        let mut app = app(4);
        send(&mut app, Message::SelectPressed(in_library(2)));
        assert!(app.selection.picking(LIBRARY));
        press(&mut app, 3, PLAIN);
        press(&mut app, 2, PLAIN);
        assert_eq!(about(&app, 3), [3]);
        // With none left it still selects: the next tap plays nothing.
        press(&mut app, 3, PLAIN);
        assert_eq!(app.selection.shown(LIBRARY), 0);
        press(&mut app, 1, PLAIN);
        assert!(app.queue.is_empty());
        assert_eq!(app.selection.shown(LIBRARY), 1);

        send(&mut app, Message::Left(LIBRARY));
        assert_eq!(app.selection.shown(LIBRARY), 0);
        press(&mut app, 1, PLAIN);
        assert_eq!(app.queue.current().unwrap().track_id, 1);
    }

    #[test]
    fn what_the_selected_songs_differ_in_shows_as_that_and_choosing_sets_them_all() {
        let mut app = app(3);
        let favour = |tracks: Vec<i64>| {
            AppMessage::Opinions(opinions::Message::FavouriteChosen {
                tracks,
                favourite: true,
            })
        };
        let rate = |tracks: Vec<i64>, stars| {
            AppMessage::Opinions(opinions::Message::RatingChosen {
                tracks,
                rating: Rating::of(stars),
            })
        };
        send(&mut app, Message::AllPressed);
        let of = |app: &Model| About::of(app, in_library(1));
        assert_eq!((of(&app).favourites, of(&app).rating), (Of::None, Some(None)));
        app_send(&mut app, favour(vec![2]));
        app_send(&mut app, rate(vec![3], 4));
        assert_eq!((of(&app).favourites, of(&app).rating), (Of::Some, None));

        let songs = of(&app).songs.to_vec();
        app_send(&mut app, favour(songs.clone()));
        app_send(&mut app, rate(songs, 2));
        assert_eq!((of(&app).favourites, of(&app).rating), (Of::All, Some(Rating::of(2))));
    }

    #[test]
    fn everything_done_to_several_is_done_in_the_order_they_show_in() {
        let mut app = app(5);
        press(&mut app, 5, PLAIN);
        for track in [4, 1, 3] {
            press(&mut app, track, Press::Toggle);
        }
        let about = About::of(&app, in_library(3));
        let tracks = about.playable.to_vec();
        app_send(&mut app, AppMessage::PlayNextPressed(tracks.clone()));
        let queued = |app: &Model| -> Vec<i64> {
            app.queue.entries().iter().map(|entry| entry.track_id).collect()
        };
        assert_eq!(queued(&app), [1, 2, 3, 4, 5, 1, 3, 4]);
        app_send(&mut app, AppMessage::AddToQueuePressed(tracks.clone()));
        assert_eq!(queued(&app), [1, 2, 3, 4, 5, 1, 3, 4, 1, 3, 4]);
        let adding = app_send(
            &mut app,
            AppMessage::AddToPlaylistPressed {
                playlist: 7,
                tracks: tracks.clone(),
            },
        );
        assert!(adding.contains(&Effect::Library(LibraryCommand::AddToPlaylist {
            playlist: 7,
            tracks,
        })));
        app_send(&mut app, AppMessage::NewPlaylistPressed(about.songs.to_vec()));
        assert_eq!(
            app.playlists.prompt.as_ref().map(|prompt| &prompt.purpose),
            Some(&playlists::Purpose::Create(vec![1, 3, 4]))
        );
        app.playlists.prompt = None;

        if tag_editor::OFFERED {
            let reading = send(&mut app, Message::EditTagsPressed(about.editable.to_vec()));
            let paths = reading.into_iter().find_map(|effect| match effect {
                Effect::InspectTags(reading) => Some(reading.paths),
                _ => None,
            });
            let wanted = [1, 3, 4].map(|id| PathBuf::from(format!("/music/{id}.flac")));
            assert_eq!(paths.as_deref(), Some(&wanted[..]));
        }
    }

    #[test]
    fn deleted_files_are_not_selected_when_they_are_back() {
        let mut app = app(3);
        send(&mut app, Message::AllPressed);
        assert_eq!(app.selection.shown(LIBRARY), 3);
        app_send(&mut app, AppMessage::FilesDeleted(vec![1, 2]));
        assert_eq!(about(&app, 3), [3]);
        let back = LibraryEvent::Changed(vec![track(1), track(2)]);
        app_send(&mut app, AppMessage::LibraryEvent(back));
        assert_eq!(about(&app, 3), [3]);
    }

    #[test]
    fn the_keys_leave_what_the_user_bound_alone() {
        let mut keybinds = keybinds::Keybinds::default();
        assert!(!taken(&keybinds, ALL_KEY));
        assert!(!taken(&keybinds, ESCAPE_KEY));
        let own = Keystroke::parse_with(ALL_KEY, APPLE).unwrap();
        keybinds.bind(keybinds::Action::Shuffle, Some(own));
        assert!(taken(&keybinds, ALL_KEY));
    }

    /// `cargo test --release --lib scale_of_a_selection -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement, not a check"]
    fn scale_of_a_selection_at_50_000_rows() {
        let mut app = app(50_000);
        let timed = |what: &str, app: &mut Model, run: &dyn Fn(&mut Model)| {
            let started = std::time::Instant::now();
            run(app);
            println!("{what}: {:?}", started.elapsed());
        };
        let row = |app: &Model, row| app.listed_track(Listing::Library, row).unwrap().id;
        let (first, last) = (row(&app, 0), row(&app, 49_999));
        timed("the first row", &mut app, &|app| {
            press(app, first, Press::Toggle);
        });
        timed("a range over them all", &mut app, &|app| {
            press(app, last, RANGE);
        });
        assert_eq!(app.selection.shown(LIBRARY), 50_000);
        timed("an update that changes none of it", &mut app, &|app| {
            app_send(app, AppMessage::PromptCancelled);
        });
        timed("its menu", &mut app, &|app| {
            assert_eq!(about(app, 7).len(), 50_000);
        });
        timed("a favourite, each of them", &mut app, &|app| {
            let message = opinions::Message::FavouriteChosen {
                tracks: (1..=50_000).collect(),
                favourite: true,
            };
            app_send(app, AppMessage::Opinions(message));
        });
        timed("Play Next, all of them", &mut app, &|app| {
            app_send(app, AppMessage::PlayNextPressed((1..=50_000).collect()));
        });
    }
}
