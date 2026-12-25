//! The writer against real files of every kind it writes: short tones made
//! with ffmpeg (`fixtures`), plain and tagged with what a player of years
//! leaves in a file.

use std::fs;
use std::path::{Path, PathBuf};

use lofty::aac::AacFile;
use lofty::config::{ParseOptions, WriteOptions};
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

fn write(path: &Path, edit: &Edit) -> Result<Outcome, WriteError> {
    write_with(path, edit, &Hooks::default())
}

fn write_with(path: &Path, edit: &Edit, hooks: &Hooks) -> Result<Outcome, WriteError> {
    super::write(path, edit, None, None, hooks).map(|(outcome, _)| outcome)
}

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
    loaded.snapshot().iter().map(formats::Said::to_string).collect()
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

const RECORDING: &str = "b1a9c0e9-d987-4042-ae91-78d6a3267d69";
const RELEASE: &str = "5f1d3b7c-1111-4222-8333-444455556666";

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
        recording_id: text(RECORDING),
        release_id: text(RELEASE),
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
        recording_id: some(RECORDING),
        release_id: some(RELEASE),
        cover: formats::pictures([cover("cover.png").data()]),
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
        assert_eq!(read.recording_id.as_deref(), Some(RECORDING), "{name}");
        assert_eq!(read.release_id.as_deref(), Some(RELEASE), "{name}");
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

/// The file at `path`, an MP3, with an ID3v2.3 tag of these frames by hand:
/// Lofty does not write every form others do.
fn give_id3v23(path: &Path, frames: &[(&str, Vec<u8>)]) {
    let mut bytes = Vec::new();
    for (id, held) in frames {
        bytes.extend(id.as_bytes());
        bytes.extend((held.len() as u32).to_be_bytes());
        bytes.extend([0, 0]);
        bytes.extend(held);
    }
    let size = bytes.len();
    let mut tag = b"ID3\x03\0\0".to_vec();
    tag.extend([21, 14, 7, 0].map(|by| (size >> by & 0x7F) as u8));
    tag.extend(bytes);
    let sound = fs::read(path).unwrap();
    let old = if sound.starts_with(b"ID3") { 10 + id3_size(&sound) } else { 0 };
    tag.extend(&sound[old..]);
    fs::write(path, tag).unwrap();
}

/// How long the ID3v2 tag that `bytes` start with says it is.
fn id3_size(bytes: &[u8]) -> usize {
    bytes[6..10].iter().fold(0, |size, &byte| size << 7 | usize::from(byte))
}

/// What a text frame holds that says `text` in Latin-1.
fn latin1(text: &str) -> Vec<u8> {
    [&[0], text.as_bytes()].concat()
}

/// The frames of the ID3v2.3 tag of the file at `path`, byte for byte.
fn raw_frames(path: &Path) -> Vec<(String, Vec<u8>)> {
    let bytes = fs::read(path).unwrap();
    assert_eq!(&bytes[..4], b"ID3\x03");
    let mut rest = &bytes[10..10 + id3_size(&bytes)];
    let mut frames = Vec::new();
    while rest.len() > 10 && rest[0] != 0 {
        let size = u32::from_be_bytes(rest[4..8].try_into().unwrap()) as usize;
        let id = String::from_utf8(rest[..4].to_vec()).unwrap();
        frames.push((id, rest[8..10 + size].to_vec()));
        rest = &rest[10 + size..];
    }
    frames
}

#[test]
fn an_id3v23_tag_keeps_every_other_frame_byte_for_byte_whatever_it_is_of() {
    let dates: [&[(&str, &str)]; 7] = [
        &[("TYER", "2001"), ("TDAT", "0302"), ("TIME", "0405")],
        // Those of ID3v2.4, alone and beside what they stand for.
        &[("TDRC", "2001")],
        &[("TDRC", "2001"), ("TDAT", "0302"), ("TIME", "0405")],
        &[("TYER", "2001"), ("TDRC", "2001"), ("TDAT", "0302")],
        &[("TDRC", "2001-02")],
        &[("TDRC", "2001-02-03T04")],
        &[("TDRC", "2001-02-03T04:05:06")],
    ];
    for date in dates {
        let (_folder, path) = copy("tone.mp3");
        let mut frames = vec![
            ("IPLS", latin1("producer\0Someone\0")),
            ("TPE2", latin1("Band")),
            ("COMM", b"\0eng\0kept comment".to_vec()),
            ("TORY", latin1("1999")),
            ("TIT2", latin1("Old Title")),
            ("COMM", b"\0engof\0another".to_vec()),
        ];
        frames.extend(date.iter().map(|(id, said)| (*id, latin1(said))));
        frames.extend([
            ("GEOB", b"\0text/plain\0a.txt\0an object\0held".to_vec()),
            ("TDOR", latin1("1999-12")),
            ("TCON", latin1("17\x0018")),
        ]);
        give_id3v23(&path, &frames);
        let filled = raw_frames(&path);
        assert_eq!(filled.len(), frames.len(), "{date:?}");
        let year = read_by_the_player(&path).year;

        for (edit, touched) in [
            (Edit { title: text("New Title"), ..Edit::default() }, "TIT2"),
            (Edit { album_artist: text("Di; Eve"), ..Edit::default() }, "TPE2"),
            (Edit { title: Change::Clear, ..Edit::default() }, "TIT2"),
        ] {
            let rest = |frames: Vec<(String, Vec<u8>)>| -> Vec<(String, Vec<u8>)> {
                frames.into_iter().filter(|(id, _)| id != touched).collect()
            };
            let before = rest(raw_frames(&path));
            assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{date:?}: {touched}");
            assert_eq!(rest(raw_frames(&path)), before, "{date:?}: {touched}");
            assert_eq!(read_by_the_player(&path).year, year, "{date:?}: {touched}");
        }
        // A date that is edited is all of the date there is.
        let edit = Edit {
            date: Change::Set(Date::parse("2019-11-08").unwrap()),
            ..Edit::default()
        };
        assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{date:?}");
        assert_eq!(tags(&path).date, some("2019-11-08"), "{date:?}");
        assert_eq!(read_by_the_player(&path).year, Some(2019), "{date:?}");
        let ids: Vec<String> = raw_frames(&path).into_iter().map(|(id, _)| id).collect();
        let dated = ids.iter().filter(|id| ["TYER", "TDAT", "TDRC", "TIME"].contains(&id.as_str()));
        assert_eq!(dated.collect::<Vec<_>>(), ["TYER", "TDAT"], "{date:?}");
    }
}

