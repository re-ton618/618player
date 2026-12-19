//! A track's file as a room's host sent it, read for what it says of
//! itself: its tags, its stream, what kind of file it is, its lyrics and
//! its cover. All of it is another player's word. The kind is told from
//! the file's bytes, never from a name; a picture that says it is larger than any cover is not
//! decoded; and a reader that gives up on the file takes nothing with it.

use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use image::{ImageReader, Limits};
use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};

use super::lyrics::{self, Lyrics};
use super::{artwork, metadata};

/// The bytes of a picture that is decoded, at most; the pixels a side it
/// may say it has; and the bytes decoding it may take.
const MOST_PICTURE: usize = 16 * 1024 * 1024;
const MOST_SIDE: u32 = 8192;
const MOST_DECODED: u64 = 256 * 1024 * 1024;
/// The bytes of lyrics that are read, at most.
const MOST_LYRICS: usize = 256 * 1024;

/// What a received file says of itself.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Received {
    pub(crate) title: Option<String>,
    pub(crate) artist: Option<String>,
    pub(crate) album: Option<String>,
    pub(crate) year: Option<u32>,
    /// What a file of its kind is named with, when the library takes the
    /// kind.
    pub(crate) extension: Option<&'static str>,
    /// Its cover, a JPEG of a square.
    pub(crate) cover: Option<Vec<u8>>,
    pub(crate) about: About,
    /// The lyrics in its tags.
    pub(crate) lyrics: Option<Lyrics>,
}

/// What a received file's tags and its stream say of it, beyond what it
/// is called.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct About {
    pub(crate) album_artist: Option<String>,
    pub(crate) genre: Option<String>,
    pub(crate) composer: Option<String>,
    pub(crate) track_number: Option<u32>,
    pub(crate) track_total: Option<u32>,
    pub(crate) disc_number: Option<u32>,
    pub(crate) disc_total: Option<u32>,
    pub(crate) duration_ms: Option<u64>,
    pub(crate) sample_rate: Option<u32>,
    pub(crate) bit_depth: Option<u8>,
    pub(crate) channels: Option<u8>,
    /// What the stream is coded as, as a listener names it.
    pub(crate) codec: Option<&'static str>,
    pub(crate) bitrate_kbps: Option<u32>,
    /// The bytes of the file; none where they were not counted.
    pub(crate) size: u64,
}

/// Reads the file at `path`: its cover as a JPEG of a square `side` pixels
/// a side, of no more than `most` bytes.
pub(crate) fn read(path: &Path, side: u32, most: usize) -> Result<Received, String> {
    catch_unwind(AssertUnwindSafe(|| read_file(path, side, most)))
        .unwrap_or_else(|_| Err("the file cannot be read".to_owned()))
}

fn read_file(path: &Path, side: u32, most: usize) -> Result<Received, String> {
    let said = |error: lofty::error::LoftyError| error.to_string();
    let probe = Probe::open(path)
        .map_err(said)?
        .guess_file_type()
        .map_err(|error| error.to_string())?;
    let extension = probe.file_type().and_then(extension);
    let options = ParseOptions::new().read_cover_art(true);
    let tagged = probe.options(options).read().map_err(said)?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    let properties = tagged.properties();
    let text = |text: Option<std::borrow::Cow<'_, str>>| {
        let text = text?.trim().to_owned();
        (!text.is_empty()).then_some(text)
    };
    let item = |key: ItemKey| {
        let written = tag.and_then(|tag| tag.get_string(&key));
        text(written.map(std::borrow::Cow::Borrowed))
    };
    let about = About {
        album_artist: item(ItemKey::AlbumArtist),
        genre: item(ItemKey::Genre),
        composer: item(ItemKey::Composer),
        track_number: tag.and_then(Accessor::track),
        track_total: tag.and_then(Accessor::track_total),
        disc_number: tag.and_then(Accessor::disk),
        disc_total: tag.and_then(Accessor::disk_total),
        duration_ms: u64::try_from(properties.duration().as_millis())
            .ok()
            .filter(|&milliseconds| milliseconds > 0),
        sample_rate: properties.sample_rate(),
        bit_depth: properties.bit_depth(),
        channels: properties.channels(),
        codec: metadata::codec(tagged.file_type(), properties.bit_depth()),
        bitrate_kbps: properties.audio_bitrate(),
        size: std::fs::metadata(path).map_or(0, |file| file.len()),
    };
    let cover = artwork::preferred_picture(tagged.tags())
        .map(|picture| picture.data())
        .filter(|bytes| !bytes.is_empty() && bytes.len() <= MOST_PICTURE)
        .and_then(|bytes| cover(bytes, side, most));
    Ok(Received {
        title: text(tag.and_then(Accessor::title)),
        artist: text(tag.and_then(Accessor::artist)),
        album: text(tag.and_then(Accessor::album)),
        year: tag.and_then(Accessor::year),
        extension,
        cover,
        about,
        lyrics: lyrics::tagged(tagged.tags(), MOST_LYRICS),
    })
}

