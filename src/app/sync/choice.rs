//! What a sync may do, and what of it the user ticked: once for each way,
//! as the songs that go and the songs that come are chosen apart.
//!
//! Songs are listed by their albums. Those the other side has nothing of
//! are ticked until the user says otherwise; those it has in another
//! version are listed all the same, and are not. A playlist gains the songs
//! that are there or are sent, so what it gains follows the ticks of the
//! songs, as does what is told of favourites, ratings and plays.

use std::collections::{HashMap, HashSet};

use super::letters::{makes_sense, Catalogue, Gain, Plan, MOST_FILLED, MOST_RULES};
use crate::app::view::{count, file_size};
use crate::library::compare::opinions::{opinions, Change, Tally};
use crate::library::compare::playlists::{additions, kept, Addition};
use crate::library::compare::plays::{Gained, Heard, Plays};
use crate::library::compare::{self, Compared, Entry, There};
use crate::platform::sync::Way;

/// The groups of what goes one way, each under a title.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::app) enum Section {
    /// The albums with songs the other side lacks.
    New,
    /// Those of which it has every song in some version.
    Versions,
    Lists,
    /// The favourites and the ratings, which are one line by themselves.
    Words,
    /// And so are the plays.
    Plays,
}

/// A line of the list of what goes one way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Line {
    Section(Section),
    /// The album at this place of the way's.
    Album(usize),
    /// A song of an album that is open, by its place in its side's list.
    Song(usize),
    /// What the playlist at this place of its side's list gains.
    List(usize),
}

/// How many of several are ticked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Ticked {
    All,
    Some,
    None,
}

impl Ticked {
    fn of(ticks: impl Iterator<Item = bool>) -> Self {
        let (mut on, mut off) = (false, false);
        for tick in ticks {
            on |= tick;
            off |= !tick;
        }
        match (on, off) {
            (true, false) => Self::All,
            (true, true) => Self::Some,
            (false, _) => Self::None,
        }
    }
}

/// An album of songs that may go, of one side.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Album {
    title: String,
    artist: String,
    songs: Vec<usize>,
    is_new: bool,
}

/// What may go one way.
#[derive(Debug, Clone, Default)]
struct Heap {
    ticked: Vec<bool>,
    albums: Vec<Album>,
    open: HashSet<usize>,
    /// What each playlist gains, and the playlists that are to gain nothing.
    lists: Vec<Addition>,
    unwanted: HashSet<usize>,
    changes: Vec<Change>,
    /// The favourites and ratings are to be told.
    words: bool,
    /// How many plays the other side lacks; none when the other device's
    /// version of the app tells of none and takes none.
    plays: Option<usize>,
    /// They are to be told.
    history: bool,
    songs: usize,
    bytes: u64,
    lines: Vec<Line>,
    /// How many playlists that fill themselves are left out ([`letters::rules`]).
    ///
    /// [`letters::rules`]: super::letters::rules
    kept: usize,
    /// The device it goes to takes songs: an Android before 11 lets no app
    /// put any in its library.
    takes: bool,
}

/// What the user chooses from, and what they chose.
#[derive(Debug, Clone)]
pub(in crate::app) struct Choice {
    ours: Catalogue,
    theirs: Catalogue,
    compared: Compared,
    plays: Option<Plays>,
    now_ms: i64,
    /// How far the other device's clock is ahead of this one's.
    ahead_ms: i64,
    pub(super) way: Way,
    to: Heap,
    from: Heap,
}

/// What an album or a song is told by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct Row {
    pub(in crate::app) title: String,
    pub(in crate::app) detail: String,
    pub(in crate::app) ticked: Ticked,
}

impl Choice {
    /// Compares the two. `heard_ms` is what the time was here as the other
    /// device told its own; `takes` tells whether the other device and this
    /// one take songs.
    pub(super) fn of(mut ours: Catalogue, mut theirs: Catalogue, heard_ms: i64, takes: (bool, bool)) -> Self {
        let ahead_ms = theirs.now_ms.saturating_sub(heard_ms);
        for song in &mut theirs.songs {
            song.opinion = song.opinion.shifted_by(ahead_ms.saturating_neg());
        }
        let latest_ms = ours.now_ms.max(theirs.now_ms);
        let sensible = |mut plays: Heard| {
            plays.retain(|(_, play)| makes_sense(play, latest_ms));
            plays
        };
        let compared = compare::songs(&ours.songs, &theirs.songs);
        let heard = ours.plays.take().zip(theirs.plays.take());
        let plays = heard.map(|(ours, theirs)| Plays::of(&sensible(ours), &sensible(theirs), &compared));
        let kept = (kept(&ours.lists, &theirs.lists), kept(&theirs.lists, &ours.lists));
        let heap = |songs: &[Entry], there: &[There], takes: bool, kept: usize| Heap {
            ticked: songs
                .iter()
                .zip(there)
                .map(|(song, there)| takes && song.can_go && there.is_wanted())
                .collect(),
            albums: if takes { albums(songs, there) } else { Vec::new() },
            words: true,
            history: true,
            kept,
            takes,
            ..Heap::default()
        };
        let mut choice = Self {
            to: heap(&ours.songs, &compared.ours, takes.0, kept.0),
            from: heap(&theirs.songs, &compared.theirs, takes.1, kept.1),
            now_ms: ours.now_ms,
            ours,
            theirs,
            compared,
            plays,
            ahead_ms,
            way: Way::To,
        };
        choice.recount();
        if choice.is_empty(Way::To) {
            choice.way = Way::From;
        }
        choice
    }

