//! A file's tags in the form the file has them, and an [`Edit`] applied to
//! that form: ID3v2 frames (MP3, AAC, WAV, AIFF), Vorbis comments (FLAC,
//! Ogg Vorbis, Opus) and MP4 atoms (M4A). Nothing passes through a tag of
//! another kind, so what this names no field of comes back as it was read.
//!
//! The tag edited is the one the player reads (`metadata.rs`): the file's
//! main one. An older tag beside it (ID3v1, APE, a RIFF INFO list, AIFF
//! text chunks) is not written; where it is all a file has, the ID3v2 tag
//! this makes starts with what that one says, so that nothing the player
//! showed is lost to it.
//!
//! The order of what is left alone is kept, and so is that of a field's
//! values: the first album artist tells the album, and the first picture
//! is the one shown. Lofty's own `remove`s swap what they pass over, so
//! nothing is taken out with them. Whatever an edit does not name
//! ([`touches`]) is to be in the tags after it as it was before.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use lofty::aac::AacFile;
use lofty::config::{ParseOptions, ParsingMode, WriteOptions};
use lofty::error::LoftyError;
use lofty::file::{AudioFile, FileType};
use lofty::flac::FlacFile;
use lofty::id3::v2::{
    AttachedPictureFrame, BinaryFrame, ExtendedTextFrame, Frame, FrameFlags, FrameId, Id3v2Tag,
    Id3v2TagFlags, Id3v2Version, TextInformationFrame, TimestampFrame, UniqueFileIdentifierFrame,
};
use lofty::iff::aiff::AiffFile;
use lofty::iff::wav::WavFile;
use lofty::mp4::{Atom, AtomData, AtomIdent, DataType, Ilst, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::ogg::{OggPictureStorage, OpusFile, VorbisComments, VorbisFile};
use lofty::picture::{MimeType, Picture, PictureInformation, PictureType};
use lofty::probe::Probe;
use lofty::tag::items::Timestamp;
use lofty::tag::{ItemKey, Tag, TagExt};
use lofty::TextEncoding;
use sha2::{Digest, Sha256};

use super::replace::Rewrite;
use super::undo::{Shelf, Shelved, Whole};
use super::{Change, Cover, CoverKind, Edit, Tags};
use crate::library::values::{self, BETWEEN};

/// What lists the artists of a credit one by one, beside the credit: a
/// comment, a user text frame or a free-form atom, in any case.
const LISTED_ARTISTS: &str = "ARTISTS";
/// Whose that free-form atom is: another program's own is not read.
const ITUNES: &str = "com.apple.iTunes";
/// Whose the frame is that holds a recording's MusicBrainz id in ID3v2:
/// what its other ids are (another frame each) is left alone.
const MUSICBRAINZ: &str = "http://musicbrainz.org";
/// What a release's goes by there, in a user text frame, and in an M4A
/// file.
const RELEASE_ID: &str = "MusicBrainz Album Id";
/// What a recording's goes by in an M4A file.
const RECORDING_ID: &str = "MusicBrainz Track Id";
/// The frames Lofty does not write into an ID3v2.3 tag as they are, and
/// what each goes by while it does. The genres it puts in a form with no
/// place for the nulls some programs part them by; the others are of
/// ID3v2.4, which some programs put in such a tag all the same, and lose
/// what ID3v2.3 has no frame for, as a month without its day.
const STAND_INS: [(&str, &str); 5] = [
    ("TCON", "T618"),
    ("TDRC", "T619"),
    ("TDOR", "T61A"),
    ("TIPL", "T61B"),
    ("TMCL", "T61C"),
];
/// The ID3v2.4 frames an ID3v2.3 tag is written without.
const NOT_IN_V3: [&str; 14] = [
    "ASPI", "EQU2", "RVA2", "SEEK", "SIGN", "TDEN", "TDRL", "TDTG", "TMOO", "TPRO", "TSOA", "TSOP",
    "TSOT", "TSST",
];

/// The kinds of file whose tags are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Mpeg,
    Aac,
    Wav,
    Aiff,
    Flac,
    Vorbis,
    Opus,
    Mp4,
}

/// What kind of file is at `path`, by its bytes, else by its name; or
/// why it is none whose tags are written.
pub(super) fn kind(path: &Path) -> Result<Kind, String> {
    let file = File::open(path).map_err(|error| format!("The file cannot be read: {error}"))?;
    let told = Probe::new(BufReader::new(file))
        .guess_file_type()
        .ok()
        .and_then(|probe| probe.file_type())
        .or_else(|| FileType::from_path(path));
    match told {
        Some(FileType::Mpeg) => Ok(Kind::Mpeg),
        Some(FileType::Aac) => Ok(Kind::Aac),
        Some(FileType::Wav) => Ok(Kind::Wav),
        Some(FileType::Aiff) => Ok(Kind::Aiff),
        Some(FileType::Flac) => Ok(Kind::Flac),
        Some(FileType::Vorbis) => Ok(Kind::Vorbis),
        Some(FileType::Opus) => Ok(Kind::Opus),
        Some(FileType::Mp4) => Ok(Kind::Mp4),
        Some(_) | None => Err("Tags cannot be written to this kind of file.".to_owned()),
    }
}

/// A file's tags, as [`load`] read them.
pub(super) enum Loaded {
    /// An ID3v2 tag, and what the older tags beside it say.
    Id3 {
        tag: Id3v2Tag,
        beside: String,
        /// The file has none yet: this is what one starts with.
        made: bool,
        /// The version it is written as.
        version: Id3v2Version,
    },
    Flac(Box<FlacFile>),
    Ogg(VorbisComments),
    Mp4(Ilst),
}

/// Reads the tags of the file at `path`, pictures and all. With them, why
/// they cannot be written back whole, when they cannot: what is read
/// leniently leaves out what it does not understand, and writing that back
/// would lose it.
pub(super) fn load(path: &Path, kind: Kind) -> Result<(Loaded, Option<String>), String> {
    match read(path, kind, ParsingMode::Strict) {
        Ok(loaded) => {
            let lossy = loaded.lossy();
            Ok((loaded, lossy))
        }
        Err(strict) => match read(path, kind, ParsingMode::BestAttempt) {
            Ok(loaded) => Ok((
                loaded,
                Some(format!(
                    "Its tags are damaged, and writing them back would lose part of them \
                     ({strict})."
                )),
            )),
            Err(error) => Err(format!("Its tags cannot be read: {error}")),
        },
    }
}

fn read(path: &Path, kind: Kind, mode: ParsingMode) -> Result<Loaded, LoftyError> {
    // An ID3v2.3 tag is read as it is. Lofty would make its date one of
    // ID3v2.4, and swap the first frame with a later one as it does.
    let converted = !matches!(kind, Kind::Mpeg | Kind::Aac | Kind::Wav | Kind::Aiff);
    let options = ParseOptions::new()
        .read_cover_art(true)
        .read_properties(false)
        .implicit_conversions(converted)
        .parsing_mode(mode);
    let mut reader = BufReader::new(File::open(path)?);
    Ok(match kind {
        Kind::Mpeg => {
            let file = MpegFile::read_from(&mut reader, options)?;
            let beside = format!("{:?} {:?}", file.id3v1(), file.ape());
            // The first the player would read, were there no ID3v2 tag.
            let seed = file
                .id3v1()
                .cloned()
                .map(Tag::from)
                .or_else(|| file.ape().cloned().map(Tag::from));
            id3(file.id3v2().cloned(), seed, beside)
        }
        Kind::Aac => {
            let file = AacFile::read_from(&mut reader, options)?;
            let beside = format!("{:?}", file.id3v1());
            let seed = file.id3v1().cloned().map(Tag::from);
            id3(file.id3v2().cloned(), seed, beside)
        }
        Kind::Wav => {
            let file = WavFile::read_from(&mut reader, options)?;
            let beside = format!("{:?}", file.riff_info());
            let seed = file.riff_info().cloned().map(Tag::from);
            id3(file.id3v2().cloned(), seed, beside)
        }
        Kind::Aiff => {
            let file = AiffFile::read_from(&mut reader, options)?;
            let beside = format!("{:?}", file.text_chunks());
            let seed = file.text_chunks().cloned().map(Tag::from);
            id3(file.id3v2().cloned(), seed, beside)
        }
        Kind::Flac => Loaded::Flac(Box::new(FlacFile::read_from(&mut reader, options)?)),
        Kind::Vorbis => {
            Loaded::Ogg(VorbisFile::read_from(&mut reader, options)?.vorbis_comments().clone())
        }
        Kind::Opus => {
            Loaded::Ogg(OpusFile::read_from(&mut reader, options)?.vorbis_comments().clone())
        }
        Kind::Mp4 => Loaded::Mp4(
            Mp4File::read_from(&mut reader, options)?
                .ilst()
                .cloned()
                .unwrap_or_default(),
        ),
    })
}