#[test]
fn genres_of_every_form_in_an_id3v23_tag_are_left_as_they_are_by_another_edit() {
    for (genre, shown) in [
        ("Electronic\0Ambient", Some("Electronic; Ambient")),
        ("17\x0018", Some("Rock; Techno")),
        ("Rock\0(18)", None),
        ("(17)\0(18)", None),
        ("(17)(18)", Some("Rock; Techno")),
        ("(17)", Some("Rock")),
        ("17", Some("Rock")),
        ("Drone", Some("Drone")),
    ] {
        let (_folder, path) = copy("tone.mp3");
        give_id3v23(&path, &[("TCON", latin1(genre)), ("TIT2", latin1("Old Title"))]);
        let before = read_by_the_player(&path).genre;
        assert!(shown.is_none() || before.as_deref() == shown, "{genre:?}: {before:?}");

        for title in ["New Title", "Newer Title"] {
            let edit = Edit {
                title: text(title),
                ..Edit::default()
            };
            assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{genre:?}");
            assert_eq!(read_by_the_player(&path).genre, before, "{genre:?}");
            assert_eq!(tags(&path).title, some(title), "{genre:?}");
            // The frame itself, name and size and all.
            let mut frame = b"TCON".to_vec();
            frame.extend((genre.len() as u32 + 1).to_be_bytes());
            frame.extend([0, 0, 0]);
            frame.extend(genre.as_bytes());
            let bytes = fs::read(&path).unwrap();
            assert!(bytes.windows(frame.len()).any(|bytes| bytes == frame), "{genre:?}");
        }
    }
}

#[test]
fn a_genre_frame_of_a_group_stays_in_it() {
    let (_folder, path) = copy("tone.mp3");
    // The byte that says the group comes before what the frame holds.
    let held = [&[7], latin1("Rock\0(18)").as_slice()].concat();
    give_id3v23(&path, &[("TCON", held), ("TIT2", latin1("Old Title"))]);
    let mut bytes = fs::read(&path).unwrap();
    let flags = bytes.windows(4).position(|bytes| bytes == b"TCON").unwrap() + 9;
    bytes[flags] = 0x20;
    fs::write(&path, bytes).unwrap();
    let genre = raw_frames(&path).remove(0);

    let edit = Edit {
        title: text("New Title"),
        ..Edit::default()
    };
    assert_eq!(write(&path, &edit), Ok(Outcome::Written));
    assert_eq!(raw_frames(&path)[0], genre);
}

#[test]
fn the_order_of_values_is_saved_when_it_alone_changes() {
    for name in PLAIN.iter().chain(&TAGGED) {
        let (_folder, path) = copy(name);
        for artists in ["Ann; Bo; Cy", "Bo; Ann; Cy"] {
            let edit = Edit {
                artist: text(artists),
                album_artist: text(artists),
                ..Edit::default()
            };
            assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{name}: {artists}");
            assert_eq!(tags(&path).artist, some(artists), "{name}");
            let read = read_by_the_player(&path);
            assert_eq!(read.artist, some(artists), "{name}");
            let first = if *name == "tagged-v23.mp3" { artists } else { &artists[..2] };
            assert!(read.album_artist.unwrap().starts_with(first), "{name}");
        }
    }
}

/// Everything in the tags of the file at `path` in the order it is there:
/// what each goes by, and all it says.
fn in_order(path: &Path) -> Vec<(String, String)> {
    use lofty::flac::FlacFile;
    use lofty::id3::v2::{Frame, Id3v2Tag};
    use lofty::ogg::{OggPictureStorage, OpusFile, VorbisComments, VorbisFile};
    use lofty::picture::{Picture, PictureInformation};

    let mut file = fs::File::open(path).unwrap();
    let hash = |data: &[u8]| format!("{} bytes {:?}", data.len(), &data[data.len() - 8..]);
    let pictures = |pictures: &[(Picture, PictureInformation)]| -> Vec<(String, String)> {
        let said = |picture: &Picture| format!("{picture:?} {}", hash(picture.data()));
        pictures.iter().map(|(picture, _)| ("picture".to_owned(), said(picture))).collect()
    };
    let comments = |comments: &VorbisComments| -> Vec<(String, String)> {
        let items = comments.items();
        let items = items.map(|(key, value)| (key.to_ascii_uppercase(), value.to_owned()));
        items.chain(pictures(comments.pictures())).collect()
    };
    let frames = |tag: Option<&Id3v2Tag>| -> Vec<(String, String)> {
        let frames = tag.into_iter().flatten();
        let named = frames.map(|frame| match frame {
            Frame::Picture(_) => ("picture".to_owned(), formats::frame_said(frame)),
            frame => (frame.id_str().to_owned(), formats::frame_said(frame)),
        });
        named.collect()
    };
    match path.extension().unwrap().to_str().unwrap() {
        "flac" => {
            let read = FlacFile::read_from(&mut file, Default::default()).unwrap();
            let mut all = comments(read.vorbis_comments().unwrap());
            all.extend(pictures(read.pictures()));
            all
        }
        "ogg" => {
            comments(VorbisFile::read_from(&mut file, Default::default()).unwrap().vorbis_comments())
        }
        "opus" => {
            comments(OpusFile::read_from(&mut file, Default::default()).unwrap().vorbis_comments())
        }
        "m4a" => {
            let read = lofty::mp4::Mp4File::read_from(&mut file, Default::default()).unwrap();
            let mut all = Vec::new();
            for atom in read.ilst().unwrap() {
                for data in atom.data() {
                    all.push(match data {
                        AtomData::Picture(picture) => {
                            ("picture".to_owned(), format!("{picture:?} {}", hash(picture.data())))
                        }
                        data => (format!("{:?}", atom.ident()), format!("{data:?}")),
                    });
                }
            }
            all
        }
        "mp3" => {
            // Converting, Lofty moves the first frame.
            let as_written = ParseOptions::new().implicit_conversions(false);
            frames(lofty::mpeg::MpegFile::read_from(&mut file, as_written).unwrap().id3v2())
        }
        "wav" => {
            let read = lofty::iff::wav::WavFile::read_from(&mut file, Default::default());
            frames(read.unwrap().id3v2())
        }
        "aiff" => {
            let read = lofty::iff::aiff::AiffFile::read_from(&mut file, Default::default());
            frames(read.unwrap().id3v2())
        }
        "aac" => frames(AacFile::read_from(&mut file, Default::default()).unwrap().id3v2()),
        other => panic!("{other}"),
    }
}