    fn heap(&self, way: Way) -> &Heap {
        match way {
            Way::To => &self.to,
            Way::From => &self.from,
        }
    }

    fn heap_mut(&mut self, way: Way) -> &mut Heap {
        match way {
            Way::To => &mut self.to,
            Way::From => &mut self.from,
        }
    }

    /// The songs of the side that sends this way, and what the other has of
    /// them.
    fn side(&self, way: Way) -> (&[Entry], &[There]) {
        match way {
            Way::To => (&self.ours.songs, &self.compared.ours),
            Way::From => (&self.theirs.songs, &self.compared.theirs),
        }
    }

    /// Works out again what follows from the ticks.
    fn recount(&mut self) {
        let (to, from) = (&self.to.ticked, &self.from.ticked);
        let (ours, theirs) = (&self.compared.ours, &self.compared.theirs);
        let (own, other) = (&self.ours.lists, &self.theirs.lists);
        let to_lists = additions(&self.ours.name, own, other, ours, theirs, |song| to[song]);
        let from_lists = additions(&self.theirs.name, other, own, theirs, ours, |song| from[song]);
        let (here, there) = opinions(
            &self.ours.songs,
            &self.theirs.songs,
            &self.compared,
            self.now_ms,
            (|song| to[song], |song| from[song]),
        );
        (self.to.lists, self.to.changes) = (to_lists, there);
        (self.from.lists, self.from.changes) = (from_lists, here);
        if let Some(plays) = &self.plays {
            self.to.plays = Some(plays.there(|song| self.to.ticked[song]).count());
            self.from.plays = Some(plays.here(|song| self.from.ticked[song]).count());
        }
        self.to.count(&self.ours.songs);
        self.from.count(&self.theirs.songs);
    }

    /// Whether there is nothing to choose this way, though a line may say why
    /// no play goes.
    pub(super) fn is_empty(&self, way: Way) -> bool {
        self.lines(way).iter().all(|line| !self.can_tick(*line))
    }

    /// Whether a line is one to tick: plays are not with a device that knows
    /// nothing of them.
    pub(in crate::app) fn can_tick(&self, line: Line) -> bool {
        line != Line::Section(Section::Plays) || self.plays.is_some()
    }

    pub(in crate::app) fn lines(&self, way: Way) -> &[Line] {
        &self.heap(way).lines
    }

    /// The songs that go this way as it is ticked, and their bytes.
    pub(in crate::app) fn sum(&self, way: Way) -> (usize, u64) {
        let heap = self.heap(way);
        (heap.songs, heap.bytes)
    }

    /// The bytes that are free where what goes this way goes to.
    pub(in crate::app) fn free(&self, way: Way) -> Option<u64> {
        match way {
            Way::To => self.theirs.free,
            Way::From => self.ours.free,
        }
    }

    /// What there is to say of the playlists that are left out this way,
    /// where the other device is called `name`.
    pub(in crate::app) fn left_out(&self, way: Way, name: &str) -> Option<String> {
        let whose = match way {
            Way::To => "this device",
            Way::From => name,
        };
        let what = match self.heap(way).kept {
            0 => return None,
            1 => format!("1 playlist of {whose} that fills itself is left out"),
            many => format!("{} playlists of {whose} that fill themselves are left out", count(many)),
        };
        Some(format!("{what}: a sync takes {MOST_FILLED}, each with rules of up to {}.", file_size(MOST_RULES as u64)))
    }

    /// What there is to say of a device, called `name`, that knows nothing of
    /// plays.
    pub(super) fn outdated(&self, name: &str) -> Option<String> {
        self.plays.is_none().then(|| format!("{name} needs an update of 618 Player for play history."))
    }

