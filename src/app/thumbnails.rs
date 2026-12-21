//! The small covers the lists show beside their tracks, and the larger ones
//! of the Albums tab: read from a file's tags and scaled off the UI thread,
//! then kept, a cover an album. They are the views' and not the model's: a
//! row asks for the one it shows ([`Thumbnails::cover`]), and nothing else
//! knows of them. Each size has a cache of its own ([`Limits`]).
//!
//! A cover is read once, and kept until the tag editor writes a cover
//! into a file: those the file was shown under are forgotten then
//! ([`Thumbnails::forget`]) and read again as they are asked for. A file
//! another program tags while the app runs keeps the cover it had until
//! the next launch.

use std::collections::HashMap;
use std::path::PathBuf;

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use crate::library::{self, Thumbnail, Track};

/// What a cache of covers holds, and how it reads them.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    /// A side of a kept cover, in pixels.
    side: u32,
    /// The covers kept: the least lately shown goes first.
    kept: usize,
    /// The files read at once.
    reads: usize,
    /// The covers waited for at most, more than are shown at once: the
    /// last asked for is read first, and the first is let go, so a list
    /// that is scrolled fast reads what it stops at.
    waiting: usize,
}

impl Limits {
    /// The covers of the lists' rows: a detailed row's at two and a half
    /// pixels a point, 37 KB each.
    pub(super) const ROWS: Self = Self {
        side: 96,
        kept: 512,
        reads: 2,
        waiting: 128,
    };
    /// The covers of the Albums tab's tiles: a large tile's at a pixel a
    /// point, 262 KB each; as many kept and waited for as a large window
    /// of small tiles shows at once.
    pub(super) const TILES: Self = Self {
        side: 256,
        kept: 240,
        reads: 4,
        waiting: 240,
    };
}

/// What names a cover: the album its track is of, or the track itself
/// when it is of none.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Album(String),
    Track(i64),
}

impl Key {
    /// What names the cover of `track`, whose album is of the identity
    /// `album`.
    fn of(track: i64, album: &str) -> Self {
        if album.is_empty() {
            Self::Track(track)
        } else {
            Self::Album(album.to_owned())
        }
    }
}

/// The covers that are no longer what their files hold: those of the
/// tracks a cover was written into.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Written {
    keys: Vec<Key>,
}

