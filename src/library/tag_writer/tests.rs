//! The writer against real files of every kind it writes: short tones made
//! with ffmpeg (`fixtures`), plain and tagged with what a player of years
//! leaves in a file.

use std::fs;
use std::path::{Path, PathBuf};

use lofty::config::WriteOptions;
use lofty::file::AudioFile;
use lofty::mp4::{Atom, AtomData, AtomIdent};
use lofty::tag::TagExt;
use tempfile::{TempDir, tempdir};

use super::*;

/// Every tagged fixture: all of them say the same in the fields an edit
/// names, but for the WAV file, whose RIFF INFO list has fewer.
const TAGGED: [&str; 8] = [
    "tagged-v23.mp3",
    "tagged-v24.mp3",
    "tagged.flac",
    "tagged.ogg",
    "tagged.opus",
    "tagged.m4a",
    "tagged.wav",
    "tagged.aiff",
];
/// The fixtures with no tag at all.
const PLAIN: [&str; 7] = [
    "tone.mp3",
    "tone.flac",
    "tone.ogg",
    "tone.opus",
    "tone.m4a",
    "tone.aiff",
    "tone.aac",
];
/// What the tagged fixtures hold that no edit names, as a snapshot says
/// it (the M4A file was given none of it).
const KEPT: [&str; 5] = [
    "kept comment",
    "kept lyrics line",
    "-6.50 dB",
    "0f2a1c3e-aaaa-bbbb-cccc-1234567890ab",
    "kept custom value",
];

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/library/tag_writer/fixtures")
        .join(name)
}

/// A copy of the fixture `name` in a folder of its own.
fn copy(name: &str) -> (TempDir, PathBuf) {
    let folder = tempdir().unwrap();
    let path = folder.path().join(name);
    fs::copy(fixture(name), &path).unwrap();
    (folder, path)
}

fn cover(name: &str) -> Cover {
    Cover::read(&fixture(name)).unwrap()
}

/// [`inspect_all`] of one file.
fn inspect(path: &Path) -> Result<Inspected, String> {
    inspect_all(&[path.to_path_buf()]).remove(0)
}

fn tags(path: &Path) -> Tags {
    let inspected = inspect(path).unwrap();
    assert_eq!(inspected.unwritable, None, "{}", path.display());
    inspected.tags
}

/// Everything the tags of the file at `path` say, read strictly.
fn everything(path: &Path) -> Vec<String> {
    let kind = formats::kind(path).unwrap();
    let (loaded, lossy) = formats::load(path, kind).unwrap();
    assert_eq!(lossy, None, "{}", path.display());
    loaded.snapshot()
}

/// Whether the file at `path` sounds as the file that held `before` did,
/// as the writer itself tells.
fn sounds_as(before: &[u8], path: &Path) -> bool {
    let extension = path.extension().and_then(|extension| extension.to_str());
    audio::same(before, path, extension)
}

/// A copy of the file at `target` beside it, whole: what a write that
/// dies before its last step leaves.
fn copy_beside(target: &Path) -> replace::Scratch {
    let original = fs::read(target).unwrap();
    let mut scratch = replace::Scratch::empty(target).unwrap();
    scratch.holding(&original).end().unwrap();
    scratch
}

/// Where in the file at `path` a byte of its sound is: one in the middle
/// of the packet in the middle of its audio stream, as Symphonia reads it.
fn a_byte_of_sound(path: &Path) -> usize {
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;

    let mut hint = Hint::new();
    hint.with_extension(path.extension().unwrap().to_str().unwrap());
    let file = fs::File::open(path).unwrap();
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut reader = symphonia::default::get_probe()
        .probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())
        .unwrap();
    let track = reader.default_track(TrackType::Audio).unwrap().id;
    let mut packets = Vec::new();
    while let Ok(Some(packet)) = reader.next_packet() {
        if packet.track_id == track {
            packets.push(packet.data);
        }
    }
    let packet = &packets[packets.len() / 2];
    let length = packet.len().min(16);
    let middle = &packet[(packet.len() - length) / 2..][..length];
    let bytes = fs::read(path).unwrap();
    let found = bytes.windows(length).position(|window| window == middle);
    found.unwrap_or_else(|| panic!("{} holds its packets as read", path.display())) + length / 2
}

/// What is in `folder`, by name.
fn names(folder: &TempDir) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn text(value: &str) -> Change<String> {
    Change::Set(value.to_owned())
}

fn some(value: &str) -> Option<String> {
    Some(value.to_owned())
}

/// An edit that names every field.
fn whole() -> Edit {
    Edit {
        title: text("New Title"),
        artist: text("New Artist"),
        album: text("New Album"),
        album_artist: text("New Band"),
        genre: text("Drone"),
        composer: text("New Composer"),
        date: Change::Set(Date::parse("2019-11-08").unwrap()),
        track_number: Change::Set(7),
        track_total: Change::Set(15),
        disc_number: Change::Set(2),
        disc_total: Change::Set(3),
        cover: Change::Set(cover("cover.png")),
    }
}

fn whole_tags() -> Tags {
    Tags {
        title: some("New Title"),
        artist: some("New Artist"),
        album: some("New Album"),
        album_artist: some("New Band"),
        genre: some("Drone"),
        composer: some("New Composer"),
        date: some("2019-11-08"),
        track_number: some("7"),
        track_total: some("15"),
        disc_number: some("2"),
        disc_total: some("3"),
        cover: true,
    }
}

/// The lines of `before` that are not in `after`, and those of `after`
/// that are not in `before`.
fn differing(before: &[String], after: &[String]) -> (Vec<String>, Vec<String>) {
    let gone = before.iter().filter(|line| !after.contains(line)).cloned().collect();
    let new = after.iter().filter(|line| !before.contains(line)).cloned().collect();
    (gone, new)
}

