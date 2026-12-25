//! Songs that played in a room, had from the user's own Mornye: what a row
//! of what played asks for beside keeping the host's file, in the quality
//! chosen in Mornye.
//!
//! A song is looked for in the catalog by its names, and Mornye is asked
//! for it by itself only when the catalog has it beyond doubt: the same
//! artist, title and length ([`surely`]). Otherwise the user picks, in the
//! Mornye tab, from what was found.
//!
//! None of it goes the way of what that tab asks, which is one thing at a
//! time and shows there: several songs may be had at once, each telling how
//! far it is on its own rows. Mornye says only how many tracks it queued,
//! not which: the one it queued is known among its downloads by what it is
//! called. A phone pairs with no Mornye, and offers none of this.

use std::collections::HashSet;

use super::{Cell, Song};
use crate::app::tabs::{Kind, Message as TabMessage};
use crate::app::{Effect, Model};
use crate::library::{Folded, MatchLevel, TrackIdentity};
use crate::platform::mornye::{Download, Found, Paired, Stage as Far};

/// The songs whose end is remembered, the last of them.
const MOST_ENDED: usize = 64;
/// The answers of Mornye after which a download it took and does not tell
/// of is not waited for: it ended before it was told, or goes by another
/// name there. Two may have been asked for before it was taken.
const LOOKS: u64 = 4;
/// The askings in a row that Mornye does not answer after which a download
/// is not waited for: it was closed halfway.
const MISSED: u64 = 3;

const NOTHING: &str = "Mornye found nothing to queue.";
const SILENT: &str = "Mornye stopped answering.";
const BUSY: &str = "It has to be picked in the Mornye tab, which is busy. Try again in a moment.";
/// The words by which an album says that it is not a studio's.
const STAGED: [&str; 4] = ["live", "unplugged", "concert", "concerts"];

/// What is asked of the songs that played, and what comes of it.
#[derive(Debug, Clone)]
pub(in crate::app) enum Message {
    /// The song of the row of this key is to be had from Mornye.
    Pressed(u64),
    /// What the catalog has by the names of what `get` is for.
    Searched {
        get: u64,
        found: Result<Vec<Found>, String>,
    },
    /// How many tracks Mornye queued for `get`.
    Asked {
        get: u64,
        queued: Result<usize, String>,
    },
}

/// What a row says of its song's way from Mornye.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum Got {
    /// How far it is.
    Coming(String),
    /// Mornye took it, and tells no more of it.
    Sent,
    /// Its download is told of no more, as one that is whole: it was taken
    /// out by hand or lost there, for all this player knows.
    Fetched,
    /// Mornye had it already.
    Had,
    /// Why it was not had.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct State {
    gets: Vec<Get>,
    last: u64,
    /// How many of Mornye's answers were taken in.
    followed: u64,
}

/// A song that is being had, or was.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Get {
    key: u64,
    /// The song as the rows that ask for it show it.
    songs: Vec<Song>,
    long: Option<u64>,
    /// The Mornye that is asked.
    of: Paired,
    stage: Stage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Stage {
    /// The catalog is looked through for it.
    Searching,
    /// Mornye is asked for this, having told of the downloads `known`.
    Asking { found: Found, known: HashSet<String> },
    /// Mornye took it, having answered this many times; which of its
    /// downloads it is is not known yet.
    Taken {
        found: Found,
        known: HashSet<String>,
        looks: u64,
    },
    /// It is Mornye's download of this id, and this far.
    Coming { id: String, far: Far, percent: u8 },
    /// Taken, and never told of.
    Sent,
    Failed(String),
}

impl Get {
    fn under_way(&self) -> bool {
        match &self.stage {
            Stage::Searching | Stage::Asking { .. } | Stage::Taken { .. } => true,
            Stage::Coming { far, .. } => !far.ended(),
            Stage::Sent | Stage::Failed(_) => false,
        }
    }

    fn says(&self) -> Got {
        let coming = |said: &str| Got::Coming(said.to_owned());
        match &self.stage {
            Stage::Searching | Stage::Asking { .. } | Stage::Taken { .. } => coming("Getting"),
            Stage::Coming { far, percent, .. } => match far {
                Far::Queued => coming("Getting"),
                Far::Downloading => Got::Coming(format!("Getting {}%", percent.min(&100))),
                Far::Finalizing => coming("Finishing"),
                Far::Completed => Got::Fetched,
                Far::Skipped => Got::Had,
                Far::Failed => Got::Failed("Mornye could not download it.".to_owned()),
            },
            Stage::Sent => Got::Sent,
            Stage::Failed(why) => Got::Failed(why.clone()),
        }
    }
}