/// Fills the tags of the file at `path` with what this player knows
/// nothing of, some of it several times: before, between and after the
/// fields it does know, which are there with several values, the first
/// of them first of all. Its pictures are three, none marked as the front.
fn fill(path: &Path) {
    use lofty::flac::FlacFile;
    use lofty::id3::v2::{
        AttachedPictureFrame, BinaryFrame, CommentFrame, ExtendedTextFrame, ExtendedUrlFrame, Frame,
        FrameId, Id3v2Tag, PopularimeterFrame, PrivateFrame, TextInformationFrame, UniqueFileIdentifierFrame,
    };
    use lofty::ogg::{OggPictureStorage, OpusFile, VorbisComments, VorbisFile};
    use lofty::picture::{MimeType, Picture, PictureInformation, PictureType};
    use lofty::TextEncoding;

    let picture = |at: u8| {
        let kinds = [PictureType::Artist, PictureType::Media, PictureType::CoverBack];
        let mut data = cover("cover.png").data().to_vec();
        data.extend([at; 8]);
        let said = Some(format!("picture {at}"));
        Picture::new_unchecked(kinds[usize::from(at)], Some(MimeType::Png), said, data)
    };
    const FIELDS: [(&str, &str, &str); 14] = [
        ("ALBUMARTIST", "TPE2", "Band"),
        ("ALBUMARTIST", "TPE2", "Orchestra"),
        ("X-FIRST", "", "unknown 1"),
        ("COMPOSER", "TCOM", "Writer"),
        ("X-TWICE", "", "unknown 2"),
        ("COMPOSER", "TCOM", "Arranger"),
        ("ARTIST", "TPE1", "Ann"),
        ("X-TWICE", "", "unknown 3"),
        ("ARTIST", "TPE1", "Bo"),
        ("GENRE", "TCON", "Drone"),
        ("GENRE", "TCON", "Ambient"),
        ("X-LAST", "", "unknown 4"),
        ("ALBUM", "TALB", "Old Album"),
        ("TITLE", "TIT2", "Old Title"),
    ];
    let comment = |comments: &mut VorbisComments| {
        let known: Vec<(String, String)> = comments.take_items().collect();
        for (key, _, value) in FIELDS {
            comments.push(key.to_owned(), value.to_owned());
        }
        for (key, value) in known {
            if !FIELDS.iter().any(|(field, ..)| field.eq_ignore_ascii_case(&key)) {
                comments.push(key, value);
            }
        }
        comments.push("Mood".to_owned(), "kept mood".to_owned());
    };
    let tag_of = |had: Option<&Id3v2Tag>| {
        let had = had.cloned().unwrap_or_default();
        let older = had.original_version() == lofty::id3::v2::Id3v2Version::V3;
        let encoding = if older { TextEncoding::UTF16 } else { TextEncoding::UTF8 };
        let frames: Vec<Frame<'static>> = (&had).into_iter().cloned().collect();
        let mut tag = had;
        tag.retain(|_| false);
        for (key, id, value) in FIELDS {
            let frame = if id.is_empty() {
                let said = value.to_owned();
                Frame::UserText(ExtendedTextFrame::new(encoding, format!("{key} {value}"), said))
            } else {
                let values = FIELDS.iter().filter(|(other, ..)| *other == key);
                let values: Vec<&str> = values.map(|&(_, _, value)| value).collect();
                if values[0] != value {
                    continue;
                }
                let between = if older { "; " } else { "\0" };
                let id = FrameId::Valid(id.into());
                Frame::Text(TextInformationFrame::new(id, encoding, values.join(between)))
            };
            tag.insert(frame);
        }
        for frame in frames {
            if !matches!(frame, Frame::Picture(_)) && tag.get(frame.id()).is_none()
                || matches!(frame, Frame::UserText(_))
            {
                tag.insert(frame);
            }
        }
        for frame in [
            Frame::Private(PrivateFrame::new("owner".to_owned(), vec![1, 2, 3])),
            Frame::UniqueFileIdentifier(UniqueFileIdentifierFrame::new(
                "https://example.org".to_owned(),
                vec![4, 5, 6],
            )),
            Frame::Popularimeter(PopularimeterFrame::new("someone".to_owned(), 196, 7)),
            Frame::Comment(CommentFrame::new(encoding, *b"eng", "one".to_owned(), "c 1".to_owned())),
            Frame::Comment(CommentFrame::new(encoding, *b"eng", "two".to_owned(), "c 2".to_owned())),
            Frame::Binary(BinaryFrame::new(
                FrameId::Valid("GEOB".into()),
                b"\0text/plain\0a.txt\0an object\0held".to_vec(),
            )),
            Frame::UserUrl(ExtendedUrlFrame::new(
                TextEncoding::Latin1,
                "shop".to_owned(),
                "https://example.org/a".to_owned(),
            )),
        ] {
            tag.insert(frame);
        }
        for at in 0..3 {
            tag.insert(Frame::Picture(AttachedPictureFrame::new(TextEncoding::Latin1, picture(at))));
        }
        (tag, older)
    };
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
    let options = WriteOptions::default();
    let rewind = |file: &mut fs::File| std::io::Seek::rewind(file).unwrap();
    let information = PictureInformation::default();
    match path.extension().unwrap().to_str().unwrap() {
        "flac" => {
            let mut read = FlacFile::read_from(&mut file, Default::default()).unwrap();
            comment(read.vorbis_comments_mut().unwrap());
            read.vorbis_comments_mut().unwrap().remove_pictures();
            read.remove_pictures();
            for at in 0..3 {
                read.set_picture(usize::MAX, picture(at), information);
            }
            rewind(&mut file);
            read.save_to(&mut file, options).unwrap();
        }
        "ogg" => {
            let mut read = VorbisFile::read_from(&mut file, Default::default()).unwrap();
            comment(read.vorbis_comments_mut());
            read.vorbis_comments_mut().remove_pictures();
            for at in 0..3 {
                read.vorbis_comments_mut().set_picture(usize::MAX, picture(at), information);
            }
            rewind(&mut file);
            read.save_to(&mut file, options).unwrap();
        }
        "opus" => {
            let mut read = OpusFile::read_from(&mut file, Default::default()).unwrap();
            comment(read.vorbis_comments_mut());
            read.vorbis_comments_mut().remove_pictures();
            for at in 0..3 {
                read.vorbis_comments_mut().set_picture(usize::MAX, picture(at), information);
            }
            rewind(&mut file);
            read.save_to(&mut file, options).unwrap();
        }
        "m4a" => {
            let mut read = lofty::mp4::Mp4File::read_from(&mut file, Default::default()).unwrap();
            let ilst = read.ilst_mut().unwrap();
            let known: Vec<Atom<'static>> = (&*ilst).into_iter().cloned().collect();
            ilst.retain(|_| false);
            let codes = [("TPE2", *b"aART"), ("TPE1", *b"\xa9ART"), ("TCOM", *b"\xa9wrt"),
                ("TCON", *b"\xa9gen"), ("TALB", *b"\xa9alb"), ("TIT2", *b"\xa9nam")];
            for (key, id, value) in FIELDS {
                let ident = match codes.iter().find(|(code, _)| *code == id) {
                    Some((_, code)) => AtomIdent::Fourcc(*code),
                    None => AtomIdent::Freeform { mean: "org.example".into(), name: key.into() },
                };
                // A second value joins the first.
                ilst.insert(Atom::new(ident, AtomData::UTF8(value.to_owned())));
            }
            // Another program's own, not the one the player reads.
            let ident = AtomIdent::Freeform { mean: "org.example".into(), name: "ARTISTS".into() };
            ilst.insert(Atom::new(ident, AtomData::UTF8("kept artists".to_owned())));
            for atom in known {
                if ilst.get(atom.ident()).is_none()
                    && !matches!(atom.data().next(), Some(AtomData::Picture(_)))
                {
                    ilst.insert(atom);
                }
            }
            for at in 0..3 {
                ilst.insert_picture(picture(at));
            }
            rewind(&mut file);
            read.save_to(&mut file, options).unwrap();
        }
        kind => {
            let (tag, older) = match kind {
                "mp3" => {
                    let read = lofty::mpeg::MpegFile::read_from(&mut file, Default::default());
                    tag_of(read.unwrap().id3v2())
                }
                "aiff" => {
                    let read = lofty::iff::aiff::AiffFile::read_from(&mut file, Default::default());
                    tag_of(read.unwrap().id3v2())
                }
                "wav" | "aac" => tag_of(None),
                other => panic!("{other}"),
            };
            rewind(&mut file);
            let mut options = options;
            tag.save_to(&mut file, options.use_id3v23(older)).unwrap();
        }
    }
}