#[test]
fn every_field_is_written_to_every_kind_of_file_and_read_back() {
    for name in PLAIN.iter().chain(&TAGGED) {
        let (folder, path) = copy(name);
        let before = fs::read(&path).unwrap();

        assert_eq!(write(&path, &whole()), Ok(Outcome::Written), "{name}");

        assert_eq!(tags(&path), whole_tags(), "{name}");
        assert!(sounds_as(&before, &path), "{name}");
        assert_eq!(names(&folder), [name.to_string()], "{name}");
        // The same asked again finds it all said.
        let written = fs::read(&path).unwrap();
        assert_eq!(write(&path, &whole()), Ok(Outcome::Unchanged), "{name}");
        assert_eq!(fs::read(&path).unwrap(), written, "{name}");
    }
}

#[test]
fn the_player_reads_what_was_written() {
    use crate::library::metadata::{MetadataJob, extract};
    use crate::library::track::MetadataState;

    for name in PLAIN.iter().chain(&TAGGED) {
        let (_folder, path) = copy(name);
        write(&path, &whole()).unwrap();

        let update = extract(&MetadataJob { id: 1, path: path.clone() });

        assert_eq!(update.metadata_state, MetadataState::Ready, "{name}");
        let read = update.metadata;
        assert_eq!(read.title, "New Title", "{name}");
        assert_eq!(read.artist.as_deref(), Some("New Artist"), "{name}");
        assert_eq!(read.album.as_deref(), Some("New Album"), "{name}");
        assert_eq!(read.album_artist.as_deref(), Some("New Band"), "{name}");
        assert_eq!(read.genre.as_deref(), Some("Drone"), "{name}");
        assert_eq!(read.composer.as_deref(), Some("New Composer"), "{name}");
        assert_eq!(read.year, Some(2019), "{name}");
        assert_eq!((read.track_number, read.track_total), (Some(7), Some(15)), "{name}");
        assert_eq!((read.disc_number, read.disc_total), (Some(2), Some(3)), "{name}");
        let shown = crate::library::artwork::load_embedded_picture(&path).unwrap();
        assert_eq!(shown.as_deref(), Some(cover("cover.png").data()), "{name}");
    }
}

#[test]
fn what_an_edit_does_not_name_stays_as_it_was() {
    for name in TAGGED {
        let (_folder, path) = copy(name);
        let before = everything(&path);
        let had = tags(&path);

        let edit = Edit {
            title: text("New Title"),
            ..Edit::default()
        };
        assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{name}");

        let after = everything(&path);
        let (gone, new) = differing(&before, &after);
        // The WAV file had no ID3v2 tag: the one it has now starts with
        // what its RIFF INFO list says, which is still in the file.
        if name != "tagged.wav" {
            assert_eq!((gone.len(), new.len()), (1, 1), "{name}: {gone:?} {new:?}");
            assert!(gone[0].contains("Old Title"), "{name}: {gone:?}");
        }
        assert!(new.iter().any(|line| line.contains("New Title")), "{name}: {new:?}");
        if name != "tagged.m4a" && name != "tagged.wav" {
            for kept in KEPT {
                assert!(after.iter().any(|line| line.contains(kept)), "{name}: {kept}");
            }
        }
        assert_eq!(
            tags(&path),
            Tags {
                title: some("New Title"),
                ..had
            },
            "{name}"
        );
    }
}

#[test]
fn an_m4a_file_keeps_the_atoms_an_edit_does_not_name() {
    let (_folder, path) = copy("tagged.m4a");
    let mut file = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
    let mut read = lofty::mp4::Mp4File::read_from(&mut file, Default::default()).unwrap();
    let ilst = read.ilst_mut().unwrap();
    for (name, value) in [
        ("MusicBrainz Track Id", "0f2a1c3e-aaaa-bbbb-cccc-1234567890ab"),
        ("replaygain_track_gain", "-6.50 dB"),
        ("CUSTOMFIELD", "kept custom value"),
    ] {
        let ident = AtomIdent::Freeform {
            mean: "com.apple.iTunes".into(),
            name: name.into(),
        };
        ilst.insert(Atom::new(ident, AtomData::UTF8(value.to_owned())));
    }
    ilst.insert(Atom::new(
        AtomIdent::Fourcc(*b"\xa9lyr"),
        AtomData::UTF8("kept lyrics line".to_owned()),
    ));
    let ilst = ilst.clone();
    std::io::Seek::rewind(&mut file).unwrap();
    ilst.save_to(&mut file, WriteOptions::default()).unwrap();
    drop(file);
    let before = everything(&path);

    let edit = Edit {
        artist: text("New Artist"),
        track_total: Change::Clear,
        ..Edit::default()
    };
    assert_eq!(write(&path, &edit), Ok(Outcome::Written));

    let after = everything(&path);
    let (gone, new) = differing(&before, &after);
    assert_eq!((gone.len(), new.len()), (2, 2), "{gone:?} {new:?}");
    for kept in KEPT {
        assert!(after.iter().any(|line| line.contains(kept)), "{kept}");
    }
    let now = tags(&path);
    assert_eq!(now.artist, some("New Artist"));
    assert_eq!((now.track_number, now.track_total), (some("3"), None));
}

