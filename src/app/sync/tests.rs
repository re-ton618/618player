//! Two apps that sync, each a [`Model`] with a library of its own, and a
//! link between them that carries letters and files as the real one does:
//! in their order, and only while the two are there.

use std::collections::VecDeque;

use nsh_core::element::Placement;
use nsh_core::geometry::{px, size};

use super::*;
use crate::app::Message as AppMessage;
use crate::library::{test_track, test_update, LibraryEvent, ListenEnd, Mixes, Moment, Playlist, Rating, Said, Track};
use crate::platform::sync::{Abilities, Step};

const PHONE: usize = 1;
const COMPUTER: usize = 0;

fn device(seed: u8) -> DeviceId {
    iroh::SecretKey::from_bytes(&[seed; 32]).public().into()
}

struct App {
    model: Model,
    id: DeviceId,
    name: &'static str,
    receives: bool,
    /// What it is to be told next.
    inbox: VecDeque<AppMessage>,
    /// Its version of the app is one that knows nothing of plays.
    is_old: bool,
    /// The tickets its library has yet to answer, as it is not read, and
    /// whether the listens are wanted.
    waiting: Vec<(u64, bool)>,
    /// What its library wrote down of what was heard.
    listens: Vec<Listen>,
    /// What its library was asked, and the last wait there is.
    asked: Vec<LibraryCommand>,
    wait: Option<(u64, Duration)>,
    links: Vec<Command>,
    files: u32,
    next_id: i64,
}

struct Pair {
    apps: [App; 2],
    /// The two are there for each other.
    is_near: bool,
    /// Letters that were on their way as the line broke are lost.
    lost: usize,
    /// Files stay on their way.
    holds: bool,
    held: Vec<(usize, Outgoing)>,
}

fn song(id: i64, name: &str) -> Track {
    let mut track = test_track(id, format!("/{name}.flac").into(), Some("Album"));
    track.title = name.to_owned();
    track.artist = Some("Someone".to_owned());
    track.duration_ms = Some(200_000);
    track.codec = Some("FLAC".to_owned());
    track.bit_depth = Some(16);
    track.relative_path = format!("{name}.flac").into();
    track.size = 1_000;
    track
}

/// `track` as a file at `path` by `artist`, read anew.
fn song_at(track: &Track, path: PathBuf, artist: &str) -> Track {
    let mut there = test_track(track.id, path, None);
    let mut read = test_update(track.id, &track.title);
    read.metadata.artist = Some(artist.to_owned());
    read.metadata.album.clone_from(&track.album);
    read.metadata.duration_ms = track.duration_ms;
    there.apply(read);
    there.size = track.size;
    there
}

fn moment(ms: i64) -> Moment {
    Moment { utc_ms: ms, ..Moment::now() }
}

impl App {
    fn new(name: &'static str, seed: u8, songs: &[&str]) -> Self {
        let mut model = Model { clock: || moment(100_000), ..Model::default() };
        model.tabs = tabs::State::from_node(&nsh_base::dock::DockNode::Tabs {
            id: None,
            panels: vec![tabs::Kind::Sync.panel()],
            active_index: 0,
        });
        let root = format!("/{name}");
        model.folders = vec![Folder { id: 1, path: root.clone().into(), available: true }];
        let songs = (1..).zip(songs).map(|(id, title)| {
            let mut track = song(id, title);
            track.path = format!("{root}/{title}.flac").into();
            track
        });
        let songs: Vec<Track> = songs.collect();
        let next_id = songs.len() as i64 + 1;
        let _ = model.set_tracks(songs);
        Self {
            model,
            id: device(seed),
            name,
            receives: true,
            is_old: false,
            inbox: VecDeque::new(),
            waiting: Vec::new(),
            listens: Vec::new(),
            asked: Vec::new(),
            wait: None,
            links: Vec::new(),
            files: 0,
            next_id,
        }
    }

    fn id_of(&self, title: &str) -> Option<i64> {
        self.model.tracks.iter().find(|track| track.title == title).map(|track| track.id)
    }

    fn titles(&self) -> Vec<&str> {
        let mut titles: Vec<&str> = self.model.tracks.iter().map(|track| track.title.as_str()).collect();
        titles.sort_unstable();
        titles
    }

    fn list(&mut self, id: i64, name: &str, songs: &[&str]) {
        let tracks: Vec<i64> = songs.iter().map(|title| self.id_of(title).unwrap()).collect();
        let mut lists = self.model.playlists.list().to_vec();
        lists.push(Playlist { id, name: name.to_owned(), tracks, smart: None });
        self.model.playlists.set(lists);
    }

    fn rate(&mut self, title: &str, stars: i64, at: i64) {
        let id = self.id_of(title).unwrap();
        let position = self.model.track_positions[&id];
        self.model.tracks[position].opinion.rating = Said { value: Rating::of(stars), changed_ms: Some(at) };
    }

    fn stars(&self, title: &str) -> Option<u8> {
        self.model.track(self.id_of(title)?)?.opinion.rating.value.map(Rating::stars)
    }

    fn shown(&self) -> Shown {
        self.model.sync.shows()
    }

    fn choice(&self) -> &Choice {
        self.model.sync.choice().expect("something to choose from")
    }

    fn over(&self) -> &Over {
        self.model.sync.over().expect("it is over")
    }

    fn library(&mut self, event: LibraryEvent) {
        self.inbox.push_back(AppMessage::LibraryEvent(event));
    }

    /// Its library says that it is read, if it is.
    fn answer(&mut self) {
        if unread(&self.model.tracks) == 0 {
            for (ticket, listens) in std::mem::take(&mut self.waiting) {
                let listens = if listens { self.listens.clone() } else { Vec::new() };
                self.library(LibraryEvent::Settled { ticket, listens });
            }
        }
    }

    /// A song was heard for so many seconds, this many minutes before
    /// [`EVENING`].
    fn heard(&mut self, title: &str, minutes: i64, seconds: u64) {
        let started = Moment { utc_ms: EVENING - minutes * 60_000, offset_min: 60 };
        let track_id = self.id_of(title).unwrap();
        let end = Some(ListenEnd::Finished);
        self.listens.push(Listen { track_id, started, heard_ms: seconds * 1_000, counted: true, end });
    }

    /// What was heard, by the titles of the songs: minutes before
    /// [`EVENING`] and seconds.
    fn history(&self) -> Vec<(&str, i64, u64)> {
        let listens = self.listens.iter();
        let mut history: Vec<(&str, i64, u64)> = listens
            .map(|listen| {
                let title = self.model.track(listen.track_id).unwrap().title.as_str();
                (title, (EVENING - listen.started.utc_ms) / 60_000, listen.heard_ms / 1_000)
            })
            .collect();
        history.sort_unstable();
        history
    }

    /// Writes down `listen` too: of one it has, the longer.
    fn merge(&mut self, listen: Listen) {
        let is_it = |own: &&mut Listen| (own.track_id, own.started.utc_ms) == (listen.track_id, listen.started.utc_ms);
        match self.listens.iter_mut().find(is_it) {
            Some(own) => own.heard_ms = own.heard_ms.max(listen.heard_ms),
            None => self.listens.push(listen),
        }
    }
}

/// A moment of an evening on which plays are synced.
const EVENING: i64 = 1_750_000_000_000;

/// `letter` with what a version that knows nothing of plays says and reads.
fn as_old(letter: Vec<u8>) -> Vec<u8> {
    let Some((run, Word::Page { page, of, now_ms, lines })) = letters::read(&letter) else {
        return letter;
    };
    let mut told = Vec::new();
    for line in lines.split(|&byte| byte == b'\n').filter(|line| !line.is_empty()) {
        let mut line: serde_json::Value = serde_json::from_slice(line).unwrap();
        line.as_object_mut().unwrap().retain(|key, _| key != "plays" && key != "heard");
        told.extend(line.to_string().bytes().chain(*b"\n"));
    }
    letters::letter(run, &Word::Page { page, of, now_ms, lines: told })
}

impl Pair {
    fn new(computer: &[&str], phone: &[&str]) -> Self {
        let apps = [App::new("Computer", 1, computer), App::new("Phone", 2, phone)];
        let mut pair = Self { apps, is_near: false, lost: 0, holds: false, held: Vec::new() };
        for at in [COMPUTER, PHONE] {
            pair.send(at, AppMessage::Sync(Message::OverClosed));
        }
        pair.run();
        pair.meet(true);
        pair
    }

    /// Two on whose clocks it is [`EVENING`].
    fn of_an_evening(computer: &[&str], phone: &[&str]) -> Self {
        let mut pair = Self::new(computer, phone);
        for app in &mut pair.apps {
            app.model.clock = || moment(EVENING);
        }
        pair
    }