    /// Whether the device songs go to this way takes any.
    pub(in crate::app) fn takes(&self, way: Way) -> bool {
        self.heap(way).takes
    }

    /// The way that is shown.
    pub(in crate::app) fn shown(&self) -> Way {
        self.way
    }

    /// Whether anything at all is ticked.
    pub(in crate::app) fn has_any(&self) -> bool {
        [Way::To, Way::From].into_iter().any(|way| {
            let heap = self.heap(way);
            heap.songs > 0
                || heap.gains().next().is_some()
                || heap.words && !heap.changes.is_empty()
                || heap.history && heap.plays.is_some_and(|plays| plays > 0)
        })
    }

    /// What is told of favourites and ratings this way, ticked or not.
    pub(in crate::app) fn tally(&self, way: Way) -> Tally {
        Tally::of(&self.heap(way).changes)
    }

    pub(in crate::app) fn is_open(&self, way: Way, album: usize) -> bool {
        self.heap(way).open.contains(&album)
    }

    /// The songs of an album show under it, or no longer.
    pub(super) fn open(&mut self, way: Way, album: usize) {
        let heap = self.heap_mut(way);
        if !heap.open.remove(&album) {
            heap.open.insert(album);
        }
        heap.lay_out();
    }

    /// The tick of a line was pressed: what it is of is ticked, or not any
    /// more when all of it was.
    pub(super) fn tick(&mut self, way: Way, line: Line) {
        let is_on = self.ticked(way, line) != Ticked::All;
        let there: Vec<bool> = self.side(way).1.iter().map(|there| there.is_wanted()).collect();
        let heap = self.heap_mut(way);
        match line {
            Line::Section(section @ (Section::New | Section::Versions)) => {
                for album in heap.albums.iter().filter(|album| album.is_new == (section == Section::New)) {
                    for &song in &album.songs {
                        // Another version is ticked by itself or with its
                        // album, never with everything that is new.
                        heap.ticked[song] = is_on && (section == Section::Versions || there[song]);
                    }
                }
            }
            Line::Album(album) => {
                for &song in heap.albums.get(album).into_iter().flat_map(|album| &album.songs) {
                    heap.ticked[song] = is_on;
                }
            }
            Line::Song(song) => {
                let may_go = heap.albums.iter().any(|album| album.songs.contains(&song));
                if may_go {
                    heap.ticked[song] = is_on;
                }
            }
            Line::Section(Section::Lists) if is_on => heap.unwanted.clear(),
            Line::Section(Section::Lists) => {
                heap.unwanted = heap.lists.iter().map(|list| list.from).collect();
            }
            Line::List(list) if is_on => drop(heap.unwanted.remove(&list)),
            Line::List(list) => drop(heap.unwanted.insert(list)),
            Line::Section(Section::Words) => heap.words = is_on,
            Line::Section(Section::Plays) => heap.history = is_on,
        }
        self.recount();
    }

    pub(in crate::app) fn ticked(&self, way: Way, line: Line) -> Ticked {
        let there = self.side(way).1;
        let heap = self.heap(way);
        let albums = |is_new: bool| heap.albums.iter().filter(move |album| album.is_new == is_new);
        match line {
            Line::Section(Section::New) => {
                let songs = albums(true).flat_map(|album| &album.songs);
                Ticked::of(songs.filter(|song| there[**song].is_wanted()).map(|song| heap.ticked[*song]))
            }
            Line::Section(Section::Versions) => {
                Ticked::of(albums(false).flat_map(|album| &album.songs).map(|song| heap.ticked[*song]))
            }
            Line::Album(album) => {
                let songs = heap.albums.get(album).into_iter().flat_map(|album| &album.songs);
                Ticked::of(songs.map(|song| heap.ticked[*song]))
            }
            Line::Song(song) => Ticked::of(heap.ticked.get(song).copied().into_iter()),
            Line::Section(Section::Lists) => {
                Ticked::of(heap.lists.iter().map(|list| !heap.unwanted.contains(&list.from)))
            }
            Line::List(list) => Ticked::of(std::iter::once(!heap.unwanted.contains(&list))),
            Line::Section(Section::Words) => Ticked::of(std::iter::once(heap.words)),
            Line::Section(Section::Plays) => Ticked::of(self.plays.iter().map(|_| heap.history)),
        }
    }

