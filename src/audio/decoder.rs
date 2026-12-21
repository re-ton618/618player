//! Reads an audio file as interleaved `f32` frames (Symphonia): one of the
//! user's own, or one a room's host sends, as far as it has arrived
//! ([`Arriving`]). That one is another player's word: its tags and pictures
//! are passed over, its layout is bounded, and a reader or codec that
//! gives up on it takes only the file with it. So does one that gives up on
//! a file of the user's own, which may be one a room sent and the user kept.

use std::fs::File;
use std::io::{Cursor, ErrorKind};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::{Limit, Tier};
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase, Timestamp};

use super::Format;
use super::arriving::{Arriving, Reader, Reading};

/// Packets in a row that may fail to decode before the file is given up.
const MAX_DECODE_ERRORS: u32 = 64;
/// What an arriving file is to have ahead of where it is read before more
/// of it is decoded: more than a packet of any codec and what is read
/// ahead of it, so that no read stops halfway through one; and a second
/// or two of a file that is not compressed away.
const AHEAD: u64 = 256 * 1024;
/// The layout of an arriving file's frames, at most.
const MOST_CHANNELS: usize = 8;
const MOST_RATE: u32 = 384_000;
/// The bytes of an arriving file's tags that are read, and of its
/// pictures: none.
const MOST_TAG: usize = 16 * 1024;
/// The rate Opus always decodes at.
const OPUS_RATE: u32 = 48_000;
/// What is said of a file its reader or its codec gave up on.
const UNREADABLE: &str = "the file cannot be read";

/// Symphonia's own codecs, and Opus, which it does not decode yet.
fn codecs() -> &'static CodecRegistry {
    static CODECS: OnceLock<CodecRegistry> = OnceLock::new();
    CODECS.get_or_init(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
        registry
    })
}

/// Where a decoder's file is read from.
#[derive(Clone)]
enum From {
    File(PathBuf),
    Arriving(Arriving),
    /// A sound built into the app, and its kind (its extension).
    Bytes(&'static [u8], &'static str),
}

/// Why an arriving file is not read.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Lack {
    /// What it takes has not arrived: it may once more has.
    NotYet,
    /// It cannot be played.
    Failed(String),
}

pub(super) struct Decoder {
    from: From,
    /// What an arriving file's reader tells.
    reading: Option<Arc<Reading>>,
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    duration: Option<Duration>,
    /// What the encoder put before the first frame that the decoder
    /// leaves in (Opus; the other codecs drop theirs).
    lead_in: Duration,
    /// Timestamps count frames, so a packet's trims do too.
    counts_frames: bool,
    /// What is still to be dropped before the next frames: the lead-in, or
    /// what a seek landed before its target.
    skip: Duration,
    /// The reader gave its last packet, or failed.
    ended: bool,
    samples: Vec<f32>,
}