#[test]
fn a_second_value_of_a_field_stays_unless_the_field_is_edited() {
    use lofty::id3::v2::{Frame, FrameId, Id3v2Tag, TextInformationFrame};
    use lofty::ogg::VorbisComments;

    // Vorbis comments: one comment a value.
    let (_folder, flac) = copy("tagged.flac");
    let mut file = fs::OpenOptions::new().read(true).write(true).open(&flac).unwrap();
    let mut read = lofty::flac::FlacFile::read_from(&mut file, Default::default()).unwrap();
    let comments: &mut VorbisComments = read.vorbis_comments_mut().unwrap();
    comments.push("ARTIST".to_owned(), "Second Artist".to_owned());
    std::io::Seek::rewind(&mut file).unwrap();
    read.save_to(&mut file, WriteOptions::default()).unwrap();
    drop(file);
    // ID3v2.4: one frame, a null between the values.
    let (_folder, mp3) = copy("tagged-v24.mp3");
    let mut file = fs::OpenOptions::new().read(true).write(true).open(&mp3).unwrap();
    let read = lofty::mpeg::MpegFile::read_from(&mut file, Default::default()).unwrap();
    let mut tag: Id3v2Tag = read.id3v2().unwrap().clone();
    tag.insert(Frame::Text(TextInformationFrame::new(
        FrameId::Valid("TPE1".into()),
        lofty::TextEncoding::UTF8,
        "Old Artist\0Second Artist".to_owned(),
    )));
    std::io::Seek::rewind(&mut file).unwrap();
    tag.save_to(&mut file, WriteOptions::default()).unwrap();
    drop(file);

    for path in [&flac, &mp3] {
        assert_eq!(tags(path).artist, some("Old Artist; Second Artist"));
        let before = everything(path);

        let edit = Edit {
            album: text("New Album"),
            ..Edit::default()
        };
        assert_eq!(write(path, &edit), Ok(Outcome::Written));

        let after = everything(path);
        assert!(after.iter().any(|line| line.contains("Second Artist")));
        let (gone, new) = differing(&before, &after);
        assert_eq!((gone.len(), new.len()), (1, 1), "{gone:?} {new:?}");
        assert_eq!(tags(path).artist, some("Old Artist; Second Artist"));

        // Edited, the field says what was typed and nothing else.
        let edit = Edit {
            artist: text("Only Artist"),
            ..Edit::default()
        };
        assert_eq!(write(path, &edit), Ok(Outcome::Written));
        assert_eq!(tags(path).artist, some("Only Artist"));
        assert!(!everything(path).iter().any(|line| line.contains("Second Artist")));
    }
}

/// What the library makes of the file at `path`.
fn read_by_the_player(path: &Path) -> crate::library::track::Metadata {
    use crate::library::metadata::{MetadataJob, extract};
    extract(&MetadataJob { id: 1, path: path.to_path_buf() }).metadata
}

/// Gives the file at `path` tags of several values, each in the form its
/// kind has for them, as other programs write them: two artists listed
/// beside a credit, two album artists, two genres and two composers. An
/// ID3v2.3 tag, which has no such form, is given nulls as well.
fn give_several_values(path: &Path) {
    use lofty::flac::FlacFile;
    use lofty::id3::v2::{ExtendedTextFrame, Frame, FrameId, TextInformationFrame};
    use lofty::mp4::Mp4File;
    use lofty::mpeg::MpegFile;
    use lofty::ogg::{OpusFile, VorbisComments, VorbisFile};

    const FIELDS: [(&str, &str, [&str; 2]); 3] = [
        ("ALBUMARTIST", "TPE2", ["Band", "Orchestra"]),
        ("GENRE", "TCON", ["Electronic", "Ambient"]),
        ("COMPOSER", "TCOM", ["Writer", "Arranger"]),
    ];
    let credit = "Björk feat. Thom";
    let listed = ["Björk", "Thom Yorke"];
    let comment = |comments: &mut VorbisComments| {
        for (key, _, values) in FIELDS {
            comments.remove(key).for_each(drop);
            for value in values {
                comments.push(key.to_owned(), value.to_owned());
            }
        }
        comments.remove("ARTIST").for_each(drop);
        comments.push("ARTIST".to_owned(), credit.to_owned());
        for artist in listed {
            comments.push("ARTISTS".to_owned(), artist.to_owned());
        }
    };
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
    let options = WriteOptions::default();
    let rewind = |file: &mut fs::File| std::io::Seek::rewind(file).unwrap();
    match path.extension().unwrap().to_str().unwrap() {
        "flac" => {
            let mut read = FlacFile::read_from(&mut file, Default::default()).unwrap();
            comment(read.vorbis_comments_mut().unwrap());
            rewind(&mut file);
            read.save_to(&mut file, options).unwrap();
        }
        "ogg" => {
            let mut read = VorbisFile::read_from(&mut file, Default::default()).unwrap();
            comment(read.vorbis_comments_mut());
            rewind(&mut file);
            read.save_to(&mut file, options).unwrap();
        }
        "opus" => {
            let mut read = OpusFile::read_from(&mut file, Default::default()).unwrap();
            comment(read.vorbis_comments_mut());
            rewind(&mut file);
            read.save_to(&mut file, options).unwrap();
        }
        "m4a" => {
            let mut read = Mp4File::read_from(&mut file, Default::default()).unwrap();
            let ilst = read.ilst_mut().unwrap();
            let atom = |ident, values: &[&str]| {
                let data = values.iter().map(|&value| AtomData::UTF8(value.to_owned()));
                Atom::from_collection(ident, data.collect()).unwrap()
            };
            for (ident, values) in [
                (*b"\xa9ART", &[credit][..]),
                (*b"aART", &FIELDS[0].2),
                (*b"\xa9gen", &FIELDS[1].2),
                (*b"\xa9wrt", &FIELDS[2].2),
            ] {
                ilst.replace_atom(atom(AtomIdent::Fourcc(ident), values));
            }
            let ident = AtomIdent::Freeform {
                mean: "com.apple.iTunes".into(),
                name: "ARTISTS".into(),
            };
            ilst.replace_atom(atom(ident, &listed));
            rewind(&mut file);
            read.save_to(&mut file, options).unwrap();
        }
        "mp3" => {
            let read = MpegFile::read_from(&mut file, Default::default()).unwrap();
            let mut tag = read.id3v2().unwrap().clone();
            let older = tag.original_version() == lofty::id3::v2::Id3v2Version::V3;
            let encoding = if older {
                lofty::TextEncoding::UTF16
            } else {
                lofty::TextEncoding::UTF8
            };
            let mut frame = |id: &'static str, text: String| {
                let id = FrameId::Valid(id.into());
                tag.insert(Frame::Text(TextInformationFrame::new(id, encoding, text)));
            };
            frame("TPE1", credit.to_owned());
            for (_, id, values) in FIELDS {
                frame(id, values.join("\0"));
            }
            tag.insert(Frame::UserText(ExtendedTextFrame::new(
                encoding,
                "ARTISTS".to_owned(),
                listed.join("\0"),
            )));
            rewind(&mut file);
            let mut options = options;
            tag.save_to(&mut file, options.use_id3v23(older)).unwrap();
        }
        other => panic!("{other}"),
    }
}