    /// What a line says, where the other device is called `name`.
    pub(in crate::app) fn row(&self, way: Way, line: Line, name: &str) -> Row {
        let there = &match way {
            Way::To => format!("on {name}"),
            Way::From => "here".to_owned(),
        };
        let heap = self.heap(way);
        let (songs, has) = self.side(way);
        let ticked = self.ticked(way, line);
        let row = |title: String, detail: String| Row {
            title,
            detail,
            ticked,
        };
        match line {
            Line::Section(Section::Words) => {
                let said = tally_said(self.tally(way));
                row(Section::Words.title().to_owned(), format!("{said}. {}", Section::Words.says(there)))
            }
            Line::Section(Section::Plays) => {
                let said = self.outdated(name).unwrap_or_else(|| {
                    let listens = listens_of(heap.plays.unwrap_or_default());
                    format!("{listens}. {}", Section::Plays.says(there))
                });
                row(Section::Plays.title().to_owned(), said)
            }
            Line::Section(section) => row(section.title().to_owned(), section.says(there)),
            Line::Album(album) => {
                let Some(album) = heap.albums.get(album) else {
                    return row(String::new(), String::new());
                };
                let size = album.songs.iter().fold(0u64, |sum, song| sum.saturating_add(songs[*song].size));
                let versions = self.versions(way, &album.songs, there);
                let songs = [Some(songs_of(album.songs.len())), versions];
                let songs = songs.into_iter().flatten().collect::<Vec<_>>().join(", ");
                let title = format!("{} \u{2014} {}", album.title, album.artist);
                row(title, format!("{songs} \u{b7} {}", file_size(size)))
            }
            Line::Song(song) => {
                let Some((entry, has)) = songs.get(song).zip(has.get(song)) else {
                    return row(String::new(), String::new());
                };
                let other = match way {
                    Way::To => &self.theirs.songs,
                    Way::From => &self.ours.songs,
                };
                let has = match *has {
                    There::Apart { at, sure } => {
                        // In what form it is there, unless in the same one.
                        let there_as = other.get(at).and_then(form).filter(|there| Some(there) != form(entry).as_ref());
                        let form = there_as.map(|form| format!(" as {form}")).unwrap_or_default();
                        Some(match (reason(entry, other.get(at)), sure) {
                            (_, false) => format!("one like it is {there}{form}"),
                            (Apart::Album, true) => format!("{there} from another album{form}"),
                            (Apart::Format, true) => format!("{there}{form}"),
                        })
                    }
                    There::Twice(_) => Some("a better copy of it is listed as well".to_owned()),
                    There::Lacks | There::Has(_) => None,
                };
                // Why it is not ticked comes first, as a line may be cut.
                let detail = [has, form(entry), Some(file_size(entry.size)), entry.song.artist.clone()];
                let title = entry.song.title.clone();
                row(title, detail.into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} "))
            }
            Line::List(at) => {
                let Some(list) = heap.lists.iter().find(|list| list.from == at) else {
                    return row(String::new(), String::new());
                };
                let gains = match (list.onto, list.songs.len()) {
                    _ if list.rules.is_some() => format!("New {there} \u{b7} Fills itself by the same rules"),
                    (_, 0) => "Nothing to add".to_owned(),
                    (Some(_), songs) => format!("{} added at its end", songs_of(songs)),
                    (None, songs) => format!("New {there} \u{b7} {}", songs_of(songs)),
                };
                let left = match list.left {
                    0 => String::new(),
                    left => format!(" \u{b7} {} not {there} and not ticked", songs_of(left)),
                };
                row(list.name.clone(), gains + &left)
            }
        }
    }

    /// How many of `songs` the other side has in another version, and in
    /// which; none when it has none.
    fn versions(&self, way: Way, songs: &[usize], there: &str) -> Option<String> {
        let (own, has) = self.side(way);
        let other = match way {
            Way::To => &self.theirs.songs,
            Way::From => &self.ours.songs,
        };
        let (mut albums, mut formats, mut alike, mut copies) = (0, 0, 0, 0);
        for &song in songs {
            match has[song] {
                There::Apart { sure: false, .. } => alike += 1,
                There::Apart { at, .. } => match reason(&own[song], other.get(at)) {
                    Apart::Album => albums += 1,
                    Apart::Format => formats += 1,
                },
                There::Twice(_) => copies += 1,
                There::Lacks | There::Has(_) => {}
            }
        }
        let said = [
            (albums, format!("{there} from other albums")),
            (formats, format!("{there} in another format")),
            (alike, format!("maybe {there} already")),
            (copies, "a copy of a better one".to_owned()),
        ];
        let said = said.into_iter().filter(|(count, _)| *count > 0);
        let said = said.map(|(many, what)| match (many, songs.len()) {
            (1, 1) => what,
            (many, all) if many == all => format!("all of them {what}"),
            (many, _) => format!("{} of them {what}", count(many)),
        });
        let said: Vec<String> = said.collect();
        (!said.is_empty()).then(|| said.join(", "))
    }