/// The ID3v2 tag of a file: the one it has, else a new one that starts
/// with what its older tag says, which stays in the file as it is.
fn id3(tag: Option<Id3v2Tag>, older: Option<Tag>, beside: String) -> Loaded {
    let made = tag.is_none();
    let tag = tag.unwrap_or_else(|| older.map(upgraded).unwrap_or_default());
    Loaded::Id3 {
        version: tag.original_version(),
        tag,
        beside,
        made,
    }
}

/// An older tag as an ID3v2.4 one. Its year is that tag's date, which is
/// where an edit looks for it.
fn upgraded(mut older: Tag) -> Id3v2Tag {
    let year = older.get_string(&ItemKey::Year).map(str::to_owned);
    let mut tag = match year {
        Some(year) if date_in(&year).is_some() => {
            older.remove_key(&ItemKey::Year);
            let mut tag = Id3v2Tag::from(older);
            if tag.get(&frame_id("TDRC")).is_none() {
                set_timestamp(&mut tag, date_in(&year));
            }
            tag
        }
        _ => Id3v2Tag::from(older),
    };
    // What a tag has none of the player reads as none, not as blank.
    tag.retain(|frame| !matches!(frame, Frame::Text(text) if text.value.trim().is_empty()));
    tag
}

/// The date `text` starts with, a year at least.
fn date_in(text: &str) -> Option<Timestamp> {
    // The year is the first four digits, however the rest is written; the
    // rest is taken where it is a date's.
    let (year, rest) = text.trim().split_at_checked(4)?;
    let mut parts = rest.strip_prefix('-').unwrap_or_default().splitn(2, '-');
    let mut small = |most: u8| {
        let number: u8 = parts.next()?.get(..2)?.parse().ok()?;
        (1..=most).contains(&number).then_some(number)
    };
    let year = year.parse().ok().filter(|&year: &u16| year > 0)?;
    let month = small(12);
    let day = month.and_then(|_| small(31));
    Some(Timestamp {
        year,
        month,
        day,
        ..Timestamp::default()
    })
}

impl Loaded {
    /// Why writing these tags back would not give what was read, when
    /// that is known from them alone.
    fn lossy(&self) -> Option<String> {
        match self {
            Self::Id3 { tag, .. } => match tag.original_version() {
                Id3v2Version::V2 => Some(
                    "Its tags are ID3v2.2, which this player reads but does not write.".to_owned(),
                ),
                Id3v2Version::V3 => {
                    let lost: Vec<&str> = tag
                        .into_iter()
                        .map(Frame::id_str)
                        .filter(|id| NOT_IN_V3.contains(id))
                        .collect();
                    (!lost.is_empty()).then(|| {
                        format!(
                            "Its ID3v2.3 tag has frames of ID3v2.4 ({}) that writing it would \
                             lose.",
                            lost.join(", ")
                        )
                    })
                }
                _ => None,
            },
            Self::Flac(file) => file.id3v2().is_some().then(|| {
                "It is a FLAC file with an ID3v2 tag before it, which this player does not write."
                    .to_owned()
            }),
            Self::Ogg(_) | Self::Mp4(_) => None,
        }
    }

    /// Everything the tags say, in a form two readings of the same tags
    /// agree on whatever text encoding they are written in, and whatever
    /// order what goes by different names comes in. What goes by one name
    /// is told with its place among those.
    pub(super) fn snapshot(&self) -> Vec<Said> {
        let mut all = Snapshot::default();
        match self {
            Self::Id3 {
                tag,
                beside,
                version,
                ..
            } => {
                // A tag of nothing is written as none, and none has these.
                if tag.into_iter().next().is_some() {
                    all.say(TAG.to_owned(), format!("{version:?} {:?}", tag.flags()));
                }
                all.say("beside".to_owned(), beside.clone());
                for frame in tag {
                    all.say(frame_name(frame), frame_said(frame));
                }
            }
            Self::Flac(file) => {
                // A FLAC file is written no block of comments that hold
                // nothing: the name of what made it, which is all such a
                // block says, is no tag.
                if let Some(comments) = file.vorbis_comments() {
                    if comments.items().next().is_some() {
                        say_comments(comments, &mut all);
                    }
                    // In the order they are written in, those among the
                    // comments first.
                    say_pictures(comments.pictures(), &mut all);
                }
                say_pictures(file.pictures(), &mut all);
            }
            Self::Ogg(comments) => {
                say_comments(comments, &mut all);
                say_pictures(comments.pictures(), &mut all);
            }
            Self::Mp4(ilst) => {
                // An atom with all it holds: two of a name with a value
                // each are not one with both.
                for atom in ilst {
                    let data = atom.data().map(|data| match data {
                        AtomData::Picture(picture) => format!("{data:?} {}", hash(picture.data())),
                        data => format!("{data:?}"),
                    });
                    let data: Vec<String> = data.collect();
                    all.say(atom_name(atom.ident()), data.join("\0"));
                }
            }
        }
        all.said.sort_unstable();
        all.said
    }

