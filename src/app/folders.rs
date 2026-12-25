//! The Folders tab: the library as it lies on the disk, a folder at a
//! time, its folders over its songs. It is worked out of where the
//! library's tracks are, and the disk is never read for it: a folder is
//! there for as long as a song that is there is in it or under it. The
//! folders the library is made of are there whatever they hold.
//!
//! The search narrows what the open folder shows to the songs it finds
//! and the folders that hold one, however deep. What a folder's menu
//! plays or queues is the whole folder, as an album's is.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nsh_core::prelude::SharedString;

use super::listing::Listing;
use super::{access, tabs, Effect, Model};
use crate::library::{matching_in_order, Folder as LibraryFolder, Search, Track};

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// The folder is to show; with none, those the library is made of.
    Opened(Option<Arc<Path>>),
    /// The row of the folder was pressed, for the `clicks`th time in a row
    /// at that place: it shows. The second click of a double one, the way
    /// folders are opened elsewhere, lands on what the first brought up
    /// under the pointer, and presses nothing.
    FolderPressed { folder: Arc<Path>, clicks: u32 },
    /// The row of a song was pressed, for the `clicks`th time as a
    /// folder's: it plays, with the songs of the open folder as the queue.
    SongPressed { track: i64, clicks: u32 },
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
            let folders = tree.in_order(&tree.folders[place].folders);
            let folder = &mut tree.folders[place];
            folder.folders = folders;
            // By name, and only then by extension, so that "Song" is
            // before "Song 2".
            folder.songs = in_order(&folder.songs, |song| {
                let path = &tracks[song].path;
                (path.file_stem().unwrap_or_default().to_string_lossy(), path)
            });
            folder.held += folder.songs.len();
            let (held, parent) = (folder.held, folder.parent);
            if let Some(parent) = parent {
                tree.folders[parent].held += held;
            }
        }
        tree.top = tree.in_order(&tree.top);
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

    /// The folders at `places` by name.
    fn in_order(&self, places: &[usize]) -> Vec<usize> {
        in_order(places, |folder| {
            let path = &*self.folders[folder].path;
            (name(path), path)
        })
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
fn name(path: &Path) -> Cow<'_, str> {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy()
}

/// `places` in the order of what `called` says is there: by its name
/// ([`order_key`]), then its path, which tells two of one name apart. The
/// name is worked out once, however many it is compared with.
fn in_order<'a>(
    places: &[usize],
    mut called: impl FnMut(usize) -> (Cow<'a, str>, &'a Path),
) -> Vec<usize> {
    let mut keyed: Vec<_> = places
        .iter()
        .map(|&place| {
            let (name, path) = called(place);
            (order_key(&name), path, place)
        })
        .collect();
    keyed.sort_unstable();
    keyed.into_iter().map(|(.., place)| place).collect()
}

/// What puts names in the order a person does when it is compared:
/// whatever their case, and the numbers in them by how much they are, so
/// that 2 is before 10. A number is written as a digit, which holds its
/// place among the letters, how many digits it has, and those, less the
/// zeros before it: of two, the longer is the greater.
fn order_key(name: &str) -> Vec<u8> {
    let mut key = Vec::with_capacity(name.len() + 2 * size_of::<u32>());
    let mut rest = name;
    while let Some(letter) = rest.chars().next() {
        let end = if letter.is_ascii_digit() {
            let end = rest
                .find(|letter: char| !letter.is_ascii_digit())
                .unwrap_or(rest.len());
            let number = rest[..end].trim_start_matches('0');
            key.push(b'0');
            key.extend((number.len() as u32).to_be_bytes());
            key.extend(number.as_bytes());
            end
        } else {
            for lowered in letter.to_lowercase() {
                key.extend(lowered.encode_utf8(&mut [0; 4]).as_bytes());
            }
            letter.len_utf8()
        };
        rest = &rest[end..];
    }
    key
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

    /// The folder that shows; none while those the library is made of do.
    pub(super) fn opened(&self) -> Option<&Arc<Path>> {
        self.open.as_ref()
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
    /// None for a copy in the app, whose name says that.
    pub(super) whole: Option<SharedString>,
    /// It is not there now: on a drive that is unplugged, or deleted.
    pub(super) missing: bool,
}

/// The folder shown in row `row` of the tab's list; none for a song's.
pub(super) fn row(model: &Model, row: usize) -> Option<Row> {
    let state = &model.folder_tab;
    let folder = &state.tree.as_ref()?.folders[*state.shown.get(row)?];
    let of_library = library_folder(model, &folder.path).filter(|_| folder.parent.is_none());
    let copy = of_library.and_then(|folder| access::copy_name(&folder.path));
    let whole = of_library.filter(|_| copy.is_none());
    Some(Row {
        path: folder.path.clone(),
        songs: folder.held,
        whole: whole.map(|_| folder.path.to_string_lossy().into_owned().into()),
        name: copy.unwrap_or_else(|| name(&folder.path).into_owned()).into(),
        missing: of_library.is_some_and(|folder| !folder.available),
    })
}

fn library_folder<'a>(model: &'a Model, path: &Path) -> Option<&'a LibraryFolder> {
    model.folders.iter().find(|folder| folder.path == path)
}

