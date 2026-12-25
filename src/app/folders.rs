//! The Folders tab: the library as it lies on the disk, a folder at a
//! time, its folders over its songs. It is worked out of where the
//! library's tracks are, and the disk is never read for it: a folder is
//! there for as long as a song that is there is in it or under it. The
//! folders the library is made of are there whatever they hold.
//!
//! The search narrows what the open folder shows to the songs it finds
//! and the folders that hold one, however deep. What a folder's menu
//! plays or queues is the whole folder, as an album's is.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use nsh_core::prelude::SharedString;

use super::listing::Listing;
use super::{tabs, Effect, Model};
use crate::library::{matching_in_order, Folder as LibraryFolder, Search, Track};

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// The folder is to show; with none, those the library is made of.
    Opened(Option<Arc<Path>>),
    /// The folder the open one is in is to show.
    UpPressed,
    /// The folder is to play from its first song, as the queue, with all
    /// that is under it.
    PlayPressed(Arc<Path>),
    /// The folder's songs are to play right after the current one
    /// (`next`), or after everything queued.
    QueuePressed { folder: Arc<Path>, next: bool },
    /// The folder is to show in the system's file manager.
    ShowPressed(Arc<Path>),
}

/// A folder of the library that has songs, or that the library is made of.
#[derive(Debug, Clone)]
struct Folder {
    path: Arc<Path>,
    /// Where the folder it is in is; none for one the library is made of.
    parent: Option<usize>,
    /// Where the folders in it are, in their order.
    folders: Vec<usize>,
    /// Where in the model's tracks the songs in it are, in their order.
    songs: Vec<usize>,
    /// How many songs are in it and under it.
    held: usize,
}

/// Every folder of the library. One is always after the one it is in.
#[derive(Debug, Clone, Default)]
struct Tree {
    folders: Vec<Folder>,
    /// Where the folder of each path is.
    places: HashMap<Arc<Path>, usize>,
    /// The folders the library is made of, in their order. One that is
    /// inside another is not among them but where it is in that one, so
    /// that every song is found in one place.
    top: Vec<usize>,
}

impl Tree {
    /// The folders `library` is made of, and those the tracks that are
    /// there are in.
    fn of(tracks: &[Track], library: &[LibraryFolder]) -> Self {
        let mut tree = Self::default();
        for LibraryFolder { path, .. } in library {
            let inside = library
                .iter()
                .any(|outer| outer.path != *path && path.starts_with(&outer.path));
            if !inside && !tree.places.contains_key(path.as_path()) {
                let place = tree.add(path, None);
                tree.top.push(place);
            }
        }

        // The tracks of a folder mostly follow one another.
        let mut last: Option<(&Path, Option<usize>)> = None;
        for (position, track) in tracks.iter().enumerate() {
            let Some(directory) = track.path.parent().filter(|_| track.present) else {
                continue;
            };
            let place = match last {
                Some((before, place)) if before == directory => place,
                _ => tree.place(directory),
            };
            last = Some((directory, place));
            if let Some(place) = place {
                tree.folders[place].songs.push(position);
            }
        }

        for place in (0..tree.folders.len()).rev() {
            let mut folders = std::mem::take(&mut tree.folders[place].folders);
            folders.sort_unstable_by(|&left, &right| tree.compare(left, right));
            let folder = &mut tree.folders[place];
            folder.folders = folders;
            folder
                .songs
                .sort_unstable_by(|&left, &right| compare_files(&tracks[left], &tracks[right]));
            folder.held += folder.songs.len();
            let (held, parent) = (folder.held, folder.parent);
            if let Some(parent) = parent {
                tree.folders[parent].held += held;
            }
        }
        let mut top = std::mem::take(&mut tree.top);
        top.sort_unstable_by(|&left, &right| tree.compare(left, right));
        tree.top = top;
        tree
    }

    fn add(&mut self, path: &Path, parent: Option<usize>) -> usize {
        let place = self.folders.len();
        let path: Arc<Path> = path.into();
        self.places.insert(path.clone(), place);
        self.folders.push(Folder {
            path,
            parent,
            folders: Vec::new(),
            songs: Vec::new(),
            held: 0,
        });
        if let Some(parent) = parent {
            self.folders[parent].folders.push(place);
        }
        place
    }

    /// Where the folder at `directory` is, made with those it is in if it
    /// is new; none when it is in no folder of the library.
    fn place(&mut self, directory: &Path) -> Option<usize> {
        let mut new = Vec::new();
        let known = directory.ancestors().find_map(|folder| {
            let known = self.places.get(folder).copied();
            if known.is_none() {
                new.push(folder);
            }
            known
        })?;
        Some(
            new.into_iter()
                .rev()
                .fold(known, |parent, folder| self.add(folder, Some(parent))),
        )
    }

