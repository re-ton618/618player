use std::io::{Read, Seek};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::mp4::{AtomData, AtomIdent, Mp4File};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, ItemValue, Tag, TagItem, TagType};

use super::{identity, values};
use super::track::{fallback_title, Metadata, MetadataState, ReplayGain, TrackUpdate};

/// What R128 gains (Opus) are measured against sits this far under
/// ReplayGain's reference level, in dB.
const R128_TO_REPLAY_GAIN_DB: f64 = 5.0;

#[derive(Debug, Clone)]
pub(super) struct MetadataJob {
    pub(super) id: i64,
    pub(super) path: PathBuf,
}

/// What the file of `job` says of itself. One its reader gives up on (a
/// panic) is a file that cannot be read, like any other: it may be one a
/// room sent and the user kept, and takes the library's thread with it no
/// more than one that does not read.
pub(super) fn extract(job: &MetadataJob) -> TrackUpdate {
    extract_with(job, read)
}

fn extract_with(
    job: &MetadataJob,
    read: impl FnOnce(&Path) -> lofty::error::Result<Metadata>,
) -> TrackUpdate {
    let read = || read(&job.path).map_err(|error| error.to_string());
    let read = catch_unwind(AssertUnwindSafe(read))
        .unwrap_or_else(|_| Err("its tags cannot be read".to_owned()));
    match read {
        Ok(metadata) => TrackUpdate {
            id: job.id,
            metadata,
            metadata_state: MetadataState::Ready,
            metadata_error: None,
        },
        Err(error) => TrackUpdate {
            id: job.id,
            metadata: Metadata {
                title: fallback_title(&job.path),
                ..Metadata::default()
            },
            metadata_state: MetadataState::Failed,
            metadata_error: Some(error),
        },
    }
}

/// Reads the file of `probe`, whose `options` are given a second time as
/// it does not tell them, with every value of its tags. Lofty takes only
/// the first of an MP4 atom that has several; the rest are put back.
pub(super) fn read_tagged<R: Read + Seek>(
    probe: Probe<R>,
    options: ParseOptions,
) -> lofty::error::Result<TaggedFile> {
    if probe.file_type() != Some(FileType::Mp4) {
        return probe.options(options).read();
    }
    let file = Mp4File::read_from(&mut probe.into_inner(), options)?;
    let mut others = Vec::new();
    for atom in file.ilst().into_iter().flatten() {
        let name = match atom.ident() {
            AtomIdent::Fourcc(code) => code.iter().map(|&byte| char::from(byte)).collect(),
            AtomIdent::Freeform { mean, name } => format!("----:{mean}:{name}"),
        };
        for data in atom.data().skip(1) {
            if let AtomData::UTF8(text) | AtomData::UTF16(text) = data {
                others.push(TagItem::new(
                    ItemKey::from_key(TagType::Mp4Ilst, &name),
                    ItemValue::Text(text.clone()),
                ));
            }
        }
    }
    let mut tagged = TaggedFile::from(file);
    if let Some(tag) = tagged.tag_mut(TagType::Mp4Ilst) {
        for other in others {
            tag.push(other);
        }
    }
    Ok(tagged)
}

/// The values `tag` has under `key`, as a track keeps them.
pub(super) fn every(tag: &Tag, key: ItemKey) -> Option<String> {
    values::taken(tag.get_strings(&key))
}

/// Who `tag` says the track is by, as shown and, where that does not list
/// them, one by one. Of a file that lists its artists beside a credit
/// ("A feat. B" by A and B), the list tells them apart; several values of
/// the credit itself are artists as well. A list of one tells nothing
/// apart: some programs write all of them as one text, with a `/` between
/// them, which is no artist's name.
pub(super) fn artists(tag: &Tag) -> (Option<String>, Option<String>) {
    let credit = every(tag, ItemKey::TrackArtist);
    let Some(listed) = every(tag, ItemKey::TrackArtists) else {
        return (credit, None);
    };
    let Some(credit) = credit else {
        return (Some(listed), None);
    };
    let is_several = |text: &str| values::split(text).nth(1).is_some();
    if !is_several(&listed) {
        return (Some(credit), None);
    }
    let several = is_several(&credit).then_some(credit.as_str());
    let all = values::taken([listed.as_str()].into_iter().chain(several));
    let all = all.filter(|all| *all != credit);
    (Some(credit), all)
}