/// What the menu of a folder offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Entry {
    Play,
    PlayNext,
    AddToQueue,
    /// To show it in the system's file manager, which is said so.
    Show(&'static str),
}

/// The menu of a folder that holds `songs`: nothing to play of one without
/// any, and no showing one that is `missing`, nor any where the system has
/// no file manager to `show` it in. One that offers nothing is no menu.
pub(super) fn menu(songs: usize, missing: bool, show: Option<&'static str>) -> Vec<Entry> {
    let mut entries = Vec::new();
    if songs > 0 {
        entries.extend([Entry::Play, Entry::PlayNext, Entry::AddToQueue]);
    }
    entries.extend(show.filter(|_| !missing).map(Entry::Show));
    entries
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
    /// Where it is, of a folder in a copy from the copy on.
    pub(super) whole: SharedString,
    pub(super) songs: usize,
    /// As a [`Row`]'s.
    pub(super) missing: bool,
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
        let of_library = parent.is_none();
        let copy = if of_library { access::copy_name(path) } else { None };
        let whereabouts = || if of_library { tree.apart(path) } else { None };
        let name = copy.unwrap_or_else(|| match whereabouts() {
            Some(whereabouts) => format!("{called} \u{2014} {whereabouts}"),
            None => called.into_owned(),
        });
        steps.push(Step {
            path: path.clone(),
            whole: path.to_string_lossy().into_owned().into(),
            name: name.into(),
            songs: *held,
            missing: library_folder(model, path).is_some_and(|folder| !folder.available),
        });
        folder = parent.map(|parent| &tree.folders[parent]);
    }
    steps.reverse();
    if let Some((copy, name)) = steps
        .first()
        .filter(|first| access::is_copy(&first.path))
        .map(|first| (first.path.clone(), first.name.clone()))
    {
        for step in &mut steps {
            let mut whole = PathBuf::from(name.as_ref());
            whole.extend(step.path.strip_prefix(&copy).into_iter().flatten());
            step.whole = whole.to_string_lossy().into_owned().into();
        }
    }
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
    state.shown = if search.finds_everything() {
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
        Message::FolderPressed { clicks, .. } | Message::SongPressed { clicks, .. }
            if clicks > 1 => {}
        Message::FolderPressed { folder, .. } => return open(model, Some(folder)),
        Message::SongPressed { track, .. } => {
            let listed = model.listed_tracks(Listing::Folder);
            return model.play_listed(listed, track);
        }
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
    use crate::app::selection::{self, About, Item, Press};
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
        // From any order they are given in.
        for turned in 0..ordered.len() {
            let mut names = ordered;
            names.rotate_left(turned);
            names[turned / 2..].reverse();
            let places: Vec<usize> = (0..names.len()).collect();
            let sorted = in_order(&places, |at| (names[at].into(), Path::new(names[at])));
            let sorted: Vec<&str> = sorted.into_iter().map(|at| names[at]).collect();
            assert_eq!(sorted, ordered);
        }
        // Longer than any number a computer counts in.
        let (less, more) = ("9".repeat(60), format!("1{}", "0".repeat(60)));
        assert!(order_key(&less) < order_key(&more));
        // Case alone, and the zeros before a number, tell nothing apart.
        assert_eq!(order_key("\u{c9}A 07"), order_key("\u{e9}a 7"));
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
    fn a_folder_copied_into_the_app_is_called_that_and_not_by_the_apps_own_path() {
        let cache = crate::platform::cache_dir().unwrap();
        let copy = cache.join("nsh-picked-1/0/Tapes");
        let (copy, song) = (copy.to_str().unwrap(), copy.join("Side A/x.flac"));
        let mut app = app(&["/music/Tape", copy], &[song.to_str().unwrap()]);
        assert_eq!(listed(&app), ["Tape/ 0", "Tapes (a copy in the app)/ 1"]);
        let whole = |at| row(&app, at).unwrap().whole.map(|whole| whole.to_string());
        assert_eq!((whole(0), whole(1)), (Some("/music/Tape".to_owned()), None));

        let _ = go(&mut app, copy);
        assert_eq!(at(&app), ["Tapes (a copy in the app)"]);
        let _ = go(&mut app, song.parent().unwrap().to_str().unwrap());
        let wholes: Vec<String> = trail(&app).iter().map(|step| step.whole.to_string()).collect();
        let inside = Path::new("Tapes (a copy in the app)").join("Side A");
        assert_eq!(wholes, ["Tapes (a copy in the app)", inside.to_str().unwrap()]);
        assert_eq!(at(&app), ["Tapes (a copy in the app)", "Side A"]);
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
        // A filter is of the songs, once it says something.
        search(&mut app, "title:");
        assert_eq!(listed(&app), ["empty/ 0", "music/ 7"]);
        search(&mut app, "title:003 plays:0");
        assert_eq!(listed(&app), ["music/ 7"]);
        search(&mut app, "title:003 plays:1");
        assert_eq!(notice(&app), Some("Nothing in here matches the search."));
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

    /// A menu is about the songs it was opened on ([`About`]), though the
    /// rows moved since, and rows are counted without the folders over them.
    #[test]
    fn a_songs_menu_deletes_the_songs_it_was_opened_on_though_a_scan_moved_the_rows() {
        let mut app = app(&["/m"], &["/m/a/1.flac", "/m/k.flac", "/m/l.flac", "/m/n.flac"]);
        go(&mut app, "/m");
        let at_row = |app: &Model, row| app.listed_track(Listing::Folder, row).cloned();
        assert!(at_row(&app, 0).is_none(), "a folder is no song");
        let item = |row| Item::Listed(Listing::Folder, at_row(&app, row).unwrap().id);
        let (first, second, last) = (item(1), item(2), item(3));
        let pressed = |app: &mut Model, item, press| {
            let message = selection::Message::Pressed(item, press);
            let _ = app_update(app, AppMessage::Selection(message));
        };
        let one = About::of(&app, first);
        pressed(&mut app, second, Press::Toggle);
        pressed(&mut app, last, Press::Extend { add: false });
        assert_eq!(app.selection.shown(first.place()), 2);
        let both = About::of(&app, last);

        // A scan finds a folder and a song that come before them.
        let mut found = songs_at(&["", "", "", "", "/m/b/2.flac", "/m/c.flac"]);
        told(&mut app, LibraryEvent::Changed(found.split_off(4)));
        assert_eq!(at_row(&app, 2).unwrap().path, Path::new("/m/c.flac"));
        assert_eq!(app.selection.shown(first.place()), 2);

        let deleted = |app: &mut Model, about: &About| -> Vec<PathBuf> {
            let message = AppMessage::DeleteFilesPressed(about.files.to_vec());
            match &app_update(app, message)[..] {
                [Effect::DeleteFiles { files, .. }] => {
                    files.iter().map(|file| file.path.clone()).collect()
                }
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(deleted(&mut app, &one), [Path::new("/m/k.flac")]);
        assert_eq!(deleted(&mut app, &both), [Path::new("/m/l.flac"), Path::new("/m/n.flac")]);

        // Another folder starts with nothing selected.
        go(&mut app, "/m/a");
        assert_eq!(app.selection.shown(first.place()), 0);
        go(&mut app, "/m");
        assert_eq!(app.selection.shown(first.place()), 0);
    }

    #[test]
    fn a_double_click_opens_one_folder_and_presses_nothing_it_brings_up() {
        let mut app = app(&["/music"], &NESTED);
        let folder = |path: &str, clicks| Message::FolderPressed {
            folder: Path::new(path).into(),
            clicks,
        };
        let song = |track, clicks| Message::SongPressed { track, clicks };

        // On a folder, whose own folder comes up under the pointer.
        let _ = press(&mut app, folder("/music", 1));
        assert!(press(&mut app, folder("/music/Set", 2)).is_empty());
        assert_eq!(at(&app), ["music"]);
        // On one whose song does.
        let _ = press(&mut app, folder("/music/Other", 1));
        assert!(press(&mut app, song(6, 2)).is_empty());
        assert_eq!(queued(&app), [0; 0]);

        // On a song: it plays once, and is not started again.
        let _ = press(&mut app, folder("/music/Set/Disc 2", 1));
        assert!(!press(&mut app, song(3, 1)).is_empty());
        assert!(press(&mut app, song(3, 2)).is_empty());
        assert_eq!(queued(&app), [5, 3, 2]);
        assert_eq!(app.current_track().unwrap().id, 3);

        // The keyboard's press is of no click.
        let _ = press(&mut app, folder("/music", 0));
        assert_eq!(at(&app), ["music"]);
    }

    #[test]
    fn a_menu_offers_what_can_be_done_with_its_folder_and_may_offer_nothing() {
        use Entry::{AddToQueue, Play, PlayNext, Show};
        let show = Some("Show");
        assert_eq!(menu(2, false, show), [Play, PlayNext, AddToQueue, Show("Show")]);
        assert_eq!(menu(2, false, None), [Play, PlayNext, AddToQueue]);
        assert_eq!(menu(0, false, show), [Show("Show")]);
        // Not there to be shown; and a phone shows none.
        assert_eq!(menu(0, true, show), []);
        assert_eq!(menu(0, false, None), []);

        // The open folder is known to be missing, as its row is.
        let mut app = app(&["/music"], &[]);
        let _ = go(&mut app, "/music");
        assert!(!trail(&app)[0].missing);
        let mut unplugged = folder(1, "/music");
        unplugged.available = false;
        told(&mut app, LibraryEvent::Folders(vec![unplugged]));
        assert!(trail(&app)[0].missing);
    }

    #[test]
    fn a_name_is_worked_out_once_however_many_it_is_sorted_among() {
        let paths: Vec<PathBuf> = (0..500).map(|at| format!("{}", at * 7 % 500).into()).collect();
        let places: Vec<usize> = (0..500).collect();
        let mut worked_out = 0;
        let ordered = in_order(&places, |place| {
            worked_out += 1;
            (name(&paths[place]), &paths[place])
        });
        assert_eq!(worked_out, 500);
        assert!(ordered.iter().enumerate().all(|(at, &place)| place * 7 % 500 == at));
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

    /// And over as many in one folder, which the library has in no order.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn scale_of_one_folder_of_50_000_songs() {
        let mut tracks = test_library(50_000);
        for (at, track) in tracks.iter_mut().enumerate() {
            let number = at * 7_919 % 50_000;
            track.path = PathBuf::from(format!("/music/Artist - Song {number}.flac"));
        }
        let library = [folder(1, "/music")];
        for _ in 0..3 {
            let started = std::time::Instant::now();
            let tree = Tree::of(&tracks, &library);
            println!("folders: one of 50,000 songs: {:?}", started.elapsed());
            assert_eq!(tree.folders[0].held, 50_000);
        }
    }
}