    /// The songs of this side, or of the other, that are ticked.
    pub(super) fn sends(&self, way: Way) -> Vec<usize> {
        let ticked = self.heap(way).ticked.iter().enumerate();
        ticked.filter(|(_, ticked)| **ticked).map(|(song, _)| song).collect()
    }

    /// What the songs that go this way are called, by their places.
    pub(super) fn names(&self, way: Way) -> HashMap<u32, String> {
        let songs = self.side(way).0;
        let sends = self.sends(way).into_iter();
        sends.filter_map(|song| Some((u32::try_from(song).ok()?, songs[song].song.title.clone()))).collect()
    }

    /// The plays that go this way as it is ticked.
    fn gained(&self, way: Way) -> Gained {
        let heap = self.heap(way);
        match self.plays.as_ref().filter(|_| heap.history) {
            Some(plays) if way == Way::To => plays.there(|song| heap.ticked[song]).collect(),
            Some(plays) => plays.here(|song| heap.ticked[song]).collect(),
            None => Vec::new(),
        }
    }

    /// What this device is to do, and what the other is: each told of its
    /// own songs by their places in the list it told.
    pub(super) fn plans(&self) -> (Plan, Plan) {
        let plan = |sends: Way, gets: Way, ahead_ms: i64| {
            let heap = self.heap(gets);
            let words = heap.changes.iter().filter(|_| heap.words);
            Plan {
                sends: self.sends(sends),
                gets: (heap.songs, heap.bytes),
                gains: heap.gains().collect(),
                words: words.map(|change| (change.item, change.word.shifted_by(ahead_ms))).collect(),
                plays: self.gained(gets),
            }
        };
        (plan(Way::To, Way::From, 0), plan(Way::From, Way::To, self.ahead_ms))
    }
}

impl Heap {
    fn gains(&self) -> impl Iterator<Item = Gain> {
        let wanted = self.lists.iter().filter(|list| !self.unwanted.contains(&list.from));
        wanted.filter(|list| list.rules.is_some() || !list.songs.is_empty()).map(|list| Gain {
            name: list.name.clone(),
            onto: list.onto,
            songs: list.songs.clone(),
            rules: list.rules.clone(),
        })
    }

    fn count(&mut self, songs: &[Entry]) {
        let ticked = songs.iter().zip(&self.ticked).filter(|(_, ticked)| **ticked);
        (self.songs, self.bytes) =
            ticked.fold((0, 0u64), |(count, bytes), (song, _)| (count + 1, bytes.saturating_add(song.size)));
        self.lay_out();
    }

    fn lay_out(&mut self) {
        self.lines.clear();
        for (section, is_new) in [(Section::New, true), (Section::Versions, false)] {
            let before = self.lines.len();
            for (at, album) in self.albums.iter().enumerate().filter(|(_, album)| album.is_new == is_new) {
                if self.lines.len() == before {
                    self.lines.push(Line::Section(section));
                }
                self.lines.push(Line::Album(at));
                if self.open.contains(&at) {
                    self.lines.extend(album.songs.iter().map(|&song| Line::Song(song)));
                }
            }
        }
        if !self.lists.is_empty() {
            self.lines.push(Line::Section(Section::Lists));
            self.lines.extend(self.lists.iter().map(|list| Line::List(list.from)));
        }
        if !Tally::of(&self.changes).is_nothing() {
            self.lines.push(Line::Section(Section::Words));
        }
        if self.plays != Some(0) {
            self.lines.push(Line::Section(Section::Plays));
        }
    }
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Self::New => "NEW SONGS",
            Self::Versions => "OTHER VERSIONS",
            Self::Lists => "PLAYLISTS",
            Self::Words => "FAVOURITES AND RATINGS",
            Self::Plays => "PLAY HISTORY",
        }
    }

    fn says(self, there: &str) -> String {
        match self {
            Self::New => format!("Not {there} yet. They are added to what is already there."),
            Self::Versions => format!(
                "Not ticked, as these songs are {there} already, from another album or in another \
                 format. Tick what you want a second time."
            ),
            Self::Lists => "Songs are added at the end. Nothing is taken out or moved.".to_owned(),
            Self::Words => "The latest change wins on both devices.".to_owned(),
            Self::Plays => {
                format!("Added to Stats, Most Played and play counts {there}. None counts twice.")
            }
        }
    }
}

/// Why two versions of a song are told apart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Apart {
    Album,
    Format,
}

