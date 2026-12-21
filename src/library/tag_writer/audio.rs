//! What a file sounds like, told without decoding it: the packets of its
//! audio stream as the player's own reader (Symphonia) hands them over.
//! Two files with the same packets play the same, whatever their tags.

use std::fs::File;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use symphonia::core::common::Limit;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;

/// What is said of a file whose reader gives up (a panic).
const UNREADABLE: &str = "its stream cannot be read";

/// Whether the file at `copy` sounds as the file that holds `original`
/// does, both of the kind `extension` names: they have the same audio
/// packets, and where the reader stops before the end it stops in both
/// for the same reason. The first packet that differs settles it.
///
/// A file the reader does not take says so the same way every time, so
/// that two files are compared by this whether they read or not.
pub(super) fn same(original: &[u8], copy: &Path, extension: Option<&str>) -> bool {
    let original = Packets::open(Box::new(Cursor::new(original)), extension);
    let copy = File::open(copy)
        .map_err(|error| error.to_string())
        .and_then(|copy| Packets::open(Box::new(copy), extension));
    match (original, copy) {
        (Ok(mut original), Ok(mut copy)) => loop {
            let next = original.next();
            if next != copy.next() {
                return false;
            }
            if matches!(next, Step::End(_)) {
                return true;
            }
        },
        (Err(original), Err(copy)) => original == copy,
        _ => false,
    }
}

/// What reading a file's sound comes to next.
#[derive(PartialEq, Eq)]
enum Step {
    Packet(Box<[u8]>),
    /// No packet is left; or the reader stopped before that, and why:
    /// where it stops is part of what the file plays as.
    End(Option<String>),
}

/// The audio packets of a file, in the order it plays them.
struct Packets<'s> {
    reader: Box<dyn FormatReader + 's>,
    track: u32,
}

impl<'s> Packets<'s> {
    /// The packets of the file `source` holds; or why it has none to tell.
    fn open(source: Box<dyn MediaSource + 's>, extension: Option<&str>) -> Result<Self, String> {
        catch_unwind(AssertUnwindSafe(|| {
            let mut hint = Hint::new();
            if let Some(extension) = extension {
                hint.with_extension(extension);
            }
            let stream = MediaSourceStream::new(source, Default::default());
            // Its pictures are not the sound: none of them is read.
            let options = MetadataOptions::default().limit_visual_bytes(Limit::Maximum(0));
            let reader = symphonia::default::get_probe()
                .probe(&hint, stream, FormatOptions::default(), options)
                .map_err(|error| format!("unsupported file: {error}"))?;
            let track = reader
                .default_track(TrackType::Audio)
                .ok_or_else(|| "no audio track".to_owned())?
                .id;
            Ok(Self { reader, track })
        }))
        .unwrap_or_else(|_| Err(UNREADABLE.to_owned()))
    }

    fn next(&mut self) -> Step {
        catch_unwind(AssertUnwindSafe(|| self.read()))
            .unwrap_or_else(|_| Step::End(Some(UNREADABLE.to_owned())))
    }

    fn read(&mut self) -> Step {
        loop {
            match self.reader.next_packet() {
                Ok(Some(packet)) if packet.track_id == self.track => {
                    return Step::Packet(packet.data);
                }
                Ok(Some(_)) | Err(Error::ResetRequired) => {}
                Ok(None) => return Step::End(None),
                Err(Error::IoError(error))
                    if error.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return Step::End(None);
                }
                Err(error) => return Step::End(Some(error.to_string())),
            }
        }
    }
}

/// The sound of the file at `path`, which is of the kind `extension`
/// names, as one word the tests compare: the hash of its audio packets
/// and of where they end; or why it has none to tell.
#[cfg(test)]
pub(super) fn digest(path: &Path, extension: Option<&str>) -> Result<[u8; 32], String> {
    use sha2::{Digest, Sha256};

    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut packets = Packets::open(Box::new(file), extension)?;
    let mut hash = Sha256::new();
    let mut count: u64 = 0;
    loop {
        match packets.next() {
            Step::Packet(data) => {
                hash.update((data.len() as u64).to_le_bytes());
                hash.update(&data);
                count += 1;
            }
            Step::End(why) => {
                hash.update(why.unwrap_or_default().as_bytes());
                break;
            }
        }
    }
    hash.update(count.to_le_bytes());
    let mut digest = [0; 32];
    digest.copy_from_slice(&hash.finalize());
    Ok(digest)
}
