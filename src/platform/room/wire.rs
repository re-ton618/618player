//! What the players of a room tell each other: frames on the one stream of
//! a guest's connection, each a length (four bytes, the big end first) and
//! that many bytes of JSON. A guest starts with [`Frame::Ask`]; the host
//! answers [`Frame::Accepted`] or [`Frame::Declined`] once its user has,
//! and after it has accepted, [`Frame::Told`] whenever what plays or who
//! is in the room changes, and [`Frame::Cover`] with the cover of what
//! plays.
//!
//! What comes in is another player's word: a frame is no longer than
//! [`MOST_FRAME`], and one that does not read as a frame is none.

use std::io::Cursor;

use image::{ImageFormat, ImageReader};
use serde_json::{json, Value};

use super::{hex, unhex, unhex_all, Programme, Song, MOST_COVER, SECRET_LENGTH};

/// The bytes of a frame's JSON, at most: several times a programme of
/// names as long as the app tells them, and more than a cover's, which is
/// written two digits a byte.
pub(super) const MOST_FRAME: usize = 256 * 1024;
/// The people of a programme that are read.
const MOST_PEOPLE: usize = 64;
/// The pixels a side of a cover that is read, at most: one that says it is
/// larger is none, however few its bytes.
pub(super) const MOST_COVER_SIDE: u32 = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Frame {
    Ask {
        secret: [u8; SECRET_LENGTH],
        name: String,
    },
    Accepted {
        host: String,
    },
    Declined,
    Told(Programme),
    /// The cover of what plays, a JPEG, or that it has none.
    Cover(Option<Vec<u8>>),
}

impl Frame {
    /// The frame as it is sent: its length, then its JSON.
    pub(super) fn written(&self) -> Vec<u8> {
        let said = match self {
            Self::Ask { secret, name } => {
                json!({ "is": "ask", "secret": hex(secret), "name": name })
            }
            Self::Accepted { host } => json!({ "is": "accepted", "host": host }),
            Self::Declined => json!({ "is": "declined" }),
            Self::Told(programme) => json!({
                "is": "told",
                "playing": programme.playing.as_ref().map(song),
                "people": programme.people,
            }),
            Self::Cover(cover) => json!({
                "is": "cover",
                "jpeg": cover.as_deref().map(hex),
            }),
        };
        let body = said.to_string().into_bytes();
        // A frame this app writes is far under four bytes' worth.
        let length = u32::try_from(body.len()).unwrap_or(u32::MAX);
        let mut written = Vec::with_capacity(4 + body.len());
        written.extend_from_slice(&length.to_be_bytes());
        written.extend_from_slice(&body);
        written
    }

    /// The frame `body` is, the JSON of one; none for anything else.
    pub(super) fn read(body: &[u8]) -> Option<Self> {
        let said: Value = serde_json::from_slice(body).ok()?;
        let text = |key: &str| said.get(key)?.as_str().map(str::to_owned);
        match said.get("is")?.as_str()? {
            "ask" => Some(Self::Ask {
                secret: unhex(said.get("secret")?.as_str()?)?,
                name: text("name")?,
            }),
            "accepted" => Some(Self::Accepted {
                host: text("host")?,
            }),
            "declined" => Some(Self::Declined),
            "told" => {
                let playing = match said.get("playing")? {
                    Value::Null => None,
                    playing => Some(read_song(playing)?),
                };
                let people = said.get("people")?.as_array()?;
                Some(Self::Told(Programme {
                    playing,
                    people: people
                        .iter()
                        .take(MOST_PEOPLE)
                        .map(|name| name.as_str().map(str::to_owned))
                        .collect::<Option<_>>()?,
                }))
            }
            "cover" => match said.get("jpeg")? {
                Value::Null => Some(Self::Cover(None)),
                jpeg => {
                    let jpeg = unhex_all(jpeg.as_str()?)?;
                    is_cover(&jpeg).then_some(Self::Cover(Some(jpeg)))
                }
            },
            _ => None,
        }
    }
}

/// Whether `bytes` are a cover as a room takes one: a JPEG, by its head,
/// of no more bytes and no more pixels a side than one may have. Its
/// pixels are not read here.
fn is_cover(bytes: &[u8]) -> bool {
    let sides = 1..=MOST_COVER_SIDE;
    bytes.len() <= MOST_COVER
        && ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg)
            .into_dimensions()
            .is_ok_and(|(width, height)| sides.contains(&width) && sides.contains(&height))
}

/// The length the four bytes before a frame's JSON tell, when a frame may
/// be that long.
pub(super) fn length(head: [u8; 4]) -> Option<usize> {
    let length = usize::try_from(u32::from_be_bytes(head)).ok()?;
    (length <= MOST_FRAME).then_some(length)
}

fn song(song: &Song) -> Value {
    json!({
        "title": song.title,
        "artist": song.artist,
        "album": song.album,
        "year": song.year,
    })
}

