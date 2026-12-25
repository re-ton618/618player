//! What two devices that sync tell each other: frames on the one stream
//! both speak on, each a length (four bytes, the big end first) and that
//! many bytes of JSON. The one that dialed opens the stream, and each
//! starts with [`Frame::Hello`].
//!
//! Two that are not paired speak of nothing but pairing: the device the
//! code is typed into starts ([`Frame::Pair`]), the one that shows it
//! answers ([`Frame::Answer`]), and each proves that it has the code, the
//! typing one first ([`Frame::Proof`], [`Frame::Proved`]).
//!
//! Each that knows the other says so, with what it can ([`Frame::Open`]).
//! Once both have, either offers files ([`Frame::Offer`]). The other says
//! from which byte on it wants one ([`Frame::Want`]), or first asks for its
//! hash ([`Frame::Check`], [`Frame::Sum`]) as it may have it; and in the end
//! that it has it ([`Frame::Have`]) or will not take it ([`Frame::Refuse`]).
//! The bytes go on a stream of their own, as do letters ([`Head`]).
//!
//! What comes in is another device's word: a frame is no longer than
//! [`MOST_FRAME`], and one that does not read as a frame is none. A key that
//! is not known is passed over, and so is a frame of a kind that is not:
//! that is how a later version says more to an earlier one. What an earlier
//! one could not pass over takes another ALPN.

use serde_json::{json, Value};

use super::{Abilities, Failure, Unpaired};
use crate::hex;
use crate::platform::room::unhex;

/// The version of these frames, which each says as it starts. A later one
/// is spoken to as this one.
pub(super) const SPEAKS: u64 = 1;
/// The bytes of a frame's JSON, at most: a file's name at its longest, each
/// character of it written out as six. And of one a device says before it
/// is known.
pub(super) const MOST_FRAME: usize = 32 * 1024;
pub(super) const MOST_FIRST: usize = 1024;
/// The folders a file is told with, its own name included, and the bytes
/// they come to, at most.
const MOST_PARTS: usize = 32;
const MOST_PATH: usize = 4096;
/// The bytes of a message or a proof of a pairing, at most: 44 as written.
const MOST_PROOF: usize = 64;
/// The bytes of a name that are read; fewer of its characters are shown.
const MOST_NAMED: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Frame {
    Hello { name: String },
    /// The device the code is typed into starts the exchange.
    Pair { message: String },
    Answer { message: String },
    Proof { proof: String },
    /// The device that shows the code has the other for paired, and here is
    /// its own proof.
    Proved { proof: String },
    Unpaired(Unpaired),
    /// The device is one this one is paired with.
    Open(Abilities),
    /// A file, by the number that names it from here on, as large and last
    /// written when its device says: the two tell whether what arrived of it
    /// earlier is of the same. `of` is the number its device's app knows it
    /// by, the same however often it is offered.
    Offer {
        file: u32,
        of: u32,
        name: Vec<String>,
        size: u64,
        modified: i64,
    },
    /// The file's bytes are wanted from this one on.
    Want { file: u32, from: u64 },
    Check { file: u32 },
    Sum { file: u32, hash: [u8; 32] },
    /// The file is there; `already` when it was before it was offered.
    Have { file: u32, already: bool },
    Refuse { file: u32, why: Failure },
    /// The file is not sent on, as its own device says.
    Gone { file: u32, why: Failure },
    /// Every file either way is stopped.
    Stop,
}