impl Written {
    /// Takes note that a cover was written into the file of `track`,
    /// which is or was shown with the album of the identity `album`
    /// ([`Track::album_identity`]).
    pub(super) fn note(&mut self, track: i64, album: &str) {
        let key = Key::of(track, album);
        if !self.keys.contains(&key) {
            self.keys.push(key);
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

/// The cover of a track, and the file it is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Source {
    key: Key,
    path: PathBuf,
}

impl Source {
    pub(super) fn of(track: &Track) -> Self {
        Self {
            key: Key::of(track.id, track.album_identity()),
            path: track.path.clone(),
        }
    }
}

enum Cover {
    /// Asked for: waiting, or being read.
    Pending,
    Ready(ImageSrc),
    /// The file has none, or it could not be read.
    Missing,
}

struct Entry {
    cover: Cover,
    /// When it was last shown, by the cache's clock.
    used: u64,
    /// Read ahead, and asked for by no row yet.
    ahead: bool,
    /// How many times covers had been forgotten when it was asked for: a
    /// read that began before then is of its file as it no longer is.
    since: u64,
}

struct Cache {
    limits: Limits,
    entries: HashMap<Key, Entry>,
    /// What is yet to be read, the last asked for last.
    waiting: Vec<Source>,
    /// What is read ahead once nothing waits: the covers of the rows a list
    /// comes near, in the order it gave them.
    ahead: Vec<Source>,
    /// How many files are being read.
    reading: usize,
    clock: u64,
    /// The clock when the last read ended. Every row that shows a cover asks
    /// for it again then ([`Self::shown`]), so the covers stamped later are
    /// the ones on screen.
    ended: u64,
    /// How many times covers were forgotten ([`Entry::since`]).
    forgotten: u64,
}

impl Cache {
    fn new(limits: Limits) -> Self {
        Self {
            limits,
            entries: HashMap::new(),
            waiting: Vec::new(),
            ahead: Vec::new(),
            reading: 0,
            clock: 0,
            ended: 0,
            forgotten: 0,
        }
    }

    /// Lets go of the covers of `keys`, kept or waited for: each is read
    /// again when it is next wanted. Every other stays.
    fn forget(&mut self, keys: &[Key]) {
        for key in keys {
            self.entries.remove(key);
        }
        self.waiting.retain(|source| !keys.contains(&source.key));
        self.ahead.retain(|source| !keys.contains(&source.key));
        self.forgotten += 1;
    }

    /// Takes note that `source` is wanted; true when that is news, and it
    /// now waits to be read.
    fn want(&mut self, source: &Source) -> bool {
        if let Some(entry) = self.entries.get_mut(&source.key) {
            entry.ahead = false;
            return false;
        }
        // Read ahead no more: a row waits for it now.
        self.ahead.retain(|ahead| ahead.key != source.key);
        self.clock += 1;
        self.entries.insert(
            source.key.clone(),
            Entry {
                cover: Cover::Pending,
                used: self.clock,
                ahead: false,
                since: self.forgotten,
            },
        );
        self.waiting.push(source.clone());
        // What is read ahead makes room first, the last given first.
        if self.waiting.len() + self.ahead.len() > self.limits.waiting && self.ahead.pop().is_none()
        {
            // Forgotten, so that it is read when it is asked for again.
            let dropped = self.waiting.remove(0);
            self.entries.remove(&dropped.key);
        }
        true
    }

    /// Takes note that `sources` are the covers of the rows a list comes
    /// near, in place of those it came near before: read once nothing asked
    /// for waits, and only those neither kept nor waited for already, as
    /// many as the covers waited for leave room for. True when one is.
    fn prefetch(&mut self, sources: impl IntoIterator<Item = Source>) -> bool {
        let room = self.limits.waiting.saturating_sub(self.waiting.len());
        self.ahead.clear();
        for source in sources {
            if self.ahead.len() >= room {
                break;
            }
            if !self.entries.contains_key(&source.key)
                && !self.ahead.iter().any(|ahead| ahead.key == source.key)
            {
                self.ahead.push(source);
            }
        }
        !self.ahead.is_empty()
    }

    /// The next file to read, when another may be read now.
    fn next(&mut self) -> Option<Source> {
        if self.reading >= self.limits.reads {
            return None;
        }
        let source = match self.waiting.pop() {
            Some(source) => source,
            None if !self.ahead.is_empty() => {
                let source = self.ahead.remove(0);
                self.clock += 1;
                self.entries.insert(
                    source.key.clone(),
                    Entry {
                        cover: Cover::Pending,
                        used: self.clock,
                        ahead: true,
                        since: self.forgotten,
                    },
                );
                source
            }
            None => return None,
        };
        self.reading += 1;
        Some(source)
    }

    /// The read of `key`, which began when covers had been forgotten
    /// `begun` times, ended with `cover` (none: the file has none); one
    /// that began before `key` was forgotten and asked for again is
    /// dropped. A cover read ahead lets go of none on screen: of itself,
    /// when every other one kept is.
    fn finish(&mut self, key: Key, cover: Option<ImageSrc>, begun: u64) {
        self.reading = self.reading.saturating_sub(1);
        let mut ahead = false;
        if let Some(entry) = self.entries.get_mut(&key) {
            if begun < entry.since {
                return;
            }
            entry.cover = cover.map_or(Cover::Missing, Cover::Ready);
            ahead = entry.ahead;
        }
        let ended = self.ended;
        while self.entries.len() > self.limits.kept {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, entry)| !matches!(entry.cover, Cover::Pending))
                .filter(|(_, entry)| !ahead || entry.used <= ended)
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
                .or_else(|| ahead.then(|| key.clone()));
            let Some(oldest) = oldest else { break };
            if self.entries.remove(&oldest).is_none() {
                break;
            }
        }
        self.ended = self.clock;
    }

