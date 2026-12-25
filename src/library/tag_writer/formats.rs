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
//! nothing is taken out with them.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use lofty::aac::AacFile;
use lofty::config::{ParseOptions, ParsingMode, WriteOptions};
use lofty::error::LoftyError;
use lofty::file::{AudioFile, FileType};
use lofty::flac::FlacFile;
use lofty::id3::v2::{
    AttachedPictureFrame, Frame, FrameId, Id3v2Tag, Id3v2Version, TextInformationFrame,
    TimestampFrame,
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
use super::{Change, Cover, CoverKind, Edit, Tags};
use crate::library::values::{self, BETWEEN};

/// What lists the artists of a credit one by one, beside the credit: a
/// comment, a user text frame or a free-form atom, in any case.
const LISTED_ARTISTS: &str = "ARTISTS";
/// Whose that free-form atom is: another program's own is not read.
const ITUNES: &str = "com.apple.iTunes";
/// What the genres' frame goes by while Lofty writes it into an ID3v2.3
/// tag: under its own name they are put in another form, one that has no
/// place for the nulls some programs part them by.
const GENRE_STAND_IN: &str = "T618";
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
    Id3 { tag: Id3v2Tag, beside: String },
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
    let mut tag = tag.unwrap_or_else(|| older.map(upgraded).unwrap_or_default());
    // A date of ID3v2.4 in an ID3v2.3 tag is one of ID3v2.3 once written.
    if tag.original_version() == Id3v2Version::V3
        && let Some(Frame::Timestamp(frame)) = tag.get(&frame_id("TDRC"))
    {
        let date = frame.timestamp;
        set_timestamp(&mut tag, Some(date));
    }
    Loaded::Id3 { tag, beside }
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
    let mut parts = text.trim().splitn(3, '-');
    let year = parts.next().filter(|year| year.len() == 4)?;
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
    pub(super) fn snapshot(&self) -> Vec<String> {
        let mut places = Places::default();
        let mut said = match self {
            Self::Id3 { tag, beside } => {
                let mut said = vec![format!("flags {:?}", tag.flags()), format!("beside {beside}")];
                said.extend(tag.into_iter().map(|frame| {
                    let place = places.next(match frame {
                        Frame::UserText(text) => format!("TXXX {}", text.description),
                        frame => frame.id_str().to_owned(),
                    });
                    format!("{place} {}", frame_said(frame))
                }));
                said
            }
            Self::Flac(file) => {
                let mut said = Vec::new();
                // A FLAC file is written no block of comments that hold
                // nothing: the name of what made it, which is all such a
                // block says, is no tag.
                if let Some(comments) = file.vorbis_comments() {
                    if comments.items().next().is_some() {
                        said.extend(comments_said(comments, &mut places));
                    }
                    // In the order they are written in, those among the
                    // comments first.
                    said.extend(pictures_said(comments.pictures(), &mut places));
                }
                said.extend(pictures_said(file.pictures(), &mut places));
                said
            }
            Self::Ogg(comments) => {
                let mut said = comments_said(comments, &mut places);
                said.extend(pictures_said(comments.pictures(), &mut places));
                said
            }
            Self::Mp4(ilst) => ilst
                .into_iter()
                .map(|atom| {
                    let pictures: Vec<String> = atom
                        .data()
                        .filter_map(|data| match data {
                            AtomData::Picture(picture) => Some(hash(picture.data())),
                            _ => None,
                        })
                        .collect();
                    let place = places.next(format!("{:?}", atom.ident()));
                    format!("{place} {atom:?} {pictures:?}")
                })
                .collect(),
        };
        said.sort();
        said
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
                    date: match tag.get(&frame_id("TDRC")) {
                        Some(Frame::Timestamp(frame)) => Some(date_of(&frame.timestamp)),
                        Some(Frame::Text(frame)) => shown(frame.value.clone()),
                        _ => older_date(tag),
                    },
                    track_number,
                    track_total,
                    disc_number,
                    disc_total,
                    cover: tag.into_iter().any(|frame| matches!(frame, Frame::Picture(_))),
                }
            }
            Self::Flac(file) => {
                let comments = file.vorbis_comments();
                let mut tags = comments.map(comment_tags).unwrap_or_default();
                tags.cover |= !file.pictures().is_empty();
                tags
            }
            Self::Ogg(comments) => comment_tags(comments),
            Self::Mp4(ilst) => {
                let text = |ident: &[u8; 4]| {
                    let ident = AtomIdent::Fourcc(*ident);
                    let values: Vec<&str> = ilst
                        .into_iter()
                        .filter(|atom| *atom.ident() == ident)
                        .flat_map(Atom::data)
                        .filter_map(|data| match data {
                            AtomData::UTF8(text) | AtomData::UTF16(text) => Some(text.as_str()),
                            _ => None,
                        })
                        .collect();
                    shown(values.join(BETWEEN))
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
                    cover: ilst.pictures().is_some_and(|mut pictures| pictures.next().is_some()),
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

    /// Writes the tags into `file`, a copy of the file they were read
    /// from. They are not to be asked for anything after.
    pub(super) fn save(&mut self, file: &mut Rewrite<'_>) -> Result<(), LoftyError> {
        file.rewind()?;
        let options = WriteOptions::default();
        match self {
            Self::Id3 { tag, .. } if tag.original_version() == Id3v2Version::V3 => {
                let mut options = options;
                let options = options.use_id3v23(true);
                let flags = *tag.flags();
                let mut written = Id3v2Tag::default();
                written.set_flags(flags);
                let mut length = None;
                for frame in std::mem::take(tag) {
                    written.insert(match frame {
                        // A checksum in the tag is of what Lofty wrote:
                        // nothing is renamed under it.
                        Frame::Text(genre) if genre.id().as_str() == "TCON" && !flags.crc => {
                            let mut stand_in = TextInformationFrame::new(
                                frame_id(GENRE_STAND_IN),
                                genre.encoding,
                                genre.value.to_string(),
                            );
                            stand_in.set_flags(genre.flags());
                            length = Some(stand_in.as_bytes(true).len());
                            Frame::Text(stand_in)
                        }
                        frame => frame,
                    });
                }
                written.save_to(file, options)?;
                if let Some(length) = length {
                    name_genre(file, length)?;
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

/// Gives the genres' frame its own name back in `file`, where it was
/// written under [`GENRE_STAND_IN`] with `length` bytes in it.
fn name_genre(file: &mut Rewrite<'_>, length: usize) -> io::Result<()> {
    let mut wanted = GENRE_STAND_IN.as_bytes().to_vec();
    wanted.extend(u32::try_from(length).unwrap_or(u32::MAX).to_be_bytes());
    let mut held: Vec<u8> = Vec::new();
    // Where in the file what is held starts.
    let mut start = 0_u64;
    let mut buffer = vec![0; 64 * 1024];
    file.rewind()?;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Err(io::Error::other("the genre is not where it was written"));
        }
        held.extend(&buffer[..count]);
        if let Some(at) = held.windows(wanted.len()).position(|bytes| bytes == wanted) {
            file.seek(SeekFrom::Start(start + at as u64))?;
            return file.write_all(b"TCON");
        }
        // It may have begun at the end of this.
        let passed = held.len().saturating_sub(wanted.len() - 1);
        held.drain(..passed);
        start += passed as u64;
    }
}

/// The places of what goes by one name, as they are come by.
#[derive(Default)]
struct Places(HashMap<String, usize>);

impl Places {
    /// The next place of `name`, as a snapshot says it.
    fn next(&mut self, name: String) -> String {
        let place = self.0.entry(name.clone()).or_default();
        *place += 1;
        format!("{name}#{place}")
    }
}

fn hash(bytes: &[u8]) -> String {
    crate::hex(&Sha256::digest(bytes))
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

fn pictures_said(
    pictures: &[(Picture, PictureInformation)],
    places: &mut Places,
) -> Vec<String> {
    pictures
        .iter()
        .map(|(picture, information)| {
            let place = places.next("picture".to_owned());
            format!("{place} {picture:?} {information:?} {}", hash(picture.data()))
        })
        .collect()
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

/// The date of an ID3v2.3 tag: a year, and a frame of its own with the day
/// and the month.
fn older_date(tag: &Id3v2Tag) -> Option<String> {
    let year = text_of(tag, "TYER")?;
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

/// The comments but for the pictures among them, each with its place
/// among those of its key, which is one in any case.
fn comments_said(comments: &VorbisComments, places: &mut Places) -> Vec<String> {
    let mut said = vec![format!("vendor {}", comments.vendor())];
    said.extend(comments.items().map(|(key, value)| {
        format!("{} {key}={value}", places.next(key.to_ascii_uppercase()))
    }));
    said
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
        cover: !comments.pictures().is_empty(),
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
    let texts: [(&[&str], &Change<String>, bool); 6] = [
        (&["TITLE"], &edit.title, false),
        (&["ARTIST"], &edit.artist, true),
        (&["ALBUM"], &edit.album, false),
        (&["ALBUMARTIST"], &edit.album_artist, true),
        (&["GENRE"], &edit.genre, true),
        (&["COMPOSER"], &edit.composer, true),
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

/// Has `ilst` hold `atom` in the place of whatever it has of `ident`.
fn set_atom(ilst: &mut Ilst, ident: &AtomIdent<'_>, atom: Option<Atom<'static>>) {
    ilst.retain(|other| other.ident() != ident);
    if let Some(atom) = atom {
        ilst.insert(atom);
    }
}

fn apply_mp4(ilst: &mut Ilst, edit: &Edit) -> Result<(), String> {
    let texts: [(&[u8; 4], Change<String>, bool); 7] = [
        (b"\xa9nam", edit.title.clone(), false),
        (b"\xa9ART", edit.artist.clone(), true),
        (b"\xa9alb", edit.album.clone(), false),
        (b"aART", edit.album_artist.clone(), true),
        (b"\xa9gen", edit.genre.clone(), true),
        (b"\xa9wrt", edit.composer.clone(), true),
        (
            b"\xa9day",
            match edit.date {
                Change::Keep => Change::Keep,
                Change::Set(date) => Change::Set(date.to_string()),
                Change::Clear => Change::Clear,
            },
            false,
        ),
    ];
    for (ident, change, several) in texts {
        let ident = AtomIdent::Fourcc(*ident);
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