impl Frame {
    /// The frame as it is sent, its length before it.
    pub(super) fn written(&self) -> Vec<u8> {
        let body = match self {
            Self::Hello { name } => json!({"is": "hello", "speaks": SPEAKS, "name": name}),
            Self::Pair { message } => json!({"is": "pair", "message": message}),
            Self::Answer { message } => json!({"is": "answer", "message": message}),
            Self::Proof { proof } => json!({"is": "proof", "proof": proof}),
            Self::Proved { proof } => json!({"is": "proved", "proof": proof}),
            Self::Unpaired(why) => {
                let (why, left) = refusal_code(*why);
                json!({"is": "unpaired", "why": why, "left": left})
            }
            Self::Open(Abilities { receives }) => {
                json!({"is": "open", "can": {"receive": receives}})
            }
            Self::Offer {
                file,
                of,
                name,
                size,
                modified,
            } => json!({
                "is": "offer", "file": file, "of": of, "name": name, "size": size,
                "modified": modified,
            }),
            Self::Want { file, from } => json!({"is": "want", "file": file, "from": from}),
            Self::Check { file } => json!({"is": "check", "file": file}),
            Self::Sum { file, hash } => json!({"is": "sum", "file": file, "sha256": hex(hash)}),
            Self::Have { file, already } => {
                json!({"is": "have", "file": file, "already": already})
            }
            Self::Refuse { file, why } => {
                json!({"is": "refuse", "file": file, "why": failure_code(*why)})
            }
            Self::Gone { file, why } => {
                json!({"is": "gone", "file": file, "why": failure_code(*why)})
            }
            Self::Stop => json!({"is": "stop"}),
        };
        let body = body.to_string();
        let length = u32::try_from(body.len()).expect("a frame is far below 4 GiB");
        let mut written = Vec::with_capacity(4 + body.len());
        written.extend(length.to_be_bytes());
        written.extend(body.as_bytes());
        written
    }

    /// The frame that `body` holds; none for anything else.
    pub(super) fn read(body: &[u8]) -> Option<Self> {
        let said: Value = serde_json::from_slice(body).ok()?;
        let text = |key: &str, most: usize| {
            let text = said[key].as_str().filter(|text| text.len() <= most)?;
            Some(text.to_owned())
        };
        let file = || u32::try_from(said["file"].as_u64()?).ok();
        let failure = || said["why"].as_str().map(failure_of);
        Some(match said["is"].as_str()? {
            "hello" => Self::Hello {
                name: text("name", MOST_NAMED).unwrap_or_default(),
            },
            "pair" => Self::Pair {
                message: text("message", MOST_PROOF)?,
            },
            "answer" => Self::Answer {
                message: text("message", MOST_PROOF)?,
            },
            "proof" => Self::Proof {
                proof: text("proof", MOST_PROOF)?,
            },
            "proved" => Self::Proved {
                proof: text("proof", MOST_PROOF)?,
            },
            "unpaired" => {
                let left = said["left"].as_u64().and_then(|left| u32::try_from(left).ok());
                Self::Unpaired(refusal_of(said["why"].as_str()?, left.unwrap_or(0)))
            }
            "open" => Self::Open(Abilities {
                receives: said["can"]["receive"].as_bool().unwrap_or(false),
            }),
            "offer" => {
                let name = said["name"].as_array()?;
                let name: Option<Vec<String>> = (name.len() <= MOST_PARTS)
                    .then(|| name.iter().map(|part| Some(part.as_str()?.to_owned())).collect())?;
                Self::Offer {
                    file: file()?,
                    of: u32::try_from(said["of"].as_u64()?).ok()?,
                    name: name.filter(|name| is_tellable(name))?,
                    size: said["size"].as_u64()?,
                    modified: said["modified"].as_i64()?,
                }
            }
            "want" => Self::Want {
                file: file()?,
                from: said["from"].as_u64()?,
            },
            "check" => Self::Check { file: file()? },
            "sum" => Self::Sum {
                file: file()?,
                hash: unhex(said["sha256"].as_str()?)?,
            },
            "have" => Self::Have {
                file: file()?,
                already: said["already"].as_bool()?,
            },
            "refuse" => Self::Refuse {
                file: file()?,
                why: failure()?,
            },
            "gone" => Self::Gone {
                file: file()?,
                why: failure()?,
            },
            "stop" => Self::Stop,
            _ => return None,
        })
    }
}

/// Whether a file of this name can be told: the other device reads no
/// longer one.
pub(super) fn is_tellable(name: &[String]) -> bool {
    let bytes: usize = name.iter().map(String::len).sum();
    (1..=MOST_PARTS).contains(&name.len()) && bytes <= MOST_PATH
}