#[test]
fn an_edit_of_one_field_leaves_everything_else_as_it_was_and_where_it_was() {
    let set = |change: fn(&mut Edit)| {
        let mut edit = Edit::default();
        change(&mut edit);
        edit
    };
    // Each edit, and what it may touch in any of the forms.
    let edits: [(Edit, &[&str]); 12] = [
        (set(|edit| edit.title = text("New Title")), &["TITLE", "TIT2", "\u{a9}nam"]),
        (set(|edit| edit.artist = text("Cy; Di")), &["ARTIST", "TPE1", "\u{a9}ART"]),
        (set(|edit| edit.album = text("New Album")), &["ALBUM", "TALB", "\u{a9}alb"]),
        (set(|edit| edit.title = Change::Clear), &["TITLE", "TIT2", "\u{a9}nam"]),
        (set(|edit| edit.genre = text("Rock; Pop")), &["GENRE", "TCON", "\u{a9}gen"]),
        (set(|edit| edit.composer = text("Eve")), &["COMPOSER", "TCOM", "\u{a9}wrt"]),
        (
            set(|edit| edit.date = Change::Set(Date::parse("2011-01-02").unwrap())),
            &["DATE", "YEAR", "TDRC", "TYER", "TDAT", "\u{a9}day"],
        ),
        (
            set(|edit| edit.track_number = Change::Set(9)),
            &["TRACKNUMBER", "TRACKTOTAL", "TOTALTRACKS", "TRCK", "trkn"],
        ),
        (
            set(|edit| edit.disc_total = Change::Set(9)),
            &["DISCNUMBER", "DISCTOTAL", "TOTALDISCS", "TPOS", "disk"],
        ),
        (set(|edit| edit.title = text("Newer Title")), &["TITLE", "TIT2", "\u{a9}nam"]),
        (set(|edit| edit.album_artist = text("Fay")), &["ALBUMARTIST", "TPE2", "aART"]),
        (set(|edit| edit.artist = Change::Clear), &["ARTIST", "TPE1", "\u{a9}ART"]),
    ];
    for name in PLAIN.iter().chain(&TAGGED) {
        let (_folder, path) = copy(name);
        if PLAIN.contains(name) && *name != "tone.aac" {
            // The tags of the others are filled below; a plain file needs
            // some to fill.
            write(&path, &whole()).unwrap();
        }
        fill(&path);
        let filled = in_order(&path);
        assert!(filled.iter().filter(|(_, said)| said.contains("unknown")).count() >= 4, "{name}");
        assert_eq!(filled.iter().filter(|(key, _)| key == "picture").count(), 3, "{name}");

        for (edit, touched) in &edits {
            // An atom goes by its code as bytes.
            let is_touched = |key: &str| {
                touched.iter().any(|field| {
                    let code: Vec<u8> = field.chars().map(|letter| letter as u8).collect();
                    key == *field
                        || <[u8; 4]>::try_from(code)
                            .is_ok_and(|code| key == format!("{:?}", AtomIdent::Fourcc(code)))
                })
            };
            let rest = |all: Vec<(String, String)>| -> Vec<(String, String)> {
                all.into_iter().filter(|(key, _)| !is_touched(key)).collect()
            };
            let before = rest(in_order(&path));
            assert_eq!(write(&path, edit), Ok(Outcome::Written), "{name}: {touched:?}");
            assert_eq!(rest(in_order(&path)), before, "{name}: {touched:?}");
        }

        // A cover takes the place of the one shown, the first here, and
        // leaves the others in their order.
        let others = |all: Vec<(String, String)>| -> Vec<(String, String)> {
            all.into_iter().filter(|(_, said)| !said.contains("CoverFront")).collect()
        };
        let mut before = in_order(&path);
        let shown = before.iter().position(|(key, _)| key == "picture").unwrap();
        before.remove(shown);
        let new = cover("cover.jpg");
        let edit = Edit {
            cover: Change::Set(new.clone()),
            ..Edit::default()
        };
        assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{name}");
        let mut after = others(in_order(&path));
        if name.ends_with("m4a") {
            // An M4A picture does not say what it is of.
            let first = after.iter().position(|(key, _)| key == "picture").unwrap();
            after.remove(first);
        }
        // An M4A has its pictures in one atom, which goes last with them.
        after.sort_by_key(|(key, _)| key == "picture");
        before.sort_by_key(|(key, _)| key == "picture");
        assert_eq!(after, before, "{name}");
        let shown = crate::library::artwork::load_embedded_picture(&path).unwrap();
        assert_eq!(shown.as_deref(), Some(new.data()), "{name}");
    }
}