    /// What the tags say in the fields an edit names.
    pub(super) fn tags(&self) -> Tags {
        match self {
            Self::Id3 { tag, .. } => {
                let (track_number, track_total) = pair_of(tag, "TRCK");
                let (disc_number, disc_total) = pair_of(tag, "TPOS");
                Tags {
                    title: text_of(tag, "TIT2"),
                    artist: text_of(tag, "TPE1"),
                    album: text_of(tag, "TALB"),
                    album_artist: text_of(tag, "TPE2"),
                    genre: tag
                        .genres()
                        .map(|genres| genres.collect::<Vec<_>>().join(BETWEEN))
                        .and_then(shown),
                    composer: text_of(tag, "TCOM"),
                    date: date_said(tag),
                    track_number,
                    track_total,
                    disc_number,
                    disc_total,
                    recording_id: tag.into_iter().find_map(|frame| match frame {
                        Frame::UniqueFileIdentifier(id) if id.owner == MUSICBRAINZ => {
                            shown(String::from_utf8_lossy(&id.identifier).into_owned())
                        }
                        _ => None,
                    }),
                    release_id: tag.into_iter().find_map(|frame| match frame {
                        Frame::UserText(text)
                            if text.description.eq_ignore_ascii_case(RELEASE_ID) =>
                        {
                            shown(text.content.replace('\0', BETWEEN))
                        }
                        _ => None,
                    }),
                    cover: pictures(tag.into_iter().filter_map(|frame| match frame {
                        Frame::Picture(frame) => Some(frame.picture.data()),
                        _ => None,
                    })),
                }
            }
            Self::Flac(file) => {
                let comments = file.vorbis_comments();
                let mut tags = comments.map(comment_tags).unwrap_or_default();
                let among = comments.map(VorbisComments::pictures).unwrap_or_default();
                let all = among.iter().chain(file.pictures());
                tags.cover = pictures(all.map(|(picture, _)| picture.data()));
                tags
            }
            Self::Ogg(comments) => comment_tags(comments),
            Self::Mp4(ilst) => {
                let said = |named: &dyn Fn(&AtomIdent<'_>) -> bool| {
                    let values: Vec<&str> = ilst
                        .into_iter()
                        .filter(|atom| named(atom.ident()))
                        .flat_map(Atom::data)
                        .filter_map(|data| match data {
                            AtomData::UTF8(text) | AtomData::UTF16(text) => Some(text.as_str()),
                            _ => None,
                        })
                        .collect();
                    shown(values.join(BETWEEN))
                };
                let text = |code: &[u8; 4]| said(&|ident| *ident == AtomIdent::Fourcc(*code));
                let id = |name: &str| {
                    said(&|ident| match ident {
                        AtomIdent::Freeform { mean, name: of } => {
                            mean == ITUNES && of.eq_ignore_ascii_case(name)
                        }
                        AtomIdent::Fourcc(_) => false,
                    })
                };
                let (track_number, track_total) = atom_pair(ilst, b"trkn");
                let (disc_number, disc_total) = atom_pair(ilst, b"disk");
                let number = |number: Option<u16>| number.map(|number| number.to_string());
                Tags {
                    title: text(b"\xa9nam"),
                    artist: text(b"\xa9ART"),
                    album: text(b"\xa9alb"),
                    album_artist: text(b"aART"),
                    genre: text(b"\xa9gen"),
                    composer: text(b"\xa9wrt"),
                    date: text(b"\xa9day"),
                    track_number: number(track_number),
                    track_total: number(track_total),
                    disc_number: number(disc_number),
                    disc_total: number(disc_total),
                    recording_id: id(RECORDING_ID),
                    release_id: id(RELEASE_ID),
                    cover: pictures(ilst.pictures().into_iter().flatten().map(Picture::data)),
                }
            }
        }
    }

    /// Changes the tags as `edit` says; or why they cannot say that.
    pub(super) fn apply(&mut self, edit: &Edit) -> Result<(), String> {
        for number in [
            &edit.track_number,
            &edit.track_total,
            &edit.disc_number,
            &edit.disc_total,
        ] {
            if matches!(number, Change::Set(0)) {
                return Err("A number or a total is 1 at least.".to_owned());
            }
        }
        // Artists listed beside a credit are of the credit as it was.
        let credit = match &edit.artist {
            Change::Keep => true,
            Change::Set(artist) => self.tags().artist.as_ref() == Some(artist),
            Change::Clear => false,
        };
        if !credit {
            self.forget_listed_artists();
        }
        match self {
            Self::Id3 { tag, .. } => apply_id3(tag, edit),
            Self::Flac(file) => {
                if file.vorbis_comments().is_none() {
                    file.set_vorbis_comments(VorbisComments::default());
                }
                let comments = file.vorbis_comments_mut().expect("the file has comments now");
                apply_comments(comments, edit);
                match &edit.cover {
                    Change::Keep => {}
                    Change::Clear => {
                        comments.remove_pictures();
                        file.remove_pictures();
                    }
                    Change::Set(cover) => {
                        let (picture, information) = picture_of(cover, PictureType::CoverFront);
                        // The picture blocks of the file come first, as
                        // the player reads them.
                        if let Some(index) = shown_picture(file.pictures().iter().map(block)) {
                            file.set_picture(index, picture, information);
                        } else {
                            let comments =
                                file.vorbis_comments_mut().expect("the file has comments now");
                            match shown_picture(comments.pictures().iter().map(block)) {
                                Some(index) => comments.set_picture(index, picture, information),
                                None => file.set_picture(usize::MAX, picture, information),
                            }
                        }
                    }
                }
                Ok(())
            }
            Self::Ogg(comments) => {
                apply_comments(comments, edit);
                match &edit.cover {
                    Change::Keep => {}
                    Change::Clear => {
                        comments.remove_pictures();
                    }
                    Change::Set(cover) => {
                        let (picture, information) = picture_of(cover, PictureType::CoverFront);
                        let index = shown_picture(comments.pictures().iter().map(block))
                            .unwrap_or(usize::MAX);
                        comments.set_picture(index, picture, information);
                    }
                }
                Ok(())
            }
            Self::Mp4(ilst) => apply_mp4(ilst, edit),
        }
    }

    /// Takes out the list of artists beside the credit, where there is one.
    fn forget_listed_artists(&mut self) {
        let listed = |name: &str| name.eq_ignore_ascii_case(LISTED_ARTISTS);
        match self {
            Self::Id3 { tag, .. } => tag.retain(
                |frame| !matches!(frame, Frame::UserText(text) if listed(&text.description)),
            ),
            Self::Flac(file) => {
                if let Some(comments) = file.vorbis_comments_mut() {
                    set_comment(comments, &[LISTED_ARTISTS], None);
                }
            }
            Self::Ogg(comments) => set_comment(comments, &[LISTED_ARTISTS], None),
            Self::Mp4(ilst) => ilst.retain(|atom| {
                !matches!(
                    atom.ident(),
                    AtomIdent::Freeform { mean, name }
                        if mean.eq_ignore_ascii_case(ITUNES) && listed(name)
                )
            }),
        }
    }

    /// What takes back what `edit` is about to change, its pictures put on
    /// `shelf`.
    pub(super) fn before(&self, edit: &Edit, shelf: &mut Shelf) -> io::Result<Before> {
        let mut items = Vec::new();
        let mut pictures = Vec::new();
        match self {
            // All of a tag the file does not have yet goes again.
            Self::Id3 { made: true, .. } => {}
            Self::Id3 { tag, .. } => {
                for (place, frame) in tag.into_iter().enumerate() {
                    if !touches(edit, &frame_name(frame)) {
                        continue;
                    }
                    let item = match frame {
                        Frame::Picture(frame) => Item::FramePicture {
                            encoding: frame.encoding,
                            flags: frame.flags(),
                            picture: KeptPicture::of(
                                &frame.picture,
                                PictureInformation::default(),
                                shelf,
                            )?,
                        },
                        frame => Item::Frame(frame.clone()),
                    };
                    items.push((place, item));
                }
            }
            Self::Flac(file) => {
                let comments = file.vorbis_comments();
                items = comments.map(|comments| kept_comments(comments, edit)).unwrap_or_default();
                if edit.changes_cover() {
                    let among = comments.map(VorbisComments::pictures).unwrap_or_default();
                    pictures = kept_pictures(among.iter().chain(file.pictures()), shelf)?;
                }
            }
            Self::Ogg(comments) => {
                items = kept_comments(comments, edit);
                if edit.changes_cover() {
                    pictures = kept_pictures(comments.pictures(), shelf)?;
                }
            }
            Self::Mp4(ilst) => {
                for (place, atom) in ilst.into_iter().enumerate() {
                    if !touches(edit, &atom_name(atom.ident())) {
                        continue;
                    }
                    let covers = atom.data().map(|data| match data {
                        AtomData::Picture(picture) => Some(picture),
                        _ => None,
                    });
                    let item = match covers.collect::<Option<Vec<_>>>() {
                        Some(covers) => Item::Covers(
                            covers
                                .into_iter()
                                .map(|cover| {
                                    KeptPicture::of(cover, PictureInformation::default(), shelf)
                                })
                                .collect::<io::Result<_>>()?,
                        ),
                        None => Item::Atom(atom.clone()),
                    };
                    items.push((place, item));
                }
            }
        }
        // The names of the fields are what is kept of the edit, not the
        // cover it brings.
        let edit = Edit {
            cover: match edit.cover {
                Change::Keep => Change::Keep,
                Change::Set(_) | Change::Clear => Change::Clear,
            },
            ..edit.clone()
        };
        let tag = match self {
            Self::Id3 { tag, version, .. } => Itself::Id3(*version, *tag.flags()),
            Self::Flac(file) => Itself::Comments(
                file.vorbis_comments().map(|comments| comments.vendor().to_owned()),
            ),
            Self::Ogg(comments) => Itself::Comments(Some(comments.vendor().to_owned())),
            Self::Mp4(_) => Itself::Atoms,
        };
        Ok(Before {
            edit,
            made: matches!(self, Self::Id3 { made: true, .. }),
            tag,
            items,
            pictures,
        })
    }