    /// Compares on the device `at`, which is to find nothing to do.
    fn finds_nothing(&mut self, at: usize) {
        self.compare(at);
        let said = self.apps[at].model.sync.said().map(|(said, _)| said.as_str());
        let other = self.apps[1 - at].name;
        let same = format!("This device and {other} have the same songs, playlists, ratings and play history.");
        assert_eq!(said, Some(same.as_str()));
    }

    /// The two are there for each other, or no longer.
    fn meet(&mut self, is_near: bool) {
        self.is_near = is_near;
        for at in [COMPUTER, PHONE] {
            let other = &self.apps[1 - at];
            let there = Device {
                id: other.id,
                name: other.name.to_owned(),
                is_marked: false,
                paired: true,
                near: is_near,
                ready: is_near.then_some(Abilities { receives: other.receives }),
            };
            if !is_near {
                let waiting = std::mem::take(&mut self.apps[at].inbox);
                let is_letter = |message: &AppMessage| {
                    matches!(message, AppMessage::Sync(Message::Linked(Event::Told { .. })))
                };
                self.lost += waiting.iter().filter(|message| is_letter(message)).count();
                self.apps[at].inbox = waiting.into_iter().filter(|message| !is_letter(message)).collect();
            }
            self.tell(at, Event::Devices(vec![there]));
        }
        self.run();
    }

    fn tell(&mut self, at: usize, event: Event) {
        self.apps[at].inbox.push_back(AppMessage::Sync(Message::Linked(event)));
    }

    fn send(&mut self, at: usize, message: AppMessage) {
        self.apps[at].inbox.push_back(message);
    }

    fn press(&mut self, at: usize, message: Message) {
        self.send(at, AppMessage::Sync(message));
        self.run();
    }

    /// Has both do what they are told until nothing is left to do.
    fn run(&mut self) {
        while self.step() {}
    }

    fn step(&mut self) -> bool {
        let Some(at) = [COMPUTER, PHONE].into_iter().find(|&at| !self.apps[at].inbox.is_empty()) else {
            return false;
        };
        self.step_of(at);
        true
    }

    /// The device `at` takes the next thing it was told.
    fn step_of(&mut self, at: usize) {
        let message = self.apps[at].inbox.pop_front().expect("something is told");
        for effect in crate::app::update(&mut self.apps[at].model, message) {
            match effect {
                Effect::Sync(Work::Link(command)) => self.link(at, command),
                Effect::Sync(Work::Wait { turn, after }) => self.apps[at].wait = Some((turn, after)),
                Effect::Sync(asked) => {
                    if let Some(message) = work(asked) {
                        self.send(at, AppMessage::Sync(message));
                    }
                }
                Effect::Library(command) => self.library(at, command),
                _ => {}
            }
        }
    }

    fn link(&mut self, at: usize, command: Command) {
        self.apps[at].links.push(command.clone());
        match command {
            Command::Open { .. } => self.tell(at, Event::Opened(Vec::new())),
            Command::Tell { letter, .. } if self.is_near => {
                let from = self.apps[at].id;
                let is_old = self.apps.iter().any(|app| app.is_old);
                let letter = if is_old { as_old(letter) } else { letter };
                self.tell(1 - at, Event::Told { from, letter: letter.into() });
            }
            Command::Send { files, .. } if self.holds => {
                self.held.extend(files.into_iter().map(|file| (at, file)));
            }
            Command::Send { files, .. } => files.into_iter().for_each(|file| self.carry(at, file)),
            // One that is away hears nothing of it, and goes on.
            Command::Stop(_) if !self.is_near => self.held.retain(|(from, _)| *from != at),
            Command::Stop(_) => {
                self.held.clear();
                let from = self.apps[at].id;
                self.tell(1 - at, Event::Stopped { device: from, by_it: true });
            }
            _ => {}
        }
    }

    /// Carries a file whole.
    fn carry(&mut self, at: usize, file: Outgoing) {
        let (here, there) = (self.apps[at].id, self.apps[1 - at].id);
        let name = file.name.last().unwrap().clone();
        self.apps[1 - at].files += 1;
        let number = self.apps[1 - at].files + 700;
        let path = PathBuf::from(format!("/{}/{}", self.apps[1 - at].name, file.name.join("/")));
        let begun = Step::Begun { of: file.file, name, size: 1_000 };
        let done = |path| Step::Done { path, already: false };
        for step in [begun.clone(), done(Some(path.clone()))] {
            self.tell(1 - at, Event::File { device: here, way: Way::From, file: number, step });
        }
        for step in [begun, done(None)] {
            self.tell(at, Event::File { device: there, way: Way::To, file: file.file, step });
        }
        // The library finds it only as it scans.
        let title = path.file_stem().unwrap().to_string_lossy().into_owned();
        let app = &mut self.apps[1 - at];
        let mut track = song(app.next_id, &title);
        track.path = path;
        app.next_id += 1;
        FOUND.with_borrow_mut(|found| found.push((app.id, track)));
    }

    /// The library of the device `at`, which answers as the real one does:
    /// nothing at all to a scan that finds nothing, and a ticket once
    /// everything is read.
    fn library(&mut self, at: usize, command: LibraryCommand) {
        let app = &mut self.apps[at];
        if let LibraryCommand::Settle { ticket, rescans } = command {
            if rescans {
                let mut found = Vec::new();
                FOUND.with_borrow_mut(|all| {
                    all.retain(|(id, track)| {
                        let is_own = *id == app.id;
                        if is_own {
                            found.push(track.clone());
                        }
                        !is_own
                    });
                });
                if !found.is_empty() {
                    app.library(LibraryEvent::Changed(found));
                    app.library(LibraryEvent::Complete);
                }
            }
            app.waiting.push((ticket, !rescans));
            app.answer();
        }
        if let LibraryCommand::MergeListens(listens) = &command {
            listens.iter().for_each(|listen| app.merge(*listen));
        }
        app.asked.push(command);
    }

    /// The user of the device `at` compares, and has what is ticked done.
    fn compare(&mut self, at: usize) {
        let other = self.apps[1 - at].id;
        self.press(at, Message::SyncPressed(other));
    }

    /// What came of the playlists of the device `at`.
    fn lists(&self, at: usize) -> Vec<&LibraryCommand> {
        let asked = self.apps[at].asked.iter();
        asked
            .filter(|command| {
                matches!(command, LibraryCommand::CreatePlaylist { .. } | LibraryCommand::AddToPlaylist { .. })
            })
            .collect()
    }
}