    /// The cover of `key` once it is read, which this shows again.
    fn shown(&mut self, key: &Key) -> Option<ImageSrc> {
        self.clock += 1;
        let entry = self.entries.get_mut(key)?;
        entry.used = self.clock;
        match &entry.cover {
            Cover::Ready(image) => Some(image.clone()),
            Cover::Pending | Cover::Missing => None,
        }
    }
}

/// The covers the lists show, and the reads that bring them.
#[derive(Clone, Copy)]
pub(super) struct Thumbnails {
    cache: Stored<Cache>,
    /// Counts the reads that ended: what shows a cover reads it again.
    read: Signal<u64>,
    /// Counts the times covers were forgotten: what shows a cover asks
    /// for it again.
    forgotten: Signal<u64>,
    /// What the reads run under: they outlive the row that asked.
    owner: Owner,
}

impl Thumbnails {
    /// Made once a size, by the store: its reads end with the owner that
    /// makes it.
    pub(super) fn new(limits: Limits) -> Self {
        Self {
            cache: stored(Cache::new(limits)),
            read: signal(0),
            forgotten: signal(0),
            owner: Owner::current(),
        }
    }

    /// The cover of `source` as it comes: none until it is read, and none
    /// for a track that has none. Asks for it whenever `source` changes,
    /// as it does in a row of a list that is scrolled.
    pub(super) fn cover(self, source: Memo<Option<Source>>) -> Memo<Option<ImageSrc>> {
        effect(move || {
            self.forgotten.get();
            if let Some(source) = source.get()
                && self.cache.with(|cache| cache.want(&source))
            {
                self.pump();
            }
        });
        computed(move || {
            self.read.get();
            source.with(|source| {
                let key = &source.as_ref()?.key;
                self.cache.with(|cache| cache.shown(key))
            })
        })
    }

    /// Reads ahead the covers of the rows a list comes near (`sources`),
    /// once those its rows on screen ask for are read: in place of what it
    /// came near before, which its rows ask for themselves if they show it.
    pub(super) fn prefetch(self, sources: Vec<Source>) {
        if self.cache.with(|cache| cache.prefetch(sources)) {
            self.pump();
        }
    }

    /// Lets go of the covers `written` names: the files they were read
    /// from hold others now. Those of them on screen are asked for again
    /// at once, and every other cover stays as it is.
    pub(super) fn forget(self, written: &Written) {
        self.cache.with(|cache| cache.forget(&written.keys));
        batch(|| {
            self.forgotten.update(|count| *count += 1);
            self.read.update(|count| *count += 1);
        });
    }