    /// By name; the paths tell two of one name apart.
    fn compare(&self, left: usize, right: usize) -> Ordering {
        let (left, right) = (&self.folders[left].path, &self.folders[right].path);
        natural(&name(left), &name(right)).then_with(|| left.cmp(right))
    }

    /// What tells the library folder at `path` from the others of its name:
    /// the nearest folder it is in that is called otherwise than theirs.
    /// None when no other has its name.
    fn apart(&self, path: &Path) -> Option<String> {
        let called = |path: &Path| name(path).to_lowercase();
        let own = called(path);
        let namesakes: Vec<&Path> = self
            .top
            .iter()
            .map(|&folder| &*self.folders[folder].path)
            .filter(|&other| other != path && called(other) == own)
            .collect();
        if namesakes.is_empty() {
            return None;
        }
        let nearest = path.ancestors().enumerate().skip(1).find(|(up, folder)| {
            let differs = |other: &&Path| {
                let above = other.ancestors().nth(*up);
                above.is_none_or(|above| called(above) != called(folder))
            };
            namesakes.iter().all(differs)
        });
        // Each differs from another at another height: the whole of it.
        let told = nearest.map(|(_, folder)| name(folder).into_owned());
        Some(told.unwrap_or_else(|| path.to_string_lossy().into_owned()))
    }

    fn get(&self, path: &Path) -> Option<&Folder> {
        self.places.get(path).map(|&place| &self.folders[place])
    }

    /// The folders in `folder`, or those the library is made of.
    fn folders_in(&self, folder: Option<&Path>) -> &[usize] {
        match folder {
            Some(path) => self.get(path).map_or(&[], |folder| &folder.folders),
            None => &self.top,
        }
    }

    /// Where in the model's tracks the songs of the folder at `path` are,
    /// in the order they are shown one folder after another: those of the
    /// folders in it, each whole, then its own.
    fn below(&self, path: &Path) -> Vec<usize> {
        let mut below = Vec::new();
        let mut left: Vec<usize> = self.places.get(path).copied().into_iter().collect();
        // From the last song to the first, without recursion: folders go
        // as deep as a path is long.
        while let Some(place) = left.pop() {
            let folder = &self.folders[place];
            below.extend(folder.songs.iter().rev());
            left.extend(&folder.folders);
        }
        below.reverse();
        below
    }

    /// Whether `found` holds for a song in the folder at `place` or under
    /// it.
    fn any(&self, place: usize, found: impl Fn(usize) -> bool) -> bool {
        let mut left = vec![place];
        while let Some(place) = left.pop() {
            let folder = &self.folders[place];
            if folder.songs.iter().any(|&song| found(song)) {
                return true;
            }
            left.extend(&folder.folders);
        }
        false
    }
}

/// What the folder at `path` is called: a drive, which has no name, as it
/// is written.
fn name(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy()
}

/// The order of two files of one folder: by name, and only then by
/// extension, so that "Song" is before "Song 2".
fn compare_files(left: &Track, right: &Track) -> Ordering {
    fn stem(track: &Track) -> std::borrow::Cow<'_, str> {
        track.path.file_stem().unwrap_or_default().to_string_lossy()
    }
    natural(&stem(left), &stem(right))
    .then_with(|| left.path.cmp(&right.path))
}