thread_local! {
    /// The files that lie in a library's folder and are yet to be found.
    static FOUND: std::cell::RefCell<Vec<(DeviceId, Track)>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[test]
fn songs_playlists_and_ratings_go_both_ways_and_each_side_is_told_what_came_from_whom() {
    let mut pair = Pair::new(&["One", "Two", "Three"], &["Three", "Four"]);
    pair.apps[COMPUTER].list(50, "Road", &["Three", "One"]);
    pair.apps[PHONE].list(60, "road", &["Three", "Four"]);
    pair.apps[COMPUTER].rate("One", 5, 7);
    pair.apps[PHONE].rate("Three", 2, 7);
    pair.compare(COMPUTER);
    assert_eq!(pair.apps[COMPUTER].choice().sum(Way::To), (2, 2_000));
    assert_eq!(pair.apps[COMPUTER].choice().sum(Way::From), (1, 1_000));
    assert!(matches!(pair.apps[PHONE].shown(), Shown::Busy(said) if said.contains("Choose on Computer")));

    pair.press(COMPUTER, Message::StartPressed);
    assert_eq!(pair.apps[COMPUTER].titles(), ["Four", "One", "Three", "Two"]);
    assert_eq!(pair.apps[PHONE].titles(), ["Four", "One", "Three", "Two"]);
    let (one, four) = (pair.apps[PHONE].id_of("One").unwrap(), pair.apps[COMPUTER].id_of("Four").unwrap());
    let grows = |playlist, track| LibraryCommand::AddToPlaylist { playlist, tracks: vec![track] };
    assert_eq!(pair.lists(COMPUTER), [&grows(50, four)]);
    assert_eq!(pair.lists(PHONE), [&grows(60, one)]);
    assert_eq!((pair.apps[PHONE].stars("One"), pair.apps[COMPUTER].stars("Three")), (Some(5), Some(2)));
    let over = pair.apps[PHONE].over();
    assert_eq!(over.lines[0], "2 songs came from Computer \u{b7} 2.0 KB");
    assert_eq!(over.lines[1], "1 song went to Computer \u{b7} 1000 bytes");
    assert_eq!(over.lines[2], "1 playlist here got songs at its end");
    assert_eq!((&over.ended, over.failed.len()), (&None, 0));
    assert_eq!(pair.apps[COMPUTER].over().lines[0], "1 song came from Phone \u{b7} 1000 bytes");
    let changed = "Favourites and ratings here: 1 rating given or changed";
    assert_eq!((over.lines[3].as_str(), pair.apps[COMPUTER].over().lines[3].as_str()), (changed, changed));

    // Once more, there is nothing left to do.
    pair.apps[COMPUTER].asked.clear();
    pair.compare(PHONE);
    let choice = pair.apps[PHONE].choice();
    assert_eq!((choice.sum(Way::To).0, choice.sum(Way::From).0), (0, 0));
}

#[test]
fn a_playlist_that_fills_itself_is_made_on_the_other_side_by_its_rules() {
    let mut pair = Pair::new(&["One"], &["One"]);
    let rules = "{\"of a later version\":1}";
    let smart = Playlist { id: 50, name: "Loved".to_owned(), tracks: vec![1], smart: Some(Kept::read(rules.to_owned())) };
    pair.apps[COMPUTER].model.playlists.set(vec![smart]);
    pair.compare(PHONE);
    pair.press(PHONE, Message::StartPressed);
    let asked = pair.apps[PHONE].asked.last();
    let made = LibraryCommand::CreateSmartPlaylist { name: "Loved".to_owned(), smart: Kept::read(rules.to_owned()) };
    assert_eq!(asked, Some(&made));
    assert_eq!(pair.apps[PHONE].over().lines, ["1 playlist here is new"]);
}

#[test]
fn nothing_to_sync_is_told_and_ends_it_on_both() {
    let mut pair = Pair::new(&["One"], &["One"]);
    pair.compare(COMPUTER);
    let (said, is_wrong) = pair.apps[COMPUTER].model.sync.said().unwrap();
    assert!(said.contains("have the same") && !is_wrong);
    assert_eq!(pair.apps[PHONE].shown(), Shown::Devices);
}

#[test]
fn a_library_that_is_still_read_is_waited_for_on_either_side() {
    for at in [COMPUTER, PHONE] {
        let mut pair = Pair::new(&["One", "Two"], &["One"]);
        pair.apps[at].model.tracks[0].metadata_state = MetadataState::Pending;
        pair.compare(COMPUTER);
        let shown = pair.apps[COMPUTER].shown();
        assert!(matches!(&shown, Shown::Busy(said) if said.contains("read")), "{shown:?}");
        // Nothing of it is taken for a song the other lacks.
        let mut read = pair.apps[at].model.tracks[0].clone();
        read.metadata_state = MetadataState::Ready;
        pair.apps[at].library(LibraryEvent::MetadataBatch(vec![read]));
        pair.run();
        pair.apps[at].answer();
        pair.run();
        assert_eq!(pair.apps[COMPUTER].choice().sum(Way::To).0, 1);
        assert_eq!(pair.apps[COMPUTER].choice().sum(Way::From).0, 0);
    }
}

#[test]
fn a_song_on_a_drive_that_is_unplugged_is_not_sent_here_again() {
    let mut pair = Pair::new(&["One"], &["One", "Two"]);
    pair.apps[COMPUTER].model.tracks[0].present = false;
    // Deleted, it may come back; out of reach with its folder, it is here.
    pair.compare(COMPUTER);
    assert_eq!(pair.apps[COMPUTER].choice().sum(Way::From).0, 2);
    pair.press(COMPUTER, Message::LeavePressed);
    pair.apps[COMPUTER].model.folders[0].available = false;
    pair.apps[COMPUTER].model.folders.push(Folder { id: 2, path: "/other".into(), available: true });
    pair.compare(COMPUTER);
    assert_eq!(pair.apps[COMPUTER].choice().sum(Way::From).0, 1);
}

#[test]
fn songs_that_come_go_in_no_copy_of_a_folder_and_their_folder_joins_the_library() {
    let Some((cache, music)) = crate::platform::cache_dir().zip(crate::platform::audio_dir()) else {
        return;
    };
    let mut pair = Pair::new(&["One"], &["One", "Two"]);
    let copy = Folder { id: 1, path: cache.join("nsh-picked-1/0/Tapes"), available: true };
    pair.apps[COMPUTER].model.folders = vec![copy];
    assert_eq!(into(&pair.apps[COMPUTER].model), Some(music.clone()));
    let adds = |pair: &Pair| pair.apps[COMPUTER].asked.contains(&LibraryCommand::AddFolder(music.clone()));
    pair.compare(COMPUTER);
    // Not for a look at what there would be to sync.
    assert!(!adds(&pair));
    pair.press(COMPUTER, Message::StartPressed);
    assert!(adds(&pair));
}

#[test]
fn a_break_loses_nothing_whatever_was_on_its_way() {
    // The line breaks after this many things were done, whatever they are.
    let mut lost = 0;
    for after in 0..80 {
        let mut pair = Pair::new(&["One", "Two"], &["Three"]);
        pair.apps[COMPUTER].list(50, "Mix", &["One", "Two"]);
        let mut left = after;
        let mut breaks = |pair: &mut Pair| {
            while pair.step() {
                left -= 1;
                if left == 0 {
                    pair.meet(false);
                    pair.meet(true);
                }
            }
        };
        let phone = pair.apps[PHONE].id;
        pair.send(COMPUTER, AppMessage::Sync(Message::SyncPressed(phone)));
        breaks(&mut pair);
        pair.send(COMPUTER, AppMessage::Sync(Message::StartPressed));
        breaks(&mut pair);
        lost += pair.lost;
        for at in [COMPUTER, PHONE] {
            assert_eq!(pair.apps[at].titles(), ["One", "Three", "Two"], "after {after}");
            assert_eq!(pair.apps[at].over().ended, None, "after {after}");
        }
        assert_eq!(pair.lists(PHONE).len(), 1, "after {after}");
    }
    assert!(lost > 5, "the breaks hit no letter");
}

#[test]
fn the_last_word_that_was_lost_is_said_again() {
    let mut pair = Pair::new(&["One"], &[]);
    pair.compare(COMPUTER);
    // Its file goes before it is sent, which only the computer knows of.
    let one = pair.apps[COMPUTER].id_of("One").unwrap();
    let position = pair.apps[COMPUTER].model.track_positions[&one];
    pair.apps[COMPUTER].model.tracks[position].present = false;
    pair.send(COMPUTER, AppMessage::Sync(Message::StartPressed));
    while pair.apps[COMPUTER].model.sync.over().is_none() {
        assert!(pair.step());
    }
    pair.meet(false);
    assert!(pair.lost > 0 && matches!(pair.apps[PHONE].shown(), Shown::Going { is_away: true, .. }));
    pair.meet(true);
    assert_eq!(pair.apps[PHONE].over().failed, [("One".to_owned(), Failure::Unread)]);
    assert_eq!(pair.apps[PHONE].over().ended, None);
}

#[test]
fn a_sync_that_is_stopped_keeps_what_came_and_says_so_on_both() {
    for stops in [COMPUTER, PHONE] {
        let mut pair = Pair::new(&["One", "Two"], &[]);
        pair.apps[COMPUTER].list(50, "Mix", &["One", "Two"]);
        pair.holds = true;
        pair.compare(COMPUTER);
        pair.press(COMPUTER, Message::StartPressed);
        assert!(matches!(pair.apps[PHONE].shown(), Shown::Going { is_away: false, .. }));
        assert_eq!(pair.apps[PHONE].model.sync.going().unwrap().whole(), ("0 of 2 songs".to_owned(), 0.0));
        let (at, file) = pair.held.remove(0);
        pair.carry(at, file);
        pair.run();
        pair.press(stops, Message::LeavePressed);
        assert_eq!(pair.apps[PHONE].titles(), ["One"]);
        // The playlist is made of what is there.
        let one = pair.apps[PHONE].id_of("One").unwrap();
        let made = LibraryCommand::CreatePlaylist { name: "Mix".to_owned(), tracks: vec![one] };
        assert_eq!(pair.lists(PHONE), [&made]);
        for at in [COMPUTER, PHONE] {
            let ended = pair.apps[at].over().ended.clone().unwrap();
            assert!(ended.contains("Songs that already arrived stay"), "{ended}");
            assert_eq!(ended.starts_with("The sync was stopped."), at == stops);
        }
        assert_eq!(pair.apps[PHONE].over().lines[0], "1 of 2 songs came from Computer \u{b7} 1000 bytes");
        // It ended early, and is not told as if songs had failed.
        assert_eq!((pair.apps[PHONE].over().failed.len(), pair.apps[PHONE].over().more), (0, 0));
    }
}

#[test]
fn a_device_whose_app_was_closed_in_between_ends_the_sync_on_the_other() {
    let mut pair = Pair::new(&["One"], &[]);
    pair.compare(COMPUTER);
    pair.meet(false);
    pair.apps[PHONE].model.sync.run = None;
    pair.meet(true);
    assert_eq!(pair.apps[COMPUTER].shown(), Shown::Devices);
    assert!(pair.apps[COMPUTER].model.sync.said().unwrap().0.contains("closed on Phone"));

    // And the same once files go.
    pair.holds = true;
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    pair.meet(false);
    assert!(matches!(pair.apps[COMPUTER].shown(), Shown::Going { is_away: true, .. }));
    pair.apps[PHONE].model.sync.run = None;
    pair.meet(true);
    assert!(pair.apps[COMPUTER].over().ended.as_ref().unwrap().contains("closed on Phone"));
}

#[test]
fn a_device_that_does_not_come_back_is_not_waited_for_for_good() {
    let mut pair = Pair::new(&["One"], &[]);
    pair.holds = true;
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    pair.meet(false);
    let (turn, after) = pair.apps[COMPUTER].wait.unwrap();
    assert_eq!(after, PATIENCE);
    // An earlier wait is of nothing any more.
    pair.press(COMPUTER, Message::Waited(turn - 1));
    assert!(matches!(pair.apps[COMPUTER].shown(), Shown::Going { .. }));
    pair.press(COMPUTER, Message::Waited(turn));
    assert!(pair.apps[COMPUTER].over().ended.as_ref().unwrap().contains("did not come back"));
}

#[test]
fn songs_that_do_not_make_it_are_told_by_name_on_both() {
    let mut pair = Pair::new(&["One", "Two"], &[]);
    pair.holds = true;
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    let held = std::mem::take(&mut pair.held);
    let [(_, one), (at, two)] = <[_; 2]>::try_from(held).ok().unwrap();
    let phone = pair.apps[PHONE].id;
    // The phone has no room for one of them.
    let computer = pair.apps[COMPUTER].id;
    let begun = Step::Begun { of: one.file, name: "One.flac".to_owned(), size: 1_000 };
    for step in [begun, Step::Failed(Failure::Full)] {
        pair.tell(PHONE, Event::File { device: computer, way: Way::From, file: 1, step });
    }
    let full = Step::Failed(Failure::Full);
    pair.tell(COMPUTER, Event::File { device: phone, way: Way::To, file: one.file, step: full });
    pair.carry(at, two);
    pair.run();
    assert_eq!(pair.apps[COMPUTER].over().failed, [("One".to_owned(), Failure::Full)]);
    assert_eq!(pair.apps[PHONE].over().failed, [("One.flac".to_owned(), Failure::Full)]);
    assert_eq!(pair.apps[PHONE].over().more, 0);
}

#[test]
fn two_that_ask_each_other_at_once_have_one_choose() {
    let mut pair = Pair::new(&["One"], &["Two"]);
    pair.apps[PHONE].model.clock = || moment(100_001);
    let (computer, phone) = (pair.apps[COMPUTER].id, pair.apps[PHONE].id);
    pair.send(COMPUTER, AppMessage::Sync(Message::SyncPressed(phone)));
    pair.send(PHONE, AppMessage::Sync(Message::SyncPressed(computer)));
    pair.run();
    assert_eq!(pair.apps[COMPUTER].shown(), Shown::Choosing);
    assert!(matches!(pair.apps[PHONE].shown(), Shown::Busy(_)));
}

#[test]
fn a_device_in_a_sync_takes_no_other() {
    let mut pair = Pair::new(&["One"], &["Two"]);
    pair.compare(COMPUTER);
    let stranger = device(9);
    let ask = letters::letter(5, &Word::Ask);
    pair.tell(COMPUTER, Event::Told { from: stranger, letter: ask.into() });
    pair.run();
    let Some(Command::Tell { to, letter }) = pair.apps[COMPUTER].links.last() else {
        panic!("nothing was answered");
    };
    assert_eq!((*to, letters::read(letter)), (stranger, Some((5, Word::Refused(Refusal::Busy)))));
    assert_eq!(pair.apps[COMPUTER].shown(), Shown::Choosing);
}

#[test]
fn the_link_is_open_only_while_the_tab_shows_or_a_sync_is_under_way() {
    let mut pair = Pair::new(&["One"], &[]);
    let leave = AppMessage::Tabs(tabs::Message::Close(tabs::Kind::Sync));
    let is_open = |pair: &Pair| {
        let links = pair.apps[COMPUTER].links.iter();
        links.fold(false, |open, command| match command {
            Command::Open { .. } => true,
            Command::Close => false,
            _ => open,
        })
    };
    assert!(is_open(&pair));
    // A sync outlives the tab, and the link the sync only by a moment.
    pair.holds = true;
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    pair.send(COMPUTER, leave.clone());
    pair.run();
    assert!(is_open(&pair));
    assert_eq!(pair.apps[COMPUTER].links.last(), Some(&Command::Search(false)));
    let (at, file) = pair.held.remove(0);
    pair.carry(at, file);
    pair.run();
    assert!(pair.apps[COMPUTER].over().ended.is_none() && is_open(&pair));
    let (turn, after) = pair.apps[COMPUTER].wait.unwrap();
    assert_eq!(after, LINGER);
    pair.press(COMPUTER, Message::Waited(turn));
    assert!(!is_open(&pair));

    // With the tab open it is over as soon, and the tab goes on looking.
    pair.send(PHONE, AppMessage::Leaving(crate::app::leaving::Message::Launched));
    pair.run();
    let (turn, after) = pair.apps[PHONE].wait.unwrap();
    assert_eq!((after, pair.apps[PHONE].model.sync.lingers), (LINGER, true));
    pair.press(PHONE, Message::Waited(turn));
    let after = pair.apps[PHONE].wait.unwrap().1;
    assert_eq!((after, pair.apps[PHONE].model.sync.lingers), (PATIENCE, false));

    // Looked at for long enough, the tab looks no more until it is asked to.
    let open = AppMessage::Tabs(tabs::Message::Open(tabs::Kind::Sync));
    pair.send(COMPUTER, open);
    pair.run();
    assert!(is_open(&pair));
    let (turn, _) = pair.apps[COMPUTER].wait.unwrap();
    pair.press(COMPUTER, Message::Waited(turn));
    assert!(!is_open(&pair) && !pair.apps[COMPUTER].model.sync.looks());
    pair.press(COMPUTER, Message::LookPressed);
    assert!(is_open(&pair));
}

#[test]
fn a_link_that_cannot_run_says_why_and_is_not_tried_over_and_over() {
    let mut pair = Pair::new(&[], &[]);
    pair.apps[COMPUTER].links.clear();
    pair.tell(COMPUTER, Event::Closed(Some("No network.".to_owned())));
    pair.run();
    assert_eq!(pair.apps[COMPUTER].model.sync.broken(), Some("No network."));
    assert!(pair.apps[COMPUTER].links.is_empty());
    pair.press(COMPUTER, Message::LookPressed);
    assert!(matches!(pair.apps[COMPUTER].links.first(), Some(Command::Open { .. })));
}

#[test]
fn songs_are_put_in_the_folder_that_was_chosen_while_it_is_there() {
    let mut pair = Pair::new(&[], &[]);
    let folders = ["/a", "/b"].map(|path| Folder { id: 1, path: path.into(), available: true });
    pair.apps[COMPUTER].library(LibraryEvent::Folders(folders.to_vec()));
    pair.press(COMPUTER, Message::FolderChosen("/b".into()));
    let opened = |pair: &Pair| match pair.apps[COMPUTER].links.iter().rev().find(|it| matches!(it, Command::Open { .. })) {
        Some(Command::Open { into, .. }) => into.clone(),
        _ => None,
    };
    assert_eq!(opened(&pair), Some("/b".into()));
    let mut gone = folders.to_vec();
    gone[1].available = false;
    pair.apps[COMPUTER].library(LibraryEvent::Folders(gone));
    pair.run();
    assert_eq!(opened(&pair), Some("/a".into()));
}

/// Has the computer in a sync that a phone chose for, which says no word but
/// those a test has it say; and what the phone tells it.
fn told_by_a_phone(songs: &[&str]) -> (Pair, impl Fn(&mut Pair, &Word)) {
    let mut pair = Pair::new(songs, &[]);
    // Nothing gets through to the phone, so that nothing of its answers.
    pair.is_near = false;
    let from = pair.apps[PHONE].id;
    let said = move |pair: &mut Pair, word: &Word| {
        pair.tell(COMPUTER, Event::Told { from, letter: letters::letter(5, word).into() });
        pair.run();
    };
    said(&mut pair, &Word::Ask);
    assert!(matches!(pair.apps[COMPUTER].shown(), Shown::Busy(_)));
    (pair, said)
}

const PLAY: Play = Play {
    started: Moment { utc_ms: EVENING, offset_min: 60 },
    heard_ms: 9_000,
    counted: true,
    end: None,
};

fn page(plan: &Plan) -> Word {
    Word::Page { page: 0, of: 1, now_ms: EVENING, lines: plan.pages().remove(0) }
}

#[test]
fn a_plan_that_names_what_there_is_not_does_nothing_and_comes_to_an_end() {
    let (mut pair, said) = told_by_a_phone(&["One"]);
    let plan = Plan {
        sends: vec![7, usize::MAX, 7],
        gets: (0, 0),
        gains: vec![letters::Gain { name: "Mix".to_owned(), onto: Some(9), songs: vec![Item::There(8), Item::Comes(3)], rules: None }],
        words: vec![(Item::There(6), Opinion::default()), (Item::Comes(usize::MAX), Opinion::default())],
        plays: vec![
            (Item::There(6), PLAY),
            (Item::Comes(usize::MAX), PLAY),
            // Of a song there is, but of no time and no length there can be.
            (Item::There(0), Play { started: moment(0), ..PLAY }),
            (Item::There(0), Play { heard_ms: 25 * 3_600_000, ..PLAY }),
        ],
    };
    said(&mut pair, &page(&plan));
    assert!(pair.lists(COMPUTER).is_empty() && pair.apps[COMPUTER].listens.is_empty());
    assert!(!pair.apps[COMPUTER].links.iter().any(|command| matches!(command, Command::Send { .. })));
    // The song there is not is told of, once.
    assert_eq!(pair.apps[COMPUTER].over().failed.len(), 1);
}

#[test]
fn a_song_that_is_asked_for_twice_goes_once() {
    let (mut pair, said) = told_by_a_phone(&["One", "Two"]);
    pair.holds = true;
    said(&mut pair, &page(&Plan { sends: vec![1, 0, 1], ..Plan::default() }));
    assert_eq!(pair.held.len(), 2);
    for (at, file) in std::mem::take(&mut pair.held) {
        pair.carry(at, file);
    }
    pair.run();
    assert_eq!(pair.apps[COMPUTER].over().lines, ["2 songs went to Phone \u{b7} 2.0 KB"]);
}

#[test]
fn songs_the_other_device_promised_and_did_not_send_are_missed() {
    let (mut pair, said) = told_by_a_phone(&["One"]);
    said(&mut pair, &page(&Plan { gets: (3, 3_000), ..Plan::default() }));
    said(&mut pair, &Word::Sent { failed: Vec::new(), count: 0 });
    let over = pair.apps[COMPUTER].over();
    assert_eq!((over.lines[0].as_str(), over.more), ("0 of 3 songs came from Phone \u{b7} 0 bytes", 3));
}

#[test]
fn what_another_device_takes_away_is_told_where_nobody_agreed_to_it() {
    let mut pair = Pair::new(&["One"], &["One"]);
    pair.apps[PHONE].rate("One", 4, 5);
    pair.apps[COMPUTER].rate("One", 0, 9);
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    assert_eq!(pair.apps[PHONE].over().lines, ["Favourites and ratings here: 1 rating taken away"]);
}

#[test]
fn a_sync_ends_though_a_song_that_came_is_not_in_the_library() {
    let mut pair = Pair::new(&["One", "Two"], &[]);
    pair.apps[COMPUTER].list(50, "Mix", &["One", "Two"]);
    pair.holds = true;
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    let mut held = std::mem::take(&mut pair.held);
    let (at, two) = held.pop().unwrap();
    let (at_one, one) = held.pop().unwrap();
    pair.carry(at_one, one);
    // It was deleted before the library ever saw it.
    FOUND.with_borrow_mut(Vec::clear);
    pair.carry(at, two);
    pair.run();
    assert_eq!(pair.apps[PHONE].titles(), ["Two"]);
    assert_eq!(pair.lists(PHONE).len(), 1);
    assert_eq!(pair.apps[PHONE].shown(), Shown::Devices);
}

#[test]
fn a_library_that_does_not_answer_can_be_left_with_what_is_there() {
    let mut pair = Pair::new(&["One"], &["Two"]);
    pair.compare(COMPUTER);
    pair.apps[PHONE].model.tracks[0].metadata_state = MetadataState::Pending;
    pair.press(COMPUTER, Message::StartPressed);
    assert!(matches!(pair.apps[PHONE].shown(), Shown::Busy(said) if said.contains("Adding")));
    pair.press(PHONE, Message::LeavePressed);
    assert_eq!(pair.apps[PHONE].over().ended, None);
    assert_eq!(pair.apps[PHONE].shown(), Shown::Devices);
}

#[test]
fn a_file_is_known_by_the_name_the_system_takes_for_the_same() {
    let landed = [(1, PathBuf::from("/Phone/The Beatles/One.flac"))].into();
    let mut pair = Pair::new(&[], &["One"]);
    pair.apps[PHONE].model.tracks[0].path = "/Phone/the beatles/One.flac".into();
    let found = tracks_at(&pair.apps[PHONE].model, &landed).len();
    assert_eq!(found, usize::from(IGNORES_CASE));
    for ignores in [true, false] {
        assert_eq!(spelled(Path::new("/A/\u{d6}"), ignores) == spelled(Path::new("/a/\u{f6}"), ignores), ignores);
    }
}

#[test]
fn a_sync_that_was_stopped_while_the_other_was_away_ends_there_as_it_is_back() {
    let mut pair = Pair::new(&["One", "Two"], &["Three"]);
    pair.holds = true;
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    pair.meet(false);
    pair.press(COMPUTER, Message::LeavePressed);
    assert!(pair.apps[COMPUTER].over().ended.is_some());
    // Nothing is taken from the phone any more, whatever it goes on with.
    let phone = pair.apps[PHONE].id;
    let takes = pair.apps[COMPUTER].links.iter().rev().find_map(|command| match command {
        Command::Take { from, takes } => Some((*from, *takes)),
        _ => None,
    });
    assert_eq!(takes, Some((phone, false)));
    assert!(matches!(pair.apps[PHONE].shown(), Shown::Going { is_away: true, .. }));
    pair.meet(true);
    assert!(pair.apps[PHONE].over().ended.as_ref().unwrap().contains("stopped on Computer"));
}

#[test]
fn a_device_that_had_nothing_to_get_is_not_said_to_have_been_closed() {
    let mut pair = Pair::new(&[], &["One"]);
    pair.compare(COMPUTER);
    pair.send(COMPUTER, AppMessage::Sync(Message::StartPressed));
    // It does its own part, and the plan of the phone is written out.
    pair.step_of(COMPUTER);
    pair.step_of(COMPUTER);
    // The phone does its part alone, and the line breaks on its answers.
    while pair.apps[PHONE].model.sync.run.is_some() {
        pair.step_of(PHONE);
    }
    pair.meet(false);
    assert!(pair.lost > 0);
    pair.meet(true);
    assert_eq!(pair.apps[COMPUTER].titles(), ["One"]);
    assert_eq!(pair.apps[COMPUTER].over().ended, None);
}

#[test]
fn a_break_as_the_library_is_told_does_not_shift_its_times() {
    let mut pair = Pair::new(&["One"], &["One"]);
    pair.apps[COMPUTER].rate("One", 5, 95_000);
    pair.apps[PHONE].rate("One", 2, 90_000);
    let phone = pair.apps[PHONE].id;
    pair.send(COMPUTER, AppMessage::Sync(Message::SyncPressed(phone)));
    // The library is written out, and what is told of it is lost.
    while pair.apps[PHONE].model.sync.run.as_ref().is_none_or(|run| run.pages.is_empty()) {
        assert!(pair.step());
    }
    pair.meet(false);
    // Eight minutes later, on both.
    for app in &mut pair.apps {
        app.model.clock = || moment(580_000);
    }
    pair.meet(true);
    pair.press(COMPUTER, Message::StartPressed);
    assert_eq!((pair.apps[PHONE].stars("One"), pair.apps[COMPUTER].stars("One")), (Some(5), Some(5)));
    assert_eq!(pair.apps[PHONE].model.tracks[0].opinion.rating.changed_ms, Some(95_000));
}

#[test]
fn a_device_that_waits_for_a_user_who_is_gone_ends_it_and_one_who_is_there_keeps_it() {
    let mut pair = Pair::new(&["One"], &[]);
    pair.compare(COMPUTER);
    let (turn, after) = pair.apps[PHONE].wait.unwrap();
    assert_eq!(after, PATIENCE);
    // A tick on the computer gives it all its time again.
    pair.apps[COMPUTER].model.clock = || moment(200_000);
    pair.press(COMPUTER, Message::WayShown(Way::To));
    assert!(pair.apps[PHONE].wait.unwrap().0 > turn);
    pair.press(PHONE, Message::Waited(turn));
    assert!(matches!(pair.apps[PHONE].shown(), Shown::Busy(_)));
    let (turn, _) = pair.apps[PHONE].wait.unwrap();
    pair.press(PHONE, Message::Waited(turn));
    assert_eq!(pair.apps[PHONE].shown(), Shown::Devices);
    assert!(pair.apps[COMPUTER].model.sync.said().unwrap().0.contains("ended on Phone"));
}

#[test]
fn a_library_may_take_longer_to_read_than_a_user_is_waited_for() {
    for at in [COMPUTER, PHONE] {
        let mut pair = Pair::new(&["One"], &["Two"]);
        // The tab is left on the one that chooses: it waits no longer either.
        pair.compare(COMPUTER);
        pair.press(COMPUTER, Message::LeavePressed);
        let leave = AppMessage::Tabs(tabs::Message::Close(tabs::Kind::Sync));
        pair.apps[at].model.tracks[0].metadata_state = MetadataState::Pending;
        pair.compare(COMPUTER);
        pair.send(COMPUTER, leave);
        pair.run();
        for app in &pair.apps {
            assert_eq!(app.model.sync.waits, Waits::Nothing, "{} counts as {at} reads", app.name);
            assert!(matches!(app.shown(), Shown::Busy(said) if said.contains("still being read") || said.contains("still reading")));
        }
        // A break changes nothing of it.
        pair.meet(false);
        pair.meet(true);
        assert!(pair.apps.iter().all(|app| app.model.sync.waits == Waits::Nothing));
        // Once it is read there is a user to wait for, on both.
        pair.apps[at].model.tracks[0].metadata_state = MetadataState::Ready;
        pair.apps[at].answer();
        pair.run();
        assert_eq!(pair.apps[COMPUTER].shown(), Shown::Choosing);
        assert!(matches!(pair.apps[PHONE].shown(), Shown::Busy(said) if said.contains("Choose on Computer")));
        for app in &pair.apps {
            assert_eq!((app.model.sync.waits, app.wait.unwrap().1), (Waits::Look, PATIENCE));
        }
    }
}

#[test]
fn a_choice_behind_the_mini_player_is_waited_for_as_with_the_tab_left() {
    let mut pair = Pair::new(&["One"], &["Two"]);
    pair.compare(COMPUTER);
    assert_eq!(pair.apps[COMPUTER].shown(), Shown::Choosing);
    let toggled = || AppMessage::Mini(crate::app::mini::Message::Toggled);
    pair.send(COMPUTER, toggled());
    pair.run();
    let computer = &pair.apps[COMPUTER];
    assert_eq!((computer.model.sync.waits, computer.wait.unwrap().1), (Waits::Look, PATIENCE));
    pair.send(COMPUTER, toggled());
    pair.run();
    assert_eq!(pair.apps[COMPUTER].model.sync.waits, Waits::Nothing);
}

/// What the device `at` last had the link do with files of the other.
fn takes(pair: &Pair, at: usize) -> Option<bool> {
    pair.apps[at].links.iter().rev().find_map(|command| match command {
        Command::Take { takes, .. } => Some(*takes),
        _ => None,
    })
}

#[test]
fn a_song_whose_arrival_was_not_heard_of_is_taken_again_until_everything_was_sent() {
    let mut pair = Pair::new(&["One"], &[]);
    pair.holds = true;
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    // It arrives, and the line breaks before the computer hears of that.
    let (at, one) = pair.held.remove(0);
    pair.carry(at, one.clone());
    let is_file = |message: &AppMessage| matches!(message, AppMessage::Sync(Message::Linked(Event::File { .. })));
    pair.apps[COMPUTER].inbox.retain(|message| !is_file(message));
    pair.run();
    assert_eq!(pair.apps[PHONE].over().ended, None);
    assert_eq!(takes(&pair, PHONE), Some(true));
    pair.meet(false);
    pair.meet(true);
    let phone = pair.apps[PHONE].id;
    let done = Step::Done { path: None, already: true };
    pair.tell(COMPUTER, Event::File { device: phone, way: Way::To, file: one.file, step: done });
    pair.run();
    let over = pair.apps[COMPUTER].over();
    assert_eq!((&over.ended, over.failed.len(), over.more), (&None, 0, 0));
    // Everything was sent: from now on nothing is taken.
    assert_eq!(takes(&pair, PHONE), Some(false));
}

#[test]
fn a_song_that_is_not_taken_as_the_sync_is_over_there_is_not_told_as_failed() {
    let mut pair = Pair::new(&["One", "Two"], &[]);
    pair.holds = true;
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    pair.meet(false);
    pair.press(PHONE, Message::LeavePressed);
    // The link offers again as soon as the phone is there, before its app
    // has said a word.
    let phone = pair.apps[PHONE].id;
    for (_, file) in std::mem::take(&mut pair.held) {
        let step = Step::Failed(Failure::Stopped);
        pair.tell(COMPUTER, Event::File { device: phone, way: Way::To, file: file.file, step });
    }
    pair.run();
    assert!(matches!(pair.apps[COMPUTER].shown(), Shown::Going { .. }));
    pair.meet(true);
    let over = pair.apps[COMPUTER].over();
    assert!(over.ended.as_ref().unwrap().contains("stopped on Phone"));
    assert_eq!((over.failed.len(), over.more), (0, 0));
}

#[test]
fn a_playlist_whose_rules_no_sync_takes_is_left_out_and_said_to_be() {
    let mut pair = Pair::new(&["One", "Two"], &["One"]);
    let smart = |id, rules: String| Playlist { id, name: "Loved".to_owned(), tracks: Vec::new(), smart: Some(Kept::read(rules)) };
    let long = format!("{{\"later\":\"{}\"}}", "x".repeat(letters::MOST_RULES));
    pair.apps[COMPUTER].model.playlists.set(vec![smart(50, long.clone()), smart(51, "{\"later\":1}".to_owned())]);
    pair.compare(COMPUTER);
    let choice = pair.apps[COMPUTER].choice();
    let said = "1 playlist of this device that fills itself is left out: a sync takes 200, each with rules of up to 8.0 KB.";
    assert_eq!(choice.left_out(Way::To, "Phone").as_deref(), Some(said));
    assert_eq!(choice.left_out(Way::From, "Phone"), None);
    pair.press(COMPUTER, Message::StartPressed);
    let made = |command: &&LibraryCommand| matches!(command, LibraryCommand::CreateSmartPlaylist { .. });
    assert_eq!(pair.apps[PHONE].asked.iter().filter(made).count(), 1);

    // Alone it is no sync, and the two are not said to have the same.
    pair.apps[COMPUTER].model.playlists.set(vec![smart(50, long)]);
    pair.compare(PHONE);
    let (said, is_wrong) = pair.apps[PHONE].model.sync.said().unwrap();
    assert!(said.contains("1 playlist of Computer that fills itself is left out") && !is_wrong, "{said}");
    assert!(!said.contains("have the same"));
}

#[test]
fn an_album_of_many_artists_is_one_line_as_the_albums_tab_has_it() {
    let mut pair = Pair::new(&["One", "Two", "Three", "Four"], &[]);
    let mut tracks = pair.apps[COMPUTER].model.tracks.clone();
    for (track, (artist, folder)) in tracks.iter_mut().zip([("Ann", "Mix"), ("Bo", "Mix"), ("Cy", "Other"), ("Di", "Other")]) {
        let name = track.path.file_name().unwrap().to_owned();
        let path = PathBuf::from("/Computer").join(folder).join(&name);
        *track = song_at(track, path, artist);
    }
    let _ = pair.apps[COMPUTER].model.set_tracks(tracks);
    // From either side: the phone can tell neither folder nor tags.
    for at in [COMPUTER, PHONE] {
        pair.compare(at);
        let way = if at == COMPUTER { Way::To } else { Way::From };
        let choice = pair.apps[at].choice();
        let titles: Vec<String> = (0..2).map(|album| choice.row(way, Line::Album(album), "Phone").title).collect();
        // Another folder's of the same name is another album.
        assert_eq!(titles, ["Album \u{2014} Various Artists"; 2]);
        assert_eq!(choice.lines(way).len(), 3);
        pair.press(at, Message::LeavePressed);
    }
}

#[test]
fn an_app_that_says_it_closes_ends_the_sync_at_once_and_a_silent_one_is_not_promised_back() {
    let mut pair = Pair::new(&["One"], &[]);
    pair.holds = true;
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    pair.meet(false);
    let said = pair.apps[COMPUTER].model.sync.says_away();
    assert!(said.contains("If 618 Player is still open on it"), "{said}");
    let phone = pair.apps[PHONE].id;
    pair.tell(COMPUTER, Event::Strayed(phone));
    pair.run();
    assert!(pair.apps[COMPUTER].model.sync.says_away().contains("over the internet"));
    // On the network again, that is over.
    pair.meet(true);
    pair.meet(false);
    assert!(!pair.apps[COMPUTER].model.sync.says_away().contains("over the internet"));

    pair.tell(COMPUTER, Event::Left(phone));
    pair.run();
    assert!(pair.apps[COMPUTER].over().ended.as_ref().unwrap().contains("closed on Phone"));

    // So it is while its user chooses.
    pair.apps[PHONE].model.sync.run = None;
    pair.meet(true);
    pair.compare(COMPUTER);
    pair.tell(COMPUTER, Event::Left(phone));
    pair.run();
    assert_eq!(pair.apps[COMPUTER].shown(), Shown::Devices);
    assert!(pair.apps[COMPUTER].model.sync.said().unwrap().0.contains("closed on Phone"));
}

#[test]
fn a_sync_whose_device_is_away_tells_how_much_came_and_no_speed() {
    let mut pair = Pair::new(&["One", "Two"], &[]);
    pair.holds = true;
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    let from = pair.apps[COMPUTER].id;
    let moves = |pair: &mut Pair, file, step| {
        pair.tell(PHONE, Event::File { device: from, way: Way::From, file, step });
        pair.run();
    };
    moves(&mut pair, 1, Step::Begun { of: 0, name: "One.flac".to_owned(), size: 1_000 });
    // What is told first may be there from before.
    moves(&mut pair, 1, Step::Moved(100));
    moves(&mut pair, 1, Step::Moved(300));
    pair.apps[PHONE].model.clock = || moment(102_000);
    moves(&mut pair, 1, Step::Moved(500));
    let figures = |pair: &Pair| match pair.apps[PHONE].shown() {
        Shown::Going { from: Some(from), .. } => from.figures,
        other => panic!("{other:?}"),
    };
    assert_eq!(figures(&pair), "500 bytes of 2.0 KB \u{b7} 100 bytes/s \u{b7} 15 seconds left");
    pair.meet(false);
    assert_eq!(figures(&pair), "500 bytes of 2.0 KB");
    // Nor is the time away counted once it goes on.
    pair.apps[PHONE].model.clock = || moment(110_000);
    pair.meet(true);
    moves(&mut pair, 1, Step::Moved(600));
    assert_eq!(figures(&pair), "600 bytes of 2.0 KB");
}

#[test]
fn what_cannot_be_read_ends_the_sync() {
    let mut pair = Pair::new(&["One"], &[]);
    pair.meet(true);
    let from = pair.apps[PHONE].id;
    pair.is_near = false;
    pair.press(COMPUTER, Message::SyncPressed(from));
    let page = Word::Page { page: 0, of: 1, now_ms: 0, lines: b"not a line".to_vec() };
    pair.tell(COMPUTER, Event::Told { from, letter: letters::letter(100_000, &page).into() });
    pair.run();
    assert_eq!(pair.apps[COMPUTER].shown(), Shown::Devices);
    assert!(pair.apps[COMPUTER].model.sync.said().unwrap().1);
}

#[test]
fn an_app_that_closes_ends_the_link_once_and_has_it_again_should_it_come_back() {
    use crate::app::leaving::Message as Leaving;

    let mut pair = Pair::new(&["One"], &[]);
    pair.compare(COMPUTER);
    let model = &mut pair.apps[COMPUTER].model;
    let asks = |model: &mut Model, message: AppMessage| -> Vec<Work> {
        let effects = crate::app::update(model, message).into_iter();
        effects.filter_map(|effect| match effect {
            Effect::Sync(work) => Some(work),
            _ => None,
        }).collect()
    };
    // The window's end alone may leave the app running, where it goes on.
    assert_eq!(asks(model, AppMessage::Closing), []);
    assert_eq!(asks(model, AppMessage::Leaving(Leaving::Ending)), [Work::Finish]);
    assert_eq!(asks(model, AppMessage::Closing), []);
    assert_eq!(asks(model, AppMessage::Sync(Message::LookPressed)), []);
    assert_eq!(model.sync.shows(), Shown::Devices);
    let again = asks(model, AppMessage::Leaving(Leaving::Launched));
    assert!(matches!(&again[..], [Work::Link(Command::Open { .. }), Work::Wait { .. }]), "{again:?}");
}

#[test]
fn plays_that_overlap_are_the_same_on_both_after_a_sync_and_the_next_moves_none() {
    const HOUR: i64 = 3_600_000;
    // The phone's clock is right, or an hour ahead: a play is told as it was
    // recorded, though it is of a time that is yet to come on the other.
    let right: (fn() -> Moment, i64) = (|| moment(EVENING), 0);
    let fast: (fn() -> Moment, i64) = (|| moment(EVENING + HOUR), 60);
    for (at, (clock, ahead)) in [(COMPUTER, right), (COMPUTER, fast), (PHONE, right), (PHONE, fast)] {
        let mut pair = Pair::of_an_evening(&["One", "Two"], &["One", "Two"]);
        pair.apps[PHONE].model.clock = clock;
        // The one is a FLAC here and an MP3 there.
        let there = &mut pair.apps[PHONE].model.tracks[0];
        (there.codec, there.bit_depth, there.bitrate_kbps) = (Some("MP3".to_owned()), None, Some(320));
        for (title, minutes, seconds) in [("One", 90, 200), ("One", 80, 50), ("Two", 70, 200)] {
            pair.apps[COMPUTER].heard(title, minutes, seconds);
        }
        for (title, minutes, seconds) in [("One", 80, 60), ("Two", 70, 200), ("Two", 5 - ahead, 200)] {
            pair.apps[PHONE].heard(title, minutes, seconds);
        }
        pair.compare(at);
        pair.press(at, Message::StartPressed);
        let both = [("One", 80, 60), ("One", 90, 200), ("Two", 5 - ahead, 200), ("Two", 70, 200)];
        for (at, line) in [
            (COMPUTER, "Play history here: 2 listens from Phone"),
            (PHONE, "Play history here: 1 listen from Computer"),
        ] {
            assert_eq!(pair.apps[at].history(), both);
            assert_eq!(pair.apps[at].over().lines, [line]);
        }
        pair.finds_nothing(COMPUTER);
        pair.finds_nothing(PHONE);
    }
}

#[test]
fn a_song_that_is_sent_takes_its_plays_along_and_a_way_that_is_not_ticked_tells_none() {
    let mut pair = Pair::of_an_evening(&["One", "Two"], &["Two", "Three"]);
    pair.apps[COMPUTER].heard("One", 90, 200);
    pair.apps[COMPUTER].heard("Two", 80, 200);
    pair.apps[PHONE].heard("Two", 70, 200);
    pair.apps[PHONE].heard("Three", 60, 200);
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::TickPressed(Way::From, Line::Section(choice::Section::Plays)));
    pair.press(COMPUTER, Message::StartPressed);
    assert_eq!(pair.apps[PHONE].history(), [("One", 90, 200), ("Three", 60, 200), ("Two", 70, 200), ("Two", 80, 200)]);
    assert_eq!(pair.apps[COMPUTER].history(), [("One", 90, 200), ("Two", 80, 200)]);
    // Now that both songs are on both, the next one has the rest of them.
    pair.compare(PHONE);
    pair.press(PHONE, Message::StartPressed);
    assert_eq!(pair.apps[COMPUTER].history(), pair.apps[PHONE].history());
    pair.finds_nothing(COMPUTER);
}