#[test]
fn an_mp3_with_only_an_ape_tag_keeps_its_year_however_that_is_written() {
    use lofty::ape::{ApeItem, ApeTag};
    use lofty::tag::ItemValue;

    for (year, date) in [
        ("1983", "1983"),
        ("1983-01-02", "1983-01-02"),
        ("1983-01", "1983-01"),
        ("1983/01/02", "1983"),
        ("19830102", "1983"),
    ] {
        let (_folder, path) = copy("tone.mp3");
        let mut tag = ApeTag::default();
        tag.insert(ApeItem::new("Year".to_owned(), ItemValue::Text(year.to_owned())).unwrap());
        let mut file = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        tag.save_to(&mut file, WriteOptions::default()).unwrap();
        drop(file);
        assert_eq!(read_by_the_player(&path).year, Some(1983), "{year}");

        let edit = Edit {
            title: text("New Title"),
            ..Edit::default()
        };
        assert_eq!(write(&path, &edit), Ok(Outcome::Written), "{year}");
        assert_eq!(read_by_the_player(&path).year, Some(1983), "{year}");
        assert_eq!(tags(&path).date, some(date), "{year}");
    }
}

#[test]
fn an_mp3_with_only_an_ape_tag_shows_all_it_did_after_its_first_edit() {
    use lofty::ape::{ApeItem, ApeTag};
    use lofty::tag::ItemValue;

    let (_folder, path) = copy("tone.mp3");
    let mut tag = ApeTag::default();
    for (key, said) in [
        ("Title", "Old Title"),
        ("Artist", "Ann\0Bo"),
        ("Album", "Old Album"),
        ("Album Artist", "Band"),
        ("Genre", "Drone\0Ambient"),
        ("Composer", "Writer"),
        ("Year", "2001-02-03"),
        ("Track", "3/12"),
        ("Disc", "1/2"),
        ("ISRC", "USRC17607839"),
        ("REPLAYGAIN_TRACK_GAIN", "-6.50 dB"),
        ("MUSICBRAINZ_ALBUMID", "0f2a1c3e-aaaa-bbbb-cccc-1234567890ab"),
        ("Compilation", "1"),
    ] {
        tag.insert(ApeItem::new(key.to_owned(), ItemValue::Text(said.to_owned())).unwrap());
    }
    let mut file = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
    tag.save_to(&mut file, WriteOptions::default()).unwrap();
    drop(file);
    let before = read_by_the_player(&path);
    assert_eq!(before.artist, some("Ann; Bo"));
    assert_eq!((before.year, before.track_total), (Some(2001), Some(12)));
    // The editor shows what the player does.
    assert_eq!(tags(&path).artist, some("Ann; Bo"));
    assert_eq!(tags(&path).date, some("2001-02-03"));

    let edit = Edit {
        title: text("New Title"),
        ..Edit::default()
    };
    assert_eq!(write(&path, &edit), Ok(Outcome::Written));

    let after = read_by_the_player(&path);
    assert_eq!(after.title, "New Title");
    let bitrate_kbps = after.bitrate_kbps;
    assert_eq!(after, crate::library::track::Metadata {
        title: "New Title".to_owned(),
        bitrate_kbps,
        ..before
    });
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

    let found = scanner::scan(folder.path(), folder.path(), &mut |_: &Path, _, _| false).unwrap();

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
    assert!(matches!(write(&gone, &whole()), Err(WriteError::Gone)));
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


/// What the file at `path` holds, sound aside, each in its place.
fn all_of(path: &Path) -> (Vec<String>, Vec<(String, String)>) {
    // A file with no tag of its form has nothing to be in order.
    let none = everything(path).iter().all(|line| !line.contains('='))
        && fs::read(path).is_ok_and(|bytes| !bytes.starts_with(b"ID3"));
    (everything(path), if none { Vec::new() } else { in_order(path) })
}

#[test]
fn what_an_edit_changed_is_taken_back_to_exactly_what_was_there() {
    let edits = [
        whole(),
        Edit {
            title: Change::Clear,
            artist: text("Cy; Di"),
            genre: Change::Clear,
            date: Change::Clear,
            recording_id: Change::Clear,
            cover: Change::Clear,
            ..Edit::default()
        },
        Edit {
            artist: Change::Clear,
            album_artist: text("Fay"),
            composer: text("Eve"),
            date: Change::Set(Date::parse("2011-01-02").unwrap()),
            track_number: Change::Set(9),
            disc_total: Change::Clear,
            release_id: text(RELEASE),
            cover: Change::Set(cover("cover.jpg")),
            ..Edit::default()
        },
    ];
    let filled = TAGGED.iter().map(|name| (name, true));
    for (name, filled) in PLAIN.iter().chain(&TAGGED).map(|name| (name, false)).chain(filled) {
        let (folder, path) = copy(name);
        if filled {
            fill(&path);
        }
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        let (sound, before) = (fs::read(&path).unwrap(), all_of(&path));
        let read = read_by_the_player(&path);

        // All in one batch, taken back one after another.
        let kept = tempdir().unwrap();
        let mut undo = Undo::new(kept.path().to_owned());
        for edit in &edits {
            assert_eq!(undo.write(1, &path, edit, None), Ok(Outcome::Written), "{name}");
        }
        assert!(undo.is_offered(), "{name}");
        assert_ne!(everything(&path), before.0, "{name}");
        while let Some((track, kept)) = undo.next() {
            assert!(kept.changes_cover());
            assert_eq!(undo.take_back(track, &path, &kept), Ok(()), "{name}, {filled}");
        }

        assert_eq!(all_of(&path), before, "{name}, {filled}");
        assert_eq!(read_by_the_player(&path), read, "{name}, {filled}");
        assert!(sounds_as(&sound, &path), "{name}");
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), old, "{name}");
        assert_eq!(names(&folder), [name.to_string()], "{name}");
    }
}