fn reason(one: &Entry, other: Option<&Entry>) -> Apart {
    let album = |entry: &Entry| entry.song.album.as_deref().map(str::to_lowercase);
    let other = other.and_then(album);
    match album(one).zip(other) {
        Some((one, other)) if one != other => Apart::Album,
        _ => Apart::Format,
    }
}

/// "FLAC 24-bit", "MP3 320 kbps".
fn form(entry: &Entry) -> Option<String> {
    let codec = entry.format.codec.as_ref()?.to_uppercase();
    let quality = match (entry.format.bit_depth, entry.format.bitrate_kbps) {
        (Some(bits), _) => format!(" {bits}-bit"),
        (None, Some(kbps)) => format!(" {kbps} kbps"),
        (None, None) => String::new(),
    };
    Some(codec + &quality)
}

pub(in crate::app) fn songs_of(songs: usize) -> String {
    match songs {
        1 => "1 song".to_owned(),
        songs => format!("{} songs", count(songs)),
    }
}

/// Not every one of them counted as a play: some were skipped.
pub(super) fn listens_of(listens: usize) -> String {
    match listens {
        1 => "1 listen".to_owned(),
        listens => format!("{} listens", count(listens)),
    }
}

/// "12 new favourites, 3 taken away; 40 ratings changed, 2 taken away".
pub(super) fn tally_said(tally: Tally) -> String {
    let Tally {
        hearts,
        hearts_gone,
        ratings,
        ratings_gone,
    } = tally;
    let many = |number: usize, one: &str, more: &str| {
        (number > 0).then(|| format!("{} {}", count(number), if number == 1 { one } else { more }))
    };
    let said = [
        many(hearts, "new favourite", "new favourites"),
        many(hearts_gone, "favourite taken away", "favourites taken away"),
        many(ratings, "rating given or changed", "ratings given or changed"),
        many(ratings_gone, "rating taken away", "ratings taken away"),
    ];
    said.into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ")
}