/// The order a person puts names in: whatever their case, and the numbers
/// in them by how much they are, so that 2 is before 10.
fn natural(left: &str, right: &str) -> Ordering {
    /// The number `text` starts with, less the zeros before it, and what
    /// is after it.
    fn number(text: &str) -> (&str, &str) {
        let end = text
            .find(|letter: char| !letter.is_ascii_digit())
            .unwrap_or(text.len());
        let (digits, rest) = text.split_at(end);
        (digits.trim_start_matches('0'), rest)
    }

    let (mut left_rest, mut right_rest) = (left, right);
    loop {
        let (mut left_letters, mut right_letters) = (left_rest.chars(), right_rest.chars());
        let order = match (left_letters.next(), right_letters.next()) {
            // The same but for case, or the zeros before a number.
            (None, None) => return left.cmp(right),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(one), Some(other)) if one.is_ascii_digit() && other.is_ascii_digit() => {
                let (one, other);
                (one, left_rest) = number(left_rest);
                (other, right_rest) = number(right_rest);
                one.len().cmp(&other.len()).then_with(|| one.cmp(other))
            }
            (Some(one), Some(other)) => {
                (left_rest, right_rest) = (left_letters.as_str(), right_letters.as_str());
                one.to_lowercase().cmp(other.to_lowercase())
            }
        };
        if order.is_ne() {
            return order;
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    /// The library's folders; none while behind the library. Worked out
    /// when the tab shows, and kept until the library changes.
    tree: Option<Tree>,
    /// The folder that shows; none while those the library is made of do.
    open: Option<Arc<Path>>,
    /// Where in the tree the folders shown over the songs are.
    shown: Vec<usize>,
}

impl State {
    /// The library's tracks or its folders are others.
    pub(super) fn library_changed(&mut self) {
        self.tree = None;
        self.shown = Vec::new();
    }

    /// How many folders are shown, over the songs.
    pub(super) fn shown(&self) -> usize {
        self.shown.len()
    }
}

/// The tree, worked out when it is behind.
fn up_to_date<'a>(
    tree: &'a mut Option<Tree>,
    tracks: &[Track],
    library: &[LibraryFolder],
) -> &'a Tree {
    tree.get_or_insert_with(|| Tree::of(tracks, library))
}

/// What a row of a folder shows.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Row {
    pub(super) path: Arc<Path>,
    pub(super) name: SharedString,
    /// How many songs are in it and under it.
    pub(super) songs: usize,
    /// Where it is, for one the library is made of: two may have one name.
    pub(super) whole: Option<SharedString>,
    /// It is not there now: on a drive that is unplugged, or deleted.
    pub(super) missing: bool,
}

/// The folder shown in row `row` of the tab's list; none for a song's.
pub(super) fn row(model: &Model, row: usize) -> Option<Row> {
    let state = &model.folder_tab;
    let folder = &state.tree.as_ref()?.folders[*state.shown.get(row)?];
    let of_library = library_folder(model, &folder.path).filter(|_| folder.parent.is_none());
    Some(Row {
        path: folder.path.clone(),
        name: name(&folder.path).into_owned().into(),
        songs: folder.held,
        whole: of_library.map(|_| folder.path.to_string_lossy().into_owned().into()),
        missing: of_library.is_some_and(|folder| !folder.available),
    })
}

fn library_folder<'a>(model: &'a Model, path: &Path) -> Option<&'a LibraryFolder> {
    model.folders.iter().find(|folder| folder.path == path)
}

/// "12 songs".
pub(super) fn songs_said(songs: usize) -> String {
    match songs {
        1 => "1 song".to_owned(),
        songs => format!("{songs} songs"),
    }
}

/// A folder on the way to the open one.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Step {
    pub(super) path: Arc<Path>,
    pub(super) name: SharedString,
    pub(super) songs: usize,
}

/// The folders from the library's to the open one, which is the last; none
/// while those the library is made of show.
pub(super) fn trail(model: &Model) -> Vec<Step> {
    let state = &model.folder_tab;
    let Some((tree, open)) = state.tree.as_ref().zip(state.open.as_ref()) else {
        return Vec::new();
    };
    let mut steps = Vec::new();
    let mut folder = tree.get(open);
    while let Some(Folder {
        path, parent, held, ..
    }) = folder
    {
        let called = name(path);
        let whereabouts = if parent.is_none() {
            tree.apart(path)
        } else {
            None
        };
        let name = match whereabouts {
            Some(whereabouts) => format!("{called} \u{2014} {whereabouts}"),
            None => called.into_owned(),
        };
        steps.push(Step {
            path: path.clone(),
            name: name.into(),
            songs: *held,
        });
        folder = parent.map(|parent| &tree.folders[parent]);
    }
    steps.reverse();
    steps
}

/// What the tab says in place of rows, while it has none.
pub(super) fn notice(model: &Model) -> Option<&'static str> {
    let state = &model.folder_tab;
    if state.shown() > 0 || !model.rows(Listing::Folder).is_empty() {
        return None;
    }
    let missing = state
        .open
        .as_ref()
        .and_then(|open| library_folder(model, open))
        .is_some_and(|folder| !folder.available);
    Some(if model.folders.is_empty() {
        "No folders in the library yet. Add one in Settings, under Library."
    } else if missing {
        "This folder is not there now. Its songs are back once it is."
    } else if !model.search_query.trim().is_empty() {
        "Nothing in here matches the search."
    } else {
        "No songs in this folder yet."
    })
}