#[test]
fn a_file_that_had_no_tag_has_none_again() {
    let mut tried = Vec::new();
    for (name, tag) in [
        ("tone.mp3", &b"ID3"[..]),
        ("tone.aac", b"ID3"),
        ("tone.aiff", b"ID3 "),
        ("tone.m4a", b"ilst"),
    ] {
        let (_folder, path) = copy(name);
        let has = |path: &Path| {
            let bytes = fs::read(path).unwrap();
            bytes.windows(tag.len()).any(|bytes| bytes == tag)
        };
        if has(&path) {
            // This one has a tag of its encoder's.
            continue;
        }
        let kept = tempdir().unwrap();
        let mut undo = Undo::new(kept.path().to_owned());
        assert_eq!(undo.write(1, &path, &whole(), None), Ok(Outcome::Written), "{name}");
        assert!(has(&path), "{name}");
        let (track, kept) = undo.next().unwrap();
        assert_eq!(undo.take_back(track, &path, &kept), Ok(()), "{name}");
        assert!(!has(&path), "{name}");
        tried.push(name);
    }
    assert!(tried.len() >= 2, "{tried:?}");
}

#[test]
fn an_id3v23_tag_is_taken_back_byte_for_byte() {
    let (_folder, path) = copy("tone.mp3");
    give_id3v23(
        &path,
        &[
            ("TCON", latin1("17\x0018")),
            ("TPE1", latin1("Björk feat. Thom".replace('ö', "o").as_str())),
            ("TXXX", latin1("ARTISTS\0Bjork/Thom")),
            ("TDRC", latin1("2001-02")),
            ("IPLS", latin1("producer\0Someone\0")),
            ("TIT2", latin1("Old Title")),
        ],
    );
    let before = raw_frames(&path);
    assert_eq!(before.len(), 6);
    let kept = tempdir().unwrap();
    let mut undo = Undo::new(kept.path().to_owned());
    assert_eq!(undo.write(1, &path, &whole(), None), Ok(Outcome::Written));
    assert!(!raw_frames(&path).iter().any(|(id, _)| id == "TDRC"));
    let (track, kept) = undo.next().unwrap();
    assert_eq!(undo.take_back(track, &path, &kept), Ok(()));
    assert_eq!(raw_frames(&path), before);
}

#[test]
fn a_file_that_changed_since_its_save_is_left_as_it_is() {
    let (_folder, path) = copy("tagged.flac");
    let kept = tempdir().unwrap();
    let edit = |title: &str| Edit {
        title: text(title),
        ..Edit::default()
    };
    let refused = || Err(WriteError::Changed);

    // Its tags are others.
    let mut undo = Undo::new(kept.path().to_owned());
    undo.write(1, &path, &edit("New Title"), None).unwrap();
    write(&path, &edit("Newer Title")).unwrap();
    let now = fs::read(&path).unwrap();
    let (track, taken) = undo.next().unwrap();
    assert_eq!(undo.take_back(track, &path, &taken), refused());
    assert_eq!(fs::read(&path).unwrap(), now);

    // It says the same, and is another file all the same.
    let mut undo = Undo::new(kept.path().to_owned());
    undo.write(1, &path, &edit("Newest Title"), None).unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
    let now = fs::read(&path).unwrap();
    let (track, taken) = undo.next().unwrap();
    assert_eq!(undo.take_back(track, &path, &taken), refused());
    assert_eq!(fs::read(&path).unwrap(), now);
}

#[test]
fn an_edit_whose_covers_cannot_be_kept_is_written_and_not_offered_to_be_taken_back() {
    let (_folder, path) = copy("tagged.flac");
    let covered = Edit {
        cover: Change::Set(cover("cover.jpg")),
        ..Edit::default()
    };
    write(&path, &covered).unwrap();
    let mut undo = Undo::new(PathBuf::from("/nowhere/at/all"));
    assert_eq!(undo.write(1, &path, &whole(), None), Ok(Outcome::Written));
    assert_eq!(tags(&path), whole_tags());
    assert!(!undo.is_offered());
}

