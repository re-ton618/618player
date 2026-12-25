use std::path::Path;

use lofty::config::ParseOptions;
use lofty::file::TaggedFileExt;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::Tag;

/// The embedded cover of `path` as a `data:` URI an image view can show.
pub(crate) fn load_embedded_data_uri(path: &Path) -> lofty::error::Result<Option<String>> {
    Ok(embedded(path)?.map(|picture| {
        let mime = picture
            .mime_type()
            .map_or("application/octet-stream", MimeType::as_str);
        data_uri(mime, picture.data())
    }))
}

/// The embedded cover of `path`, its bytes as the file holds them.
pub(crate) fn load_embedded_picture(path: &Path) -> lofty::error::Result<Option<Vec<u8>>> {
    Ok(embedded(path)?.map(Picture::into_data))
}

/// A cover scaled down for a list: a square of `side` pixels cut from its
/// middle, as straight 8-bit RGBA, its rows from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Thumbnail {
    pub(crate) side: u32,
    pub(crate) rgba: Vec<u8>,
}

/// The embedded cover of `path`, scaled to a square of `side` pixels.
pub(crate) fn load_embedded_thumbnail(path: &Path, side: u32) -> Result<Option<Thumbnail>, String> {
    let Some(picture) = embedded(path).map_err(|error| error.to_string())? else {
        return Ok(None);
    };
    thumbnail(picture.data(), side).map(Some)
}

/// The embedded cover of `path` scaled to a square of `side` pixels, as a
/// `data:` URI an image view can show: a tenth of its pixels' bytes or
/// less, for the lists to keep many of. The view decodes the ones on
/// screen.
pub(crate) fn load_embedded_cover(path: &Path, side: u32) -> Result<Option<String>, String> {
    load_embedded_thumbnail(path, side)?
        .map(encoded_cover)
        .transpose()
}

/// The picture `bytes` are, scaled to a square of `side` pixels, as
/// [`load_embedded_cover`] gives one, and how large it is itself: its
/// width and height. One larger than any cover is not decoded.
pub(crate) fn picture_cover(bytes: &[u8], side: u32) -> Result<(String, (u32, u32)), String> {
    /// The most pixels along a side of a picture that is decoded.
    const MOST_SIDE: u32 = 10_000;

    let size = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| error.to_string())?
        .into_dimensions()
        .map_err(|error| error.to_string())?;
    if size.0 > MOST_SIDE || size.1 > MOST_SIDE {
        return Err("The picture is too large to show.".to_owned());
    }
    Ok((encoded_cover(thumbnail(bytes, side)?)?, size))
}

/// `cover` as a `data:` URI: a JPEG, or a PNG when some of it is
/// see-through, which a JPEG cannot be.
fn encoded_cover(Thumbnail { side, rgba }: Thumbnail) -> Result<String, String> {
    /// High enough that a small cover shows no trace of it.
    const QUALITY: u8 = 90;

    let opaque = rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255);
    let picture = image::RgbaImage::from_raw(side, side, rgba).ok_or("a cover cut short")?;
    let mut written = Vec::new();
    if opaque {
        let picture = image::DynamicImage::ImageRgba8(picture).into_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut written, QUALITY)
            .encode_image(&picture)
            .map_err(|error| error.to_string())?;
        Ok(jpeg_data_uri(&written))
    } else {
        picture
            .write_to(
                &mut std::io::Cursor::new(&mut written),
                image::ImageFormat::Png,
            )
            .map_err(|error| error.to_string())?;
        Ok(data_uri("image/png", &written))
    }
}

/// The embedded cover of `path` as it is sent to another player: a JPEG of
/// a square of `side` pixels, written smaller until it is no more than
/// `most` bytes. None for a track without a cover, and for one whose cover
/// is more bytes than that however it is written.
pub(crate) fn load_embedded_jpeg(
    path: &Path,
    side: u32,
    most: usize,
) -> Result<Option<Vec<u8>>, String> {
    let Some(Thumbnail { side, rgba }) = load_embedded_thumbnail(path, side)? else {
        return Ok(None);
    };
    jpeg(side, rgba, most)
}

/// The square of `side` pixels `rgba` holds, as a JPEG of no more than
/// `most` bytes; none when it is more however it is written.
pub(super) fn jpeg(side: u32, rgba: Vec<u8>, most: usize) -> Result<Option<Vec<u8>>, String> {
    /// How well a cover is written, the first that fits.
    const QUALITIES: [u8; 3] = [82, 60, 40];

    let picture = image::RgbaImage::from_raw(side, side, rgba).ok_or("a cover cut short")?;
    // A JPEG has no see-through pixels.
    let picture = image::DynamicImage::ImageRgba8(picture).into_rgb8();
    for quality in QUALITIES {
        let mut written = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut written, quality)
            .encode_image(&picture)
            .map_err(|error| error.to_string())?;
        if written.len() <= most {
            return Ok(Some(written));
        }
    }
    Ok(None)
}