impl State {
    /// How far `song` is, when it was asked for.
    pub(super) fn of(&self, song: &Song) -> Option<Got> {
        let get = self.gets.iter().rev().find(|get| get.songs.contains(song));
        get.map(Get::says)
    }

    /// Whether Mornye is to be asked how far its downloads are.
    pub(super) fn under_way(&self) -> bool {
        self.gets.iter().any(Get::under_way)
    }

    /// The rows that showed `was` show `now`.
    pub(super) fn renamed(&mut self, was: &Song, now: &Song) {
        let songs = self.gets.iter_mut().flat_map(|get| &mut get.songs);
        for song in songs.filter(|song| *song == was) {
            song.clone_from(now);
        }
    }

    fn waiting(&mut self, key: u64) -> Option<&mut Get> {
        self.gets.iter_mut().find(|get| get.key == key)
    }

    /// Takes in what `downloads` tell, the newest first, Mornye having been
    /// asked for them `looks` times and not having answered the last
    /// `missed` of those.
    fn follow(&mut self, downloads: &[&Download], looks: u64, missed: u64) {
        let mut claimed: HashSet<String> = HashSet::new();
        for get in &self.gets {
            if let Stage::Coming { id, .. } = &get.stage {
                claimed.insert(id.clone());
            }
        }
        for get in &mut self.gets {
            let waits = matches!(get.stage, Stage::Taken { .. } | Stage::Coming { .. });
            if waits && get.under_way() && missed >= MISSED {
                get.stage = Stage::Failed(SILENT.to_owned());
                continue;
            }
            let download = match &get.stage {
                Stage::Coming { id, far, .. } if !far.ended() => {
                    downloads.iter().find(|download| download.id == *id)
                }
                // What was told before it was taken is not it.
                Stage::Taken { looks: at, .. } if looks <= *at => continue,
                Stage::Taken { found, known, .. } => downloads.iter().find(|download| {
                    !known.contains(&download.id)
                        && !claimed.contains(&download.id)
                        && is_called(download, found)
                }),
                _ => continue,
            };
            match (download, &get.stage) {
                (Some(download), _) => {
                    claimed.insert(download.id.clone());
                    get.stage = Stage::Coming {
                        id: download.id.clone(),
                        far: download.stage,
                        percent: download.percent,
                    };
                }
                (None, Stage::Taken { looks: at, .. }) if looks < at + LOOKS => {}
                (None, _) => get.stage = Stage::Sent,
            }
        }
    }
}

/// Whether `download` is what Mornye calls `found`.
fn is_called(download: &Download, found: &Found) -> bool {
    let lower = |told: &str| told.trim().to_lowercase();
    let (by, artist) = (lower(&download.artist), lower(&found.artist));
    lower(&download.title) == lower(&found.title) && (by.contains(&artist) || artist.contains(&by))
}

/// `song` as it is matched, `long` milliseconds of it: by its names and its
/// length, or by its album too.
fn matched(song: &Song, long: Option<u64>, album: bool) -> Folded {
    let named = |name: &str| Some(name.to_owned()).filter(|name| !name.trim().is_empty());
    let identity = TrackIdentity {
        title: song.title.clone(),
        artist: named(&song.artist),
        album: named(&song.album).filter(|_| album),
        duration_ms: long,
        ..TrackIdentity::default()
    };
    identity.folded()
}

/// Whether `album` says that it was played before people, or for a stage.
fn is_staged(album: &str) -> bool {
    let album = album.to_lowercase();
    album.split(|c: char| !c.is_alphanumeric()).any(|word| STAGED.contains(&word))
}

