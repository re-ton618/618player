//! What a file sounds like, told without decoding it: the packets of its
//! audio stream as the player's own reader (Symphonia) hands them over.
//! Two files with the same word here play the same, whatever their tags.

use std::fs::File;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use sha2::{Digest, Sha256};
use symphonia::core::common::Limit;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// The hash of the audio packets of the file at `path`, which is of the
/// kind `extension` names; or why it has none to tell. A file the reader
/// does not take says so the same way every time, so that two files are
/// compared by this whether they read or not.
pub(super) fn digest(path: &Path, extension: Option<&str>) -> Result<[u8; 32], String> {
    catch_unwind(AssertUnwindSafe(|| packets(path, extension)))
        .unwrap_or_else(|_| Err("its stream cannot be read".to_owned()))
}

fn packets(path: &Path, extension: Option<&str>) -> Result<[u8; 32], String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut hint = Hint::new();
    if let Some(extension) = extension {
        hint.with_extension(extension);
    }
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    // Its pictures are not the sound: none of them is read.
    let options = MetadataOptions::default().limit_visual_bytes(Limit::Maximum(0));
    let mut reader = symphonia::default::get_probe()
        .probe(&hint, stream, FormatOptions::default(), options)
        .map_err(|error| format!("unsupported file: {error}"))?;
    let track = reader
        .default_track(TrackType::Audio)
        .ok_or_else(|| "no audio track".to_owned())?
        .id;

    let mut hash = Sha256::new();
    let mut count: u64 = 0;
    loop {
        match reader.next_packet() {
            Ok(Some(packet)) if packet.track_id == track => {
                hash.update((packet.data.len() as u64).to_le_bytes());
                hash.update(&packet.data);
                count += 1;
            }
            Ok(Some(_)) | Err(Error::ResetRequired) => {}
            Ok(None) => break,
            Err(Error::IoError(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            // Where the reader stops is part of what the file plays as.
            Err(error) => {
                hash.update(error.to_string().as_bytes());
                break;
            }
        }
    }
    hash.update(count.to_le_bytes());
    let mut digest = [0; 32];
    digest.copy_from_slice(&hash.finalize());
    Ok(digest)
}