/// The first album artist of `tag`, as it is written, and every one of
/// them where that does not list them.
fn album_artists(tag: &Tag) -> (Option<String>, Option<String>) {
    let first = tag.get_string(&ItemKey::AlbumArtist).and_then(clean);
    let all = every(tag, ItemKey::AlbumArtist);
    let told = values::taken(first.as_deref());
    (first, all.filter(|all| Some(all) != told.as_ref()))
}

fn read(path: &Path) -> lofty::error::Result<Metadata> {
    let options = ParseOptions::new().read_cover_art(false);
    let tagged_file = read_tagged(Probe::open(path)?, options)?;
    let tag = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag());
    let properties = tagged_file.properties();
    let text = |key: ItemKey| tag.and_then(|tag| tag.get_string(&key)).and_then(clean);
    let every = |key: ItemKey| tag.and_then(|tag| every(tag, key));
    let (artist, artists) = tag.map(artists).unwrap_or_default();
    let (album_artist, album_artists) = tag.map(album_artists).unwrap_or_default();

    Ok(Metadata {
        title: tag
            .and_then(Accessor::title)
            .as_deref()
            .and_then(clean)
            .unwrap_or_else(|| fallback_title(path)),
        artist,
        artists,
        album: tag.and_then(Accessor::album).as_deref().and_then(clean),
        album_artist,
        album_artists,
        genre: every(ItemKey::Genre),
        composer: every(ItemKey::Composer),
        year: tag.and_then(Accessor::year),
        duration_ms: Some(properties.duration().as_millis().min(u64::MAX as u128) as u64),
        track_number: tag.and_then(Accessor::track),
        track_total: tag.and_then(Accessor::track_total),
        disc_number: tag.and_then(Accessor::disk),
        disc_total: tag.and_then(Accessor::disk_total),
        compilation: text(ItemKey::FlagCompilation).is_some_and(|flag| flag != "0"),
        release_id: text(ItemKey::MusicBrainzReleaseId),
        isrc: text(ItemKey::Isrc).as_deref().and_then(identity::isrc),
        recording_id: text(ItemKey::MusicBrainzRecordingId)
            .as_deref()
            .and_then(identity::recording_id),
        sample_rate: properties.sample_rate(),
        bit_depth: properties.bit_depth(),
        channels: properties.channels(),
        codec: codec(tagged_file.file_type(), properties.bit_depth()).map(str::to_owned),
        bitrate_kbps: properties.audio_bitrate(),
        replay_gain: tag.map(replay_gain).unwrap_or_default(),
    })
}

/// What the stream is coded as, as a listener names it. MP4 holds either
/// AAC or ALAC, and only the lossless one tells a bit depth.
pub(super) fn codec(file_type: FileType, bit_depth: Option<u8>) -> Option<&'static str> {
    Some(match file_type {
        FileType::Flac => "FLAC",
        FileType::Mpeg => "MP3",
        FileType::Mp4 if bit_depth.is_some() => "ALAC",
        FileType::Mp4 | FileType::Aac => "AAC",
        FileType::Opus => "Opus",
        FileType::Vorbis => "Vorbis",
        FileType::Speex => "Speex",
        FileType::Wav | FileType::Aiff => "PCM",
        FileType::Ape => "Monkey's Audio",
        FileType::WavPack => "WavPack",
        FileType::Mpc => "Musepack",
        _ => return None,
    })
}