/// The one of `found` that is `song` beyond doubt: by the same artist,
/// called the same, and as long as it, give or take what two masterings
/// differ by. Not where one of the two albums says it is a concert and the
/// other does not: a song is often called the same on both. Of several, one of the same album, then the nearest in
/// length, then the first. None for a song that does not say how long it
/// is.
fn surely<'a>(song: &Song, long: Option<u64>, found: &'a [Found]) -> Option<&'a Found> {
    let asked = |album| matched(song, long, album);
    let (names, whole) = (asked(false), asked(true));
    let level = |found: &Found, of: &Folded, album| {
        let song = Song {
            title: found.title.clone(),
            artist: found.artist.clone(),
            album: found.album.clone(),
            year: None,
        };
        let long = u64::from(found.seconds) * 1000;
        matched(&song, crate::library::known_ms(Some(long)), album).compare(of)
    };
    let strong = Some(MatchLevel::Strong);
    let staged = is_staged(&song.album);
    let sure = found.iter().filter(|found| {
        is_staged(&found.album) == staged && level(found, &names, false) == strong
    });
    sure.min_by_key(|found| {
        let apart = (u64::from(found.seconds) * 1000).abs_diff(long.unwrap_or_default());
        (level(found, &whole, true) != strong, apart)
    })
}

/// Whether a row whose file offers `cell` offers its song from Mornye,
/// being as far as `got`: not one that comes, or that Mornye says it has.
pub(super) fn offered(model: &Model, cell: &Cell, got: Option<&Got>) -> bool {
    !cfg!(target_os = "android")
        && model.mornye.paired().is_some()
        && *cell != Cell::Own
        && !matches!(got, Some(Got::Coming(_) | Got::Had))
}

/// Takes `message`: what was pressed of the rows, and what was answered.
pub(in crate::app) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::Pressed(row) => {
            let Some(row) = super::rows(model).into_iter().find(|shown| shown.key == row) else {
                return Vec::new();
            };
            let Some(of) = model.mornye.paired().filter(|_| row.gets).cloned() else {
                return Vec::new();
            };
            let long = model.room.length(row.key);
            let state = &mut model.room.getting;
            // The same song under other tags is had once; one that is not as
            // long is another take of it.
            let song = matched(&row.song, long, false);
            let same = |get: &Get| {
                let known = |known: &Song| {
                    matched(known, get.long, false).compare(&song) == Some(MatchLevel::Strong)
                };
                get.under_way() && get.songs.iter().any(known)
            };
            if let Some(get) = state.gets.iter_mut().find(|get| same(get)) {
                get.songs.push(row.song);
                return Vec::new();
            }
            for get in &mut state.gets {
                get.songs.retain(|song| *song != row.song);
            }
            state.gets.retain(|get| !get.songs.is_empty());
            let ended = state.gets.iter().filter(|get| !get.under_way()).count();
            if ended >= MOST_ENDED
                && let Some(oldest) = state.gets.iter().position(|get| !get.under_way())
            {
                state.gets.remove(oldest);
            }
            state.last += 1;
            let get = state.last;
            let query = query(&row.song);
            state.gets.push(Get {
                key: get,
                songs: vec![row.song],
                long,
                of,
                stage: Stage::Searching,
            });
            vec![Effect::SearchForRoom { get, query }]
        }
        Message::Searched { get: key, found } => {
            let known = model.mornye.known().map(|download| download.id.clone()).collect();
            let waits = model.room.getting.waiting(key);
            let Some(get) = waits.filter(|get| get.stage == Stage::Searching) else {
                return Vec::new();
            };
            let found = match found {
                Ok(found) => found,
                Err(why) => {
                    get.stage = Stage::Failed(why);
                    return Vec::new();
                }
            };
            if let Some(found) = surely(&get.songs[0], get.long, &found).cloned() {
                get.stage = Stage::Asking {
                    found: found.clone(),
                    known,
                };
                return vec![Effect::FetchForRoom { get: key, found }];
            }
            // Which of them it is is the user's to say, in a tab that shows
            // nothing else just then.
            if model.mornye.busy() {
                get.stage = Stage::Failed(BUSY.to_owned());
                return Vec::new();
            }
            let query = query(&get.songs[0]);
            model.room.getting.gets.retain(|get| get.key != key);
            model.mornye.look_for(query, found);
            model.arrange(TabMessage::Open(Kind::Mornye))
        }
        Message::Asked { get: key, queued } => {
            let looks = model.mornye.looks();
            let Some(get) = model.room.getting.waiting(key) else {
                return Vec::new();
            };
            let Stage::Asking { found, known } = &get.stage else {
                return Vec::new();
            };
            get.stage = match queued {
                Ok(0) => Stage::Failed(NOTHING.to_owned()),
                Ok(_) => Stage::Taken {
                    found: found.clone(),
                    known: known.clone(),
                    looks,
                },
                Err(why) => Stage::Failed(why),
            };
            if get.under_way() {
                model.mornye.nudge();
            }
            Vec::new()
        }
    }
}