/// The tagged fixtures of each form several values have.
const SEVERAL: [&str; 6] = [
    "tagged-v23.mp3",
    "tagged-v24.mp3",
    "tagged.flac",
    "tagged.ogg",
    "tagged.opus",
    "tagged.m4a",
];

#[test]
fn every_value_a_file_has_is_read_and_stays_through_an_edit_of_another_field() {
    for name in SEVERAL {
        let (_folder, path) = copy(name);
        give_several_values(&path);
        let holds_all = |path: &Path| {
            let read = read_by_the_player(path);
            assert_eq!(read.artist, some("Björk feat. Thom"), "{name}");
            assert_eq!(read.artists, some("Björk; Thom Yorke"), "{name}");
            // The album is told by the first, as it always was.
            assert_eq!(read.album_artist, some("Band"), "{name}");
            assert_eq!(read.album_artists, some("Band; Orchestra"), "{name}");
            assert_eq!(read.genre, some("Electronic; Ambient"), "{name}");
            assert_eq!(read.composer, some("Writer; Arranger"), "{name}");
        };
        holds_all(&path);
        assert_eq!(tags(&path).genre, some("Electronic; Ambient"), "{name}");
        assert_eq!(tags(&path).album_artist, some("Band; Orchestra"), "{name}");

        let edit = Edit {
            title: text("New Title"),
            // Said as it is: the list of artists beside it stays true.
            artist: text("Björk feat. Thom"),
            ..Edit::default()
        };
        assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{name}");
        holds_all(&path);

        // Another credit is not who is listed.
        let edit = Edit {
            artist: text("Someone Else"),
            ..Edit::default()
        };
        assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{name}");
        let read = read_by_the_player(&path);
        assert_eq!((read.artist, read.artists), (some("Someone Else"), None), "{name}");
        assert!(!everything(&path).iter().any(|line| line.contains("Thom Yorke")), "{name}");
    }
}

#[test]
fn genres_with_a_null_between_them_in_an_id3v23_tag_are_read_and_survive_an_edit() {
    let (_folder, path) = copy("tone.mp3");
    // The tag by hand: Lofty does not write one so.
    let mut frames = Vec::new();
    for (id, said) in [("TIT2", "Old Title"), ("TCON", "Electronic\0Ambient")] {
        frames.extend(id.as_bytes());
        frames.extend((said.len() as u32 + 1).to_be_bytes());
        frames.extend([0, 0, 0]);
        frames.extend(said.as_bytes());
    }
    let mut bytes = b"ID3\x03\0\0\0\0\0".to_vec();
    bytes.push(u8::try_from(frames.len()).unwrap());
    bytes.extend(frames);
    let sound = fs::read(&path).unwrap();
    bytes.extend(if sound.starts_with(b"ID3") {
        let size = sound[6..10].iter().fold(0, |size, &byte| size << 7 | usize::from(byte));
        &sound[10 + size..]
    } else {
        &sound[..]
    });
    fs::write(&path, bytes).unwrap();
    assert_eq!(read_by_the_player(&path).genre, some("Electronic; Ambient"));

    let edit = Edit {
        title: text("New Title"),
        ..Edit::default()
    };
    assert_eq!(write(&path, &edit), Ok(Outcome::Written));
    assert_eq!(read_by_the_player(&path).genre, some("Electronic; Ambient"));
    assert_eq!(tags(&path).title, some("New Title"));
}

#[test]
fn values_typed_with_a_semicolon_are_written_as_values_of_their_own() {
    for name in PLAIN.iter().chain(&TAGGED) {
        let (_folder, path) = copy(name);
        let edit = Edit {
            // A title is one text, whatever is in it.
            title: text("One; Two"),
            artist: text("Björk;Sigur Rós ; björk"),
            album_artist: text("AC/DC; Rock, Pop"),
            genre: text("Electronic; Ambient; Rock & Roll"),
            composer: text("Writer; Arranger"),
            ..Edit::default()
        };
        assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{name}");

        let now = tags(&path);
        assert_eq!(now.title, some("One; Two"), "{name}");
        assert_eq!(now.artist, some("Björk; Sigur Rós"), "{name}");
        assert_eq!(now.album_artist, some("AC/DC; Rock, Pop"), "{name}");
        assert_eq!(now.genre, some("Electronic; Ambient; Rock & Roll"), "{name}");
        assert_eq!(now.composer, some("Writer; Arranger"), "{name}");
        let read = read_by_the_player(&path);
        assert_eq!((read.artist, read.artists), (some("Björk; Sigur Rós"), None), "{name}");
        assert_eq!(read.genre, some("Electronic; Ambient; Rock & Roll"), "{name}");
        assert_eq!(write(&path, &edit), Ok(Outcome::Unchanged), "{name}");

        // What is in the file: each value apart, but in an ID3v2.3 tag.
        let bytes = fs::read(&path).unwrap();
        let holds = |wanted: &[u8]| bytes.windows(wanted.len()).any(|bytes| bytes == wanted);
        match *name {
            "tagged-v23.mp3" => {
                let utf16 = |text: &str| -> Vec<u8> {
                    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
                };
                assert!(holds(&utf16("Björk; Sigur Rós")));
                assert!(holds(&utf16("Electronic; Ambient; Rock & Roll")));
            }
            name if name.ends_with("flac") => {
                // The key is spelled as the file spells it.
                let bytes = bytes.to_ascii_lowercase();
                for said in ["artist=björk", "artist=sigur rós", "genre=ambient"] {
                    let said = said.as_bytes();
                    assert!(bytes.windows(said.len()).any(|bytes| bytes == said), "{name}");
                }
            }
            name if name.ends_with("ogg") || name.ends_with("opus") || name.ends_with("m4a") => {
                assert!(!holds("Björk; Sigur".as_bytes()) && !holds(b"Electronic; "), "{name}");
            }
            name => {
                assert!(holds("Björk\0Sigur Rós".as_bytes()), "{name}");
                assert!(holds(b"Electronic\0Ambient\0Rock & Roll"), "{name}");
            }
        }
    }
    // Nothing but what parts values is no value.
    let (_folder, path) = copy("tagged.flac");
    let edit = Edit {
        genre: text(" ; ;"),
        ..Edit::default()
    };
    assert_eq!(write(&path, &edit), Ok(Outcome::Written));
    assert_eq!(tags(&path).genre, None);
}