impl Decoder {
    pub(super) fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|error| error.to_string())?;
        let mut hint = Hint::new();
        if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
            hint.with_extension(extension);
        }
        let stream = MediaSourceStream::new(Box::new(file), Default::default());
        guarded(|| {
            Self::probe(
                From::File(path.to_path_buf()),
                None,
                stream,
                &hint,
                MetadataOptions::default(),
            )
        })
    }

    /// Opens a sound built into the app; `extension` tells its kind.
    pub(super) fn open_bytes(
        bytes: &'static [u8],
        extension: &'static str,
    ) -> Result<Self, String> {
        let mut hint = Hint::new();
        hint.with_extension(extension);
        let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
        guarded(|| {
            Self::probe(
                From::Bytes(bytes, extension),
                None,
                stream,
                &hint,
                MetadataOptions::default(),
            )
        })
    }

    /// Opens what has arrived of `source`, when that is enough to tell what
    /// it is. Its kind is told from its bytes alone.
    pub(super) fn open_arriving(source: &Arriving) -> Result<Self, Lack> {
        let reader = source
            .reader()
            .map_err(|error| Lack::Failed(error.to_string()))?;
        let reading = reader.reading();
        let options = MetadataOptions::default()
            .limit_tag_bytes(Limit::Maximum(MOST_TAG))
            .limit_visual_bytes(Limit::Maximum(0));
        let opened = guarded(|| {
            let stream = MediaSourceStream::new(Box::new(reader), Default::default());
            let from = From::Arriving(source.clone());
            Self::probe(from, Some(Arc::clone(&reading)), stream, &Hint::new(), options)
        });
        lacking(&reading, opened)
    }

    fn probe(
        from: From,
        reading: Option<Arc<Reading>>,
        stream: MediaSourceStream<'static>,
        hint: &Hint,
        options: MetadataOptions,
    ) -> Result<Self, String> {
        let reader = symphonia::default::get_probe()
            .probe(hint, stream, FormatOptions::default(), options)
            .map_err(|error| format!("unsupported file: {error}"))?;

        let track = reader
            .default_track(TrackType::Audio)
            .ok_or_else(|| "no audio track".to_owned())?;
        let parameters = track
            .codec_params
            .as_ref()
            .and_then(|parameters| parameters.audio())
            .ok_or_else(|| "no audio codec parameters".to_owned())?;
        let decoder = codecs()
            .make_audio_decoder(parameters, &AudioDecoderOptions::default())
            .map_err(|error| format!("unsupported codec: {error}"))?;

        let opus = parameters.codec == CODEC_ID_OPUS;
        let rate = if opus {
            Some(OPUS_RATE)
        } else {
            parameters.sample_rate
        };
        let lead_in = track
            .delay
            .filter(|_| opus)
            .map_or(Duration::ZERO, |frames| {
                Duration::from_secs_f64(f64::from(frames) / f64::from(OPUS_RATE))
            });
        let time_base = track
            .time_base
            .or_else(|| rate.and_then(TimeBase::try_from_recip));
        let counts_frames =
            time_base.is_some() && time_base == rate.and_then(TimeBase::try_from_recip);
        let duration = track
            .duration
            .zip(time_base)
            .and_then(|(duration, time_base)| time_base.calc_duration(duration))
            .and_then(to_duration)
            .or_else(|| {
                let frames = track.num_frames?;
                let rate = parameters.sample_rate.filter(|&rate| rate > 0)?;
                Some(Duration::from_secs_f64(frames as f64 / f64::from(rate)))
            })
            .map(|duration| duration.saturating_sub(lead_in));

        Ok(Self {
            from,
            reading,
            ended: false,
            track_id: track.id,
            time_base,
            duration,
            lead_in,
            counts_frames,
            skip: lead_in,
            samples: Vec::new(),
            decoder,
            reader,
        })
    }

    /// Where the file is, when it is one of the user's own.
    pub(super) fn path(&self) -> Option<&Path> {
        match &self.from {
            From::File(path) => Some(path),
            From::Arriving(_) | From::Bytes(..) => None,
        }
    }

    /// Whether it reads a file this player had all along as an arriving
    /// one is read ([`Arriving::whole_if`]).
    pub(super) fn was_here(&self) -> bool {
        matches!(&self.from, From::Arriving(source) if source.was_here())
    }

    /// The file's length, when its container tells it.
    pub(super) fn duration(&self) -> Option<Duration> {
        self.duration
    }

    /// The next frames, interleaved, or `None` at the end. A packet that
    /// fails to decode is skipped.
    pub(super) fn next(&mut self) -> Result<Option<(Format, &[f32])>, String> {
        let format = if self.reading.is_some() {
            guarded(|| self.decode()).inspect_err(|_| self.ended = true)?
        } else {
            match catch_unwind(AssertUnwindSafe(|| self.decode())) {
                Ok(format) => format?,
                Err(_) => {
                    self.ended = true;
                    return Err(UNREADABLE.to_owned());
                }
            }
        };
        Ok(format.map(|format| (format, self.samples.as_slice())))
    }

    /// Whether an arriving file has too little ahead of where it is read
    /// for more of it to be decoded: it waits for more to arrive, which is
    /// asked for when it is not coming by itself.
    pub(super) fn starved(&self) -> bool {
        let (From::Arriving(source), Some(reading)) = (&self.from, &self.reading) else {
            return false;
        };
        let at = reading.at();
        let wanted = AHEAD.min(source.size().saturating_sub(at));
        let ahead = source.ahead(at);
        if ahead < wanted {
            source.lack(at + ahead);
        }
        ahead < wanted
    }

    /// Whether the reader of an arriving file was asked, since this was
    /// last asked, for bytes that have not arrived: what failed then may
    /// not once they have.
    pub(super) fn lacked(&self) -> bool {
        self.reading
            .as_ref()
            .is_some_and(|reading| reading.take_lacked())
    }

    /// Decodes the next frames into `samples`, and tells their layout;
    /// `None` at the end.
    fn decode(&mut self) -> Result<Option<Format>, String> {
        let mut errors = 0;
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(packet)) => packet,
                Err(Error::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Ok(None) => {
                    self.ended = true;
                    return Ok(None);
                }
                Err(Error::IoError(error)) if error.kind() == ErrorKind::UnexpectedEof => {
                    self.ended = true;
                    return Ok(None);
                }
                Err(error) => {
                    self.ended = true;
                    return Err(error.to_string());
                }
            };
            if packet.track_id != self.track_id {
                continue;
            }

            let buffer = match self.decoder.decode(&packet) {
                Ok(buffer) => buffer,
                Err(Error::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(Error::DecodeError(_) | Error::IoError(_)) if errors < MAX_DECODE_ERRORS => {
                    errors += 1;
                    continue;
                }
                Err(error) => return Err(error.to_string()),
            };
            let format = Format {
                rate: buffer.spec().rate(),
                channels: buffer.num_planes(),
            };
            if buffer.frames() == 0 || format.rate == 0 || format.channels == 0 {
                continue;
            }
            if self.reading.is_some()
                && (format.channels > MOST_CHANNELS || format.rate > MOST_RATE)
            {
                self.ended = true;
                return Err("a layout no room's track has".to_owned());
            }
            self.samples.clear();
            buffer.copy_to_vec_interleaved(&mut self.samples);

            // The encoder's lead-in and padding, where the decoder left
            // them in: without them one file runs into the next gaplessly.
            let (start, end) = (packet.trim_start.get(), packet.trim_end.get());
            let frames = (self.samples.len() / format.channels) as u64;
            if self.counts_frames && start + end > 0 && frames == packet.block_dur().get() {
                self.samples
                    .truncate((frames - end) as usize * format.channels);
                self.samples.drain(..start as usize * format.channels);
                if self.samples.is_empty() {
                    continue;
                }
            }

            if !self.skip.is_zero() {
                let frames = self.samples.len() / format.channels;
                let wanted = (self.skip.as_secs_f64() * f64::from(format.rate)).round() as usize;
                let dropped = wanted.min(frames);
                self.skip = if dropped == wanted {
                    Duration::ZERO
                } else {
                    self.skip.saturating_sub(Duration::from_secs_f64(
                        dropped as f64 / f64::from(format.rate),
                    ))
                };
                self.samples.drain(..dropped * format.channels);
                if self.samples.is_empty() {
                    continue;
                }
            }
            return Ok(Some(format));
        }
    }

    /// Goes back to the first frame.
    pub(super) fn restart(&mut self) -> Result<(), String> {
        *self = match &self.from {
            From::File(path) => Self::open(path)?,
            From::Bytes(bytes, extension) => Self::open_bytes(bytes, extension)?,
            From::Arriving(source) => Self::open_arriving(source).map_err(|lack| match lack {
                Lack::NotYet => "not arrived yet".to_owned(),
                Lack::Failed(error) => error,
            })?,
        };
        Ok(())
    }

    /// As [`Decoder::seek`], in an arriving file: where what it takes to
    /// find the position has not arrived, that is asked for.
    pub(super) fn seek_arriving(&mut self, position: Duration) -> Result<Duration, Lack> {
        let Some(reading) = self.reading.clone() else {
            return self.seek(position).map_err(Lack::Failed);
        };
        let sought = guarded(|| self.seek(position));
        lacking(&reading, sought)
    }

    /// Has as much dropped before the next frames, on top of what is
    /// still to be.
    pub(super) fn skip(&mut self, more: Duration) {
        self.skip += more;
    }

    /// Moves to `position`, and tells where the next frames are from.
    pub(super) fn seek(&mut self, position: Duration) -> Result<Duration, String> {
        guarded(|| self.sought(position))
    }

    fn sought(&mut self, position: Duration) -> Result<Duration, String> {
        // Not every reader goes back once it has read its end.
        if self.ended {
            self.restart()?;
        }
        let time = i64::try_from(position.as_secs())
            .ok()
            .and_then(|seconds| Time::try_new(seconds, position.subsec_nanos()))
            .ok_or_else(|| "position out of range".to_owned())?;
        let seeked = self
            .reader
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|error| error.to_string())?;
        self.decoder.reset();

        // The reader lands on the packet holding the position; the frames
        // of it before the position are dropped as they are decoded.
        let (landed, wanted) = (
            self.time_of(seeked.actual_ts),
            self.time_of(seeked.required_ts),
        );
        match (landed, wanted) {
            (Some(landed), Some(wanted)) => {
                self.skip = wanted.saturating_sub(landed);
                if landed.is_zero() {
                    self.skip += self.lead_in;
                }
                Ok(landed.max(wanted))
            }
            _ => {
                self.skip = Duration::ZERO;
                Ok(landed.unwrap_or(position))
            }
        }
    }

    fn time_of(&self, timestamp: Timestamp) -> Option<Duration> {
        self.time_base?.calc_time(timestamp).and_then(to_duration)
    }
}