/// A track as it was told: its name, and the tags it came with. A year
/// that is no year is none.
fn read_song(said: &Value) -> Option<Song> {
    let tag = |key: &str| match said.get(key) {
        Some(tag) => tag.as_str().map(str::to_owned),
        None => Some(String::new()),
    };
    let year = said.get("year").and_then(Value::as_u64);
    Some(Song {
        title: said.get("title")?.as_str()?.to_owned(),
        artist: tag("artist")?,
        album: tag("album")?,
        year: year.and_then(|year| u32::try_from(year).ok()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str) -> Song {
        Song {
            title: title.to_owned(),
            artist: "Someone \"S\" Else\n".to_owned(),
            album: String::new(),
            year: Some(1997),
        }
    }

    /// The JSON of a written frame, its length checked.
    fn body(written: &[u8]) -> &[u8] {
        let (head, body) = written.split_at(4);
        assert_eq!(length(head.try_into().unwrap()), Some(body.len()));
        body
    }

    #[test]
    fn every_frame_is_read_as_it_was_written() {
        let frames = [
            Frame::Ask {
                secret: [0xa5; SECRET_LENGTH],
                name: "Ada".to_owned(),
            },
            Frame::Accepted {
                host: "Studio".to_owned(),
            },
            Frame::Declined,
            Frame::Told(Programme::default()),
            Frame::Told(Programme {
                playing: Some(song("Thr\u{e9}e")),
                people: vec!["Ada".to_owned(), "B\u{f6}".to_owned()],
            }),
            Frame::Told(Programme {
                playing: Some(Song {
                    album: "Songs".to_owned(),
                    year: None,
                    ..song("One")
                }),
                people: Vec::new(),
            }),
        ];
        for frame in frames {
            assert_eq!(Frame::read(body(&frame.written())), Some(frame));
        }
    }

    #[test]
    fn what_does_not_read_as_a_frame_is_none() {
        for said in [
            "",
            "{",
            "[]",
            "{}",
            r#"{"is":"sing"}"#,
            r#"{"is":"ask","secret":"a5","name":"Ada"}"#,
            r#"{"is":"ask","secret":7,"name":"Ada"}"#,
            r#"{"is":"accepted"}"#,
            r#"{"is":"told","playing":null}"#,
            r#"{"is":"told","playing":{"artist":"Someone"},"people":[]}"#,
            r#"{"is":"told","playing":{"title":"One","album":7},"people":[]}"#,
            r#"{"is":"told","playing":null,"people":["Ada",7]}"#,
        ] {
            assert_eq!(Frame::read(said.as_bytes()), None, "{said}");
        }
    }

    /// A JPEG of a square `side` pixels a side.
    fn jpeg(side: u32) -> Vec<u8> {
        let picture = image::RgbImage::from_pixel(side, side, image::Rgb([40, 90, 200]));
        let mut written = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut written)
            .encode_image(&picture)
            .unwrap();
        written
    }

    #[test]
    fn a_cover_is_read_as_it_was_written_when_it_is_one_a_room_takes() {
        for cover in [None, Some(jpeg(1)), Some(jpeg(64))] {
            let frame = Frame::Cover(cover);
            assert_eq!(Frame::read(body(&frame.written())), Some(frame));
        }

        // What is no JPEG, what says it is larger than a cover may be, and
        // what is more bytes than one.
        let png = {
            let mut written = Cursor::new(Vec::new());
            image::RgbImage::new(4, 4)
                .write_to(&mut written, ImageFormat::Png)
                .unwrap();
            written.into_inner()
        };
        let mut long = jpeg(8);
        long.resize(MOST_COVER + 1, 0);
        for cover in [
            Vec::new(),
            b"cover".to_vec(),
            png,
            jpeg(MOST_COVER_SIDE + 1),
            long,
        ] {
            let frame = Frame::Cover(Some(cover));
            assert_eq!(Frame::read(body(&frame.written())), None);
        }
        for said in [
            r#"{"is":"cover"}"#,
            r#"{"is":"cover","jpeg":7}"#,
            r#"{"is":"cover","jpeg":"ffd8f"}"#,
        ] {
            assert_eq!(Frame::read(said.as_bytes()), None, "{said}");
        }
        // The largest a room shows is under what a frame may hold.
        let largest = Frame::Cover(Some(vec![0xff; MOST_COVER]));
        assert!(largest.written().len() - 4 <= MOST_FRAME);
    }

    #[test]
    fn a_track_is_read_with_the_tags_it_came_with() {
        let said = br#"{"is":"told","playing":{"title":"One","year":"1997"},"people":[]}"#;
        let Some(Frame::Told(read)) = Frame::read(said) else {
            panic!("not a programme");
        };
        let bare = Song {
            title: "One".to_owned(),
            artist: String::new(),
            album: String::new(),
            year: None,
        };
        assert_eq!(read.playing, Some(bare));
    }

    #[test]
    fn a_frame_and_a_programme_are_no_longer_than_they_may_be() {
        assert_eq!(length([0, 0, 0, 9]), Some(9));
        assert_eq!(length([0, 4, 0, 0]), Some(MOST_FRAME));
        assert_eq!(length([0, 4, 0, 1]), None);
        assert_eq!(length([0xff; 4]), None);

        let long = Frame::Told(Programme {
            playing: None,
            people: vec!["Ada".to_owned(); MOST_PEOPLE + 5],
        });
        let Some(Frame::Told(read)) = Frame::read(body(&long.written())) else {
            panic!("not a programme");
        };
        assert_eq!(read.people.len(), MOST_PEOPLE);
    }
}