#[test]
fn an_id3_tag_keeps_its_version_and_the_older_tag_beside_it() {
    for (name, version) in [("tagged-v23.mp3", 3), ("tagged-v24.mp3", 4)] {
        let (_folder, path) = copy(name);
        let before = fs::read(&path).unwrap();
        assert_eq!((&before[..3], before[3]), (&b"ID3"[..], version), "{name}");

        write(&path, &whole()).unwrap();

        let after = fs::read(&path).unwrap();
        assert_eq!((&after[..3], after[3]), (&b"ID3"[..], version), "{name}");
        if name == "tagged-v24.mp3" {
            // Its ID3v1 tag, the last 128 bytes, is not this writer's.
            let older = &before[before.len() - 128..];
            assert_eq!(&older[..3], b"TAG");
            assert_eq!(&after[after.len() - 128..], older);
        }
    }
}

#[test]
fn clearing_a_field_takes_its_tag_out_and_leaving_it_alone_keeps_it() {
    for name in TAGGED {
        let (_folder, path) = copy(name);
        let had = tags(&path);

        let edit = Edit {
            genre: Change::Clear,
            album: Change::Clear,
            date: Change::Clear,
            // Blank text is no value.
            artist: text("  "),
            ..Edit::default()
        };
        assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{name}");

        let now = tags(&path);
        assert_eq!(
            now,
            Tags {
                genre: None,
                album: None,
                date: None,
                artist: None,
                ..had.clone()
            },
            "{name}"
        );
        assert_eq!(now.title, some("Old Title"), "{name}");
        let said = everything(&path);
        if name != "tagged.wav" {
            for cleared in ["Ambient", "Old Album", "Old Artist", "2001"] {
                // Its older tag, which is not written, says what it said.
                let still = said
                    .iter()
                    .any(|line| !line.starts_with("beside") && line.contains(cleared));
                assert!(!still, "{name}: {cleared}");
            }
        }
        // Cleared again, there is nothing to clear.
        assert_eq!(write(&path, &edit), Ok(Outcome::Unchanged), "{name}");
    }
}

#[test]
fn numbers_and_totals_are_edited_one_at_a_time() {
    for name in TAGGED {
        if name == "tagged.wav" {
            continue;
        }
        let (_folder, path) = copy(name);

        let edit = Edit {
            track_total: Change::Set(20),
            disc_number: Change::Clear,
            ..Edit::default()
        };
        assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{name}");
        let now = tags(&path);
        assert_eq!((now.track_number, now.track_total), (some("3"), some("20")), "{name}");
        assert_eq!((now.disc_number, now.disc_total), (None, some("2")), "{name}");

        let edit = Edit {
            track_number: Change::Set(4),
            track_total: Change::Clear,
            disc_total: Change::Clear,
            ..Edit::default()
        };
        assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{name}");
        let now = tags(&path);
        assert_eq!((now.track_number, now.track_total), (some("4"), None), "{name}");
        assert_eq!((now.disc_number, now.disc_total), (None, None), "{name}");
    }
}

#[test]
fn a_cover_is_set_replaced_and_removed() {
    use crate::library::artwork::load_embedded_picture;

    for name in PLAIN.iter().chain(&TAGGED) {
        let (_folder, path) = copy(name);
        let said = tags(&path);
        let before = fs::read(&path).unwrap();
        let with = |cover| Edit {
            cover,
            ..Edit::default()
        };

        let png = cover("cover.png");
        assert_eq!(write(&path, &with(Change::Set(png.clone()))), Ok(Outcome::Written), "{name}");
        assert_eq!(load_embedded_picture(&path).unwrap().as_deref(), Some(png.data()), "{name}");

        let jpeg = cover("cover.jpg");
        assert_eq!(jpeg.kind(), CoverKind::Jpeg);
        assert_eq!(write(&path, &with(Change::Set(jpeg.clone()))), Ok(Outcome::Written), "{name}");
        assert_eq!(load_embedded_picture(&path).unwrap().as_deref(), Some(jpeg.data()), "{name}");
        // Replaced, not added to.
        let pictures = everything(&path).iter().filter(|line| line.contains("Picture")).count();
        assert_eq!(pictures, 1, "{name}");

        assert_eq!(write(&path, &with(Change::Clear)), Ok(Outcome::Written), "{name}");
        assert_eq!(load_embedded_picture(&path).unwrap(), None, "{name}");
        // The WAV file's fields are its ID3v2 tag's now, as they were
        // its RIFF INFO list's.
        if *name != "tagged.wav" {
            assert_eq!(tags(&path), said, "{name}");
        }
        assert!(sounds_as(&before, &path), "{name}");
    }
}

#[test]
fn a_picture_frame_is_told_apart_by_all_it_holds_but_its_text_encoding() {
    use lofty::TextEncoding;
    use lofty::id3::v2::{AttachedPictureFrame, Frame, FrameFlags};
    use lofty::picture::{MimeType, Picture, PictureType};

    #[derive(Clone)]
    struct Made {
        kind: PictureType,
        mime: Option<MimeType>,
        description: Option<&'static str>,
        data: &'static [u8],
        flags: FrameFlags,
        encoding: TextEncoding,
    }
    let said = |made: Made| {
        let description = made.description.map(str::to_owned);
        let picture =
            Picture::new_unchecked(made.kind, made.mime, description, made.data.to_vec());
        let mut frame = AttachedPictureFrame::new(made.encoding, picture);
        frame.set_flags(made.flags);
        formats::frame_said(&Frame::Picture(frame))
    };
    let one = Made {
        kind: PictureType::CoverFront,
        mime: Some(MimeType::Png),
        description: Some("Front"),
        data: &[1, 2, 3],
        flags: FrameFlags::default(),
        encoding: TextEncoding::UTF8,
    };
    let others = [
        Made {
            kind: PictureType::CoverBack,
            ..one.clone()
        },
        Made {
            mime: Some(MimeType::Jpeg),
            ..one.clone()
        },
        Made {
            mime: None,
            ..one.clone()
        },
        Made {
            description: Some("Back"),
            ..one.clone()
        },
        Made {
            description: None,
            ..one.clone()
        },
        // As long, and other bytes; then the same bytes, and one more.
        Made {
            data: &[1, 2, 4],
            ..one.clone()
        },
        Made {
            data: &[1, 2, 3, 0],
            ..one.clone()
        },
        Made {
            flags: FrameFlags {
                read_only: true,
                ..FrameFlags::default()
            },
            ..one.clone()
        },
    ];
    let same = Made {
        encoding: TextEncoding::UTF16,
        ..one.clone()
    };

    let line = said(one);
    for other in others {
        assert_ne!(said(other), line);
    }
    assert_eq!(said(same), line);
}