/// Brings what the tab shows up to date: before its rows are read
/// ([`rows`]). A folder that is gone gives way to the nearest it was in
/// that is left.
pub(super) fn refresh(model: &mut Model) {
    let state = &mut model.folder_tab;
    let tree = up_to_date(&mut state.tree, &model.tracks, &model.folders);
    if let Some(open) = &state.open
        && !tree.places.contains_key(open)
    {
        state.open = open
            .ancestors()
            .find_map(|folder| tree.get(folder))
            .map(|folder| folder.path.clone());
    }
    let folders = tree.folders_in(state.open.as_deref());
    let search = Search::of(&model.search_query);
    state.shown = if matches!(search, Search::Everything) {
        folders.to_vec()
    } else {
        let found = |song: usize| search.finds(&model.tracks[song]);
        folders
            .iter()
            .copied()
            .filter(|&folder| tree.any(folder, found))
            .collect()
    };
}

/// Where in the model's tracks the songs of the open folder that the
/// search finds are, in their order.
pub(super) fn rows(model: &Model) -> Vec<usize> {
    let state = &model.folder_tab;
    let open = state.open.as_ref().zip(state.tree.as_ref());
    let Some(folder) = open.and_then(|(open, tree)| tree.get(open)) else {
        return Vec::new();
    };
    matching_in_order(
        &model.tracks,
        folder.songs.iter().copied(),
        &model.search_query,
    )
}

/// The workspace's tabs changed: closed, the tab forgets where it was.
pub(super) fn tabs_changed(model: &mut Model) {
    if model.folder_tab.open.is_some() && !model.tabs.is_open(tabs::Kind::Folders) {
        model.folder_tab.open = None;
        model.mark_stale(Listing::Folder);
    }
}

/// The ids of the songs in the folder at `path` and under it, as they are
/// shown.
fn songs(model: &mut Model, path: &Path) -> Vec<i64> {
    up_to_date(&mut model.folder_tab.tree, &model.tracks, &model.folders)
        .below(path)
        .into_iter()
        .map(|position| model.tracks[position].id)
        .collect()
}

