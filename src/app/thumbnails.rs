//! The small covers the lists show beside their tracks, and the larger ones
//! of the Albums tab: read from a file's tags and scaled off the UI thread,
//! then kept, a cover an album. They are the views' and not the model's: a
//! row asks for the one it shows ([`Thumbnails::cover`]), and nothing else
//! knows of them. Each size has a cache of its own ([`Limits`]).
//!
//! A cover is read once: a file tagged again while the app runs keeps the
//! cover it had until the next launch.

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

/// The cover of a track, and the file it is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Source {
    key: Key,
    path: PathBuf,
}

impl Source {
    pub(super) fn of(track: &Track) -> Self {
        let album = track.album_identity();
        Self {
            key: if album.is_empty() {
                Key::Track(track.id)
            } else {
                Key::Album(album.to_owned())
            },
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
}

struct Cache {
    limits: Limits,
    entries: HashMap<Key, Entry>,
    /// What is yet to be read, the last asked for last.
    waiting: Vec<Source>,
    /// How many files are being read.
    reading: usize,
    clock: u64,
}

impl Cache {
    fn new(limits: Limits) -> Self {
        Self {
            limits,
            entries: HashMap::new(),
            waiting: Vec::new(),
            reading: 0,
            clock: 0,
        }
    }

    /// Takes note that `source` is wanted; true when that is news, and it
    /// now waits to be read.
    fn want(&mut self, source: &Source) -> bool {
        if self.entries.contains_key(&source.key) {
            return false;
        }
        self.clock += 1;
        self.entries.insert(
            source.key.clone(),
            Entry {
                cover: Cover::Pending,
                used: self.clock,
            },
        );
        self.waiting.push(source.clone());
        if self.waiting.len() > self.limits.waiting {
            // Forgotten, so that it is read when it is asked for again.
            let dropped = self.waiting.remove(0);
            self.entries.remove(&dropped.key);
        }
        true
    }

    /// The next file to read, when another may be read now.
    fn next(&mut self) -> Option<Source> {
        if self.reading >= self.limits.reads {
            return None;
        }
        let source = self.waiting.pop()?;
        self.reading += 1;
        Some(source)
    }

    /// The read of `key` ended with `cover` (none: the file has none).
    fn finish(&mut self, key: Key, cover: Option<ImageSrc>) {
        self.reading = self.reading.saturating_sub(1);
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.cover = cover.map_or(Cover::Missing, Cover::Ready);
        }
        while self.entries.len() > self.limits.kept {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, entry)| !matches!(entry.cover, Cover::Pending))
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone());
            let Some(oldest) = oldest else { break };
            self.entries.remove(&oldest);
        }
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
            owner: Owner::current(),
        }
    }

    /// The cover of `source` as it comes: none until it is read, and none
    /// for a track that has none. Asks for it whenever `source` changes,
    /// as it does in a row of a list that is scrolled.
    pub(super) fn cover(self, source: Memo<Option<Source>>) -> Memo<Option<ImageSrc>> {
        effect(move || {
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

    /// Starts as many of the waiting reads as may run now.
    fn pump(self) {
        let side = self.cache.with(|cache| cache.limits.side);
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
                    self.cache.with(|cache| cache.finish(key, cover));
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
        cache.finish(Key::Track(3), Some(cover.clone()));
        cache.finish(Key::Track(2), None);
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
            cache.finish(read.key, Some(image()));
        }
        assert_eq!(cache.entries.len(), KEPT);
        assert!(cache.shown(&Key::Track(0)).is_some());
        assert!(!cache.entries.contains_key(&Key::Track(1)));
    }
}
