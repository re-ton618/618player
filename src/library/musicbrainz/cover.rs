//! The front cover of a release, from the Cover Art Archive
//! (<https://coverartarchive.org>), beside the covers the songs have.

use std::path::PathBuf;
use std::sync::Arc;

use super::super::artwork::{load_embedded_picture, picture_cover, picture_size};
use super::super::tag_writer::Cover;

/// The most bytes of a cover that is taken: the archive scales them to
/// [`SIDES`], a few hundred kB.
const MOST_BYTES: usize = 8 << 20;
/// The sizes that are asked for, the first there is.
pub(crate) const SIDES: [u32; 2] = [1_200, 500];
/// The most pixels along a side of an embedded cover that is decoded to be
/// shown.
const MOST_SIDE: u32 = 6_000;
/// The pixels of a side of the pictures that are shown, twice what the
/// view draws.
const SHOWN_SIDE: u32 = 96;

/// Where the cover of the release of this id is, `side` pixels large.
pub(crate) fn url(release: &str, side: u32) -> String {
    format!("https://coverartarchive.org/release/{release}/front-{side}")
}

/// A picture to show: itself, small, and how large it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picture {
    /// A `data:` URI; none for one that cannot be shown.
    pub(crate) uri: Option<Arc<str>>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) bytes: usize,
}

impl Picture {
    /// The one `bytes` are, which is decoded when it is no larger than
    /// `most` pixels a side.
    fn of(bytes: &[u8], most: u32) -> Self {
        let (width, height) = picture_size(bytes).unwrap_or_default();
        let shown = (1..=most).contains(&width) && (1..=most).contains(&height);
        let uri = shown.then(|| picture_cover(bytes, SHOWN_SIDE).ok()).flatten();
        Self {
            uri: uri.map(Arc::from),
            width,
            height,
            bytes: bytes.len(),
        }
    }

    pub(crate) fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

/// The cover a song has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Embedded {
    None,
    /// The release's, to the byte.
    Same,
    Other(Picture),
}

/// A release's cover, and what each song has in its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) cover: Cover,
    pub(crate) picture: Picture,
    pub(crate) songs: Vec<Embedded>,
}

/// The cover `bytes` are, beside those embedded in the files at `paths`,
/// which are read; or why it is none to embed.
pub(crate) fn compare(bytes: Vec<u8>, paths: &[PathBuf]) -> Result<Found, String> {
    if bytes.len() > MOST_BYTES {
        return Err("It is over 8 MB.".to_owned());
    }
    let picture = Picture::of(&bytes, SIDES[0]);
    if picture.uri.is_none() {
        return Err("It does not read as a cover.".to_owned());
    }
    let cover = Cover::from_bytes(bytes)?;
    let songs = embedded(&cover, paths);
    Ok(Found {
        cover,
        picture,
        songs,
    })
}

/// The cover each of the files at `paths` has, beside the release's.
pub(crate) fn embedded(cover: &Cover, paths: &[PathBuf]) -> Vec<Embedded> {
    // The songs of an album mostly have one picture: it is shown from one.
    let mut last: Option<(Vec<u8>, Picture)> = None;
    let songs = paths.iter().map(|path| {
        // A file that cannot be read is not written either.
        let Some(embedded) = load_embedded_picture(path).ok().flatten() else {
            return Embedded::None;
        };
        if embedded == cover.data() {
            return Embedded::Same;
        }
        if let Some((_, picture)) = last.as_ref().filter(|(bytes, _)| *bytes == embedded) {
            return Embedded::Other(picture.clone());
        }
        let picture = Picture::of(&embedded, MOST_SIDE);
        last = Some((embedded, picture.clone()));
        Embedded::Other(picture)
    });
    songs.collect()
}
