//! The front cover of a release, from the Cover Art Archive
//! (<https://coverartarchive.org>), beside the covers the songs have.

use std::path::PathBuf;

use super::super::artwork::{load_embedded_picture, picture_cover};
use super::super::tag_writer::Cover;

/// The most bytes of a cover that is taken: the archive scales them to
/// [`SIDES`], a few hundred kB.
const MOST_BYTES: usize = 8 << 20;
/// The sizes that are asked for, the first there is.
pub(crate) const SIDES: [u32; 2] = [1_200, 500];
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
    /// A `data:` URI.
    pub(crate) uri: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) bytes: usize,
}

impl Picture {
    fn of(bytes: &[u8]) -> Result<Self, String> {
        let (uri, (width, height)) = picture_cover(bytes, SHOWN_SIDE)?;
        Ok(Self {
            uri,
            width,
            height,
            bytes: bytes.len(),
        })
    }
}

/// A release's cover, and what the songs have in its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) cover: Cover,
    pub(crate) picture: Picture,
    /// The first other cover the songs have.
    pub(crate) was: Option<Picture>,
    /// Whether each song has this very cover, in their order.
    pub(crate) has: Vec<bool>,
}

/// The cover `bytes` are, beside those embedded in the files at `paths`,
/// which are read; or why it is none to embed.
pub(crate) fn compare(bytes: Vec<u8>, paths: &[PathBuf]) -> Result<Found, String> {
    if bytes.len() > MOST_BYTES {
        return Err("It is over 8 MB.".to_owned());
    }
    let picture = Picture::of(&bytes)?;
    let cover = Cover::from_bytes(bytes)?;
    let mut was = None;
    let has = paths.iter().map(|path| {
        // A file whose cover cannot be read has none to show.
        let embedded = load_embedded_picture(path).ok().flatten();
        let same = embedded.as_deref() == Some(cover.data());
        if !same && was.is_none() {
            was = embedded.and_then(|embedded| Picture::of(&embedded).ok());
        }
        same
    });
    let has = has.collect();
    Ok(Found {
        cover,
        picture,
        was,
        has,
    })
}