    /// Puts back what `before` kept, each thing in the place it had, and
    /// leaves the rest as it is.
    pub(super) fn put_back(&mut self, before: &Before, shelf: &mut Shelf) -> io::Result<()> {
        let edit = &before.edit;
        match self {
            Self::Id3 { tag, version, .. } => {
                if let Itself::Id3(was, flags) = &before.tag {
                    *version = *was;
                    tag.set_flags(*flags);
                }
                let mut frames: Vec<Frame<'static>> = if before.made {
                    Vec::new()
                } else {
                    (&*tag)
                        .into_iter()
                        .filter(|frame| !touches(edit, &frame_name(frame)))
                        .cloned()
                        .collect()
                };
                for (place, item) in &before.items {
                    let frame = match item {
                        Item::Frame(frame) => frame.clone(),
                        Item::FramePicture {
                            encoding,
                            flags,
                            picture,
                        } => {
                            let (picture, _) = picture.back(shelf)?;
                            let mut frame = AttachedPictureFrame::new(*encoding, picture);
                            frame.set_flags(*flags);
                            Frame::Picture(frame)
                        }
                        _ => continue,
                    };
                    frames.insert((*place).min(frames.len()), frame);
                }
                tag.retain(|_| false);
                for frame in frames {
                    tag.insert(frame);
                }
            }
            Self::Flac(file) => {
                if file.vorbis_comments().is_none() {
                    file.set_vorbis_comments(VorbisComments::default());
                }
                if let Some(comments) = file.vorbis_comments_mut() {
                    put_back_comments(comments, before);
                    if edit.changes_cover() {
                        comments.remove_pictures();
                    }
                }
                if edit.changes_cover() {
                    file.remove_pictures();
                    for picture in &before.pictures {
                        let (picture, information) = picture.back(shelf)?;
                        file.set_picture(usize::MAX, picture, information);
                    }
                }
            }
            Self::Ogg(comments) => {
                put_back_comments(comments, before);
                if edit.changes_cover() {
                    comments.remove_pictures();
                    for picture in &before.pictures {
                        let (picture, information) = picture.back(shelf)?;
                        comments.set_picture(usize::MAX, picture, information);
                    }
                }
            }
            Self::Mp4(ilst) => {
                let mut atoms: Vec<Atom<'static>> = std::mem::take(ilst)
                    .into_iter()
                    .filter(|atom| !touches(edit, &atom_name(atom.ident())))
                    .collect();
                for (place, item) in &before.items {
                    let atom = match item {
                        Item::Atom(atom) => Some(atom.clone()),
                        Item::Covers(covers) => {
                            let mut data = Vec::with_capacity(covers.len());
                            for cover in covers {
                                data.push(AtomData::Picture(cover.back(shelf)?.0));
                            }
                            Atom::from_collection(AtomIdent::Fourcc(*b"covr"), data)
                        }
                        _ => None,
                    };
                    if let Some(atom) = atom {
                        atoms.insert((*place).min(atoms.len()), atom);
                    }
                }
                *ilst = as_listed(atoms)
                    .map_err(|error| io::Error::other(error.to_string()))?;
            }
        }
        Ok(())
    }

    /// Writes the tags into `file`, a copy of the file they were read
    /// from. They are not to be asked for anything after.
    pub(super) fn save(&mut self, file: &mut Rewrite<'_>) -> Result<(), LoftyError> {
        file.rewind()?;
        let options = WriteOptions::default();
        match self {
            Self::Id3 {
                tag,
                version: Id3v2Version::V3,
                ..
            } => {
                let mut options = options;
                let options = options.use_id3v23(true);
                let flags = *tag.flags();
                let mut written = Id3v2Tag::default();
                written.set_flags(flags);
                let mut renamed = Vec::new();
                for frame in std::mem::take(tag) {
                    // A checksum in the tag is of what Lofty wrote: nothing
                    // is renamed under it.
                    let stand_in = if flags.crc { None } else { stand_in(&frame)? };
                    written.insert(match stand_in {
                        Some((name, stand_in)) => {
                            renamed.push((name, stand_in.id().as_str().to_owned(), {
                                let group = stand_in.flags().grouping_identity.is_some();
                                stand_in.as_bytes().len() + usize::from(group)
                            }));
                            Frame::Binary(stand_in)
                        }
                        None => frame,
                    });
                }
                written.save_to(file, options)?;
                for (name, stand_in, length) in renamed {
                    rename_frame(file, &stand_in, length, name)?;
                }
                Ok(())
            }
            Self::Id3 { tag, .. } => tag.save_to(file, options),
            Self::Flac(flac) => flac.save_to(file, options),
            Self::Ogg(comments) => comments.save_to(file, options),
            Self::Mp4(ilst) => ilst.save_to(file, options),
        }
    }
}

/// What the tags of a file said in the fields an edit names, in the form
/// the file has them: what takes the edit back.
#[derive(Debug)]
pub(super) struct Before {
    /// The edit: what it names is what goes back.
    edit: Edit,
    /// The file had no tag of this form. The one the edit made goes.
    made: bool,
    tag: Itself,
    /// The frames, comments or atoms, each with the place it had among all
    /// of the tag's, in that order.
    items: Vec<(usize, Item)>,
    /// All the pictures of a FLAC or Ogg file, where the edit names them.
    pictures: Vec<KeptPicture>,
}

impl Before {
    pub(super) fn changes_cover(&self) -> bool {
        self.edit.changes_cover()
    }
}

/// What a tag is beside what it holds. An edit that empties a tag takes it
/// out of the file, and this with it.
#[derive(Debug)]
enum Itself {
    Id3(Id3v2Version, Id3v2TagFlags),
    /// The name of what made the comments, where there are any.
    Comments(Option<String>),
    Atoms,
}