/// Shows `folder`, from its top; on the way up, where the folder that was
/// left is.
fn open(model: &mut Model, folder: Option<Arc<Path>>) -> Vec<Effect> {
    let left = std::mem::replace(&mut model.folder_tab.open, folder);
    model.rebuild_listing(Listing::Folder);
    let state = &model.folder_tab;
    let from = left.zip(state.tree.as_ref()).and_then(|(left, tree)| {
        state
            .shown
            .iter()
            .position(|&folder| left.starts_with(&tree.folders[folder].path))
    });
    vec![match from {
        Some(row) => Effect::ScrollToRow(Listing::Folder, row),
        None => Effect::ScrollToTop(Listing::Folder),
    }]
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::Opened(folder) => return open(model, folder),
        Message::UpPressed => {
            // The one before the last on the way.
            let trail = trail(model);
            let above = trail.iter().rev().nth(1).map(|step| step.path.clone());
            return open(model, above);
        }
        Message::PlayPressed(folder) => {
            let listed = songs(model, &folder);
            if let Some(&first) = listed.first() {
                return model.play_listed(listed, first);
            }
        }
        Message::QueuePressed { folder, next } => {
            let listed = songs(model, &folder);
            model.enqueue(listed, next);
        }
        Message::ShowPressed(folder) => {
            return vec![Effect::ShowInFolder(folder.to_path_buf())];
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::app::{update as app_update, Message as AppMessage};
    use crate::library::{test_library, test_track, LibraryEvent};

    fn folder(id: i64, path: &str) -> LibraryFolder {
        LibraryFolder {
            id,
            path: PathBuf::from(path),
            available: true,
        }
    }

    fn songs_at(paths: &[&str]) -> Vec<Track> {
        let track = |(at, path): (usize, &&str)| test_track(at as i64 + 1, path.into(), None);
        paths.iter().enumerate().map(track).collect()
    }

    fn told(app: &mut Model, event: LibraryEvent) {
        let _ = app_update(app, AppMessage::LibraryEvent(event));
    }

    /// The Folders tab over a library of `folders`, of the songs at
    /// `paths`, whose ids count from 1.
    fn app(folders: &[&str], paths: &[&str]) -> Model {
        let mut app = Model::default();
        let folders = (1..).zip(folders).map(|(id, path)| folder(id, path));
        told(&mut app, LibraryEvent::Folders(folders.collect()));
        told(&mut app, LibraryEvent::Loaded(songs_at(paths)));
        let show = tabs::Message::Open(tabs::Kind::Folders);
        let _ = app_update(&mut app, AppMessage::Tabs(show));
        app
    }

    fn press(app: &mut Model, message: Message) -> Vec<Effect> {
        app_update(app, AppMessage::Folders(message))
    }

    fn go(app: &mut Model, path: &str) -> Vec<Effect> {
        press(app, Message::Opened(Some(Path::new(path).into())))
    }

    fn search(app: &mut Model, typed: &str) {
        let _ = app_update(app, AppMessage::SearchChanged(typed.to_owned()));
    }

    /// What the tab lists, a line each: a folder's name with a slash, how
    /// many songs it holds after it; a song's file name.
    fn listed(app: &Model) -> Vec<String> {
        let count = app.folder_tab.shown() + app.rows(Listing::Folder).len();
        (0..count)
            .map(|at| match row(app, at) {
                Some(folder) => {
                    assert!(app.listed_track(Listing::Folder, at).is_none());
                    format!("{}/ {}", folder.name, folder.songs)
                }
                None => {
                    let track = app.listed_track(Listing::Folder, at).unwrap();
                    track.path.file_name().unwrap().to_string_lossy().into_owned()
                }
            })
            .collect()
    }

    fn at(app: &Model) -> Vec<String> {
        trail(app).iter().map(|step| step.name.to_string()).collect()
    }

    fn queued(app: &Model) -> Vec<i64> {
        app.queue.entries().iter().map(|entry| entry.track_id).collect()
    }

    /// Two discs and a loose song in a folder, beside a folder with one.
    const NESTED: [&str; 7] = [
        "/music/Set/Disc 10/1.flac",
        "/music/Set/Disc 2/10 Last.flac",
        "/music/Set/Disc 2/2 Middle.flac",
        "/music/Set/loose.flac",
        "/music/Set/Disc 2/1 First.flac",
        "/music/Other/one.flac",
        "/music/top.flac",
    ];

    #[test]
    fn names_are_in_the_order_a_person_puts_them_in() {
        let ordered = [
            "", "01", "1", "2 b", "10 a", "010 b", "a", "a 2", "a 10", "A 10 b", "b1", "b1c2",
            "b1c10", "b02", "Z", "\u{e9}",
        ];
        for (at, left) in ordered.iter().enumerate() {
            for (other, right) in ordered.iter().enumerate() {
                assert_eq!(natural(left, right), at.cmp(&other), "{left:?} {right:?}");
            }
        }
        // Longer than any number a computer counts in.
        let (less, more) = ("9".repeat(60), format!("1{}", "0".repeat(60)));
        assert_eq!(natural(&less, &more), Ordering::Less);
        assert_eq!(natural("A", "a"), "A".cmp("a"));
    }

    #[test]
    fn a_folder_lists_its_folders_then_its_songs_and_counts_what_is_under_them() {
        let mut app = app(&["/music"], &NESTED);
        assert_eq!(listed(&app), ["music/ 7"]);
        assert_eq!(at(&app), [""; 0]);

        let _ = go(&mut app, "/music");
        assert_eq!(listed(&app), ["Other/ 1", "Set/ 5", "top.flac"]);
        let _ = go(&mut app, "/music/Set");
        assert_eq!(listed(&app), ["Disc 2/ 3", "Disc 10/ 1", "loose.flac"]);
        let _ = go(&mut app, "/music/Set/Disc 2");
        assert_eq!(listed(&app), ["1 First.flac", "2 Middle.flac", "10 Last.flac"]);
        assert_eq!(at(&app), ["music", "Set", "Disc 2"]);
    }

    #[test]
    fn a_song_is_before_the_one_its_name_begins() {
        let mut app = app(&["/m"], &["/m/Song 2.flac", "/m/Song.mp3", "/m/Song.flac"]);
        let _ = go(&mut app, "/m");
        assert_eq!(listed(&app), ["Song.flac", "Song.mp3", "Song 2.flac"]);
    }

    #[test]
    fn a_folder_plays_and_is_queued_with_all_under_it_in_the_order_shown() {
        let mut app = app(&["/music"], &NESTED);
        let set: Arc<Path> = Path::new("/music/Set").into();
        let _ = press(&mut app, Message::PlayPressed(set.clone()));
        assert_eq!(queued(&app), [5, 3, 2, 1, 4]);
        assert_eq!(app.current_track().unwrap().id, 5);

        let other: Arc<Path> = Path::new("/music/Other").into();
        let next = |folder: &Arc<Path>, next| Message::QueuePressed {
            folder: folder.clone(),
            next,
        };
        let _ = press(&mut app, next(&other, false));
        assert_eq!(queued(&app), [5, 3, 2, 1, 4, 6]);
        let _ = press(&mut app, next(&set, true));
        assert_eq!(queued(&app), [5, 5, 3, 2, 1, 4, 3, 2, 1, 4, 6]);

        // One that is not there plays nothing and leaves what does.
        let gone = Message::PlayPressed(Path::new("/music/gone").into());
        assert!(press(&mut app, gone).is_empty());
        assert_eq!(app.current_track().unwrap().id, 5);
    }

    #[test]
    fn a_pressed_song_plays_with_the_songs_of_its_folder_as_the_queue() {
        let mut app = app(&["/music"], &NESTED);
        let _ = go(&mut app, "/music/Set/Disc 2");
        let _ = app_update(&mut app, AppMessage::TrackPressed(Listing::Folder, 3));
        assert_eq!(queued(&app), [5, 3, 2]);
        assert_eq!(app.current_track().unwrap().id, 3);

        // The folders beside a song are not part of what it plays with.
        let _ = go(&mut app, "/music/Set");
        let _ = app_update(&mut app, AppMessage::TrackPressed(Listing::Folder, 4));
        assert_eq!(queued(&app), [4]);
    }

    #[test]
    fn the_way_up_leads_to_the_row_of_the_folder_that_was_left() {
        let mut app = app(&["/music"], &NESTED);
        let top = Effect::ScrollToTop(Listing::Folder);
        assert!(go(&mut app, "/music/Set/Disc 10").contains(&top));

        let up = press(&mut app, Message::UpPressed);
        assert!(up.contains(&Effect::ScrollToRow(Listing::Folder, 1)));
        assert_eq!(at(&app), ["music", "Set"]);
        let _ = go(&mut app, "/music/Set/Disc 10");
        // Two up at once: the folder it was somewhere under.
        let up = go(&mut app, "/music");
        assert!(up.contains(&Effect::ScrollToRow(Listing::Folder, 1)));

        let _ = press(&mut app, Message::UpPressed);
        assert_eq!(listed(&app), ["music/ 7"]);
        let _ = press(&mut app, Message::UpPressed);
        assert_eq!(listed(&app), ["music/ 7"]);
    }

    #[test]
    fn library_folders_of_one_name_are_told_apart_by_where_they_are() {
        let paths = ["/b/Music/x.flac", "/a/Music/y.flac", "/a/Music/z.flac", "/c/Jazz/j.flac"];
        let mut app = app(&["/b/Music", "/c/Jazz", "/a/Music"], &paths);
        assert_eq!(listed(&app), ["Jazz/ 1", "Music/ 2", "Music/ 1"]);
        let whole = |at| row(&app, at).unwrap().whole.unwrap().to_string();
        assert_eq!((whole(1), whole(2)), ("/a/Music".into(), "/b/Music".into()));

        let _ = go(&mut app, "/b/Music");
        assert_eq!(listed(&app), ["x.flac"]);
        assert_eq!(at(&app), ["Music \u{2014} b"]);
        let _ = go(&mut app, "/c/Jazz");
        assert_eq!(at(&app), ["Jazz"]);

        // By the nearest folder that tells them apart; or by all of it.
        let three = ["/x/in/Music", "/y/in/music", "/x/out/Music"];
        let tree = |folders: &[&str]| {
            let folders = (1..).zip(folders).map(|(id, path)| folder(id, path));
            Tree::of(&[], &folders.collect::<Vec<_>>())
        };
        let apart = |folders: &[&str]| tree(folders).apart(Path::new(folders[0]));
        assert_eq!(apart(&three[..2]).as_deref(), Some("x"));
        assert_eq!(apart(&three).as_deref(), Some("/x/in/Music"));
        assert_eq!(apart(&["/Music", "/a/Music"]).as_deref(), Some("/"));
    }

    #[test]
    fn a_library_folder_inside_another_is_listed_where_it_is_and_once() {
        let mut paths = songs_at(&["/music/a.flac", "/music/in/deep/b.flac", "/musical/c.flac"]);
        // Scanned as part of the inner folder.
        paths[1].folder_id = Some(2);
        paths[1].relative_path = PathBuf::from("b.flac");
        let mut app = app(&["/music/in/deep", "/music", "/musical"], &[]);
        told(&mut app, LibraryEvent::Loaded(paths));
        assert_eq!(listed(&app), ["music/ 2", "musical/ 1"]);
        let _ = go(&mut app, "/music/in/deep");
        assert_eq!(listed(&app), ["b.flac"]);
        assert_eq!(at(&app), ["music", "in", "deep"]);
    }

    #[test]
    fn an_empty_library_and_an_empty_folder_say_so() {
        let mut app = app(&[], &[]);
        assert!(notice(&app).unwrap().starts_with("No folders in the library"));

        told(&mut app, LibraryEvent::Folders(vec![folder(1, "/music")]));
        assert_eq!(listed(&app), ["music/ 0"]);
        assert_eq!(notice(&app), None);
        let _ = go(&mut app, "/music");
        assert_eq!(notice(&app), Some("No songs in this folder yet."));

        // On a drive that is unplugged.
        let mut unplugged = folder(1, "/music");
        unplugged.available = false;
        told(&mut app, LibraryEvent::Folders(vec![unplugged]));
        assert!(notice(&app).unwrap().starts_with("This folder is not there"));
        let _ = press(&mut app, Message::UpPressed);
        assert!(row(&app, 0).unwrap().missing);
    }

    #[test]
    fn songs_that_are_absent_or_of_no_library_folder_are_not_there() {
        let paths = ["/music/a/1.flac", "/music/b/2.flac", "/elsewhere/3.flac"];
        let mut app = app(&["/music"], &paths);
        let mut gone = app.tracks[1].clone();
        gone.present = false;
        told(&mut app, LibraryEvent::Changed(vec![gone]));
        assert_eq!(listed(&app), ["music/ 1"]);
        let _ = go(&mut app, "/music");
        assert_eq!(listed(&app), ["a/ 1"]);
        let _ = press(&mut app, Message::PlayPressed(Path::new("/music").into()));
        assert_eq!(queued(&app), [1]);
    }

    #[test]
    fn a_folder_that_vanishes_while_open_gives_way_to_the_nearest_left() {
        let mut app = app(&["/music"], &NESTED);
        let _ = go(&mut app, "/music/Set/Disc 10");
        let mut gone = app.tracks[0].clone();
        gone.present = false;
        told(&mut app, LibraryEvent::Changed(vec![gone.clone()]));
        assert_eq!(at(&app), ["music", "Set"]);
        assert_eq!(listed(&app), ["Disc 2/ 3", "loose.flac"]);

        // A song that moves takes its folder along.
        let _ = go(&mut app, "/music/Other");
        let mut moved = app.tracks[5].clone();
        moved.path = PathBuf::from("/music/New/one.flac");
        told(&mut app, LibraryEvent::Changed(vec![moved]));
        assert_eq!(listed(&app), ["New/ 1", "Set/ 4", "top.flac"]);

        // The whole library folder is taken out.
        told(&mut app, LibraryEvent::Folders(Vec::new()));
        assert_eq!(at(&app), [""; 0]);
        assert_eq!(listed(&app), [""; 0]);
    }

    #[test]
    fn a_folder_stays_open_when_the_library_takes_up_one_around_it() {
        let mut app = app(&["/home/music"], &["/home/music/a/1.flac"]);
        let _ = go(&mut app, "/home/music/a");
        told(&mut app, LibraryEvent::Folders(vec![folder(2, "/home")]));
        assert_eq!(at(&app), ["home", "music", "a"]);
        assert_eq!(listed(&app), ["1.flac"]);
    }

    #[test]
    fn the_search_narrows_what_shows_to_what_it_finds_and_not_what_a_folder_plays() {
        let mut app = app(&["/music", "/empty"], &NESTED);
        let _ = go(&mut app, "/music");
        search(&mut app, "middle");
        assert_eq!(listed(&app), ["Set/ 5"]);
        let _ = go(&mut app, "/music/Set");
        assert_eq!(listed(&app), ["Disc 2/ 3"]);
        let _ = press(&mut app, Message::PlayPressed(Path::new("/music/Set").into()));
        assert_eq!(queued(&app).len(), 5);

        // A pressed song plays with what is shown, as in the other lists.
        let _ = go(&mut app, "/music/Set/Disc 2");
        assert_eq!(listed(&app), ["2 Middle.flac"]);
        let _ = app_update(&mut app, AppMessage::TrackPressed(Listing::Folder, 3));
        assert_eq!(queued(&app), [3]);

        let _ = go(&mut app, "/music/Other");
        assert_eq!(notice(&app), Some("Nothing in here matches the search."));
        search(&mut app, "  ");
        assert_eq!(listed(&app), ["one.flac"]);
        let _ = press(&mut app, Message::Opened(None));
        assert_eq!(listed(&app), ["empty/ 0", "music/ 7"]);
    }

    #[test]
    fn the_folders_are_worked_out_when_the_tab_shows_and_kept_until_the_library_changes() {
        let mut app = app(&["/music"], &NESTED);
        let _ = go(&mut app, "/music/Set");
        let tabs = |message| AppMessage::Tabs(message);
        // The tab beside it, over it.
        let _ = app_update(&mut app, tabs(tabs::Message::Open(tabs::Kind::Visualizer)));
        let _ = app_update(&mut app, tabs(tabs::Message::Open(tabs::Kind::Folders)));
        search(&mut app, "loose");
        assert!(app.folder_tab.tree.is_some());
        assert_eq!(listed(&app), ["loose.flac"]);
        search(&mut app, "");

        // Behind and not shown, it waits.
        let _ = app_update(&mut app, tabs(tabs::Message::Open(tabs::Kind::Visualizer)));
        let mut gone = app.tracks[3].clone();
        gone.present = false;
        told(&mut app, LibraryEvent::Changed(vec![gone]));
        assert!(app.folder_tab.tree.is_none());
        let _ = app_update(&mut app, tabs(tabs::Message::Open(tabs::Kind::Folders)));
        assert_eq!(listed(&app), ["Disc 2/ 3", "Disc 10/ 1"]);

        // Closed, it starts over.
        let _ = app_update(&mut app, tabs(tabs::Message::Close(tabs::Kind::Folders)));
        let _ = app_update(&mut app, tabs(tabs::Message::Open(tabs::Kind::Folders)));
        assert_eq!(listed(&app), ["music/ 6"]);
    }

    /// Only there does a backslash part folders: here it is of a name.
    #[test]
    #[cfg(windows)]
    fn a_path_is_parted_at_either_separator() {
        let paths = [r"C:\Music\Set\2.flac", r"C:\Music\Set/In\1.flac", r"D:\3.flac"];
        let mut app = app(&[r"C:\Music", r"D:\"], &paths);
        assert_eq!(listed(&app), [r"D:\/ 1", "Music/ 2"]);
        let _ = go(&mut app, r"C:\Music\Set");
        assert_eq!(listed(&app), ["In/ 1", "2.flac"]);
        assert_eq!(at(&app), ["Music", "Set"]);
    }

    #[test]
    #[cfg(not(windows))]
    fn a_backslash_is_part_of_a_name() {
        let mut app = app(&["/music"], &[r"/music/a\b/1.flac"]);
        let _ = go(&mut app, "/music");
        assert_eq!(listed(&app), [r"a\b/ 1"]);
    }

    #[test]
    fn folders_as_deep_as_a_path_can_be_are_walked() {
        let deep = format!("/music/{}1.flac", "d/".repeat(2_000));
        let mut app = app(&["/music"], &[&deep]);
        let _ = press(&mut app, Message::PlayPressed(Path::new("/music").into()));
        assert_eq!(queued(&app), [1]);
    }

    /// How long the tab takes over a library of 50,000 tracks in deep
    /// folders: `cargo test --lib scale -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn scale_of_the_folders_at_50_000_tracks() {
        use std::time::Instant;

        let mut tracks = test_library(50_000);
        for (at, track) in tracks.iter_mut().enumerate() {
            let deep = format!("{}/{}/{}/{}", at % 10, at % 100, at % 1_000, at % 5_000);
            track.path = Path::new("/music/a/b/c/d").join(deep).join(format!("{at}.flac"));
        }
        let mut app = app(&["/music"], &[]);
        let timed = |what: &str, app: &mut Model, message: AppMessage| {
            let started = Instant::now();
            let _ = app_update(app, message);
            println!("folders: {what}: {:?}", started.elapsed());
        };
        let show = |kind| AppMessage::Tabs(tabs::Message::Open(kind));
        let _ = app_update(&mut app, show(tabs::Kind::Visualizer));
        told(&mut app, LibraryEvent::Loaded(tracks));
        timed("the tab shows", &mut app, show(tabs::Kind::Folders));
        let open = |path: &str| AppMessage::Folders(Message::Opened(Some(Path::new(path).into())));
        timed("a folder opens", &mut app, open("/music/a/b/c/d"));
        assert_eq!(app.folder_tab.shown(), 10);
        let search = |typed: &str| AppMessage::SearchChanged(typed.to_owned());
        timed("a search (and the library's)", &mut app, search("zzzz"));
        timed("search cleared (and the library's)", &mut app, search(""));
        let play = Message::PlayPressed(Path::new("/music").into());
        timed("all of it plays", &mut app, AppMessage::Folders(play));
        assert_eq!(app.queue.entries().len(), 50_000);
    }
}