#[test]
fn a_sync_that_was_cut_off_anywhere_is_put_right_by_the_next() {
    let mut cut_short = 0;
    for after in 0..60 {
        let mut pair = Pair::of_an_evening(&["One", "Two"], &["Two", "Three"]);
        pair.apps[COMPUTER].heard("One", 90, 200);
        pair.apps[COMPUTER].heard("Two", 80, 200);
        pair.apps[PHONE].heard("Two", 70, 200);
        pair.apps[PHONE].heard("Three", 60, 200);
        pair.compare(COMPUTER);
        pair.send(COMPUTER, AppMessage::Sync(Message::StartPressed));
        for _ in 0..after {
            pair.step();
        }
        cut_short += usize::from(pair.apps.iter().any(|app| app.history().len() < 4));
        // Both apps are closed, and find what came as they are opened again.
        for at in [COMPUTER, PHONE] {
            pair.apps[at].inbox.clear();
            pair.apps[at].model.sync.run = None;
            pair.library(at, LibraryCommand::Settle { ticket: 0, rescans: true });
        }
        pair.run();
        pair.compare(PHONE);
        if pair.apps[PHONE].model.sync.choice().is_some() {
            pair.press(PHONE, Message::StartPressed);
        }
        let all = [("One", 90, 200), ("Three", 60, 200), ("Two", 70, 200), ("Two", 80, 200)];
        for app in &pair.apps {
            assert_eq!(app.history(), all, "{} after {after}", app.name);
        }
        pair.finds_nothing(COMPUTER);
    }
    assert!(cut_short > 5, "it was over before it was cut off");
}