/// What the catalog is searched for to find `song`: words, whatever its
/// host calls it. Every link and every service's own address has a colon
/// after its first word ([`super::super::mornye::is_link`]), and a search is
/// none the worse without.
fn query(song: &Song) -> String {
    let words = format!("{} {}", song.artist, song.title).replace(':', " ");
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Has the songs that are being had follow what Mornye tells of its
/// downloads, once it told something new; what was asked of a Mornye that
/// is not paired with any more is let go.
pub(in crate::app) fn follow(model: &mut Model) {
    let state = &mut model.room.getting;
    if !state.under_way() {
        return;
    }
    let paired = model.mornye.paired();
    state.gets.retain(|get| !get.under_way() || Some(&get.of) == paired);
    let looks = model.mornye.looks();
    if state.followed == looks {
        return;
    }
    state.followed = looks;
    let downloads: Vec<&Download> = model.mornye.known().collect();
    state.follow(&downloads, looks, model.mornye.missed());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{room, update, Message as AppMessage};
    use crate::audio::{Arriving, Timeline};
    use crate::platform::room::{test_invite, Entered, Event, Heard, Programme, Timing};

    fn song(title: &str) -> Song {
        Song {
            title: title.to_owned(),
            artist: "Someone".to_owned(),
            album: "Songs".to_owned(),
            year: Some(1997),
        }
    }

    fn found(id: &str, title: &str, album: &str, seconds: u32) -> Found {
        Found {
            id: id.to_owned(),
            title: title.to_owned(),
            artist: "Someone".to_owned(),
            album: album.to_owned(),
            seconds,
            cover: None,
            thumb: None,
        }
    }

    fn download(id: &str, title: &str, stage: Far, percent: u8) -> Download {
        Download {
            id: id.to_owned(),
            title: title.to_owned(),
            artist: "Someone".to_owned(),
            stage,
            percent,
        }
    }

    fn linked(model: &mut Model, heard: Heard) -> Vec<Effect> {
        let session = model.room.session;
        update(model, AppMessage::Room(room::Message::Linked(Event { session, heard })))
    }

    fn got(model: &mut Model, message: Message) -> Vec<Effect> {
        update(model, AppMessage::Room(room::Message::Get(message)))
    }

    /// Mornye tells of `downloads`.
    fn tells(model: &mut Model, downloads: Vec<Download>) {
        let _ = update(model, AppMessage::MornyeWatched(Ok(downloads)));
    }

    fn join(model: &mut Model) {
        let pasted = room::Message::JoinPressed(test_invite().to_string());
        let _ = update(model, AppMessage::Room(pasted));
        let _ = linked(model, Heard::Joined(Ok(Entered::test("Studio"))));
    }

    /// The room's `track`, called `title`, plays from now on, its file
    /// being sent into `folder`, and is 215 seconds long by its host.
    fn plays(model: &mut Model, folder: &std::path::Path, track: u32, title: &str) {
        let source = Arriving::create(folder.join(track.to_string()), 1_000).unwrap();
        let told = Programme {
            playing: Some(song(title)),
            ..Programme::default()
        };
        let named = TrackIdentity {
            title: title.to_owned(),
            duration_ms: Some(215_000),
            ..TrackIdentity::default()
        };
        let timing = Timing {
            track,
            timeline: Timeline {
                position: std::time::Duration::ZERO,
                at: std::time::Instant::now(),
                playing: true,
            },
        };
        let _ = linked(model, Heard::Told(told));
        let _ = linked(model, Heard::Named { track, song: named });
        let _ = linked(model, Heard::Offered { track, source, next: false });
        let _ = linked(model, Heard::Owned { track, source: None });
        let _ = linked(model, Heard::Timed(Some(timing)));
    }

    fn pair(model: &mut Model) {
        let studio = Paired {
            name: "Studio".to_owned(),
            address: "192.168.1.20:47710".to_owned(),
            code: "f7a3 1a56".to_owned(),
        };
        let _ = update(model, AppMessage::MornyePaired(Ok(studio)));
    }

    /// A guest paired with a Mornye, in whose room "One" plays.
    fn guest(folder: &std::path::Path) -> Model {
        let mut model = Model::default();
        pair(&mut model);
        join(&mut model);
        plays(&mut model, folder, 1, "One");
        model
    }

    fn rows(model: &Model) -> Vec<(String, Option<Got>, bool)> {
        let rows = room::rows(model).into_iter();
        rows.map(|row| (row.song.title, row.got, row.gets)).collect()
    }

    fn press(model: &mut Model, row: usize) -> Vec<Effect> {
        let key = room::rows(model)[row].key;
        got(model, Message::Pressed(key))
    }

    fn coming(said: &str) -> Option<Got> {
        Some(Got::Coming(said.to_owned()))
    }

    /// What the catalog and Mornye are asked for, for a room's song.
    fn asked(effects: &[Effect]) -> Vec<&Effect> {
        let asks = |effect: &&Effect| {
            matches!(effect, Effect::SearchForRoom { .. } | Effect::FetchForRoom { .. })
        };
        effects.iter().filter(asks).collect()
    }

    #[test]
    fn only_a_song_by_the_same_artist_called_the_same_and_as_long_is_sure() {
        let long = Some(215_000);
        let sure = |found: &[Found]| surely(&song("One"), long, found).map(|found| found.id.clone());
        let one = |id, album, seconds| found(id, "One", album, seconds);

        assert_eq!(sure(&[one("1", "Songs", 215)]).as_deref(), Some("1"));
        // Another album has the same recording; a remaster is one too.
        assert_eq!(sure(&[one("1", "Hits", 217)]).as_deref(), Some("1"));
        let remaster = found("1", "One (Remastered 2011)", "Songs", 215);
        assert_eq!(sure(&[remaster]).as_deref(), Some("1"));
        // Another take, another song, another artist, or one that does not
        // say how long it is.
        assert_eq!(sure(&[one("1", "Songs", 219)]), None);
        assert_eq!(sure(&[found("1", "One (Live)", "Songs", 215)]), None);
        assert_eq!(sure(&[found("1", "Two", "Songs", 215)]), None);
        assert_eq!(sure(&[one("1", "Songs", 0)]), None);
        let other = Found {
            artist: "Other".to_owned(),
            ..one("1", "Songs", 215)
        };
        assert_eq!(sure(&[other]), None);

        // A concert's song is often called what the studio's is.
        assert_eq!(sure(&[one("1", "Live at Wembley", 215)]), None);
        assert_eq!(sure(&[one("1", "MTV Unplugged", 215)]), None);
        assert_eq!(sure(&[one("1", "Alive", 215)]).as_deref(), Some("1"));
        let staged = Song {
            album: "Live at Wembley".to_owned(),
            ..song("One")
        };
        let of = |album| [one("1", album, 215)];
        assert_eq!(surely(&staged, long, &of("Songs")), None);
        assert!(surely(&staged, long, &of("Live at Wembley (Deluxe)")).is_some());

        // Of several: the album's own, then the nearest, then the first.
        let several = [one("1", "Hits", 215), one("2", "Songs", 217), one("3", "Songs", 216)];
        assert_eq!(sure(&several).as_deref(), Some("3"));
        let same = [one("1", "Hits", 215), one("2", "Best", 215)];
        assert_eq!(sure(&same).as_deref(), Some("1"));

        // A song that does not say how long it is, or by whom, is never.
        let whole = [one("1", "Songs", 215)];
        assert_eq!(surely(&song("One"), None, &whole), None);
        let nobodys = Song {
            artist: " ".to_owned(),
            ..song("One")
        };
        assert_eq!(surely(&nobodys, long, &whole), None);
    }

    #[test]
    fn a_song_that_played_is_had_from_mornye_and_its_row_says_how_far_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let mut model = Model::default();
        join(&mut model);
        plays(&mut model, folder.path(), 1, "One");
        // Paired with none, there is nobody to ask.
        assert_eq!(rows(&model), [("One".to_owned(), None, false)]);
        assert!(asked(&press(&mut model, 0)).is_empty());
        pair(&mut model);
        assert_eq!(rows(&model), [("One".to_owned(), None, true)]);

        // Pressed, it is looked for, and once however often it is pressed.
        let effects = press(&mut model, 0);
        let query = "Someone One".to_owned();
        assert_eq!(asked(&effects), [&Effect::SearchForRoom { get: 1, query }]);
        assert_eq!(rows(&model), [("One".to_owned(), coming("Getting"), false)]);
        assert!(asked(&press(&mut model, 0)).is_empty());
        // A download of that name Mornye had before is not this one.
        let old = || download("old", "One", Far::Downloading, 90);
        tells(&mut model, vec![old()]);

        // The catalog has it beyond doubt: Mornye is asked at once, and
        // for its downloads as it took it.
        let one = found("7", "One", "Songs", 215);
        let searched = Message::Searched {
            get: 1,
            found: Ok(vec![found("6", "One (Live)", "Songs", 215), one.clone()]),
        };
        let effects = got(&mut model, searched);
        assert_eq!(asked(&effects), [&Effect::FetchForRoom { get: 1, found: one }]);
        let effects = got(&mut model, Message::Asked { get: 1, queued: Ok(1) });
        assert!(effects.contains(&Effect::WatchMornye(std::time::Duration::ZERO)));
        // The Mornye tab was asked nothing, and has nothing to show of it.
        assert!(!model.mornye.busy() && model.mornye.found().is_empty());
        assert_eq!(model.mornye.line(), None);

        let mut told = |download: Download| {
            tells(&mut model, vec![old(), download]);
            rows(&model).remove(0).1
        };
        assert_eq!(told(download("new", "One", Far::Queued, 0)), coming("Getting"));
        assert_eq!(told(download("new", "One", Far::Downloading, 42)), coming("Getting 42%"));
        assert_eq!(told(download("new", "One", Far::Finalizing, 100)), coming("Finishing"));
        // Taken out of its queue as it completed, or by hand: it reads as
        // fetched, and can be asked for again.
        tells(&mut model, vec![old()]);
        assert_eq!(rows(&model), [("One".to_owned(), Some(Got::Fetched), true)]);
        assert!(!room::getting(&model));
    }

    #[test]
    fn a_song_the_catalog_has_not_for_sure_is_the_users_to_pick_in_the_mornye_tab() {
        let folder = tempfile::tempdir().unwrap();
        let mut model = guest(folder.path());
        let _ = press(&mut model, 0);
        let near = vec![found("6", "One (Live)", "Songs", 215)];
        let effects = got(&mut model, Message::Searched { get: 1, found: Ok(near.clone()) });
        assert!(asked(&effects).is_empty());
        assert!(model.tabs.shows(Kind::Mornye));
        assert_eq!(model.mornye.filled(), Some(&(1, "Someone One".to_owned())));
        assert_eq!(model.mornye.found(), near);
        // The row is as it was: it can be asked for again.
        assert_eq!(rows(&model), [("One".to_owned(), None, true)]);

        // While the tab waits for an answer of its own, its field and what
        // it found are left alone, and the row says why.
        let _ = update(&mut model, AppMessage::MornyeEntered("two".to_owned()));
        assert_eq!(model.mornye.filled(), None);
        let _ = press(&mut model, 0);
        let _ = got(&mut model, Message::Searched { get: 2, found: Ok(Vec::new()) });
        assert!(model.mornye.busy());
        assert_eq!((model.mornye.filled(), model.mornye.found()), (None, near.as_slice()));
        assert_eq!(rows(&model), [("One".to_owned(), Some(Got::Failed(BUSY.to_owned())), true)]);
    }

    #[test]
    fn what_a_host_calls_a_song_is_searched_for_and_never_queued_as_a_link() {
        let links = [
            "https://music.example/playlist/1",
            "HTTP://music.example/a",
            "spotify:album:4aawyAB9vmqN3uQ7FjRGTy",
            "x1:y",
            " deezer:playlist:1\u{a0}",
            "tidal://album/1",
        ];
        for link in links {
            assert!(crate::app::mornye::is_link(link.trim()), "{link}");
            for (artist, title) in [("", link), (link, ""), (" ", link)] {
                let named = Song {
                    title: title.to_owned(),
                    artist: artist.to_owned(),
                    ..song("")
                };
                let query = query(&named);
                assert!(!crate::app::mornye::is_link(&query), "{query}");
            }

            // The whole way, by a host that names no artist: what Search in
            // the tab then asks for, again and again.
            let mut model = Model::default();
            pair(&mut model);
            join(&mut model);
            let told = Programme {
                playing: Some(Song {
                    artist: String::new(),
                    ..song(link)
                }),
                ..Programme::default()
            };
            let _ = linked(&mut model, Heard::Told(told));
            let _ = press(&mut model, 0);
            let _ = got(&mut model, Message::Searched { get: 1, found: Ok(Vec::new()) });
            let (_, filled) = model.mornye.filled().unwrap().clone();
            for _ in 0..2 {
                let effects = update(&mut model, AppMessage::MornyeEntered(filled.clone()));
                assert!(effects.contains(&Effect::SearchForMornye(filled.clone())), "{effects:?}");
                let _ = update(&mut model, AppMessage::MornyeSearched(filled.clone(), Ok(Vec::new())));
            }
        }
    }

    #[test]
    fn a_mornye_that_stops_answering_is_not_asked_for_ever() {
        let folder = tempfile::tempdir().unwrap();
        let mut model = guest(folder.path());
        let sure = || Ok(vec![found("7", "One", "Songs", 215)]);
        let silent = |model: &mut Model| {
            let _ = update(model, AppMessage::MornyeWatched(Err("No answer.".to_owned())));
        };
        let _ = press(&mut model, 0);
        // Not running as it is asked, it is opened: that it was silent
        // before it took the song is no matter.
        for _ in 0..MISSED + 1 {
            silent(&mut model);
        }
        let _ = got(&mut model, Message::Searched { get: 1, found: sure() });
        let _ = got(&mut model, Message::Asked { get: 1, queued: Ok(1) });
        tells(&mut model, vec![download("new", "One", Far::Downloading, 42)]);
        for _ in 1..MISSED {
            silent(&mut model);
            assert_eq!(rows(&model)[0].1, coming("Getting 42%"));
        }
        // One answer, and it is waited for as before.
        tells(&mut model, vec![download("new", "One", Far::Downloading, 50)]);
        for _ in 0..MISSED {
            assert!(room::getting(&model));
            silent(&mut model);
        }
        let failed = Some(Got::Failed(SILENT.to_owned()));
        assert_eq!(rows(&model), [("One".to_owned(), failed, true)]);
        assert!(!room::getting(&model));
        assert_eq!(asked(&press(&mut model, 0)).len(), 1);
    }

    #[test]
    fn a_download_that_was_there_before_is_not_taken_for_the_one_asked_for() {
        let folder = tempfile::tempdir().unwrap();
        let mut model = guest(folder.path());
        let _ = press(&mut model, 0);
        let sure = Ok(vec![found("7", "One", "Songs", 215)]);
        let _ = got(&mut model, Message::Searched { get: 1, found: sure });
        // First told of as Mornye is asked: one of that name that failed
        // long ago.
        let old = || download("old", "One", Far::Failed, 0);
        tells(&mut model, vec![old()]);
        let _ = got(&mut model, Message::Asked { get: 1, queued: Ok(1) });
        assert_eq!(rows(&model)[0].1, coming("Getting"));
        tells(&mut model, vec![old(), download("new", "One", Far::Downloading, 10)]);
        assert_eq!(rows(&model)[0].1, coming("Getting 10%"));
    }

    #[test]
    fn a_song_that_was_not_had_says_why_and_can_be_asked_for_again() {
        let folder = tempfile::tempdir().unwrap();
        let mut model = guest(folder.path());
        let failed = |model: &Model, why: &str| {
            let failed = Some(Got::Failed(why.to_owned()));
            assert_eq!(rows(model), [("One".to_owned(), failed, true)]);
        };
        let _ = press(&mut model, 0);
        let offline = Err("The catalog did not answer.".to_owned());
        let _ = got(&mut model, Message::Searched { get: 1, found: offline });
        failed(&model, "The catalog did not answer.");
        // An answer nobody waits for any more.
        let sure = || Ok(vec![found("7", "One", "Songs", 215)]);
        assert!(asked(&got(&mut model, Message::Searched { get: 1, found: sure() })).is_empty());

        let refusal = || Err("No download provider".to_owned());
        for (get, queued, why) in [(2, refusal(), "No download provider"), (3, Ok(0), NOTHING)] {
            assert_eq!(asked(&press(&mut model, 0)).len(), 1);
            let _ = got(&mut model, Message::Searched { get, found: sure() });
            let _ = got(&mut model, Message::Asked { get, queued });
            failed(&model, why);
        }

        let _ = press(&mut model, 0);
        let _ = got(&mut model, Message::Searched { get: 4, found: sure() });
        let _ = got(&mut model, Message::Asked { get: 4, queued: Ok(1) });
        // One of that name that had failed before is not this one.
        let old = download("old", "One", Far::Skipped, 0);
        tells(&mut model, vec![old, download("new", "One", Far::Failed, 0)]);
        failed(&model, "Mornye could not download it.");
    }

    #[test]
    fn a_download_mornye_never_tells_of_is_not_waited_for_without_end() {
        let folder = tempfile::tempdir().unwrap();
        let mut model = guest(folder.path());
        let sure = || Ok(vec![found("7", "One", "Songs", 215)]);
        let _ = press(&mut model, 0);
        let _ = got(&mut model, Message::Searched { get: 1, found: sure() });
        let _ = got(&mut model, Message::Asked { get: 1, queued: Ok(1) });
        for _ in 1..LOOKS {
            tells(&mut model, vec![download("other", "Two", Far::Downloading, 9)]);
            assert_eq!(rows(&model)[0].1, coming("Getting"));
        }
        tells(&mut model, Vec::new());
        assert_eq!(rows(&model), [("One".to_owned(), Some(Got::Sent), true)]);
        assert!(!room::getting(&model));

        // Nor is one of a Mornye that is not paired with any more.
        let _ = press(&mut model, 0);
        let _ = got(&mut model, Message::Searched { get: 2, found: sure() });
        let _ = update(&mut model, AppMessage::MornyeForgetPressed);
        assert_eq!(rows(&model), [("One".to_owned(), None, false)]);
        assert!(!room::getting(&model));
    }

    #[test]
    fn a_song_is_had_once_whatever_rows_it_has_and_after_its_room_is_left() {
        let folder = tempfile::tempdir().unwrap();
        let mut model = guest(folder.path());
        plays(&mut model, folder.path(), 2, "Two");
        plays(&mut model, folder.path(), 3, "One (Remastered 2011)");
        let _ = press(&mut model, 2);
        assert!(asked(&press(&mut model, 0)).is_empty());
        let shown = |model: &Model| -> Vec<Option<Got>> {
            rows(model).into_iter().map(|(_, got, _)| got).collect()
        };
        assert_eq!(shown(&model), [coming("Getting"), None, coming("Getting")]);
        // Another is had beside it.
        assert_eq!(asked(&press(&mut model, 1)).len(), 1);

        // The room left, its files are gone; how long its songs were is
        // still known, and they are had all the same.
        let sure = room::Message::LeaveConfirmed(model.room.session());
        let _ = update(&mut model, AppMessage::Room(sure));
        for (get, title) in [(1, "One"), (2, "Two")] {
            let sure = Ok(vec![found("7", title, "Songs", 215)]);
            let effects = got(&mut model, Message::Searched { get, found: sure });
            assert_eq!(asked(&effects).len(), 1, "{title}");
            let _ = got(&mut model, Message::Asked { get, queued: Ok(1) });
        }
        let downloads = [("a", "One"), ("b", "Two")];
        tells(&mut model, downloads.map(|(id, title)| download(id, title, Far::Skipped, 0)).into());
        assert!(shown(&model).iter().all(|got| *got == Some(Got::Had)));
        assert!(rows(&model).iter().all(|(_, _, gets)| !gets));

        // One asked for only then is as sure.
        join(&mut model);
        plays(&mut model, folder.path(), 4, "Three");
        let sure = room::Message::LeaveConfirmed(model.room.session());
        let _ = update(&mut model, AppMessage::Room(sure));
        let _ = press(&mut model, 0);
        let sure = Ok(vec![found("9", "Three", "Songs", 215)]);
        assert_eq!(asked(&got(&mut model, Message::Searched { get: 3, found: sure })).len(), 1);

        // Another take of it, which is not as long, is another song to have.
        let live = Song {
            title: "Three (2020 Remaster)".to_owned(),
            ..song("Three")
        };
        let row = model.room.played.last_mut().unwrap();
        (row.song, row.long) = (live, Some(222_000));
        let last = rows(&model).len() - 1;
        assert_eq!(asked(&press(&mut model, last)).len(), 1);
    }
}