fn replay_gain(tag: &Tag) -> ReplayGain {
    let number = |key: ItemKey| tag.get_string(&key).and_then(decibels);
    // Opus files carry R128 gains instead: 1/256 dB against a quieter
    // reference.
    let r128 = |name: &str| {
        tag.get_string(&ItemKey::Unknown(name.to_owned()))
            .and_then(|value| value.trim().parse::<f64>().ok())
            .map(|value| value / 256.0 + R128_TO_REPLAY_GAIN_DB)
    };
    ReplayGain {
        track_gain_db: number(ItemKey::ReplayGainTrackGain).or_else(|| r128("R128_TRACK_GAIN")),
        track_peak: number(ItemKey::ReplayGainTrackPeak),
        album_gain_db: number(ItemKey::ReplayGainAlbumGain).or_else(|| r128("R128_ALBUM_GAIN")),
        album_peak: number(ItemKey::ReplayGainAlbumPeak),
    }
}

/// The number of a ReplayGain tag: "-6.54 dB", "+1.2", "0.988553".
fn decibels(value: &str) -> Option<f64> {
    let value = value.trim();
    let number = value
        .strip_suffix("dB")
        .or_else(|| value.strip_suffix("db"))
        .or_else(|| value.strip_suffix("DB"))
        .unwrap_or(value)
        .trim();
    number
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
}