#[derive(Debug)]
enum Item {
    Frame(Frame<'static>),
    FramePicture {
        encoding: TextEncoding,
        flags: FrameFlags,
        picture: KeptPicture,
    },
    Comment(String, String),
    Atom(Atom<'static>),
    /// Those of the atom that holds an M4A file's.
    Covers(Vec<KeptPicture>),
}

/// A picture, but for its bytes, which are on a [`Shelf`].
#[derive(Debug)]
struct KeptPicture {
    kind: PictureType,
    mime: Option<MimeType>,
    description: Option<String>,
    information: PictureInformation,
    data: Shelved,
}

impl KeptPicture {
    fn of(
        picture: &Picture,
        information: PictureInformation,
        shelf: &mut Shelf,
    ) -> io::Result<Self> {
        Ok(Self {
            kind: picture.pic_type(),
            mime: picture.mime_type().cloned(),
            description: picture.description().map(str::to_owned),
            information,
            data: shelf.keep(picture.data())?,
        })
    }

    fn back(&self, shelf: &mut Shelf) -> io::Result<(Picture, PictureInformation)> {
        let picture = Picture::new_unchecked(
            self.kind,
            self.mime.clone(),
            self.description.clone(),
            shelf.read(self.data)?,
        );
        Ok((picture, self.information))
    }
}

fn kept_pictures<'a>(
    pictures: impl IntoIterator<Item = &'a (Picture, PictureInformation)>,
    shelf: &mut Shelf,
) -> io::Result<Vec<KeptPicture>> {
    pictures
        .into_iter()
        .map(|(picture, information)| KeptPicture::of(picture, *information, shelf))
        .collect()
}

fn kept_comments(comments: &VorbisComments, edit: &Edit) -> Vec<(usize, Item)> {
    comments
        .items()
        .enumerate()
        .filter(|(_, (key, _))| touches(edit, key))
        .map(|(place, (key, value))| (place, Item::Comment(key.to_owned(), value.to_owned())))
        .collect()
}

fn put_back_comments(comments: &mut VorbisComments, before: &Before) {
    if let Itself::Comments(Some(vendor)) = &before.tag {
        comments.set_vendor(vendor.clone());
    }
    let mut items: Vec<(String, String)> = comments
        .take_items()
        .filter(|(key, _)| !touches(&before.edit, key))
        .collect();
    for (place, item) in &before.items {
        if let Item::Comment(key, value) = item {
            items.insert((*place).min(items.len()), (key.clone(), value.clone()));
        }
    }
    for (key, value) in items {
        comments.push(key, value);
    }
}

/// What Lofty is given to write into an ID3v2.3 tag in the place of
/// `frame`, one of [`STAND_INS`]: the same bytes under another name. With
/// its own name, to be given back; none for any other frame.
fn stand_in(
    frame: &Frame<'static>,
) -> Result<Option<(&'static str, BinaryFrame<'static>)>, LoftyError> {
    let Some(&(name, stand_in)) = STAND_INS.iter().find(|(name, _)| *name == frame.id_str()) else {
        return Ok(None);
    };
    let (bytes, flags) = match frame {
        Frame::Text(frame) => (frame.as_bytes(true), frame.flags()),
        Frame::Timestamp(frame) => (frame.as_bytes(true)?, frame.flags()),
        Frame::KeyValue(frame) => (frame.as_bytes(true), frame.flags()),
        _ => return Ok(None),
    };
    let mut stand_in = BinaryFrame::new(frame_id(stand_in), bytes);
    stand_in.set_flags(flags);
    Ok(Some((name, stand_in)))
}

/// Gives the frame written into `file` as `stand_in`, with `length` bytes
/// in it, the name `name`.
fn rename_frame(
    file: &mut Rewrite<'_>,
    stand_in: &str,
    length: usize,
    name: &str,
) -> io::Result<()> {
    let mut wanted = stand_in.as_bytes().to_vec();
    wanted.extend(u32::try_from(length).unwrap_or(u32::MAX).to_be_bytes());
    let mut held: Vec<u8> = Vec::new();
    // Where in the file what is held starts.
    let mut start = 0_u64;
    let mut buffer = vec![0; 64 * 1024];
    file.rewind()?;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Err(io::Error::other(format!("{name} is not where it was written")));
        }
        held.extend(&buffer[..count]);
        if let Some(at) = held.windows(wanted.len()).position(|bytes| bytes == wanted) {
            file.seek(SeekFrom::Start(start + at as u64))?;
            return file.write_all(name.as_bytes());
        }
        // It may have begun at the end of this.
        let passed = held.len().saturating_sub(wanted.len() - 1);
        held.drain(..passed);
        start += passed as u64;
    }
}

/// One thing a snapshot tells of the tags.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Said {
    /// What it goes by in the tags: a frame, a comment or an atom.
    pub(super) name: String,
    /// Its place among what goes by that name.
    place: usize,
    said: String,
}

impl fmt::Display for Said {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{} {}", self.name, self.place, self.said)
    }
}

#[derive(Default)]
struct Snapshot {
    said: Vec<Said>,
    places: HashMap<String, usize>,
}

impl Snapshot {
    fn say(&mut self, name: String, said: String) {
        let place = self.places.entry(name.clone()).or_default();
        *place += 1;
        self.said.push(Said {
            name,
            place: *place,
            said,
        });
    }
}

/// What an ID3v2 tag goes by itself, and the name of what made comments.
/// Both go with the last thing a tag holds.
const TAG: &str = "tag";
const VENDOR: &str = "vendor";

/// What the pictures of a FLAC or Ogg file go by.
const PICTURE: &str = "picture";

/// What a frame goes by: those there are several of by a name, or an
/// owner, by that as well.
fn frame_name(frame: &Frame<'_>) -> String {
    match frame {
        Frame::UserText(text) => format!("TXXX {}", text.description),
        Frame::UniqueFileIdentifier(id) => format!("UFID {}", id.owner),
        frame => frame.id_str().to_owned(),
    }
}

/// What an atom goes by.
fn atom_name(ident: &AtomIdent<'_>) -> String {
    match ident {
        AtomIdent::Fourcc(code) => code.iter().map(|&byte| char::from(byte)).collect(),
        AtomIdent::Freeform { mean, name } => format!("----:{mean}:{name}"),
    }
}

/// Whether `edit` may change what goes by `name` in tags of any form.
/// Whatever else they hold is to be there after it as it was before.
pub(super) fn touches(edit: &Edit, name: &str) -> bool {
    let cover = edit.changes_cover();
    let fields: [(bool, &[&str]); 13] = [
        (!edit.title.is_keep(), &["TIT2", "TITLE", "\u{a9}nam"]),
        (
            !edit.artist.is_keep(),
            &[
                "TPE1",
                "TXXX ARTISTS",
                "ARTIST",
                "ARTISTS",
                "\u{a9}ART",
                "----:com.apple.iTunes:ARTISTS",
            ],
        ),
        (!edit.album.is_keep(), &["TALB", "ALBUM", "\u{a9}alb"]),
        (!edit.album_artist.is_keep(), &["TPE2", "ALBUMARTIST", "aART"]),
        (!edit.genre.is_keep(), &["TCON", "GENRE", "\u{a9}gen"]),
        (!edit.composer.is_keep(), &["TCOM", "COMPOSER", "\u{a9}wrt"]),
        (
            !edit.date.is_keep(),
            &["TDRC", "TYER", "TDAT", "TIME", "DATE", "YEAR", "\u{a9}day"],
        ),
        (
            !edit.track_number.is_keep() || !edit.track_total.is_keep(),
            &["TRCK", "TRACKNUMBER", "TRACKTOTAL", "TOTALTRACKS", "trkn"],
        ),
        (
            !edit.disc_number.is_keep() || !edit.disc_total.is_keep(),
            &["TPOS", "DISCNUMBER", "DISCTOTAL", "TOTALDISCS", "disk"],
        ),
        (
            !edit.recording_id.is_keep(),
            &[
                "UFID http://musicbrainz.org",
                "MUSICBRAINZ_TRACKID",
                "----:com.apple.iTunes:MusicBrainz Track Id",
            ],
        ),
        (
            !edit.release_id.is_keep(),
            &[
                "TXXX MusicBrainz Album Id",
                "MUSICBRAINZ_ALBUMID",
                "----:com.apple.iTunes:MusicBrainz Album Id",
            ],
        ),
        (cover, &["APIC", PICTURE, "covr"]),
        (true, &[TAG, VENDOR]),
    ];
    fields
        .iter()
        .any(|(touched, names)| *touched && names.iter().any(|one| one.eq_ignore_ascii_case(name)))
}

fn hash(bytes: &[u8]) -> String {
    crate::hex(&Sha256::digest(bytes))
}

/// What tells these pictures from others; none when there is none.
pub(super) fn pictures<'a>(pictures: impl IntoIterator<Item = &'a [u8]>) -> Option<Whole> {
    let mut all = None;
    for picture in pictures {
        all.get_or_insert_with(Sha256::new).update(Sha256::digest(picture));
    }
    all.map(|all| all.finalize().into())
}

/// `text` as a field shows it: none when it is blank.
fn shown(text: String) -> Option<String> {
    (!text.trim().is_empty()).then_some(text)
}