#[test]
fn a_picture_that_is_none_is_no_cover() {
    assert!(Cover::from_bytes(b"GIF89a....".to_vec()).is_err());
    assert!(Cover::from_bytes(b"\x89PNG\r\n\x1a\nnot a picture".to_vec()).is_err());
    assert!(Cover::read(&fixture("tone.mp3")).is_err());
    assert!(Cover::read(&fixture("nothing.png")).is_err());
}

#[test]
fn a_write_that_fails_at_the_last_step_leaves_the_file_as_it_was() {
    for name in TAGGED {
        let (folder, path) = copy(name);
        let before = fs::read(&path).unwrap();

        let hooks = Hooks {
            put: &|_, _| Err(std::io::Error::other("the disk is full")),
            ..Hooks::default()
        };
        let failed = write_with(&path, &whole(), &hooks);

        assert_eq!(failed, Err(WriteError::Failed("the disk is full".to_owned())), "{name}");
        assert_eq!(fs::read(&path).unwrap(), before, "{name}");
        assert_eq!(names(&folder), [name.to_string()], "{name}");
    }
}

#[test]
fn a_write_that_gives_up_leaves_the_file_as_it_was() {
    let (folder, path) = copy("tagged.flac");
    let before = fs::read(&path).unwrap();

    let hooks = Hooks {
        put: &|_, _| panic!("gave up"),
        ..Hooks::default()
    };
    let failed = write_with(&path, &whole(), &hooks);

    assert!(matches!(failed, Err(WriteError::Failed(_))));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(names(&folder), ["tagged.flac"]);
}

#[test]
fn a_copy_that_does_not_sound_as_its_file_does_is_not_put_in_its_place() {
    for name in PLAIN.iter().chain(&TAGGED) {
        let (folder, path) = copy(name);
        let before = fs::read(&path).unwrap();
        let edit = Edit {
            title: text("New Title"),
            ..Edit::default()
        };

        let hooks = Hooks {
            copied: &|copy| {
                let mut bytes = fs::read(copy).unwrap();
                bytes[a_byte_of_sound(copy)] ^= 0x10;
                fs::write(copy, bytes).unwrap();
            },
            ..Hooks::default()
        };
        let failed = write_with(&path, &edit, &hooks);

        assert_eq!(
            failed,
            Err(WriteError::Failed(
                "What was written does not sound as the file does.".to_owned()
            )),
            "{name}"
        );
        assert_eq!(fs::read(&path).unwrap(), before, "{name}");
        assert_eq!(names(&folder), [name.to_string()], "{name}");
    }
}

#[test]
fn the_copy_tags_are_written_into_behaves_as_one_made_beforehand_would() {
    use std::io::{Read, Seek, SeekFrom, Write};

    use lofty::io::{Length, Truncate};

    trait Whole:
        Read + Write + Seek + Truncate<Error = std::io::Error> + Length<Error = std::io::Error>
    {
    }
    impl<T> Whole for T where
        T: Read + Write + Seek + Truncate<Error = std::io::Error> + Length<Error = std::io::Error>
    {
    }
    fn rest(file: &mut dyn Whole) -> Vec<u8> {
        let mut read = Vec::new();
        file.read_to_end(&mut read).unwrap();
        read.extend(file.len().unwrap().to_le_bytes());
        read
    }

    // What a writer does to the copy, and what it reads of it meanwhile.
    let ways: [fn(&mut dyn Whole) -> Vec<u8>; 5] = [
        // As most files are written: read whole, emptied, written anew.
        |file| {
            let read = rest(file);
            file.rewind().unwrap();
            file.truncate(0).unwrap();
            file.write_all(&read[..500]).unwrap();
            file.write_all(b"new").unwrap();
            read
        },
        // As a FLAC file is: cut down to its head, and written from there.
        |file| {
            file.seek(SeekFrom::Start(42)).unwrap();
            let read = rest(file);
            file.seek(SeekFrom::Start(42)).unwrap();
            file.truncate(42).unwrap();
            file.write_all(b"new").unwrap();
            read
        },
        // Written into where it is.
        |file| {
            file.seek(SeekFrom::End(-10)).unwrap();
            file.write_all(b"new").unwrap();
            file.seek(SeekFrom::Current(-6)).unwrap();
            rest(file)
        },
        // Made longer than it was.
        |file| {
            file.seek(SeekFrom::Start(990)).unwrap();
            file.truncate(1010).unwrap();
            rest(file)
        },
        // Not written at all.
        |file| {
            let mut read = vec![0; 7];
            file.seek(SeekFrom::Start(3)).unwrap();
            file.read_exact(&mut read).unwrap();
            assert!(file.seek(SeekFrom::Current(-11)).is_err());
            read
        },
    ];
    let original: Vec<u8> = (0..=255).cycle().take(1000).collect();
    for (way, does) in ways.into_iter().enumerate() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("file");
        fs::write(&path, &original).unwrap();
        let beforehand = folder.path().join("beforehand");
        fs::copy(&path, &beforehand).unwrap();
        let mut file = fs::OpenOptions::new().read(true).write(true).open(&beforehand).unwrap();

        let read_of_file = does(&mut file);
        let mut scratch = replace::Scratch::empty(&path).unwrap();
        let mut copy = scratch.holding(&original);
        let read_of_copy = does(&mut copy);
        copy.end().unwrap();
        scratch.settle().unwrap();

        assert_eq!(read_of_copy, read_of_file, "way {way}");
        assert_eq!(fs::read(scratch.path()).unwrap(), fs::read(&beforehand).unwrap(), "way {way}");
    }
}