/// A time from the file's start; none before it.
fn to_duration(time: Time) -> Option<Duration> {
    u64::try_from(time.as_nanos())
        .ok()
        .map(Duration::from_nanos)
}

/// An arriving file is read as one whose length is known: a reader looks
/// anywhere in it, and what it finds missing is asked for.
impl MediaSource for Reader {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.size())
    }
}

/// What `doing` came to, when it reads a file: a reader or a codec that
/// gave up on it (a panic) is a file that cannot be played, and takes
/// nothing else with it.
fn guarded<T>(doing: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(doing)).unwrap_or_else(|_| Err(UNREADABLE.to_owned()))
}

/// What came of reading an arriving file: what failed for the lack of
/// bytes that have not arrived may not fail once they have.
fn lacking<T>(reading: &Reading, came: Result<T, String>) -> Result<T, Lack> {
    let lacked = reading.take_lacked();
    came.map_err(|error| {
        if lacked {
            Lack::NotYet
        } else {
            Lack::Failed(error)
        }
    })
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read, Seek, SeekFrom};
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    /// A file whose reader gives up (a panic) once it is `broken`.
    struct Breaking {
        bytes: Cursor<Vec<u8>>,
        broken: Arc<AtomicBool>,
    }

    impl Read for Breaking {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            assert!(!self.broken.load(Ordering::Relaxed), "a reader that gives up");
            self.bytes.read(buffer)
        }
    }

    impl Seek for Breaking {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.bytes.seek(to)
        }
    }

    impl MediaSource for Breaking {
        fn is_seekable(&self) -> bool {
            true
        }

        fn byte_len(&self) -> Option<u64> {
            Some(self.bytes.get_ref().len() as u64)
        }
    }

    /// A mono 16-bit WAV of `frames` frames of nothing.
    fn wav(frames: u32) -> Vec<u8> {
        let (rate, size) = (8_000_u32, frames * 2);
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + size).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16_u32.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(rate.to_le_bytes());
        bytes.extend((rate * 2).to_le_bytes());
        bytes.extend(2_u16.to_le_bytes());
        bytes.extend(16_u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(size.to_le_bytes());
        bytes.resize(bytes.len() + size as usize, 0);
        bytes
    }

    /// As a file of the user's own is read: not one that arrives.
    #[test]
    fn a_file_of_the_users_own_whose_reader_gives_up_takes_only_itself() {
        let broken = Arc::new(AtomicBool::new(false));
        let source = Breaking {
            bytes: Cursor::new(wav(400_000)),
            broken: Arc::clone(&broken),
        };
        let stream = MediaSourceStream::new(Box::new(source), Default::default());
        let from = From::File(PathBuf::from("Kept Song.wav"));
        let options = MetadataOptions::default();
        let mut decoder = Decoder::probe(from, None, stream, &Hint::new(), options).unwrap();
        assert!(matches!(decoder.next(), Ok(Some(_))));

        // What was read ahead plays out; then the file is one that cannot
        // be played, and whoever asked for its frames is told so.
        broken.store(true, Ordering::Relaxed);
        let failed = (0..10_000).find_map(|_| decoder.next().err());
        assert_eq!(failed.as_deref(), Some(UNREADABLE));
    }

    /// What the tag editor does to a file that plays: where a file is
    /// replaced by a rename (not on Windows, where the editor refuses),
    /// who has the old one open reads it to its end.
    #[cfg(unix)]
    #[test]
    fn a_file_whose_tags_are_written_while_it_plays_plays_to_its_end() {
        use crate::library::tag_writer::{self, Change, Edit, Outcome};

        /// The samples left in `decoder`.
        fn rest(decoder: &mut Decoder) -> usize {
            let mut samples = 0;
            while let Some((_, frames)) = decoder.next().unwrap() {
                samples += frames.len();
            }
            samples
        }

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Song.wav");
        // More than is read ahead at once.
        std::fs::write(&path, wav(4_000_000)).unwrap();
        let whole = rest(&mut Decoder::open(&path).unwrap());
        assert!(whole > 1_000_000);

        let mut playing = Decoder::open(&path).unwrap();
        let (_, first) = playing.next().unwrap().unwrap();
        let heard = first.len();
        let edit = Edit {
            title: Change::Set("New Song".to_owned()),
            ..Edit::default()
        };
        assert_eq!(tag_writer::write(&path, &edit), Ok(Outcome::Written));

        assert_eq!(heard + rest(&mut playing), whole);
        // Opened again, it is the file with its tags, and sounds the same.
        assert_eq!(rest(&mut Decoder::open(&path).unwrap()), whole);
        assert_eq!(
            tag_writer::inspect(&path).unwrap().tags.title.as_deref(),
            Some("New Song")
        );
    }

    /// What the tag editor may not change of a file of any kind it
    /// writes: one sample of what the file decodes to.
    #[test]
    fn a_file_whose_tags_are_written_decodes_to_the_samples_it_did() {
        use crate::library::tag_writer::{self, Change, Cover, Edit, Outcome};

        /// Every sample the file at `path` decodes to, to the bit.
        fn samples(path: &Path) -> Vec<u32> {
            let mut decoder = Decoder::open(path).unwrap();
            let mut samples = Vec::new();
            while let Some((_, frames)) = decoder.next().unwrap() {
                samples.extend(frames.iter().map(|sample| sample.to_bits()));
            }
            samples
        }

        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/library/tag_writer/fixtures");
        let edit = Edit {
            title: Change::Set("New Title".to_owned()),
            cover: Change::Set(Cover::read(&fixtures.join("cover.png")).unwrap()),
            ..Edit::default()
        };
        let folder = tempfile::tempdir().unwrap();
        for name in [
            "tagged-v23.mp3",
            "tagged-v24.mp3",
            "tagged.flac",
            "tagged.ogg",
            "tagged.opus",
            "tagged.m4a",
            "tagged.wav",
            "tagged.aiff",
            "tone.aac",
        ] {
            let path = folder.path().join(name);
            std::fs::copy(fixtures.join(name), &path).unwrap();
            let before = samples(&path);
            assert!(!before.is_empty(), "{name}");

            assert_eq!(tag_writer::write(&path, &edit), Ok(Outcome::Written), "{name}");

            assert!(samples(&path) == before, "{name}");
        }
    }
}