/// The picture in a base64 `data:` URI (the artwork the views show),
/// scaled to a square of `side` pixels ([`cut`]).
pub(crate) fn data_uri_thumbnail(uri: &str, side: u32) -> Result<Thumbnail, String> {
    let bytes = data_uri_bytes(uri).ok_or("not a base64 data: URI")?;
    thumbnail(&bytes, side)
}

/// A JPEG as a `data:` URI an image view can show.
pub(crate) fn jpeg_data_uri(jpeg: &[u8]) -> String {
    data_uri("image/jpeg", jpeg)
}

/// The picture in `bytes`, its short side scaled to `side` and its long
/// one cut to its middle.
fn thumbnail(bytes: &[u8], side: u32) -> Result<Thumbnail, String> {
    let picture = image::load_from_memory(bytes).map_err(|error| error.to_string())?;
    cut(&picture, side)
}

/// `picture`, its short side scaled to `side` and its long one cut to its
/// middle.
pub(super) fn cut(picture: &image::DynamicImage, side: u32) -> Result<Thumbnail, String> {
    let short = picture.width().min(picture.height());
    if short == 0 || side == 0 {
        return Err("a picture with no pixels".to_owned());
    }
    let scaled = |length: u32| {
        let length = (u64::from(length) * u64::from(side)).div_ceil(u64::from(short));
        u32::try_from(length).unwrap_or(u32::MAX).max(side)
    };
    let fitted = picture.thumbnail_exact(scaled(picture.width()), scaled(picture.height()));
    let cut = fitted.crop_imm(
        (fitted.width() - side) / 2,
        (fitted.height() - side) / 2,
        side,
        side,
    );
    Ok(Thumbnail {
        side,
        rgba: cut.into_rgba8().into_raw(),
    })
}

fn embedded(path: &Path) -> lofty::error::Result<Option<Picture>> {
    let tagged_file = Probe::open(path)?
        .options(
            ParseOptions::new()
                .read_cover_art(true)
                // Else the first of the pictures of an ID3v2.3 tag that has
                // a whole date may not be the first in the file.
                .implicit_conversions(false)
                .read_properties(false),
        )
        .read()?;
    Ok(preferred_picture(tagged_file.tags())
        .filter(|picture| !picture.data().is_empty())
        .cloned())
}

fn data_uri(mime: &str, bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut uri = String::with_capacity(mime.len() + 13 + bytes.len().div_ceil(3) * 4);
    uri.push_str("data:");
    uri.push_str(mime);
    uri.push_str(";base64,");
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &byte)| n | (u32::from(byte) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                uri.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                uri.push('=');
            }
        }
    }
    uri
}

/// The bytes of a base64 `data:` URI, as [`data_uri`] writes it; none
/// for anything else.
fn data_uri_bytes(uri: &str) -> Option<Vec<u8>> {
    let (head, body) = uri.strip_prefix("data:")?.split_once(',')?;
    if !head.ends_with(";base64") {
        return None;
    }
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let body = body.trim_end_matches('=').as_bytes();
    let mut bytes = Vec::with_capacity(body.len() * 3 / 4);
    for chunk in body.chunks(4) {
        if chunk.len() == 1 {
            return None;
        }
        let n = chunk.iter().enumerate().try_fold(0u32, |n, (i, &c)| {
            Some(n | (u32::from(value(c)?) << (18 - 6 * i)))
        })?;
        bytes.extend(&n.to_be_bytes()[1..chunk.len()]);
    }
    Some(bytes)
}

pub(super) fn preferred_picture(tags: &[Tag]) -> Option<&Picture> {
    tags.iter()
        .find_map(|tag| tag.get_picture_type(PictureType::CoverFront))
        .or_else(|| tags.iter().find_map(|tag| tag.pictures().first()))
}

#[cfg(test)]
mod tests {
    use lofty::tag::TagType;

    use super::*;

    #[test]
    fn later_front_cover_wins_over_earlier_other_picture() {
        let mut earlier = Tag::new(TagType::VorbisComments);
        earlier.push_picture(Picture::new_unchecked(
            PictureType::Other,
            Some(MimeType::Png),
            None,
            vec![1],
        ));
        let mut later = Tag::new(TagType::VorbisComments);
        later.push_picture(Picture::new_unchecked(
            PictureType::CoverFront,
            Some(MimeType::Jpeg),
            None,
            vec![2],
        ));

        let tags = [earlier, later];
        assert_eq!(preferred_picture(&tags).map(Picture::data), Some(&[2][..]));
    }