/// The cover a room's host shows, as this player draws it: the picture in
/// `bytes`, read here and written anew as a JPEG of a square `side` pixels
/// a side, of no more than `most` bytes. None for what does not read as a
/// picture, and for one its reader gave up on.
pub(crate) fn shown(bytes: &[u8], side: u32, most: usize) -> Option<Vec<u8>> {
    catch_unwind(AssertUnwindSafe(|| cover(bytes, side, most)))
        .ok()
        .flatten()
}

/// The picture in `bytes` as a cover; none for what is no picture, or
/// one larger than a cover is.
fn cover(bytes: &[u8], side: u32, most: usize) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MOST_SIDE);
    limits.max_image_height = Some(MOST_SIDE);
    limits.max_alloc = Some(MOST_DECODED);
    reader.limits(limits);
    let picture = reader.decode().ok()?;
    let artwork::Thumbnail { side, rgba } = artwork::cut(&picture, side).ok()?;
    artwork::jpeg(side, rgba, most).ok().flatten()
}

/// What a file of this kind is named with, when the library takes it.
fn extension(kind: FileType) -> Option<&'static str> {
    Some(match kind {
        FileType::Flac => "flac",
        FileType::Mpeg => "mp3",
        FileType::Mp4 => "m4a",
        FileType::Aac => "aac",
        FileType::Opus => "opus",
        FileType::Vorbis => "ogg",
        FileType::Wav => "wav",
        FileType::Aiff => "aiff",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mono 16-bit WAV of nothing, with what an ID3 tag says of it.
    fn wav(title: &str, artist: &str) -> Vec<u8> {
        let frame = |id: &[u8; 4], text: &str| {
            let mut frame = id.to_vec();
            frame.extend((text.len() as u32 + 1).to_be_bytes());
            frame.extend([0, 0, 3]);
            frame.extend(text.as_bytes());
            frame
        };
        // The words: in UTF-8, of no description.
        let words = |text: &str| {
            let mut frame = b"USLT".to_vec();
            frame.extend((text.len() as u32 + 5).to_be_bytes());
            frame.extend([0, 0, 3, b'e', b'n', b'g', 0]);
            frame.extend(text.as_bytes());
            frame
        };
        let frames = [
            frame(b"TIT2", title),
            frame(b"TPE1", artist),
            frame(b"TDRC", "1997"),
            frame(b"TCON", "Quiet"),
            frame(b"TRCK", "3/12"),
            words("[00:01.00]Hello"),
        ]
        .concat();
        let size = frames.len() as u32;
        let syncsafe = [
            (size >> 21) as u8 & 0x7f,
            (size >> 14) as u8 & 0x7f,
            (size >> 7) as u8 & 0x7f,
            size as u8 & 0x7f,
        ];
        let mut tag = b"ID3\x04\x00\x00".to_vec();
        tag.extend(syncsafe);
        tag.extend(frames);
        if tag.len() % 2 == 1 {
            tag.push(0);
        }

        let samples = vec![0_u8; 8_000];
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + samples.len() as u32 + 8 + tag.len() as u32).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16_u32.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(8_000_u32.to_le_bytes());
        bytes.extend(16_000_u32.to_le_bytes());
        bytes.extend(2_u16.to_le_bytes());
        bytes.extend(16_u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend((samples.len() as u32).to_le_bytes());
        bytes.extend(samples);
        bytes.extend(b"id3 ");
        bytes.extend((tag.len() as u32).to_le_bytes());
        bytes.extend(tag);
        bytes
    }

    #[test]
    fn a_file_under_no_name_tells_its_kind_and_its_tags() {
        let folder = tempfile::tempdir().unwrap();
        // As a guest has it: named by a number, with nothing after it.
        let path = folder.path().join("7");
        let bytes = wav("  One  ", "Someone");
        std::fs::write(&path, &bytes).unwrap();
        let read = read(&path, 64, 65_536).unwrap();
        assert_eq!(read.extension, Some("wav"));
        assert_eq!(read.title.as_deref(), Some("One"));
        assert_eq!(read.artist.as_deref(), Some("Someone"));
        assert_eq!(read.album, None);
        assert_eq!(read.year, Some(1997));
        assert_eq!(read.cover, None);
        // And its stream, the rest of its tags and its words.
        let about = &read.about;
        assert_eq!(about.codec, Some("PCM"));
        assert_eq!(about.sample_rate, Some(8_000));
        assert_eq!((about.bit_depth, about.channels), (Some(16), Some(1)));
        assert_eq!(about.duration_ms, Some(500));
        assert_eq!(about.genre.as_deref(), Some("Quiet"));
        assert_eq!((about.track_number, about.track_total), (Some(3), Some(12)));
        assert_eq!(about.size, bytes.len() as u64);
        let lyrics = read.lyrics.expect("its lyrics");
        assert!(lyrics.synced);
        assert_eq!(lyrics.lines[0].text, "Hello");
    }

    #[test]
    fn what_is_no_audio_file_is_not_read() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("8");
        std::fs::write(&path, b"#!/bin/sh\nrm -rf ~\n").unwrap();
        assert!(read(&path, 64, 65_536).is_err());
        assert!(read(&folder.path().join("none"), 64, 65_536).is_err());
    }

    #[test]
    fn a_cover_is_cut_to_a_square_and_one_too_large_is_none() {
        let png = |width: u32, height: u32| {
            let mut written = Cursor::new(Vec::new());
            image::RgbImage::from_pixel(width, height, image::Rgb([200, 40, 90]))
                .write_to(&mut written, image::ImageFormat::Png)
                .unwrap();
            written.into_inner()
        };
        let jpeg = cover(&png(300, 200), 64, 65_536).expect("a cover");
        let read = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((read.width(), read.height()), (64, 64));
        // More pixels a side than any cover has, and what is no picture.
        assert_eq!(cover(&png(MOST_SIDE + 1, 1), 64, 65_536), None);
        assert_eq!(cover(b"cover", 64, 65_536), None);
        // And one that does not fit the bytes it may be.
        assert_eq!(cover(&png(300, 200), 64, 16), None);
    }

    #[test]
    fn a_cover_another_player_shows_is_drawn_from_its_pixels_written_anew() {
        let sent = {
            let picture = image::RgbImage::from_pixel(8, 8, image::Rgb([40, 90, 200]));
            let mut written = Vec::new();
            image::codecs::jpeg::JpegEncoder::new(&mut written)
                .encode_image(&picture)
                .unwrap();
            written
        };
        let drawn = shown(&sent, 64, 65_536).expect("a cover");
        assert_ne!(drawn, sent);
        let read = image::load_from_memory(&drawn).unwrap();
        assert_eq!((read.width(), read.height()), (64, 64));
        // What a host put behind the picture is not passed on with it.
        let hiding = [sent.as_slice(), b"<svg onload=alert(1)>"].concat();
        assert_eq!(shown(&hiding, 64, 65_536), Some(drawn));
        // And what only starts as a picture is none.
        assert_eq!(shown(b"\xff\xd8\xff\xe0 no picture", 64, 65_536), None);
    }
}