fn clean(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

#[cfg(test)]
pub(super) mod tests {
    use std::path::Path;

    use lofty::config::WriteOptions;
    use lofty::id3::v2::Id3v2Tag;
    use lofty::tag::{ItemKey, ItemValue, Tag, TagExt, TagItem, TagType};

    use super::*;

    /// Writes a mono 16-bit WAV file of `frames` silent frames.
    pub(in crate::library) fn write_wav(path: &Path, rate: u32, frames: u32) {
        let bytes = crate::audio::test_wav(rate, &vec![0_i16; frames as usize]);
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn replay_gain_numbers_parse_with_and_without_their_unit() {
        assert_eq!(decibels("-6.54 dB"), Some(-6.54));
        assert_eq!(decibels("+1.20dB"), Some(1.2));
        assert_eq!(decibels(" 0.988553 "), Some(0.988553));
        assert_eq!(decibels("loud"), None);
        assert_eq!(decibels("NaN"), None);
    }

    #[test]
    fn a_list_of_artists_that_is_one_text_does_not_stand_for_the_credit() {
        let of = |credit: &[&str], listed: &[&str]| {
            let mut tag = Tag::new(TagType::VorbisComments);
            let credit = credit.iter().map(|&artist| (ItemKey::TrackArtist, artist));
            let listed = listed.iter().map(|&artist| (ItemKey::TrackArtists, artist));
            for (key, artist) in credit.chain(listed) {
                tag.push(TagItem::new(key, ItemValue::Text(artist.to_owned())));
            }
            artists(&tag)
        };
        let some = |text: &str| Some(text.to_owned());
        let credit = "Daft Punk feat. Pharrell Williams";
        assert_eq!(of(&[credit], &["Daft Punk/Pharrell Williams"]), (some(credit), None));
        let both = some("Daft Punk; Pharrell Williams");
        assert_eq!(of(&[credit], &["Daft Punk", "Pharrell Williams"]), (some(credit), both.clone()));
        assert_eq!(of(&["Daft Punk", "Pharrell Williams"], &["Daft Punk"]), (both, None));
        assert_eq!(of(&[], &["Daft Punk"]), (some("Daft Punk"), None));
    }

    #[test]
    fn mp4_is_named_by_what_it_holds() {
        assert_eq!(codec(FileType::Mp4, Some(24)), Some("ALAC"));
        assert_eq!(codec(FileType::Mp4, None), Some("AAC"));
        assert_eq!(codec(FileType::Flac, Some(16)), Some("FLAC"));
    }

    #[test]
    fn tags_and_stream_properties_are_read_from_a_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("song.wav");
        write_wav(&path, 48_000, 24_000);
        let mut tag = Tag::new(TagType::Id3v2);
        tag.set_title("Song".to_owned());
        tag.set_artist("Soloist".to_owned());
        tag.set_album("Album".to_owned());
        tag.set_genre("Chamber".to_owned());
        tag.set_track(3);
        tag.set_track_total(9);
        tag.set_disk(2);
        tag.set_disk_total(2);
        for (key, value) in [
            (ItemKey::AlbumArtist, "Ensemble"),
            (ItemKey::Composer, "Composer"),
            (ItemKey::FlagCompilation, "1"),
            (ItemKey::Isrc, "us-rc1-76-07839"),
            (ItemKey::ReplayGainTrackGain, "-7.25 dB"),
            (ItemKey::ReplayGainTrackPeak, "0.95"),
            (ItemKey::ReplayGainAlbumGain, "-8.00 dB"),
            (ItemKey::ReplayGainAlbumPeak, "1.0"),
        ] {
            tag.insert_text(key, value.to_owned());
        }
        // ID3v2 keeps the recording id in a frame of its own (UFID), which
        // has no name to check the key against.
        tag.insert_unchecked(TagItem::new(
            ItemKey::MusicBrainzRecordingId,
            ItemValue::Text("B1A9C0E9-D987-4042-AE91-78D6A3267D69".to_owned()),
        ));
        // Written as ID3v2 itself, which is what makes the frame of it.
        Id3v2Tag::from(tag)
            .save_to_path(&path, WriteOptions::default())
            .unwrap();

        let update = extract(&MetadataJob { id: 7, path });

        assert_eq!(update.metadata_state, MetadataState::Ready);
        let metadata = update.metadata;
        assert_eq!(metadata.title, "Song");
        assert_eq!(metadata.album_artist.as_deref(), Some("Ensemble"));
        assert_eq!(metadata.genre.as_deref(), Some("Chamber"));
        assert_eq!(metadata.composer.as_deref(), Some("Composer"));
        assert_eq!(
            (metadata.track_number, metadata.track_total),
            (Some(3), Some(9))
        );
        assert_eq!(
            (metadata.disc_number, metadata.disc_total),
            (Some(2), Some(2))
        );
        assert!(metadata.compilation);
        // The identifiers are kept as they are compared, not as written.
        assert_eq!(metadata.isrc.as_deref(), Some("USRC17607839"));
        assert_eq!(
            metadata.recording_id.as_deref(),
            Some("b1a9c0e9-d987-4042-ae91-78d6a3267d69")
        );
        assert_eq!(metadata.duration_ms, Some(500));
        assert_eq!(metadata.sample_rate, Some(48_000));
        assert_eq!(metadata.bit_depth, Some(16));
        assert_eq!(metadata.channels, Some(1));
        assert_eq!(metadata.codec.as_deref(), Some("PCM"));
        assert_eq!(metadata.bitrate_kbps, Some(768));
        assert_eq!(
            metadata.replay_gain,
            ReplayGain {
                track_gain_db: Some(-7.25),
                track_peak: Some(0.95),
                album_gain_db: Some(-8.0),
                album_peak: Some(1.0),
            }
        );
    }

    #[test]
    fn a_file_whose_reader_gives_up_falls_back_to_its_name_too() {
        let path = PathBuf::from("Listen Together/Kept Song.flac");
        let update = extract_with(&MetadataJob { id: 3, path }, |_| {
            panic!("a reader that gives up")
        });

        assert_eq!(update.metadata_state, MetadataState::Failed);
        assert_eq!(update.metadata.title, "Kept Song");
        assert!(update.metadata_error.is_some());
    }

    #[test]
    fn a_file_that_cannot_be_read_falls_back_to_its_name() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Broken Song.flac");
        std::fs::write(&path, b"not audio").unwrap();

        let update = extract(&MetadataJob { id: 1, path });

        assert_eq!(update.metadata_state, MetadataState::Failed);
        assert_eq!(update.metadata.title, "Broken Song");
        assert!(update.metadata_error.is_some());
    }
}