fn date_of(timestamp: &Timestamp) -> String {
    let mut date = format!("{:04}", timestamp.year);
    if let Some(month) = timestamp.month {
        date.push_str(&format!("-{month:02}"));
        if let Some(day) = timestamp.day {
            date.push_str(&format!("-{day:02}"));
        }
    }
    date
}

/// The picture of `pictures` the player shows: the front cover, else the
/// first.
fn shown_picture<'a>(pictures: impl IntoIterator<Item = &'a Picture>) -> Option<usize> {
    let mut pictures = pictures.into_iter().peekable();
    let first = pictures.peek().map(|_| 0);
    pictures
        .position(|picture| picture.pic_type() == PictureType::CoverFront)
        .or(first)
}

/// The picture of a picture block.
fn block((picture, _): &(Picture, PictureInformation)) -> &Picture {
    picture
}

fn picture_of(cover: &Cover, kind: PictureType) -> (Picture, PictureInformation) {
    let mime = match cover.kind() {
        CoverKind::Png => MimeType::Png,
        CoverKind::Jpeg => MimeType::Jpeg,
    };
    let picture = Picture::new_unchecked(kind, Some(mime), None, cover.data().to_vec());
    // What a picture block says of its picture; nothing where the picture
    // is laid out as this reader does not follow.
    let information = PictureInformation::from_picture(&picture).unwrap_or_default();
    (picture, information)
}

fn say_pictures(pictures: &[(Picture, PictureInformation)], all: &mut Snapshot) {
    for (picture, information) in pictures {
        let said = format!("{picture:?} {information:?} {}", hash(picture.data()));
        all.say(PICTURE.to_owned(), said);
    }
}

// ID3v2.

