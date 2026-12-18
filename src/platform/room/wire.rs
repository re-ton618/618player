//! What the players of a room tell each other: frames on the one stream of
//! a guest's connection, each a length (four bytes, the big end first) and
//! that many bytes of JSON. A guest starts with [`Frame::Ask`]; the host
//! answers [`Frame::Accepted`] or [`Frame::Declined`] once its user has,
//! and after it has accepted, [`Frame::Told`] whenever what plays or who
//! is in the room changes, and [`Frame::Cover`] with the cover of what
//! plays.
//!
//! A room with sound says more. Who asks and who accepts each say they
//! speak of it (`"sound"`), which a player from before it neither says nor
//! minds; between two that do, the host offers the file of what plays and
//! of what follows ([`Frame::Offer`], then its hash, [`Frame::Sum`]),
//! says where what plays is by its own clock ([`Frame::State`]) and
//! answers a guest's [`Frame::Ping`] with that clock, and a guest says
//! which bytes of a file it wants next ([`Frame::Want`]). The files
//! themselves go on streams of their own, never in a frame ([`record`]).
//!
//! What comes in is another player's word: a frame is no longer than
//! [`MOST_FRAME`], and one that does not read as a frame is none.

use std::io::Cursor;

use image::{ImageFormat, ImageReader};
use serde_json::{json, Value};

use super::{hex, unhex, unhex_all, Programme, Song, HASH_LENGTH, MOST_COVER, SECRET_LENGTH};

/// The bytes of a frame's JSON, at most: several times a programme of
/// names as long as the app tells them, and more than a cover's, which is
/// written two digits a byte.
pub(super) const MOST_FRAME: usize = 256 * 1024;
/// The people of a programme that are read.
const MOST_PEOPLE: usize = 64;
/// The pixels a side of a cover that is read, at most: one that says it is
/// larger is none, however few its bytes.
pub(super) const MOST_COVER_SIDE: u32 = 1024;
/// The version of how a room's sound is spoken of.
const SOUND: u64 = 1;
/// The bytes of a file one record of its stream carries, at most.
pub(super) const MOST_RECORD: usize = 64 * 1024;
/// The bytes before a record's own: where in the file they go (eight, the
/// big end first) and how many they are (four).
pub(super) const RECORD_HEAD: usize = 12;
/// The bytes a file's stream starts with: the track it is of, and the
/// request it answers (four each, the big end first).
pub(super) const STREAM_HEAD: usize = 8;

/// Where what plays in a room is, by its host's clock: `position` of the
/// track is heard at `at`, both in microseconds, the clock's since the
/// room was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stand {
    pub(super) track: u32,
    pub(super) playing: bool,
    pub(super) position: u64,
    pub(super) at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Frame {
    Ask {
        secret: [u8; SECRET_LENGTH],
        name: String,
        /// The guest's player plays a room's sound.
        sound: bool,
    },
    Accepted {
        host: String,
        /// The host's player sends a room's sound.
        sound: bool,
        /// The host lets its guests keep what plays.
        keeping: bool,
    },
    Declined,
    Told(Programme),
    /// The cover of what plays, a JPEG, or that it has none.
    Cover(Option<Vec<u8>>),
    /// The host has the file of a track for its guest: the one that plays
    /// or, `next`, the one that follows. `track` names it from here on.
    Offer {
        track: u32,
        size: u64,
        next: bool,
    },
    /// The SHA-256 of an offered file.
    Sum {
        track: u32,
        hash: [u8; HASH_LENGTH],
    },
    /// The host has the file of a track no more.
    Gone {
        track: u32,
    },
    /// Where what plays is, or that nothing plays.
    State(Option<Stand>),
    /// The host lets its guests keep what plays, or no longer does.
    Keeping(bool),
    /// A guest's clock, in microseconds, as it asks for the host's.
    Ping {
        sent: u64,
    },
    /// The host's clock, as it read the ping that was `sent`.
    Pong {
        sent: u64,
        at: u64,
    },
    /// A guest wants the bytes `from` up to `to` of a track's file, on a
    /// stream that says it answers `stream`, in place of what it was
    /// being sent of the file.
    Want {
        track: u32,
        stream: u32,
        from: u64,
        to: u64,
    },
    /// A guest has this many bytes of a track's file.
    Have {
        track: u32,
        bytes: u64,
    },
}