#[test]
fn a_musicbrainz_id_takes_the_place_of_its_own_and_of_no_other() {
    use lofty::id3::v2::{Frame, UniqueFileIdentifierFrame};
    use lofty::mpeg::MpegFile;

    let release_track = "MUSICBRAINZ_RELEASETRACKID";
    let ids = Edit {
        recording_id: text(RECORDING),
        release_id: text(RELEASE),
        ..Edit::default()
    };
    let (_folder, path) = copy("tagged.flac");
    let mut file = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
    let mut read = lofty::flac::FlacFile::read_from(&mut file, Default::default()).unwrap();
    let comments = read.vorbis_comments_mut().unwrap();
    comments.push(release_track.to_owned(), "another id".to_owned());
    comments.push("musicbrainz_trackid".to_owned(), "one".to_owned());
    comments.push("MUSICBRAINZ_TRACKID".to_owned(), "two".to_owned());
    std::io::Seek::rewind(&mut file).unwrap();
    read.save_to(&mut file, WriteOptions::default()).unwrap();
    drop(file);
    assert_eq!(write(&path, &ids), Ok(Outcome::Written));
    let said = in_order(&path);
    let named = |name: &str| said.iter().filter(|(key, _)| key.eq_ignore_ascii_case(name)).count();
    assert_eq!((named("MUSICBRAINZ_TRACKID"), named(release_track)), (1, 1));
    assert_eq!(read_by_the_player(&path).recording_id.as_deref(), Some(RECORDING));

    for name in ["tagged-v23.mp3", "tagged-v24.mp3"] {
        let (_folder, path) = copy(name);
        let mut file = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        let mut tag = MpegFile::read_from(&mut file, Default::default()).unwrap().id3v2().unwrap().clone();
        for owner in ["http://example.org", "http://musicbrainz.org"] {
            tag.insert(Frame::UniqueFileIdentifier(UniqueFileIdentifierFrame::new(
                owner.to_owned(),
                b"an id".to_vec(),
            )));
        }
        std::io::Seek::rewind(&mut file).unwrap();
        let older = tag.original_version() == lofty::id3::v2::Id3v2Version::V3;
        tag.save_to(&mut file, WriteOptions::default().use_id3v23(older)).unwrap();
        drop(file);
        assert_eq!(write(&path, &ids), Ok(Outcome::Written), "{name}");
        let said = everything(&path);
        assert!(said.iter().any(|line| line.starts_with("UFID http://example.org#1")), "{name}");
        assert_eq!(said.iter().filter(|line| line.starts_with("UFID")).count(), 2, "{name}");
        let read = read_by_the_player(&path);
        assert_eq!(read.recording_id.as_deref(), Some(RECORDING), "{name}");
        assert_eq!(read.release_id.as_deref(), Some(RELEASE), "{name}");
    }
}

#[test]
fn an_edit_that_emptied_a_tag_is_taken_back_with_the_tag_as_it_was() {
    use lofty::flac::FlacFile;
    use lofty::id3::v2::{Frame, FrameId, Id3v2Tag, TextInformationFrame};
    use lofty::iff::aiff::AiffFile;
    use lofty::mp4::{Ilst, Mp4File};
    use lofty::ogg::{OpusFile, VorbisComments, VorbisFile};
    use std::io::Seek as _;

    // A title is all each of them has.
    let alone = |comments: &mut VorbisComments| {
        let _ = comments.take_items();
        comments.push("title".to_owned(), "Only Title".to_owned());
        comments.set_vendor("What made it".to_owned());
    };
    let options = WriteOptions::default();
    for name in ["old.mp3", "tone.mp3", "tone.aac", "tone.aiff", "tone.flac", "tone.ogg", "tone.opus", "tone.m4a"]
    {
        let (_folder, path) = copy(if name == "old.mp3" { "tone.mp3" } else { name });
        if name == "old.mp3" {
            give_id3v23(&path, &[("TIT2", latin1("Only Title"))]);
        } else {
            let mut file = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
            let read = ParseOptions::new();
            let mut tag = Id3v2Tag::default();
            tag.insert(Frame::Text(TextInformationFrame::new(
                FrameId::Valid("TIT2".into()),
                lofty::TextEncoding::UTF8,
                "Only Title".to_owned(),
            )));
            match name {
                "tone.flac" => {
                    let mut flac = FlacFile::read_from(&mut file, read).unwrap();
                    if flac.vorbis_comments().is_none() {
                        flac.set_vorbis_comments(VorbisComments::default());
                    }
                    alone(flac.vorbis_comments_mut().unwrap());
                    file.rewind().unwrap();
                    flac.save_to(&mut file, options).unwrap();
                }
                "tone.ogg" => {
                    let mut ogg = VorbisFile::read_from(&mut file, read).unwrap();
                    alone(ogg.vorbis_comments_mut());
                    file.rewind().unwrap();
                    ogg.save_to(&mut file, options).unwrap();
                }
                "tone.opus" => {
                    let mut opus = OpusFile::read_from(&mut file, read).unwrap();
                    alone(opus.vorbis_comments_mut());
                    file.rewind().unwrap();
                    opus.save_to(&mut file, options).unwrap();
                }
                "tone.m4a" => {
                    let mut ilst = Ilst::default();
                    let title = AtomIdent::Fourcc(*b"\xa9nam");
                    ilst.insert(Atom::new(title, AtomData::UTF8("Only Title".to_owned())));
                    ilst.save_to(&mut file, options).unwrap();
                    file.rewind().unwrap();
                    let read = Mp4File::read_from(&mut file, read).unwrap();
                    assert_eq!(read.ilst().unwrap().into_iter().count(), 1);
                }
                _ => tag.save_to(&mut file, options).unwrap(),
            }
            if name == "tone.aiff" {
                file.rewind().unwrap();
                let read = AiffFile::read_from(&mut file, read).unwrap();
                assert_eq!(read.id3v2().unwrap().into_iter().count(), 1);
            }
        }
        let before = (everything(&path), in_order(&path));
        assert_eq!(before.1.len(), 1, "{name}");
        let read = read_by_the_player(&path);
        assert_eq!(read.title, "Only Title", "{name}");

        let kept = tempdir().unwrap();
        let mut undo = Undo::new(kept.path().to_owned());
        let edit = Edit {
            title: Change::Clear,
            ..Edit::default()
        };
        assert_eq!(undo.write(1, &path, &edit, None), Ok(Outcome::Written), "{name}");
        assert_eq!(tags(&path), Tags::default(), "{name}");
        let (track, kept) = undo.next().unwrap();
        assert_eq!(undo.take_back(track, &path, &kept), Ok(()), "{name}");
        assert_eq!((everything(&path), in_order(&path)), before, "{name}");
        assert_eq!(read_by_the_player(&path), read, "{name}");
    }

    // The year of an ID3v2.3 tag is one only in such a tag.
    let (_folder, path) = copy("tone.mp3");
    give_id3v23(&path, &[("TYER", latin1("1999")), ("TDAT", latin1("0302"))]);
    let before = raw_frames(&path);
    assert_eq!(read_by_the_player(&path).year, Some(1999));
    let kept = tempdir().unwrap();
    let mut undo = Undo::new(kept.path().to_owned());
    let edit = Edit {
        date: Change::Clear,
        ..Edit::default()
    };
    assert_eq!(undo.write(1, &path, &edit, None), Ok(Outcome::Written));
    assert_eq!(read_by_the_player(&path).year, None);
    let (track, kept) = undo.next().unwrap();
    assert_eq!(undo.take_back(track, &path, &kept), Ok(()));
    assert_eq!(raw_frames(&path), before);
    assert_eq!(read_by_the_player(&path).year, Some(1999));
}