fn refusal_code(why: Unpaired) -> (&'static str, Option<u32>) {
    match why {
        Unpaired::Wrong { left } => ("wrong", Some(left)),
        Unpaired::Unkept => ("unkept", None),
        // The rest are this side's own to find.
        Unpaired::NoCode
        | Unpaired::Unreached
        | Unpaired::Closed
        | Unpaired::Interrupted
        | Unpaired::Unproven => ("closed", None),
    }
}

fn refusal_of(code: &str, left: u32) -> Unpaired {
    match code {
        "wrong" => Unpaired::Wrong { left },
        "unkept" => Unpaired::Unkept,
        _ => Unpaired::Closed,
    }
}

fn failure_code(why: Failure) -> &'static str {
    match why {
        Failure::Unread => "unread",
        Failure::Changed => "changed",
        Failure::Unwilling => "unwilling",
        Failure::Unfit => "unfit",
        Failure::Full => "full",
        Failure::Unwritten => "unwritten",
        Failure::Garbled => "garbled",
        Failure::Stopped => "stopped",
        Failure::Unpaired => "unpaired",
    }
}

/// The failure a device told of. One this version does not know is told as
/// the least it can be: the file was not taken.
fn failure_of(code: &str) -> Failure {
    match code {
        "unread" => Failure::Unread,
        "changed" => Failure::Changed,
        "unwilling" => Failure::Unwilling,
        "full" => Failure::Full,
        "unwritten" => Failure::Unwritten,
        "garbled" => Failure::Garbled,
        "stopped" => Failure::Stopped,
        "unpaired" => Failure::Unpaired,
        _ => Failure::Unfit,
    }
}

/// How a stream of its own starts: with what it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Head {
    /// The bytes of an offered file from this one to its last, then the
    /// SHA-256 of the whole file (32 bytes).
    File { file: u32, from: u64 },
    /// A letter of this many bytes.
    Letter { length: u32 },
}

/// The bytes of a head, whatever it carries: its kind, then its numbers,
/// the big end first.
pub(super) const HEAD: usize = 13;
const FILE: u8 = 1;
const LETTER: u8 = 2;

impl Head {
    pub(super) fn written(self) -> [u8; HEAD] {
        let (kind, number, more) = match self {
            Self::File { file, from } => (FILE, file, from),
            Self::Letter { length } => (LETTER, length, 0),
        };
        let mut head = [0; HEAD];
        head[0] = kind;
        head[1..5].copy_from_slice(&number.to_be_bytes());
        head[5..].copy_from_slice(&more.to_be_bytes());
        head
    }