#[test]
fn a_device_whose_version_knows_no_plays_syncs_all_else_and_is_said_to_need_an_update() {
    let plays = Line::Section(choice::Section::Plays);
    // Whichever of the two asks: the computer's app is the new one.
    for at in [COMPUTER, PHONE] {
        let mut pair = Pair::of_an_evening(&["One", "Two"], &["Two"]);
        pair.apps[PHONE].is_old = true;
        pair.apps[COMPUTER].heard("Two", 80, 200);
        pair.apps[PHONE].heard("Two", 70, 200);
        pair.apps[COMPUTER].rate("Two", 4, EVENING - 9);
        pair.compare(at);
        if at == COMPUTER {
            let choice = pair.apps[COMPUTER].choice();
            for way in [Way::To, Way::From] {
                assert_eq!(choice.lines(way).last(), Some(&plays));
                // By the name the rest of the tab has for it.
                let row = choice.row(way, plays, "Phone (ab12)");
                assert_eq!(row.ticked, Ticked::None);
                assert_eq!(row.detail, "Phone (ab12) needs an update of 618 Player for play history.");
            }
            // Nothing else comes from it, and a press on the line changes nothing.
            assert!(choice.is_empty(Way::From));
            pair.press(COMPUTER, Message::TickPressed(Way::To, plays));
            assert_eq!(pair.apps[COMPUTER].choice().ticked(Way::To, plays), Ticked::None);
        }
        pair.press(at, Message::StartPressed);
        assert_eq!((pair.apps[PHONE].titles(), pair.apps[PHONE].stars("Two")), (vec!["One", "Two"], Some(4)));
        assert_eq!(pair.apps.each_ref().map(|app| app.listens.len()), [1, 1]);
        // With nothing else to do, it is said why no play goes.
        pair.compare(COMPUTER);
        let said = pair.apps[COMPUTER].model.sync.said().unwrap().0.as_str();
        assert_eq!(said, "There is nothing to sync with Phone. Phone needs an update of 618 Player for play history.");
    }
}