fn frame_id(id: &'static str) -> FrameId<'static> {
    FrameId::Valid(Cow::Borrowed(id))
}

/// A frame as a snapshot has it: whole, but for the encoding its text is
/// written in, which a tag of another version changes and no reader shows.
pub(super) fn frame_said(frame: &Frame<'static>) -> String {
    let utf8 = TextEncoding::UTF8;
    // A picture is megabytes, and is not copied to say this of it: its
    // line is made of all the frame holds but that encoding.
    if let Frame::Picture(frame) = frame {
        let picture = &frame.picture;
        return format!(
            "Picture {:?} {:?} {:?} {:?} {:?} {} bytes {}",
            frame.id(),
            frame.flags(),
            picture.pic_type(),
            picture.mime_type(),
            picture.description(),
            picture.data().len(),
            hash(picture.data())
        );
    }
    let mut frame = frame.clone();
    match &mut frame {
        Frame::Text(frame) => frame.encoding = utf8,
        Frame::UserText(frame) => frame.encoding = utf8,
        Frame::UserUrl(frame) => frame.encoding = utf8,
        Frame::Comment(frame) => frame.encoding = utf8,
        Frame::UnsynchronizedText(frame) => frame.encoding = utf8,
        Frame::KeyValue(frame) => frame.encoding = utf8,
        Frame::Timestamp(frame) => frame.encoding = utf8,
        _ => {}
    }
    format!("{frame:?} ")
}

fn text_of(tag: &Id3v2Tag, id: &'static str) -> Option<String> {
    match tag.get(&frame_id(id)) {
        Some(Frame::Text(frame)) => shown(frame.value.replace('\0', BETWEEN)),
        _ => None,
    }
}

/// The number and the total of a `number/total` frame, as written; a
/// number of nothing but zeros is none.
fn pair_of(tag: &Id3v2Tag, id: &'static str) -> (Option<String>, Option<String>) {
    let Some(Frame::Text(frame)) = tag.get(&frame_id(id)) else {
        return (None, None);
    };
    let mut parts = frame.value.splitn(2, ['/', '\0']);
    let mut part = || {
        parts
            .next()
            .map(str::trim)
            .filter(|part| !part.is_empty() && part.bytes().any(|byte| byte != b'0'))
            .map(str::to_owned)
    };
    (part(), part())
}

/// The text encoding a new frame of `tag` is written in.
fn encoding(tag: &Id3v2Tag) -> TextEncoding {
    if tag.original_version() == Id3v2Version::V3 {
        TextEncoding::UTF16
    } else {
        TextEncoding::UTF8
    }
}

fn set_text(tag: &mut Id3v2Tag, id: &'static str, value: Option<String>) {
    let encoding = encoding(tag);
    tag.retain(|frame| frame.id_str() != id);
    if let Some(value) = value {
        let frame = TextInformationFrame::new(frame_id(id), encoding, value);
        tag.insert(Frame::Text(frame));
    }
}

/// The values of `text` as a frame of `tag` holds them: ID3v2.4 has a
/// null between them. ID3v2.3 has no form for several, and readers of it
/// stop at a null, so there they are one text, which every reader shows
/// whole and this player reads as the values they are.
fn frame_values(tag: &Id3v2Tag, text: &str) -> String {
    let between = if tag.original_version() == Id3v2Version::V3 {
        BETWEEN
    } else {
        "\0"
    };
    values::distinct([text]).join(between)
}

/// The date of an ID3v2 tag: a timestamp in ID3v2.4; in ID3v2.3 a year,
/// and a frame of its own with the day and the month.
fn date_said(tag: &Id3v2Tag) -> Option<String> {
    let year = match tag.get(&frame_id("TDRC")) {
        Some(Frame::Timestamp(frame)) => date_of(&frame.timestamp),
        Some(Frame::Text(frame)) => shown(frame.value.clone())?,
        _ => text_of(tag, "TYER")?,
    };
    let day = text_of(tag, "TDAT")
        .filter(|day| year.len() == 4 && day.len() == 4 && day.bytes().all(|b| b.is_ascii_digit()));
    Some(match day {
        Some(day) => format!("{year}-{}-{}", &day[2..], &day[..2]),
        None => year,
    })
}

fn set_timestamp(tag: &mut Id3v2Tag, timestamp: Option<Timestamp>) {
    let encoding = encoding(tag);
    // What an ID3v2.3 tag has in its place, were it left unread.
    tag.retain(|frame| !["TDRC", "TYER", "TDAT", "TIME"].contains(&frame.id_str()));
    if let Some(timestamp) = timestamp {
        if tag.original_version() == Id3v2Version::V3 {
            let two = |first: u8, second: u8| format!("{first:02}{second:02}");
            let day = timestamp.day.zip(timestamp.month).map(|(day, month)| two(day, month));
            let time = timestamp.hour.zip(timestamp.minute).map(|(hour, minute)| two(hour, minute));
            let year = Some(format!("{:04}", timestamp.year));
            for (id, value) in [("TYER", year), ("TDAT", day), ("TIME", time)] {
                set_text(tag, id, value);
            }
            return;
        }
        let frame = TimestampFrame::new(frame_id("TDRC"), encoding, timestamp);
        tag.insert(Frame::Timestamp(frame));
    }
}

fn apply_id3(tag: &mut Id3v2Tag, edit: &Edit) -> Result<(), String> {
    let texts = [
        ("TIT2", &edit.title, false),
        ("TPE1", &edit.artist, true),
        ("TALB", &edit.album, false),
        ("TPE2", &edit.album_artist, true),
        ("TCON", &edit.genre, true),
        ("TCOM", &edit.composer, true),
    ];
    for (id, change, several) in texts {
        match change {
            Change::Keep => {}
            Change::Set(value) if several => {
                let value = frame_values(tag, value);
                set_text(tag, id, Some(value));
            }
            Change::Set(value) => set_text(tag, id, Some(value.clone())),
            Change::Clear => set_text(tag, id, None),
        }
    }
    match edit.date {
        Change::Keep => {}
        Change::Clear => set_timestamp(tag, None),
        Change::Set(date) => {
            if tag.original_version() == Id3v2Version::V3 && date.month.is_some() != date.day.is_some()
            {
                return Err(
                    "Its ID3v2.3 tag holds a year or a whole date, not a month alone.".to_owned(),
                );
            }
            set_timestamp(
                tag,
                Some(Timestamp {
                    year: date.year,
                    month: date.month,
                    day: date.day,
                    ..Timestamp::default()
                }),
            );
        }
    }
    let pairs = [
        ("TRCK", &edit.track_number, &edit.track_total),
        ("TPOS", &edit.disc_number, &edit.disc_total),
    ];
    for (id, number, total) in pairs {
        if number.is_keep() && total.is_keep() {
            continue;
        }
        let (had_number, had_total) = pair_of(tag, id);
        let now = (
            number.resolve(had_number, u32::to_string),
            total.resolve(had_total, u32::to_string),
        );
        let value = match now {
            (None, None) => None,
            (Some(number), None) => Some(number),
            // A total alone still stands behind a number: none.
            (number, Some(total)) => Some(format!("{}/{total}", number.as_deref().unwrap_or("0"))),
        };
        set_text(tag, id, value);
    }
    if !edit.recording_id.is_keep() {
        tag.retain(
            |frame| !matches!(frame, Frame::UniqueFileIdentifier(id) if id.owner == MUSICBRAINZ),
        );
        if let Change::Set(id) = &edit.recording_id {
            tag.insert(Frame::UniqueFileIdentifier(UniqueFileIdentifierFrame::new(
                MUSICBRAINZ.to_owned(),
                id.clone().into_bytes(),
            )));
        }
    }
    if !edit.release_id.is_keep() {
        tag.retain(|frame| {
            !matches!(
                frame,
                Frame::UserText(text) if text.description.eq_ignore_ascii_case(RELEASE_ID)
            )
        });
        if let Change::Set(id) = &edit.release_id {
            tag.insert(Frame::UserText(ExtendedTextFrame::new(
                encoding(tag),
                RELEASE_ID.to_owned(),
                id.clone(),
            )));
        }
    }
    match &edit.cover {
        Change::Keep => {}
        Change::Clear => tag.retain(|frame| !matches!(frame, Frame::Picture(_))),
        Change::Set(cover) => {
            // The picture the player shows gives way; any other stays.
            let shown = shown_picture((&*tag).into_iter().filter_map(|frame| match frame {
                Frame::Picture(frame) => Some(&frame.picture),
                _ => None,
            }));
            let mut at = 0;
            tag.retain(|frame| {
                if !matches!(frame, Frame::Picture(_)) {
                    return true;
                }
                at += 1;
                Some(at - 1) != shown
            });
            let (picture, _) = picture_of(cover, PictureType::CoverFront);
            let frame = AttachedPictureFrame::new(TextEncoding::Latin1, picture);
            tag.insert(Frame::Picture(frame));
        }
    }
    Ok(())
}

// Vorbis comments.

/// Says the comments, but for the pictures among them: each by its key,
/// which is one in any case.
fn say_comments(comments: &VorbisComments, all: &mut Snapshot) {
    all.say(VENDOR.to_owned(), comments.vendor().to_owned());
    for (key, value) in comments.items() {
        all.say(key.to_ascii_uppercase(), format!("{key}={value}"));
    }
}

/// The keys a total goes by, the one this writes first.
const TRACK_TOTALS: [&str; 2] = ["TRACKTOTAL", "TOTALTRACKS"];
const DISC_TOTALS: [&str; 2] = ["DISCTOTAL", "TOTALDISCS"];
/// The date; a year alone is what the player reads first.
const DATES: [&str; 2] = ["DATE", "YEAR"];

/// The number and the total a pair of comments says: the total under a
/// key of its own, else behind the number (`3/12`), as some write it.
fn comment_pair(
    comments: &VorbisComments,
    number: &str,
    totals: &[&str],
) -> (Option<String>, Option<String>) {
    let said = |key: &str| comments.get(key).map(str::trim).filter(|said| !said.is_empty());
    let whole = said(number);
    let (first, behind) = match whole.and_then(|whole| whole.split_once('/')) {
        Some((first, behind)) => (Some(first.trim()), Some(behind.trim())),
        None => (whole, None),
    };
    let total = totals.iter().find_map(|key| said(key)).or(behind);
    let kept = |part: Option<&str>| part.filter(|part| !part.is_empty()).map(str::to_owned);
    (kept(first), kept(total))
}

fn comment_tags(comments: &VorbisComments) -> Tags {
    let text = |keys: &[&str]| {
        keys.iter().find_map(|key| {
            shown(comments.get_all(key).collect::<Vec<_>>().join(BETWEEN))
        })
    };
    let (track_number, track_total) = comment_pair(comments, "TRACKNUMBER", &TRACK_TOTALS);
    let (disc_number, disc_total) = comment_pair(comments, "DISCNUMBER", &DISC_TOTALS);
    Tags {
        title: text(&["TITLE"]),
        artist: text(&["ARTIST"]),
        album: text(&["ALBUM"]),
        album_artist: text(&["ALBUMARTIST"]),
        genre: text(&["GENRE"]),
        composer: text(&["COMPOSER"]),
        date: text(&["YEAR"]).or_else(|| text(&["DATE"])),
        track_number,
        track_total,
        disc_number,
        disc_total,
        recording_id: text(&["MUSICBRAINZ_TRACKID"]),
        release_id: text(&["MUSICBRAINZ_ALBUMID"]),
        cover: pictures(comments.pictures().iter().map(|(picture, _)| picture.data())),
    }
}

/// Has `comments` say `values`, a comment each, or nothing, under the one
/// of `keys` they used first, else the first; no other of them is left to
/// say otherwise. They come where the first of those was, else last, and
/// every other comment stays where it is among the others.
fn set_comment(
    comments: &mut VorbisComments,
    keys: &[&str],
    values: impl IntoIterator<Item = String>,
) {
    let named = |used: &str| keys.iter().any(|key| key.eq_ignore_ascii_case(used));
    let mut items: Vec<(String, String)> = comments.take_items().collect();
    let first = items.iter().position(|(key, _)| named(key));
    // The key as the file spells it, which may be in small letters.
    let used = first.map_or(keys[0], |at| &items[at].0).to_owned();
    items.retain(|(key, _)| !named(key));
    let at = first.unwrap_or(items.len());
    items.splice(at..at, values.into_iter().map(|value| (used.clone(), value)));
    for (key, value) in items {
        comments.push(key, value);
    }
}

fn apply_comments(comments: &mut VorbisComments, edit: &Edit) {
    let texts: [(&[&str], &Change<String>, bool); 8] = [
        (&["TITLE"], &edit.title, false),
        (&["ARTIST"], &edit.artist, true),
        (&["ALBUM"], &edit.album, false),
        (&["ALBUMARTIST"], &edit.album_artist, true),
        (&["GENRE"], &edit.genre, true),
        (&["COMPOSER"], &edit.composer, true),
        (&["MUSICBRAINZ_TRACKID"], &edit.recording_id, false),
        (&["MUSICBRAINZ_ALBUMID"], &edit.release_id, false),
    ];
    for (keys, change, several) in texts {
        match change {
            Change::Keep => {}
            Change::Set(value) if several => {
                let values = values::distinct([value.as_str()]);
                set_comment(comments, keys, values.into_iter().map(str::to_owned));
            }
            Change::Set(value) => set_comment(comments, keys, Some(value.clone())),
            Change::Clear => set_comment(comments, keys, None),
        }
    }
    match edit.date {
        Change::Keep => {}
        // A date is a DATE, whatever said the year before: spelled as
        // the file spells it.
        Change::Set(date) => {
            set_comment(comments, &DATES[1..], None);
            set_comment(comments, &DATES[..1], Some(date.to_string()));
        }
        Change::Clear => set_comment(comments, &DATES, None),
    }
    let pairs: [CommentPair<'_>; 2] = [
        ("TRACKNUMBER", &TRACK_TOTALS, &edit.track_number, &edit.track_total),
        ("DISCNUMBER", &DISC_TOTALS, &edit.disc_number, &edit.disc_total),
    ];
    for (key, totals, number, total) in pairs {
        if number.is_keep() && total.is_keep() {
            continue;
        }
        // Both are written anew, each under its own key: a total that
        // stood behind the number is neither lost nor said twice.
        let (had_number, had_total) = comment_pair(comments, key, totals);
        set_comment(comments, &[key], number.resolve(had_number, u32::to_string));
        set_comment(comments, totals, total.resolve(had_total, u32::to_string));
    }
}

// MP4.

/// The number and the total of a `trkn` or `disk` atom; zero is none.
fn atom_pair(ilst: &Ilst, ident: &[u8; 4]) -> (Option<u16>, Option<u16>) {
    let data = ilst
        .get(&AtomIdent::Fourcc(*ident))
        .and_then(|atom| match atom.data().next() {
            Some(AtomData::Unknown { data, .. }) if data.len() >= 6 => Some(data.clone()),
            _ => None,
        });
    let Some(data) = data else {
        return (None, None);
    };
    let read = |at: usize| Some(u16::from_be_bytes([data[at], data[at + 1]])).filter(|&n| n > 0);
    (read(2), read(4))
}

/// The atoms in this order, two of one name apart. Lofty adds an atom to
/// the one of its name and keeps them apart only as it reads them: so they
/// are written, into a file of nothing else in memory, and read.
fn as_listed(atoms: Vec<Atom<'static>>) -> Result<Ilst, LoftyError> {
    let holding = |name: &[u8; 4], held: &[u8]| -> io::Result<Vec<u8>> {
        let size = u32::try_from(held.len() + 8)
            .map_err(|_| io::Error::other("the tags are larger than an M4A file holds"))?;
        Ok([&size.to_be_bytes(), name, held].concat())
    };
    let mut held = Vec::new();
    for atom in atoms {
        let mut alone = Ilst::default();
        alone.insert(atom);
        let mut bytes = Vec::new();
        alone.dump_to(&mut bytes, WriteOptions::default())?;
        // Within a list of its own, whose size and name come first.
        held.extend_from_slice(bytes.get(8..).unwrap_or_default());
    }
    if held.is_empty() {
        return Ok(Ilst::default());
    }
    let mut file = holding(b"ftyp", b"M4A \0\0\0\0")?;
    let list = [&[0; 4], holding(b"ilst", &held)?.as_slice()].concat();
    file.extend(holding(b"moov", &holding(b"udta", &holding(b"meta", &list)?)?)?);
    let options = ParseOptions::new().read_properties(false).parsing_mode(ParsingMode::Strict);
    let read = Mp4File::read_from(&mut io::Cursor::new(file), options)?;
    Ok(read.ilst().cloned().unwrap_or_default())
}

/// Has `ilst` hold `atom` in the place of whatever it has of `ident`, in
/// whichever letters that is named.
fn set_atom(ilst: &mut Ilst, ident: &AtomIdent<'_>, atom: Option<Atom<'static>>) {
    let name = atom_name(ident);
    ilst.retain(|other| match other.ident() {
        AtomIdent::Fourcc(_) => other.ident() != ident,
        AtomIdent::Freeform { .. } => !atom_name(other.ident()).eq_ignore_ascii_case(&name),
    });
    if let Some(atom) = atom {
        ilst.insert(atom);
    }
}

fn apply_mp4(ilst: &mut Ilst, edit: &Edit) -> Result<(), String> {
    let field = |code: &[u8; 4]| AtomIdent::Fourcc(*code);
    let named = |name: &'static str| AtomIdent::Freeform {
        mean: ITUNES.into(),
        name: name.into(),
    };
    let date = match edit.date {
        Change::Keep => Change::Keep,
        Change::Set(date) => Change::Set(date.to_string()),
        Change::Clear => Change::Clear,
    };
    let texts: [(AtomIdent<'static>, Change<String>, bool); 9] = [
        (field(b"\xa9nam"), edit.title.clone(), false),
        (field(b"\xa9ART"), edit.artist.clone(), true),
        (field(b"\xa9alb"), edit.album.clone(), false),
        (field(b"aART"), edit.album_artist.clone(), true),
        (field(b"\xa9gen"), edit.genre.clone(), true),
        (field(b"\xa9wrt"), edit.composer.clone(), true),
        (field(b"\xa9day"), date, false),
        (named(RECORDING_ID), edit.recording_id.clone(), false),
        (named(RELEASE_ID), edit.release_id.clone(), false),
    ];
    for (ident, change, several) in texts {
        match change {
            Change::Keep => {}
            Change::Set(value) if several => {
                let values = values::distinct([value.as_str()]);
                let data = values.into_iter().map(|value| AtomData::UTF8(value.to_owned()));
                set_atom(ilst, &ident, Atom::from_collection(ident.clone(), data.collect()));
            }
            Change::Set(value) => {
                let atom = Atom::new(ident.clone(), AtomData::UTF8(value));
                set_atom(ilst, &ident, Some(atom));
            }
            Change::Clear => set_atom(ilst, &ident, None),
        }
    }
    let pairs: [AtomPair<'_>; 2] = [
        (b"trkn", 8, &edit.track_number, &edit.track_total),
        (b"disk", 6, &edit.disc_number, &edit.disc_total),
    ];
    for (ident, length, number, total) in pairs {
        if number.is_keep() && total.is_keep() {
            continue;
        }
        let (had_number, had_total) = atom_pair(ilst, ident);
        let fits = |number: &u32| {
            u16::try_from(*number).map_err(|_| "An M4A file holds numbers up to 65535.".to_owned())
        };
        // Zero is how the atom says none.
        let now = |change: &Change<u32>, had: Option<u16>| {
            change.resolve(had.map(Ok), fits).unwrap_or(Ok(0))
        };
        let (number, total) = (now(number, had_number)?, now(total, had_total)?);
        let ident = AtomIdent::Fourcc(*ident);
        // The atom as long as it was, with what else it holds.
        let mut data = match ilst.get(&ident).and_then(|atom| atom.data().next()) {
            Some(AtomData::Unknown { data, .. }) if data.len() >= 6 => data.clone(),
            _ => vec![0; length],
        };
        if number == 0 && total == 0 {
            set_atom(ilst, &ident, None);
            continue;
        }
        data[2..4].copy_from_slice(&number.to_be_bytes());
        data[4..6].copy_from_slice(&total.to_be_bytes());
        let data = AtomData::Unknown {
            code: DataType::Reserved,
            data,
        };
        set_atom(ilst, &ident, Some(Atom::new(ident.clone(), data)));
    }
    match &edit.cover {
        Change::Keep => {}
        Change::Clear => ilst.remove_pictures(),
        Change::Set(cover) => {
            // The first picture is the one shown: the new one takes its
            // place, ahead of the rest.
            let rest: Vec<Picture> = ilst
                .pictures()
                .map(|pictures| pictures.skip(1).cloned().collect())
                .unwrap_or_default();
            ilst.remove_pictures();
            ilst.insert_picture(picture_of(cover, PictureType::Other).0);
            for picture in rest {
                ilst.insert_picture(picture);
            }
        }
    }
    Ok(())
}

/// A number and its total in Vorbis comments: the number's key, the keys
/// a total goes by, and what is to become of each.
type CommentPair<'a> = (&'a str, &'a [&'a str], &'a Change<u32>, &'a Change<u32>);

/// A number and its total in an MP4 atom: the atom, how long a new one
/// is, and what is to become of each.
type AtomPair<'a> = (&'a [u8; 4], usize, &'a Change<u32>, &'a Change<u32>);