    pub(super) fn read(head: [u8; HEAD]) -> Option<Self> {
        let [kind, a, b, c, d, more @ ..] = head;
        let number = u32::from_be_bytes([a, b, c, d]);
        match kind {
            FILE => Some(Self::File {
                file: number,
                from: u64::from_be_bytes(more),
            }),
            LETTER => Some(Self::Letter { length: number }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(written: &[u8]) -> &[u8] {
        let (length, body) = written.split_at(4);
        assert_eq!(u32::from_be_bytes(length.try_into().unwrap()) as usize, body.len());
        body
    }

    #[test]
    fn every_frame_is_read_as_it_was_written() {
        let proof = "to4mZ5ghz3sf5WcIRouwHouQyR1srq9Y0m2xYqwRl_I".to_owned();
        for frame in [
            Frame::Hello { name: "Ph\u{f6}ne \"2\"".to_owned() },
            Frame::Pair { message: proof.clone() },
            Frame::Answer { message: proof.clone() },
            Frame::Proof { proof: proof.clone() },
            Frame::Proved { proof },
            Frame::Unpaired(Unpaired::Closed),
            Frame::Unpaired(Unpaired::Unkept),
            Frame::Unpaired(Unpaired::Wrong { left: 2 }),
            Frame::Open(Abilities { receives: true }),
            Frame::Open(Abilities { receives: false }),
            Frame::Offer {
                file: u32::MAX,
                of: 7,
                name: vec!["A\\B".to_owned(), "\u{1}.flac".to_owned()],
                size: u64::MAX,
                modified: i64::MIN,
            },
            Frame::Want { file: 1, from: u64::MAX },
            Frame::Check { file: 1 },
            Frame::Sum { file: 1, hash: [0xa7; 32] },
            Frame::Have { file: 1, already: true },
            Frame::Stop,
        ] {
            assert_eq!(Frame::read(body(&frame.written())), Some(frame));
        }
        for why in [
            Failure::Unread,
            Failure::Changed,
            Failure::Unwilling,
            Failure::Unfit,
            Failure::Full,
            Failure::Unwritten,
            Failure::Garbled,
            Failure::Stopped,
            Failure::Unpaired,
        ] {
            for frame in [Frame::Refuse { file: 7, why }, Frame::Gone { file: 7, why }] {
                assert_eq!(Frame::read(body(&frame.written())), Some(frame));
            }
        }
    }

    #[test]
    fn what_is_no_frame_is_none_and_what_a_later_version_adds_is_passed_over() {
        for said in [
            "",
            "{}",
            "[]",
            "null",
            "{\"is\":7}",
            "{\"is\":\"later\"}",
            "{\"is\":\"want\",\"file\":-1,\"from\":0}",
            "{\"is\":\"want\",\"file\":4294967296,\"from\":0}",
            "{\"is\":\"want\",\"file\":1,\"from\":1.5}",
            "{\"is\":\"sum\",\"file\":1,\"sha256\":\"ab\"}",
            "{\"is\":\"offer\",\"file\":1,\"name\":\"a.mp3\",\"size\":1,\"modified\":0}",
            "{\"is\":\"offer\",\"file\":1,\"name\":[],\"size\":1,\"modified\":0}",
            "{\"is\":\"offer\",\"file\":1,\"name\":[7],\"size\":1,\"modified\":0}",
            "{\"is\":\"offer\",\"file\":1,\"name\":[\"a.mp3\"],\"size\":-1,\"modified\":0}",
        ] {
            assert_eq!(Frame::read(said.as_bytes()), None, "{said}");
        }
        // Nested deeper than any reader's stack goes.
        assert_eq!(Frame::read("[".repeat(MOST_FRAME).as_bytes()), None);

        let later = br#"{"is":"open","can":{"receive":true,"compare":3},"more":[1]}"#;
        assert_eq!(Frame::read(later), Some(Frame::Open(Abilities { receives: true })));
        let later = br#"{"is":"refuse","file":1,"why":"tired"}"#;
        assert_eq!(Frame::read(later), Some(Frame::Refuse { file: 1, why: Failure::Unfit }));
    }

    #[test]
    fn a_name_is_told_and_read_only_as_long_as_a_path_gets() {
        let offer = |name: Vec<String>| Frame::Offer {
            of: 1,
            file: 1,
            name,
            size: 1,
            modified: 0,
        };
        // The longest there is fits a frame however it is written.
        let longest = vec!["\u{1}".repeat(MOST_PATH / MOST_PARTS); MOST_PARTS];
        assert!(is_tellable(&longest));
        let written = offer(longest.clone()).written();
        assert!(body(&written).len() <= MOST_FRAME);
        assert_eq!(Frame::read(body(&written)), Some(offer(longest)));

        for long in [vec!["a".to_owned(); MOST_PARTS + 1], vec!["a".repeat(MOST_PATH + 1)]] {
            assert!(!is_tellable(&long));
            assert_eq!(Frame::read(body(&offer(long).written())), None);
        }
        // Nor is more of a proof read than one has.
        let long = Frame::Proof { proof: "a".repeat(MOST_PROOF + 1) };
        assert_eq!(Frame::read(body(&long.written())), None);
    }

    #[test]
    fn a_stream_says_what_it_carries() {
        for head in [
            Head::File { file: u32::MAX, from: u64::MAX - 1 },
            Head::File { file: 1, from: 0 },
            Head::Letter { length: u32::MAX },
        ] {
            assert_eq!(Head::read(head.written()), Some(head));
        }
        assert_eq!(Head::read([0; HEAD]), None);
        assert_eq!(Head::read([9; HEAD]), None);
    }
}