#[test]
fn a_song_that_still_plays_is_told_with_the_next_sync_and_one_a_crash_cut_off_at_once() {
    let mut pair = Pair::of_an_evening(&["One"], &["One"]);
    pair.apps[COMPUTER].heard("One", 90, 40);
    pair.apps[COMPUTER].heard("One", 1, 15);
    pair.apps[COMPUTER].listens.iter_mut().for_each(|listen| listen.end = None);
    let plays = pair.apps[COMPUTER].listens[1].started;
    pair.apps[COMPUTER].model.listens.insert(1, plays);
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    assert_eq!(pair.apps[PHONE].history(), [("One", 90, 40)]);
    pair.finds_nothing(PHONE);
    pair.apps[COMPUTER].model.listens.clear();
    pair.apps[COMPUTER].listens[1].heard_ms = 200_000;
    pair.compare(PHONE);
    pair.press(PHONE, Message::StartPressed);
    assert_eq!(pair.apps[PHONE].history(), [("One", 1, 200), ("One", 90, 40)]);
}

#[test]
fn plays_that_come_have_the_open_stats_and_mixes_worked_out_again_after_them() {
    let mut pair = Pair::of_an_evening(&["One"], &["One"]);
    for kind in [tabs::Kind::Stats, tabs::Kind::Mixes] {
        let aside = tabs::Message::OpenAside { kind, side: Placement::Right, area: size(px(3_200.0), px(900.0)) };
        pair.send(PHONE, AppMessage::Tabs(aside));
    }
    pair.run();
    pair.apps[PHONE].library(LibraryEvent::Stats(Box::default()));
    let day = moment(EVENING).local().date();
    pair.apps[PHONE].library(LibraryEvent::Mixes(Box::new(Mixes { day, mixes: Vec::new(), awaited: Vec::new() })));
    pair.apps[COMPUTER].heard("One", 90, 200);
    pair.run();
    pair.apps[PHONE].asked.clear();
    pair.compare(COMPUTER);
    pair.press(COMPUTER, Message::StartPressed);
    let asked = &pair.apps[PHONE].asked[..];
    assert!(matches!(asked, [.., LibraryCommand::MergeListens(_), LibraryCommand::Stats(_), LibraryCommand::Mixes(_)]), "{asked:?}");
}