#[test]
fn a_copy_a_crash_left_is_no_track_of_the_library() {
    use crate::library::scanner;

    let (folder, path) = copy("tagged.flac");
    // What is there when the player dies before the last step.
    let scratch = copy_beside(&path);
    let left = scratch.path().to_path_buf();
    std::mem::forget(scratch);
    assert!(left.exists());

    let found = scanner::scan(folder.path(), folder.path(), |_, _, _| false);

    let found: Vec<_> = found.iter().map(|track| track.path.clone()).collect();
    assert_eq!(found, std::slice::from_ref(&path));
    assert_eq!(fs::read(&path).unwrap(), fs::read(fixture("tagged.flac")).unwrap());
}

#[test]
fn a_file_that_changes_while_it_is_written_is_not_replaced() {
    let (folder, path) = copy("tagged.flac");
    let other = fs::read(fixture("tone.flac")).unwrap();
    // Another program writes the file once the copy is made of it as it
    // was: what that program wrote stays.
    let hooks = Hooks {
        meanwhile: &|| fs::write(&path, &other).unwrap(),
        ..Hooks::default()
    };
    let refused = write_with(&path, &whole(), &hooks);

    assert_eq!(
        refused,
        Err(WriteError::Failed(
            "The file changed while its tags were written.".to_owned()
        ))
    );
    assert_eq!(fs::read(&path).unwrap(), other);
    assert_eq!(names(&folder), ["tagged.flac"]);
}

#[test]
fn a_read_only_file_is_said_to_be_before_anything_is_tried() {
    let (folder, path) = copy("tagged.flac");
    let before = fs::read(&path).unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();

    let inspected = inspect(&path).unwrap();
    assert_eq!(inspected.unwritable.as_deref(), Some("The file is read-only."));
    assert_eq!(inspected.tags.title, some("Old Title"));
    assert_eq!(
        write(&path, &whole()),
        Err(WriteError::Unwritable("The file is read-only.".to_owned()))
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(names(&folder), ["tagged.flac"]);
}

#[cfg(unix)]
#[test]
fn a_folder_that_takes_no_file_is_said_to_before_anything_is_tried() {
    use std::os::unix::fs::PermissionsExt as _;

    let (folder, path) = copy("tagged.flac");
    let before = fs::read(&path).unwrap();
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o555)).unwrap();

    let inspected = inspect(&path).unwrap();
    let failed = write(&path, &whole());
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o755)).unwrap();

    let why = inspected.unwritable.unwrap();
    assert!(why.starts_with("Its folder cannot be written to"), "{why}");
    assert_eq!(failed, Err(WriteError::Unwritable(why)));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(names(&folder), ["tagged.flac"]);
}

#[test]
fn a_folder_is_tried_once_for_all_the_files_inspected_in_it() {
    let (folder, first) = copy("tagged.flac");
    let second = folder.path().join("tone.mp3");
    fs::copy(fixture("tone.mp3"), &second).unwrap();
    let (other, third) = copy("tagged.ogg");
    let mut tried = Vec::new();

    let inspected = inspect_with(&[first, second, third], |path| {
        let folder = path.parent().unwrap().to_path_buf();
        let why = format!("{} takes no file.", folder.display());
        tried.push(folder);
        Some(why)
    });

    let folders = [folder.path(), other.path()].map(|folder| fs::canonicalize(folder).unwrap());
    assert_eq!(tried, folders);
    // What a folder said holds for every file in it.
    let said: Vec<_> = inspected
        .into_iter()
        .map(|inspected| inspected.unwrap().unwritable.unwrap())
        .collect();
    let [here, there] = folders.map(|folder| format!("{} takes no file.", folder.display()));
    assert_eq!(said, [here.clone(), here, there]);
}

#[test]
fn a_copy_is_known_by_its_name_whatever_its_file_is_called() {
    let folder = tempdir().unwrap();
    // Longer than a copy's name keeps of it.
    let long = format!("{}.flac", "ö".repeat(100));
    for name in ["a.flac", ".hidden.b.flac", long.as_str()] {
        let path = folder.path().join(name);
        fs::write(&path, [1]).unwrap();

        let scratch = copy_beside(&path);

        assert!(is_copy(scratch.path()), "{}", scratch.path().display());
        assert!(!is_copy(&path), "{name}");
    }
    for name in ["a.618tag", ".a.flac.618tag", "a.flac.12-3.618tag", ".a.flac.12-x.618tag"] {
        assert!(!is_copy(&folder.path().join(name)), "{name}");
    }
}

#[cfg(unix)]
#[test]
fn a_written_file_keeps_its_permissions_and_a_link_to_it_stays_a_link() {
    use std::os::unix::fs::PermissionsExt as _;

    let (folder, path) = copy("tagged.flac");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let link = folder.path().join("link.flac");
    std::os::unix::fs::symlink(&path, &link).unwrap();

    assert_eq!(write(&link, &whole()), Ok(Outcome::Written));

    assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
    assert_eq!(tags(&path), whole_tags());
}

#[cfg(unix)]
#[test]
fn a_written_file_keeps_its_owner_and_group() {
    use std::os::unix::fs::MetadataExt as _;

    let (_folder, path) = copy("tagged.flac");
    let was = fs::metadata(&path).unwrap();

    assert_eq!(write(&path, &whole()), Ok(Outcome::Written));

    let now = fs::metadata(&path).unwrap();
    assert_eq!((now.uid(), now.gid()), (was.uid(), was.gid()));
}