#[test]
fn only_a_uuid_is_written_as_a_musicbrainz_id() {
    let (_folder, path) = copy("tagged.flac");
    let untouched = fs::read(&path).unwrap();
    let two = format!("{RELEASE}; {RECORDING}");
    for wrong in ["an id", &RELEASE[1..], &two, "00000000-0000-0000-0000-000000000000"] {
        for edit in [
            Edit { recording_id: text(wrong), ..Edit::default() },
            Edit { release_id: text(wrong), title: text("New"), ..Edit::default() },
        ] {
            assert!(matches!(write(&path, &edit), Err(WriteError::Invalid(_))), "{wrong}");
        }
    }
    assert_eq!(fs::read(&path).unwrap(), untouched);
    // In whichever letters it is given, it is written in small ones.
    let edit = Edit {
        release_id: text(&format!(" {} ", RELEASE.to_uppercase())),
        ..Edit::default()
    };
    assert_eq!(write(&path, &edit), Ok(Outcome::Written));
    assert_eq!(read_by_the_player(&path).release_id.as_deref(), Some(RELEASE));
}

/// Gives the M4A file at `path` its tags anew: these atoms, by hand, as
/// Lofty makes one of two of a name.
fn give_atoms(path: &Path, atoms: &[(&str, &str)]) {
    use lofty::mp4::Ilst;

    // Lofty makes the list, each under a name of its own as long as the
    // one it is given then.
    let mut ilst = Ilst::default();
    let mut names = Vec::new();
    for (index, (name, value)) in atoms.iter().enumerate() {
        let stand_in = format!("{index:0>width$}", width = name.chars().count());
        let bytes: Vec<u8> = name.chars().map(|letter| letter as u8).collect();
        let ident = match <[u8; 4]>::try_from(stand_in.as_bytes()) {
            Ok(code) => AtomIdent::Fourcc(code),
            Err(_) => AtomIdent::Freeform {
                mean: "com.apple.iTunes".into(),
                name: stand_in.clone().into(),
            },
        };
        ilst.insert(Atom::new(ident, AtomData::UTF8((*value).to_owned())));
        names.push((stand_in.into_bytes(), bytes));
    }
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
    ilst.save_to(&mut file, WriteOptions::default()).unwrap();
    drop(file);
    let mut bytes = fs::read(path).unwrap();
    let list = bytes.windows(4).position(|bytes| bytes == b"ilst").unwrap();
    for (stand_in, name) in names {
        let at = bytes[list..].windows(name.len()).position(|bytes| bytes == stand_in).unwrap();
        bytes[list + at..][..name.len()].copy_from_slice(&name);
    }
    fs::write(path, bytes).unwrap();
}

#[test]
fn atoms_of_one_name_stay_apart_through_an_edit_and_its_undo() {
    let (_folder, path) = copy("tone.m4a");
    let atoms = [
        ("Their Own Name", "one"),
        ("\u{a9}ART", "Ann"),
        ("\u{a9}cmt", "a comment"),
        ("\u{a9}ART", "Bob"),
        ("Their Own Name", "two"),
        ("\u{a9}cmt", "another"),
        ("\u{a9}nam", "Old Title"),
    ];
    give_atoms(&path, &atoms);
    let before = (everything(&path), in_order(&path));
    assert_eq!(before.1.len(), atoms.len(), "{:?}", before.1);

    let edits = [
        Edit { title: text("New Title"), ..Edit::default() },
        Edit { artist: text("Cy; Di"), title: Change::Clear, ..Edit::default() },
        Edit { cover: Change::Set(cover("cover.png")), ..Edit::default() },
    ];
    let kept = tempdir().unwrap();
    let mut undo = Undo::new(kept.path().to_owned());
    for edit in &edits {
        assert_eq!(undo.write(1, &path, edit, None), Ok(Outcome::Written));
        let said = everything(&path);
        let apart = said.iter().filter(|line| line.contains("Their Own Name#")).count();
        assert_eq!(apart, 2, "{said:?}");
    }
    while let Some((track, kept)) = undo.next() {
        assert_eq!(undo.take_back(track, &path, &kept), Ok(()));
    }
    assert_eq!((everything(&path), in_order(&path)), before);
}

#[test]
fn an_id_atom_in_other_letters_is_replaced_not_joined_by_a_second() {
    let (_folder, path) = copy("tone.m4a");
    give_atoms(&path, &[("MUSICBRAINZ ALBUM ID", "another"), ("MusicBrainz Release Group Id", "kept")]);
    let edit = Edit {
        release_id: text(RELEASE),
        ..Edit::default()
    };
    assert_eq!(write(&path, &edit), Ok(Outcome::Written));
    let said = everything(&path);
    let named = |name: &str| {
        said.iter().filter(|line| line.to_ascii_lowercase().contains(&format!(":{name}#"))).count()
    };
    assert_eq!((named("musicbrainz album id"), named("musicbrainz release group id")), (1, 1));
    assert_eq!(read_by_the_player(&path).release_id.as_deref(), Some(RELEASE));
}

#[test]
fn what_is_in_the_way_of_a_file_is_waited_for_and_for_all_files_together_only_once() {
    // A program that looks at what was just written lets go of it soon.
    let mut asked = 0;
    let mut patience = Patience::default();
    assert!(!patience.lasts(|| {
        asked += 1;
        asked < 4
    }));
    assert_eq!(asked, 4);

    let started = std::time::Instant::now();
    let mut patience = Patience::default();
    assert!(patience.lasts(|| true));
    let once = started.elapsed();
    assert!(once >= std::time::Duration::from_millis(900), "{once:?}");
    assert!(patience.lasts(|| true));
    assert!(started.elapsed() < once * 2);
}