/// A device without a screen, with its own library and its own link, for the
/// app to sync with while somebody looks at it: it is told what to do on its
/// input, a word a line, and says what it shows. Run by hand, on a network
/// made for it and with `XDG_DATA_HOME` and `XDG_CONFIG_HOME` of its own.
#[test]
#[ignore = "a device for an app that is looked at"]
fn a_device_without_a_screen_to_sync_with() {
    use std::sync::mpsc::channel;

    let Some(music) = std::env::var_os("SYNC618_MUSIC") else {
        return;
    };
    let (messages, inbox) = channel::<Result<AppMessage, String>>();
    let mut model = Model::restored();
    model.tabs = tabs::State::from_node(&nsh_base::dock::DockNode::Tabs {
        id: None,
        panels: vec![tabs::Kind::Sync.panel()],
        active_index: 0,
    });
    let told = messages.clone();
    let library = crate::library::Library::spawn(false, move |event| {
        told.send(Ok(AppMessage::LibraryEvent(event))).is_ok()
    });
    library.send(LibraryCommand::AddFolder(music.into()));
    let told = messages.clone();
    let link = spawn_link(move |event| told.send(Ok(AppMessage::Sync(Message::Linked(event)))).is_ok());
    let said = messages.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            let _ = said.send(Err(line));
        }
    });
    let mut before = String::new();
    while let Ok(message) = inbox.recv() {
        let message = match message {
            Ok(message) => message,
            Err(said) => {
                let words: Vec<&str> = said.split(' ').collect();
                let there = |is: fn(&Device) -> bool| model.sync.devices().iter().find(|it| is(it)).map(|it| it.id);
                let asked = match words[..] {
                    ["quit"] => break,
                    ["show"] => Some(Message::ShowCodePressed),
                    ["pair", code] => there(|it| !it.paired)
                        .map(|device| Message::PairPressed { device, code: code.to_owned() }),
                    ["sync"] => there(|it| it.ready.is_some()).map(Message::SyncPressed),
                    ["start"] => Some(Message::StartPressed),
                    ["stop"] => Some(Message::LeavePressed),
                    ["love", ref title @ ..] => {
                        let title = title.join(" ");
                        let tracks = model.tracks.iter().filter(|track| track.title == title).map(|track| track.id);
                        let loved = opinions::Message::FavouriteChosen { tracks: tracks.collect(), favourite: true };
                        let _ = messages.send(Ok(AppMessage::Opinions(loved)));
                        None
                    }
                    ["list", name, ref titles @ ..] => {
                        let titles = titles.join(" ");
                        let titles: Vec<&str> = titles.split('|').collect();
                        let song = |title: &&str| model.tracks.iter().find(|track| track.title == *title).map(|track| track.id);
                        let tracks = titles.iter().filter_map(song).collect();
                        library.send(LibraryCommand::CreatePlaylist { name: name.to_owned(), tracks });
                        None
                    }
                    _ => None,
                };
                match asked {
                    Some(asked) => AppMessage::Sync(asked),
                    None => continue,
                }
            }
        };
        // Where it is, for a device that nothing is found from by itself.
        if let AppMessage::Sync(Message::Linked(Event::Opened(at))) = &message {
            println!("@at {}", at.iter().map(ToString::to_string).collect::<Vec<_>>().join(" "));
        }
        for effect in crate::app::update(&mut model, message) {
            match effect {
                Effect::Sync(Work::Link(command)) => link.send(command),
                Effect::Sync(Work::Wait { .. }) => {}
                Effect::Sync(asked) => {
                    if let Some(message) = work(asked) {
                        let _ = messages.send(Ok(AppMessage::Sync(message)));
                    }
                }
                Effect::Library(command) => library.send(command),
                _ => {}
            }
        }
        let devices: Vec<String> = model
            .sync
            .devices()
            .iter()
            .map(|it| format!("{} {} {} {}", it.name, it.paired, it.near, it.ready.is_some()))
            .collect();
        let now = format!(
            "@ {} songs, {devices:?}, code {:?}, {:?}, said {:?}, over {:?}",
            model.tracks.len(),
            model.sync.code().map(|code| &code.digits),
            model.sync.shows(),
            model.sync.said(),
            model.sync.over(),
        );
        if now != before {
            println!("{now}");
            before = now;
        }
    }
    link.finish();
}