impl Frame {
    /// The frame as it is sent: its length, then its JSON.
    pub(super) fn written(&self) -> Vec<u8> {
        let said = match self {
            Self::Ask {
                secret,
                name,
                sound,
            } => json!({
                "is": "ask",
                "secret": hex(secret),
                "name": name,
                "sound": sound.then_some(SOUND),
            }),
            Self::Accepted {
                host,
                sound,
                keeping,
            } => json!({
                "is": "accepted",
                "host": host,
                "sound": sound.then_some(SOUND),
                "keeping": keeping,
            }),
            Self::Offer { track, size, next } => {
                json!({ "is": "offer", "track": track, "size": size, "next": next })
            }
            Self::Sum { track, hash } => json!({ "is": "sum", "track": track, "sha256": hex(hash) }),
            Self::Gone { track } => json!({ "is": "gone", "track": track }),
            Self::State(None) => json!({ "is": "state", "track": null }),
            Self::State(Some(stand)) => json!({
                "is": "state",
                "track": stand.track,
                "playing": stand.playing,
                "position": stand.position,
                "at": stand.at,
            }),
            Self::Keeping(keeping) => json!({ "is": "keeping", "keeping": keeping }),
            Self::Ping { sent } => json!({ "is": "ping", "sent": sent }),
            Self::Pong { sent, at } => json!({ "is": "pong", "sent": sent, "at": at }),
            Self::Want {
                track,
                stream,
                from,
                to,
            } => json!({ "is": "want", "track": track, "stream": stream, "from": from, "to": to }),
            Self::Have { track, bytes } => json!({ "is": "have", "track": track, "bytes": bytes }),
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
        let number = |key: &str| said.get(key)?.as_u64();
        let track = || u32::try_from(number("track")?).ok();
        let flag = |key: &str| said.get(key)?.as_bool();
        // A player from before a room had sound says nothing of it, and
        // one from after this one speaks of it some other way.
        let sound = number("sound") == Some(SOUND);
        match said.get("is")?.as_str()? {
            "ask" => Some(Self::Ask {
                secret: unhex(said.get("secret")?.as_str()?)?,
                name: text("name")?,
                sound,
            }),
            "accepted" => Some(Self::Accepted {
                host: text("host")?,
                sound,
                keeping: flag("keeping").unwrap_or(false),
            }),
            "offer" => Some(Self::Offer {
                track: track()?,
                size: number("size")?,
                next: flag("next")?,
            }),
            "sum" => Some(Self::Sum {
                track: track()?,
                hash: unhex(said.get("sha256")?.as_str()?)?,
            }),
            "gone" => Some(Self::Gone { track: track()? }),
            "state" => match said.get("track")? {
                Value::Null => Some(Self::State(None)),
                _ => Some(Self::State(Some(Stand {
                    track: track()?,
                    playing: flag("playing")?,
                    position: number("position")?,
                    at: number("at")?,
                }))),
            },
            "keeping" => Some(Self::Keeping(flag("keeping")?)),
            "ping" => Some(Self::Ping {
                sent: number("sent")?,
            }),
            "pong" => Some(Self::Pong {
                sent: number("sent")?,
                at: number("at")?,
            }),
            "want" => Some(Self::Want {
                track: track()?,
                stream: u32::try_from(number("stream")?).ok()?,
                from: number("from")?,
                to: number("to")?,
            }),
            "have" => Some(Self::Have {
                track: track()?,
                bytes: number("bytes")?,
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

/// What a file's stream starts with: the track it is of, and the request
/// of the guest's it answers (none: what the host sends unasked).
pub(super) fn stream_head(track: u32, stream: u32) -> [u8; STREAM_HEAD] {
    let mut head = [0; STREAM_HEAD];
    head[..4].copy_from_slice(&track.to_be_bytes());
    head[4..].copy_from_slice(&stream.to_be_bytes());
    head
}

/// The track a file's stream is of and the request it answers, as its
/// first bytes tell them.
pub(super) fn read_stream_head(head: [u8; STREAM_HEAD]) -> (u32, u32) {
    let (track, stream) = head.split_at(4);
    (
        u32::from_be_bytes(track.try_into().unwrap_or_default()),
        u32::from_be_bytes(stream.try_into().unwrap_or_default()),
    )
}

/// What comes before the bytes of a file's stream that go at `offset` of
/// the file: where they go, and how many they are.
pub(super) fn record(offset: u64, length: usize) -> [u8; RECORD_HEAD] {
    let mut head = [0; RECORD_HEAD];
    head[..8].copy_from_slice(&offset.to_be_bytes());
    // A record this app writes is no longer than one may be.
    let length = u32::try_from(length).unwrap_or(u32::MAX);
    head[8..].copy_from_slice(&length.to_be_bytes());
    head
}

/// Where in a file of `size` bytes the bytes after a record's head go and
/// how many they are, when a record may be that long and they lie within
/// the file.
pub(super) fn read_record(head: [u8; RECORD_HEAD], size: u64) -> Option<(u64, usize)> {
    let (offset, length) = head.split_at(8);
    let offset = u64::from_be_bytes(offset.try_into().ok()?);
    let length = usize::try_from(u32::from_be_bytes(length.try_into().ok()?)).ok()?;
    let end = offset.checked_add(length as u64)?;
    (length > 0 && length <= MOST_RECORD && end <= size).then_some((offset, length))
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
                sound: true,
            },
            Frame::Accepted {
                host: "Studio".to_owned(),
                sound: true,
                keeping: true,
            },
            Frame::Accepted {
                host: "Studio".to_owned(),
                sound: false,
                keeping: false,
            },
            Frame::Declined,
            Frame::Offer {
                track: 7,
                size: 31_457_280,
                next: true,
            },
            Frame::Sum {
                track: 7,
                hash: [0x3c; HASH_LENGTH],
            },
            Frame::Gone { track: 7 },
            Frame::State(None),
            Frame::State(Some(Stand {
                track: 7,
                playing: true,
                position: 61_250_000,
                at: 3_600_000_000,
            })),
            Frame::Keeping(false),
            Frame::Ping { sent: 12 },
            Frame::Pong { sent: 12, at: 99 },
            Frame::Want {
                track: 7,
                stream: 3,
                from: 65_536,
                to: 131_072,
            },
            Frame::Have {
                track: 7,
                bytes: 131_072,
            },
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
            r#"{"is":"offer","track":-1,"size":9,"next":false}"#,
            r#"{"is":"offer","track":4294967296,"size":9,"next":false}"#,
            r#"{"is":"offer","track":1,"size":"9","next":false}"#,
            r#"{"is":"sum","track":1,"sha256":"3c"}"#,
            r#"{"is":"state","track":1,"playing":true,"position":-5,"at":0}"#,
            r#"{"is":"state"}"#,
            r#"{"is":"want","track":1,"stream":1,"from":0}"#,
            r#"{"is":"ping","sent":1.5}"#,
        ] {
            assert_eq!(Frame::read(said.as_bytes()), None, "{said}");
        }
    }

    /// As deep as a frame's bytes go: brackets in brackets, and layer in
    /// layer of the text a reader built with raw values reads again
    /// (RUSTSEC-2026-0650). Reading either goes no deeper than the reader
    /// lets it, on a thread like the ones the link reads on.
    #[test]
    fn a_frame_that_goes_deep_is_none_and_takes_nothing_with_it() {
        let open = "[".repeat(MOST_FRAME);
        assert_eq!(Frame::read(open.as_bytes()), None);
        let half = MOST_FRAME / 2;
        let closed = format!("{}{}", "[".repeat(half), "]".repeat(half));
        assert_eq!(Frame::read(closed.as_bytes()), None);

        let mut layers = "1".to_owned();
        loop {
            let text = format!("{}{layers}{}", "[".repeat(120), "]".repeat(120))
                .replace('\\', "\\u005c")
                .replace('"', "\\u0022");
            let layer = format!(r#"{{"$serde_json::private::RawValue":"{text}"}}"#);
            if layer.len() > MOST_FRAME {
                break;
            }
            layers = layer;
        }
        assert!(layers.len() > half);
        assert_eq!(Frame::read(layers.as_bytes()), None);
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
    fn a_player_from_before_sound_is_read_and_reads_what_one_with_it_says() {
        // What 0.1.11 asks and accepts with says nothing of sound.
        let asked = format!(
            r#"{{"is":"ask","secret":"{}","name":"Ada"}}"#,
            hex(&[0xa5; SECRET_LENGTH])
        );
        assert!(matches!(
            Frame::read(asked.as_bytes()),
            Some(Frame::Ask { sound: false, .. })
        ));
        let accepted = Frame::Accepted {
            host: "Studio".to_owned(),
            sound: false,
            keeping: false,
        };
        assert_eq!(Frame::read(br#"{"is":"accepted","host":"Studio"}"#), Some(accepted));
        // A later way of speaking of sound is not this one.
        let later = br#"{"is":"accepted","host":"Studio","sound":2,"keeping":true}"#;
        assert!(matches!(
            Frame::read(later),
            Some(Frame::Accepted { sound: false, .. })
        ));
        // And what this one asks with has all that 0.1.11 reads of it.
        let ask = Frame::Ask {
            secret: [0xa5; SECRET_LENGTH],
            name: "Ada".to_owned(),
            sound: true,
        };
        let said: Value = serde_json::from_slice(body(&ask.written())).unwrap();
        assert_eq!(said["is"], "ask");
        assert_eq!(said["name"], "Ada");
        assert_eq!(said["secret"], hex(&[0xa5; SECRET_LENGTH]));
    }

    #[test]
    fn a_record_is_read_as_it_was_written_when_it_lies_within_its_file() {
        assert_eq!(read_stream_head(stream_head(7, 3)), (7, 3));
        let size = 3 * MOST_RECORD as u64;
        assert_eq!(read_record(record(65_536, 1), size), Some((65_536, 1)));
        assert_eq!(
            read_record(record(size - MOST_RECORD as u64, MOST_RECORD), size),
            Some((size - MOST_RECORD as u64, MOST_RECORD))
        );
        // Empty, longer than one may be, past the file's end, or so far
        // that its end cannot be told.
        assert_eq!(read_record(record(0, 0), size), None);
        assert_eq!(read_record(record(0, MOST_RECORD + 1), size), None);
        assert_eq!(read_record(record(size - 1, 2), size), None);
        assert_eq!(read_record(record(u64::MAX, 2), u64::MAX), None);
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