/// The songs that may go, by their albums: who they are by, then what they
/// are called, each with its songs in their order.
fn albums(songs: &[Entry], there: &[There]) -> Vec<Album> {
    let mut places: HashMap<(Option<u32>, String, String), usize> = HashMap::new();
    let mut albums: Vec<Album> = Vec::new();
    for (at, (song, has)) in songs.iter().zip(there).enumerate() {
        if !song.can_go || !has.may_go() {
            continue;
        }
        let title = song.song.album.as_deref().unwrap_or("No album");
        let artist = song.album_artist.as_deref().or(song.song.artist.as_deref()).unwrap_or("Unknown artist");
        // By its number alone where its side gave it one.
        let key = match song.album {
            Some(album) => (Some(album), String::new(), String::new()),
            None => (None, artist.to_lowercase(), title.to_lowercase()),
        };
        let place = *places.entry(key).or_insert_with(|| {
            albums.push(Album {
                title: title.to_owned(),
                artist: artist.to_owned(),
                songs: Vec::new(),
                is_new: false,
            });
            albums.len() - 1
        });
        albums[place].songs.push(at);
        albums[place].is_new |= has.is_wanted();
    }
    for album in &mut albums {
        album.songs.sort_by_key(|&at| (songs[at].place, at));
    }
    albums.sort_by_cached_key(|album| (album.artist.to_lowercase(), album.title.to_lowercase()));
    albums
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::library::compare::playlists::Listed;
    use crate::library::compare::{Format, Item};
    use crate::library::compare::plays::Play;
    use crate::library::{Moment, Opinion, Rating, Said, TrackIdentity};

    pub(in crate::app::sync) fn song(title: &str, album: &str) -> Entry {
        Entry {
            id: 0,
            song: TrackIdentity {
                title: title.to_owned(),
                artist: Some("Someone".to_owned()),
                album: Some(album.to_owned()),
                duration_ms: Some(240_000),
                ..TrackIdentity::default()
            },
            format: Format {
                codec: Some("flac".to_owned()),
                bit_depth: Some(16),
                ..Format::default()
            },
            album: None,
            album_artist: None,
            place: (None, None),
            size: 1_000 + title.len() as u64,
            can_go: true,
            opinion: Opinion::default(),
        }
    }

    fn rated(stars: i64, at: i64) -> Opinion {
        Opinion {
            rating: Said {
                value: Rating::of(stars),
                changed_ms: Some(at),
            },
            ..Opinion::default()
        }
    }

    fn library(songs: Vec<Entry>, lists: &[(&str, &[usize])]) -> Catalogue {
        let lists = lists.iter().map(|(name, songs)| Listed {
            name: (*name).to_owned(),
            songs: songs.to_vec(),
            rules: None,
        });
        Catalogue {
            name: "Phone".to_owned(),
            count: songs.len(),
            now_ms: 10_000,
            free: Some(1 << 30),
            songs,
            lists: lists.collect(),
            plays: Some(Vec::new()),
        }
    }

    fn choice(ours: Catalogue, theirs: Catalogue) -> Choice {
        Choice::of(ours, theirs, 10_000, (true, true))
    }

    const NEW: Line = Line::Section(Section::New);

    #[test]
    fn what_the_other_side_lacks_is_ticked_and_other_versions_are_told_and_not() {
        let hits: Vec<Entry> = ["One", "Two", "Three"].map(|title| song(title, "Greatest Hits")).into();
        let theirs = library(vec![song("One", "First"), song("Two", "First")], &[]);
        let mut choice = choice(library(hits, &[]), theirs);
        assert_eq!(choice.lines(Way::To), [NEW, Line::Album(0)]);
        let row = choice.row(Way::To, Line::Album(0), "Phone");
        assert_eq!(row.title, "Greatest Hits \u{2014} Someone");
        assert_eq!(row.detail, "3 songs, 2 of them on Phone from other albums \u{b7} 2.9 KB");
        assert_eq!((row.ticked, choice.sum(Way::To)), (Ticked::Some, (1, 1_005)));

        // The album is ticked whole at once, and let go of whole.
        choice.tick(Way::To, Line::Album(0));
        assert_eq!((choice.ticked(Way::To, Line::Album(0)), choice.sum(Way::To).0), (Ticked::All, 3));
        choice.tick(Way::To, Line::Album(0));
        assert_eq!(choice.sum(Way::To), (0, 0));
        // All that is new is the one song.
        choice.tick(Way::To, NEW);
        assert_eq!((choice.ticked(Way::To, NEW), choice.sends(Way::To)), (Ticked::All, vec![2]));

        // The other way it is an album of which every song is here.
        assert_eq!(choice.lines(Way::From), [Line::Section(Section::Versions), Line::Album(0)]);
        assert_eq!(choice.sum(Way::From), (0, 0));
        assert_eq!(choice.row(Way::From, Line::Album(0), "Phone").detail, "2 songs, all of them here from other albums \u{b7} 2.0 KB");
        choice.open(Way::From, 0);
        let one = choice.row(Way::From, Line::Song(0), "Phone").detail;
        assert_eq!(one, "here from another album \u{b7} FLAC 16-bit \u{b7} 1003 bytes \u{b7} Someone");
        choice.tick(Way::From, Line::Section(Section::Versions));
        assert_eq!(choice.sends(Way::From), [0, 1]);
        assert_eq!(choice.sends(Way::To), [2]);
    }

    #[test]
    fn an_album_opens_to_its_songs_in_their_order() {
        let mut ours = vec![song("Second", "Album"), song("First", "Album")];
        (ours[0].place, ours[1].place) = ((None, Some(2)), (None, Some(1)));
        let mut choice = choice(library(ours, &[]), library(Vec::new(), &[]));
        choice.open(Way::To, 0);
        assert_eq!(choice.lines(Way::To), [NEW, Line::Album(0), Line::Song(1), Line::Song(0)]);
        assert_eq!(choice.row(Way::To, Line::Song(1), "Phone").detail, "FLAC 16-bit \u{b7} 1005 bytes \u{b7} Someone");
        choice.tick(Way::To, Line::Song(1));
        assert_eq!((choice.sends(Way::To), choice.ticked(Way::To, NEW)), (vec![0], Ticked::Some));
        choice.open(Way::To, 0);
        assert_eq!(choice.lines(Way::To).len(), 2);
    }

    #[test]
    fn what_a_playlist_gains_follows_the_ticks_of_its_songs() {
        let ours = library(vec![song("One", "A"), song("Two", "B")], &[("Road", &[0, 1])]);
        let theirs = library(vec![song("One", "A")], &[("road", &[])]);
        let mut choice = choice(ours, theirs);
        let row = |choice: &Choice| choice.row(Way::To, Line::List(0), "Phone").detail;
        assert_eq!(row(&choice), "2 songs added at its end");
        let gains = |choice: &Choice| choice.plans().1.gains;
        assert_eq!(gains(&choice)[0].songs, [Item::There(0), Item::Comes(1)]);
        choice.tick(Way::To, NEW);
        assert_eq!(row(&choice), "1 song added at its end \u{b7} 1 song not on Phone and not ticked");
        assert_eq!((gains(&choice)[0].onto, gains(&choice)[0].songs.as_slice()), (Some(0), &[Item::There(0)][..]));
        // Not wanted, it gains nothing, and nothing is left to do.
        choice.tick(Way::To, Line::List(0));
        assert!(gains(&choice).is_empty() && !choice.has_any());
        choice.tick(Way::To, Line::Section(Section::Lists));
        assert!(choice.has_any());
    }

    #[test]
    fn a_word_of_a_clock_that_is_ahead_is_told_in_the_time_of_who_reads_it() {
        // Its clock is an hour ahead: 5,000 there was 3,595,000 before now.
        let hour = 3_600_000;
        let thought = |opinion| Entry { opinion, ..song("One", "A") };
        let theirs = |at| Catalogue { now_ms: 10_000 + hour, ..library(vec![thought(rated(2, at))], &[]) };
        // Said there before this one was, though its clock says it was not.
        let ours = library(vec![thought(rated(5, 9_000))], &[]);
        let choice = Choice::of(ours.clone(), theirs(8_000 + hour), 10_000, (true, true));
        let (here, there) = choice.plans();
        assert!(here.words.is_empty());
        assert_eq!(there.words, [(Item::There(0), rated(5, 9_000 + hour))]);
        let words = Line::Section(Section::Words);
        assert!(choice.row(Way::To, words, "Phone").detail.starts_with("1 rating given or changed. "));
        // And one said after it holds here, in this one's time.
        let mut choice = Choice::of(ours, theirs(9_500 + hour), 10_000, (true, true));
        assert_eq!(choice.plans().0.words, [(Item::There(0), rated(2, 9_500))]);
        // The user may leave them out.
        choice.tick(Way::From, words);
        assert!(choice.plans().0.words.is_empty() && !choice.has_any());
    }

    #[test]
    fn the_plays_that_go_follow_the_ticks_of_their_songs_and_have_one_of_their_own() {
        let now = 1_750_000_000_000;
        let play = |at| Play {
            started: Moment { utc_ms: now - at, offset_min: 0 },
            heard_ms: 9_000,
            counted: true,
            end: None,
        };
        let ours = Catalogue {
            now_ms: now,
            plays: Some((0..1_200).map(|at| (0, play(at))).chain([(1, play(5)), (1, play(-3_600_000))]).collect()),
            ..library(vec![song("One", "A"), song("Two", "A")], &[])
        };
        let theirs = Catalogue { now_ms: now, ..library(vec![song("One", "A")], &[]) };
        let mut choice = Choice::of(ours, theirs, now, (true, true));
        let plays = Line::Section(Section::Plays);
        let said = |choice: &Choice| choice.row(Way::To, plays, "Phone").detail;
        assert_eq!(choice.lines(Way::To), [NEW, Line::Album(0), plays]);
        // But for the one that is yet to come.
        assert!(said(&choice).starts_with("1,201 listens. "), "{}", said(&choice));
        assert_eq!(choice.plans().1.plays.last(), Some(&(Item::Comes(1), play(5))));
        choice.tick(Way::To, NEW);
        assert!(said(&choice).starts_with("1,200 listens. ") && choice.has_any());
        assert!(choice.is_empty(Way::From) && choice.plans().0.plays.is_empty());
        choice.tick(Way::To, plays);
        assert!(choice.plans().1.plays.is_empty() && !choice.has_any());
        assert_eq!(choice.ticked(Way::To, plays), Ticked::None);
    }

    #[test]
    fn a_device_that_takes_no_songs_is_offered_none() {
        let ours = library(vec![song("One", "A"), song("Two", "A")], &[("Mix", &[0, 1])]);
        let theirs = library(vec![song("One", "A")], &[]);
        let choice = Choice::of(ours, theirs, 10_000, (false, true));
        assert_eq!(choice.lines(Way::To), [Line::Section(Section::Lists), Line::List(0)]);
        assert_eq!((choice.sum(Way::To).0, choice.takes(Way::To)), (0, false));
        assert_eq!(choice.plans().1.gains[0].songs, [Item::There(0)]);
    }

    #[test]
    fn songs_out_of_reach_are_neither_listed_nor_sent() {
        let away = Entry { can_go: false, ..song("One", "A") };
        let choice = choice(library(vec![away], &[]), library(Vec::new(), &[]));
        assert!(choice.is_empty(Way::To) && choice.is_empty(Way::From) && !choice.has_any());
    }

    #[test]
    fn sizes_that_are_only_claimed_add_up_to_no_nonsense() {
        let huge = |title| Entry { size: u64::MAX, ..song(title, "A") };
        let choice = choice(library(Vec::new(), &[]), library(vec![huge("One"), huge("Two")], &[]));
        assert_eq!(choice.sum(Way::From), (2, u64::MAX));
    }
}