    #[test]
    fn first_picture_is_used_without_a_front_cover() {
        let mut first = Tag::new(TagType::VorbisComments);
        first.push_picture(Picture::new_unchecked(
            PictureType::Other,
            Some(MimeType::Png),
            None,
            vec![1],
        ));
        let mut second = Tag::new(TagType::VorbisComments);
        second.push_picture(Picture::new_unchecked(
            PictureType::Other,
            Some(MimeType::Jpeg),
            None,
            vec![2],
        ));

        let tags = [first, second];
        assert_eq!(preferred_picture(&tags).map(Picture::data), Some(&[1][..]));
    }

    #[test]
    fn data_uris_are_padded_base64() {
        assert_eq!(data_uri("image/png", b""), "data:image/png;base64,");
        assert_eq!(data_uri("image/png", b"f"), "data:image/png;base64,Zg==");
        assert_eq!(data_uri("image/png", b"fo"), "data:image/png;base64,Zm8=");
        assert_eq!(
            data_uri("image/jpeg", b"foobar"),
            "data:image/jpeg;base64,Zm9vYmFy"
        );
    }

    #[test]
    fn data_uris_read_back_as_their_bytes() {
        for length in 0..8 {
            let bytes: Vec<u8> = (0..length).map(|i| (i * 37 + 200) as u8).collect();
            assert_eq!(data_uri_bytes(&data_uri("image/png", &bytes)), Some(bytes));
        }
        assert_eq!(data_uri_bytes("data:image/png,abcd"), None);
        assert_eq!(data_uri_bytes("data:image/png;base64,ab!d"), None);
        assert_eq!(data_uri_bytes("https://example.com/a.png"), None);
    }

    #[test]
    fn a_thumbnail_is_the_middle_of_the_picture_at_its_size() {
        // Eight by four: red on the left, blue on the right.
        let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
        let wide =
            image::RgbaImage::from_fn(8, 4, |x, _| image::Rgba(if x < 4 { red } else { blue }));
        let mut png = Vec::new();
        wide.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();

        let Thumbnail { side, rgba } = thumbnail(&png, 2).unwrap();
        assert_eq!(side, 2);
        assert_eq!(rgba, [red, blue, red, blue].concat());
        // A smaller picture is scaled up to it.
        assert_eq!(thumbnail(&png, 16).unwrap().rgba.len(), 16 * 16 * 4);
        assert!(thumbnail(b"not a picture", 2).is_err());
    }

    #[test]
    fn a_cover_is_written_as_a_jpeg_of_no_more_bytes_than_it_may_be() {
        let side = 32;
        // Half see-through, as a JPEG cannot be.
        let rgba = [90, 140, 200, 128].repeat((side * side) as usize);
        let written = jpeg(side, rgba.clone(), 64 * 1024).unwrap().unwrap();
        let read = image::load_from_memory_with_format(&written, image::ImageFormat::Jpeg).unwrap();
        assert_eq!((read.width(), read.height()), (side, side));
        assert!(jpeg_data_uri(&written).starts_with("data:image/jpeg;base64,/9j/"));

        // One that fits in no way is none, and one cut short an error.
        assert_eq!(jpeg(side, rgba, 16), Ok(None));
        assert!(jpeg(side, vec![0; 7], 64 * 1024).is_err());
    }

    #[test]
    fn a_kept_cover_is_a_small_jpeg_and_a_see_through_one_stays_see_through() {
        let side = 64;
        let cover = |alpha: u8| Thumbnail {
            side,
            rgba: [200, 40, 90, alpha].repeat((side * side) as usize),
        };

        let uri = encoded_cover(cover(255)).unwrap();
        assert!(uri.starts_with("data:image/jpeg;base64,"));
        assert!(uri.len() < (side * side * 4) as usize / 8);
        let read = data_uri_thumbnail(&uri, side).unwrap();
        for (read, wrote) in read.rgba.iter().zip([200u8, 40, 90, 255].iter().cycle()) {
            assert!(read.abs_diff(*wrote) <= 3, "{read} for {wrote}");
        }

        let uri = encoded_cover(cover(128)).unwrap();
        assert!(uri.starts_with("data:image/png;base64,"));
        assert_eq!(data_uri_thumbnail(&uri, side).unwrap(), cover(128));
    }

    #[test]
    fn empty_tags_have_no_artwork() {
        assert!(preferred_picture(&[]).is_none());
        assert!(preferred_picture(&[Tag::new(TagType::VorbisComments)]).is_none());
    }
}