    /// Starts as many of the waiting reads as may run now.
    fn pump(self) {
        let (side, begun) = self.cache.with(|cache| (cache.limits.side, cache.forgotten));
        while let Some(Source { key, path }) = self.cache.with(Cache::next) {
            self.owner.run(|| {
                spawn(async move {
                    let result = blocking(move || library::load_embedded_thumbnail(&path, side))
                        .await
                        .unwrap_or_else(|error| Err(error.to_string()));
                    let cover = match result {
                        Ok(cover) => cover.map(|Thumbnail { side, rgba }| {
                            ImageSrc::rgba(side, side, rgba)
                        }),
                        Err(error) => {
                            eprintln!("Cover thumbnail failed: {error}");
                            None
                        }
                    };
                    self.cache.with(|cache| cache.finish(key, cover, begun));
                    self.read.update(|count| *count += 1);
                    self.pump();
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX_WAITING: usize = Limits::ROWS.waiting;
    const KEPT: usize = Limits::ROWS.kept;

    fn rows() -> Cache {
        Cache::new(Limits::ROWS)
    }

    fn source(id: i64) -> Source {
        Source {
            key: Key::Track(id),
            path: PathBuf::from(format!("{id}.flac")),
        }
    }

    fn image() -> ImageSrc {
        ImageSrc::rgba(1, 1, vec![0u8; 4])
    }

    #[test]
    fn a_cover_is_asked_for_once_and_the_last_asked_for_is_read_first() {
        let mut cache = rows();
        assert!(cache.want(&source(1)));
        assert!(!cache.want(&source(1)));
        assert!(cache.want(&source(2)));
        assert!(cache.want(&source(3)));

        assert_eq!(cache.next(), Some(source(3)));
        assert_eq!(cache.next(), Some(source(2)));
        // Two are read at once.
        assert_eq!(cache.next(), None);
        assert_eq!(cache.shown(&Key::Track(3)), None);

        let cover = image();
        cache.finish(Key::Track(3), Some(cover.clone()), 0);
        cache.finish(Key::Track(2), None, 0);
        assert_eq!(cache.shown(&Key::Track(3)), Some(cover));
        assert_eq!(cache.shown(&Key::Track(2)), None);
        // A track without a cover is not read again.
        assert!(!cache.want(&source(2)));
        assert_eq!(cache.next(), Some(source(1)));
    }

    #[test]
    fn what_waited_longest_is_let_go_and_can_be_asked_for_again() {
        let mut cache = rows();
        for id in 0..=MAX_WAITING as i64 {
            assert!(cache.want(&source(id)));
        }
        assert_eq!(cache.waiting.len(), MAX_WAITING);
        assert!(cache.want(&source(0)));
    }

    #[test]
    fn the_cover_least_lately_shown_goes_first() {
        let mut cache = rows();
        for id in 0..=KEPT as i64 {
            cache.want(&source(id));
            let read = cache.next().unwrap();
            // The first is shown again before every later one comes.
            cache.shown(&Key::Track(0));
            cache.finish(read.key, Some(image()), 0);
        }
        assert_eq!(cache.entries.len(), KEPT);
        assert!(cache.shown(&Key::Track(0)).is_some());
        assert!(!cache.entries.contains_key(&Key::Track(1)));
    }

    /// A cache that keeps two covers, reads one at a time and waits for
    /// four.
    fn small() -> Cache {
        Cache::new(Limits {
            side: 1,
            kept: 2,
            reads: 1,
            waiting: 4,
        })
    }

    /// Reads `id`'s cover to its end, with nothing else being read.
    fn read(cache: &mut Cache, id: i64) {
        assert_eq!(cache.next(), Some(source(id)));
        cache.finish(Key::Track(id), Some(image()), 0);
    }

    #[test]
    fn what_is_read_ahead_is_read_after_what_rows_ask_for() {
        let mut cache = rows();
        assert!(cache.want(&source(1)));
        assert!(cache.prefetch([source(2), source(3), source(4)]));
        assert!(cache.want(&source(5)));
        // A row asks for one that was to be read ahead: it waits as any.
        assert!(cache.want(&source(3)));

        assert_eq!(cache.next(), Some(source(3)));
        assert_eq!(cache.next(), Some(source(5)));
        cache.finish(Key::Track(3), None, 0);
        cache.finish(Key::Track(5), None, 0);
        assert_eq!(cache.next(), Some(source(1)));
        assert_eq!(cache.next(), Some(source(2)));
        cache.finish(Key::Track(1), None, 0);
        assert_eq!(cache.next(), Some(source(4)));
        assert_eq!(cache.next(), None);
    }

    #[test]
    fn rows_come_near_replace_those_come_near_before() {
        let mut cache = rows();
        assert!(cache.prefetch([source(1), source(2)]));
        assert!(cache.prefetch([source(3)]));
        assert_eq!(cache.next(), Some(source(3)));
        assert_eq!(cache.next(), None);
        cache.finish(Key::Track(3), None, 0);
        assert_eq!(cache.next(), None);
        // Forgotten, so that a row reads them when it shows them.
        assert!(cache.want(&source(1)));
    }

    #[test]
    fn what_is_read_ahead_never_crowds_out_what_is_asked_for() {
        let mut cache = small();
        for id in 1..=3 {
            assert!(cache.want(&source(id)));
        }
        assert!(cache.prefetch([source(4), source(5), source(6)]));
        assert_eq!(cache.ahead, [source(4)]);
        assert!(cache.want(&source(7)));
        assert!(cache.ahead.is_empty());
        assert_eq!(cache.waiting.len(), 4);
    }

    #[test]
    fn a_cover_kept_or_waited_for_is_not_read_ahead() {
        let mut cache = rows();
        cache.want(&source(1));
        cache.want(&source(2));
        assert_eq!(cache.next(), Some(source(2)));
        cache.finish(Key::Track(2), None, 0);
        assert_eq!(cache.next(), Some(source(1)));

        assert!(cache.prefetch([source(1), source(2), source(3), source(3)]));
        assert_eq!(cache.ahead, [source(3)]);
        assert!(!cache.prefetch([source(1), source(2)]));
        // One being read ahead is read once, whoever asks for it again.
        cache.finish(Key::Track(1), None, 0);
        assert!(cache.prefetch([source(4)]));
        assert_eq!(cache.next(), Some(source(4)));
        assert!(!cache.want(&source(4)));
        assert!(!cache.prefetch([source(4)]));
    }

    #[test]
    fn a_cover_read_ahead_lets_go_of_none_on_screen() {
        let mut cache = small();
        cache.want(&source(1));
        read(&mut cache, 1);
        cache.want(&source(2));
        read(&mut cache, 2);
        // The rows on screen ask again as a read ends: 1 shows, 2 no more.
        cache.shown(&Key::Track(1));

        cache.prefetch([source(3)]);
        read(&mut cache, 3);
        assert!(cache.entries.contains_key(&Key::Track(1)));
        assert!(!cache.entries.contains_key(&Key::Track(2)));
        assert!(cache.entries.contains_key(&Key::Track(3)));

        // Both show now: the next one read ahead lets go of itself.
        cache.shown(&Key::Track(1));
        cache.shown(&Key::Track(3));
        cache.prefetch([source(4)]);
        read(&mut cache, 4);
        assert!(cache.shown(&Key::Track(1)).is_some());
        assert!(cache.shown(&Key::Track(3)).is_some());
        assert!(!cache.entries.contains_key(&Key::Track(4)));
        assert!(cache.want(&source(4)));
    }

    #[test]
    fn covers_that_are_forgotten_are_read_again_and_a_read_under_way_is_dropped() {
        let mut cache = rows();
        assert!(cache.want(&source(1)));
        assert!(cache.want(&source(2)));
        assert_eq!(cache.next(), Some(source(2)));
        cache.finish(Key::Track(2), Some(image()), 0);
        assert!(cache.shown(&Key::Track(2)).is_some());
        // The read of the first is under way when a cover is written.
        assert_eq!(cache.next(), Some(source(1)));

        cache.forget(&[Key::Track(1), Key::Track(2)]);

        assert!(cache.shown(&Key::Track(2)).is_none());
        // What it read is the file as it was: asked for again, it is
        // read again, and the old read's cover is not the one shown.
        assert!(cache.want(&source(1)));
        cache.finish(Key::Track(1), Some(image()), 0);
        assert!(cache.shown(&Key::Track(1)).is_none());
        assert_eq!(cache.next(), Some(source(1)));
        cache.finish(Key::Track(1), Some(image()), 1);
        assert!(cache.shown(&Key::Track(1)).is_some());
        assert!(cache.want(&source(2)));
    }

    #[test]
    fn a_cover_written_for_one_track_leaves_the_cover_of_another_in_place() {
        let mut cache = rows();
        assert!(cache.want(&source(1)));
        assert!(cache.want(&source(2)));
        assert!(cache.want(&source(3)));
        assert_eq!(cache.next(), Some(source(3)));
        cache.finish(Key::Track(3), Some(image()), 0);
        assert_eq!(cache.next(), Some(source(2)));
        cache.finish(Key::Track(2), Some(image()), 0);
        // The read of the first is under way when the third's is written.
        assert_eq!(cache.next(), Some(source(1)));

        let mut written = Written::default();
        written.note(3, "");
        cache.forget(&written.keys);

        // The second's is kept and not asked for again; the first's read
        // began before, of a file nobody wrote, and is kept as it ends.
        assert!(cache.shown(&Key::Track(2)).is_some());
        assert!(!cache.want(&source(2)));
        cache.finish(Key::Track(1), Some(image()), 0);
        assert!(cache.shown(&Key::Track(1)).is_some());
        // The third's alone is read again.
        assert!(cache.shown(&Key::Track(3)).is_none());
        assert!(cache.want(&source(3)));
        assert_eq!(cache.next(), Some(source(3)));
        assert_eq!(cache.next(), None);
    }
}