#[cfg(unix)]
#[test]
#[ignore = "needs a user in two groups"]
fn a_written_file_keeps_a_group_a_new_file_would_not_get() {
    use std::os::unix::fs::{MetadataExt as _, chown};

    let (_folder, path) = copy("tagged.flac");
    // A new file is of the group its user is in first (or its folder's):
    // another of the user's groups is one only keeping it leaves.
    let made_with = fs::metadata(&path).unwrap().gid();
    let groups = std::process::Command::new("id").arg("-G").output().unwrap();
    let other = String::from_utf8_lossy(&groups.stdout)
        .split_whitespace()
        .filter_map(|group| group.parse::<u32>().ok())
        .find(|&group| group != made_with)
        .expect("this user is in a second group");
    chown(&path, None, Some(other)).unwrap();

    assert_eq!(write(&path, &whole()), Ok(Outcome::Written));

    assert_eq!(fs::metadata(&path).unwrap().gid(), other);
    assert_eq!(tags(&path), whole_tags());
}

#[test]
fn a_file_whose_tags_cannot_be_written_says_so() {
    let folder = tempdir().unwrap();
    // No kind of file this writes.
    let wma = folder.path().join("song.wma");
    fs::write(&wma, b"0&\xb2u\x8ef\xcf\x11\xa6\xd9\x00\xaa\x00b\xcel and so on").unwrap();
    assert!(inspect(&wma).is_err());
    assert!(matches!(write(&wma, &whole()), Err(WriteError::Unwritable(_))));
    // Not there.
    let gone = folder.path().join("gone.flac");
    assert!(inspect(&gone).is_err());
    assert!(matches!(write(&gone, &whole()), Err(WriteError::Failed(_))));
    // Named as what it is not: its bytes say what it is.
    let named = folder.path().join("named.mp3");
    fs::copy(fixture("tagged.flac"), &named).unwrap();
    assert_eq!(tags(&named).title, some("Old Title"));
    // A file cut short.
    let cut = folder.path().join("cut.flac");
    let bytes = fs::read(fixture("tagged.flac")).unwrap();
    fs::write(&cut, &bytes[..60]).unwrap();
    assert!(write(&cut, &whole()).is_err());
    assert_eq!(fs::read(&cut).unwrap(), &bytes[..60]);
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 3);
}

#[test]
fn a_tag_that_would_not_come_back_whole_is_not_written() {
    use lofty::id3::v2::{Frame, FrameId, Id3v2Tag, TextInformationFrame};

    // An ID3v2.3 tag with a frame only ID3v2.4 has, which is not written
    // into one.
    let (folder, path) = copy("tagged-v23.mp3");
    let mut file = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
    let read = lofty::mpeg::MpegFile::read_from(&mut file, Default::default()).unwrap();
    let mut tag: Id3v2Tag = read.id3v2().unwrap().clone();
    tag.insert(Frame::Text(TextInformationFrame::new(
        FrameId::Valid("TSOP".into()),
        lofty::TextEncoding::UTF16,
        "Artist, Old".to_owned(),
    )));
    let mut bytes = fs::read(&path).unwrap();
    // Written as ID3v2.4, then said to be ID3v2.3: its frames are laid
    // out alike while none is larger than 127 bytes.
    std::io::Seek::rewind(&mut file).unwrap();
    tag.save_to(&mut file, WriteOptions::default()).unwrap();
    drop(file);
    bytes.clear();
    bytes.extend(fs::read(&path).unwrap());
    assert_eq!(bytes[3], 4);
    bytes[3] = 3;
    fs::write(&path, &bytes).unwrap();

    let inspected = inspect(&path).unwrap();
    let refused = write(&path, &whole());

    match inspected.unwritable {
        Some(why) => {
            assert_eq!(refused, Err(WriteError::Unwritable(why)));
        }
        None => panic!("{:?}", inspected.tags),
    }
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(names(&folder), ["tagged-v23.mp3"]);
}

#[test]
fn an_edit_a_tag_cannot_say_is_refused() {
    let (_folder, path) = copy("tagged.m4a");
    let before = fs::read(&path).unwrap();
    for edit in [
        Edit {
            track_number: Change::Set(0),
            ..Edit::default()
        },
        Edit {
            disc_total: Change::Set(70_000),
            ..Edit::default()
        },
    ] {
        assert!(matches!(write(&path, &edit), Err(WriteError::Invalid(_))));
    }
    assert_eq!(fs::read(&path).unwrap(), before);

    // A month without a day is what ID3v2.3 has no frame for.
    let (_folder, path) = copy("tagged-v23.mp3");
    let edit = Edit {
        date: Change::Set(Date::parse("2019-11").unwrap()),
        ..Edit::default()
    };
    assert!(matches!(write(&path, &edit), Err(WriteError::Invalid(_))));
    let edit = Edit {
        date: Change::Set(Date::parse("2019").unwrap()),
        ..Edit::default()
    };
    assert_eq!(write(&path, &edit), Ok(Outcome::Written));
    assert_eq!(tags(&path).date, some("2019"));
}

#[test]
fn an_edit_of_nothing_touches_nothing() {
    let (_folder, path) = copy("tagged.flac");
    let before = fs::metadata(&path).unwrap().modified().unwrap();

    assert_eq!(write(&path, &Edit::default()), Ok(Outcome::Unchanged));
    // What it says already.
    let edit = Edit {
        title: text("Old Title"),
        track_number: Change::Set(3),
        date: Change::Set(Date::parse("2001-02-03").unwrap()),
        ..Edit::default()
    };
    assert_eq!(write(&path, &edit), Ok(Outcome::Unchanged));

    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
    assert_eq!(fs::read(&path).unwrap(), fs::read(fixture("tagged.flac")).unwrap());
}

#[test]
fn dates_are_a_year_a_month_of_one_or_a_day_of_one() {
    for text in ["2001", " 1999-12 ", "2024-02-29"] {
        let date = Date::parse(text).unwrap();
        assert_eq!(date.to_string(), text.trim());
    }
    for text in ["", "01", "20011", "2001-13", "2001-00", "2001-02-32", "2001-2", "2001-02-03-04", "0000", "year"] {
        assert_eq!(Date::parse(text), None, "{text}");
    }
    assert_eq!(Change::text("  "), Change::Clear);
    assert_eq!(Change::text(" a "), Change::Set("a".to_owned()));
}

