//! Writes tags into the user's files: the one place the library changes a
//! file it did not make. UI-free, and of no use to the editor alone: what
//! finds duplicates or looks tags up says what to change with an [`Edit`]
//! as the editor does.
//!
//! An [`Edit`] names each field once, and says of it that it stays, is set
//! or is cleared ([`Change`]): a field nobody named cannot be written by
//! mistake, and clearing one is not leaving it alone.
//!
//! A write ([`Undo::write`]) never writes into the file it is given. It reads the tags
//! from the file, then reads the file whole, once, for the copy and the
//! comparison: what it read is written beside the file with its new tags
//! (the copy, written once), the copy is read back (its tags are to be
//! what was meant and nothing else, and its sound what was read), and
//! only then is the copy put in the file's place, in one step of the
//! file system.
//! The file is in memory meanwhile, and a second time while what writes
//! its tags (Lofty) has it. Whatever fails before that step leaves the
//! file as it was; so does a crash, which leaves only a copy the library
//! takes for no track of its own (`.618tag`) and takes away at a later
//! scan, once it is plainly nobody's ([`remove_abandoned_copy`]).
//!
//! The tags are changed in the form the file has them (`formats`): no tag
//! is turned into one of another kind or version, and what this knows
//! nothing of is written back as it was read. A file whose tags cannot be
//! written back whole is not written at all ([`WriteError::Unwritable`]),
//! and [`inspect_all`] says so before anyone types.
//!
//! What a batch of edits changed can be taken back while its [`Undo`] is
//! kept.

mod audio;
mod formats;
mod replace;
#[cfg(test)]
mod tests;
mod undo;

use std::collections::HashMap;
use std::fmt;
use std::fs::Metadata;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

pub(crate) use replace::remove_abandoned_copy;
pub(crate) use undo::Undo;
use undo::{Kept, Left, Shelf, Whole};

/// The bytes of a cover that is embedded, at most: what a FLAC picture
/// block holds, less what else is in one.
const MOST_COVER: usize = 16 * 1024 * 1024 - 4096;

const CHANGES_OTHERS: &str =
    "Its tags cannot be written back as they are: other tags of it would change.";

const HELD: &str = "Another program has it open, and Windows replaces no file that is.";

/// What becomes of one field.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum Change<T> {
    /// It stays as the file has it, whatever that is.
    #[default]
    Keep,
    Set(T),
    /// The file is to have none.
    Clear,
}

impl<T> Change<T> {
    pub(crate) fn is_keep(&self) -> bool {
        matches!(self, Self::Keep)
    }

    /// What a field holds once this is done to it: what it `had`, what
    /// this sets, as `written` writes it in the field's own form, or
    /// nothing.
    fn resolve<U>(&self, had: Option<U>, written: impl FnOnce(&T) -> U) -> Option<U> {
        match self {
            Self::Keep => had,
            Self::Set(value) => Some(written(value)),
            Self::Clear => None,
        }
    }
}

impl Change<String> {
    /// `text` as the value of a field: cleared when it is blank.
    pub(crate) fn text(text: &str) -> Self {
        match text.trim() {
            "" => Self::Clear,
            text => Self::Set(text.to_owned()),
        }
    }
}

/// When a track was released: a year, or a month or a day of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Date {
    year: u16,
    month: Option<u8>,
    day: Option<u8>,
}

impl Date {
    /// `2001`, `2001-02` or `2001-02-03`; none of anything else.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let mut parts = text.trim().split('-');
        let digits = |part: &str, length: usize| {
            (part.len() == length && part.bytes().all(|byte| byte.is_ascii_digit())).then_some(())
        };
        let year = parts.next()?;
        digits(year, 4)?;
        let year: u16 = year.parse().ok().filter(|&year| year > 0)?;
        let mut small = |most: u8| -> Option<Option<u8>> {
            match parts.next() {
                None => Some(None),
                Some(part) => {
                    digits(part, 2)?;
                    let number: u8 = part.parse().ok()?;
                    (1..=most).contains(&number).then_some(Some(number))
                }
            }
        };
        let month = small(12)?;
        let day = small(31)?;
        parts.next().is_none().then_some(Self { year, month, day })
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}", self.year)?;
        if let Some(month) = self.month {
            write!(f, "-{month:02}")?;
            if let Some(day) = self.day {
                write!(f, "-{day:02}")?;
            }
        }
        Ok(())
    }
}

/// What kind of picture a [`Cover`] is: the two every tag takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoverKind {
    Png,
    Jpeg,
}

/// A picture to embed as a track's cover: a PNG or a JPEG that reads as
/// one, as its file has it. It is not scaled or coded again.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Cover {
    kind: CoverKind,
    data: Arc<[u8]>,
}

impl Cover {
    /// The picture these bytes are; or why they are none to embed.
    pub(crate) fn from_bytes(data: Vec<u8>) -> Result<Self, String> {
        let kind = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            CoverKind::Png
        } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
            CoverKind::Jpeg
        } else {
            return Err("It is neither a PNG nor a JPEG picture.".to_owned());
        };
        if data.len() > MOST_COVER {
            return Err("It is larger than a tag holds (16 MB).".to_owned());
        }
        let said = image::ImageReader::new(std::io::Cursor::new(&data[..]))
            .with_guessed_format()
            .map_err(|error| error.to_string())
            .and_then(|reader| reader.into_dimensions().map_err(|error| error.to_string()));
        match said {
            Ok((width, height)) if width > 0 && height > 0 => Ok(Self {
                kind,
                data: data.into(),
            }),
            Ok(_) => Err("It is a picture with no pixels.".to_owned()),
            Err(error) => Err(format!("It does not read as a picture: {error}")),
        }
    }

    /// The picture in the file at `path`.
    pub(crate) fn read(path: &Path) -> Result<Self, String> {
        let size = std::fs::metadata(path)
            .map_err(|error| error.to_string())?
            .len();
        if size > MOST_COVER as u64 {
            return Err("It is larger than a tag holds (16 MB).".to_owned());
        }
        Self::from_bytes(std::fs::read(path).map_err(|error| error.to_string())?)
    }

    pub(crate) fn kind(&self) -> CoverKind {
        self.kind
    }

    pub(crate) fn data(&self) -> &[u8] {
        &self.data
    }
}

impl fmt::Debug for Cover {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Cover({:?}, {} bytes)", self.kind, self.data.len())
    }
}

/// What to change of a file's tags: every field of it stays unless it
/// says otherwise.
///
/// Setting the cover puts the picture in the place of the one the player
/// shows (the front cover, else the first picture) and keeps any other;
/// clearing it takes every embedded picture out, since the player shows
/// whichever is left.
///
/// The artist, the album artist, the genre and the composer take several
/// values, a `;` between them ([`super::values`]): each is written as a
/// value of its own where the tag has a form for that.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Edit {
    pub(crate) title: Change<String>,
    pub(crate) artist: Change<String>,
    pub(crate) album: Change<String>,
    pub(crate) album_artist: Change<String>,
    pub(crate) genre: Change<String>,
    pub(crate) composer: Change<String>,
    pub(crate) date: Change<Date>,
    pub(crate) track_number: Change<u32>,
    pub(crate) track_total: Change<u32>,
    pub(crate) disc_number: Change<u32>,
    pub(crate) disc_total: Change<u32>,
    /// The MusicBrainz ids of the recording and of the release, a UUID
    /// each, as the player reads them. The id of the track on its release,
    /// which other programs write beside them, is neither.
    pub(crate) recording_id: Change<String>,
    pub(crate) release_id: Change<String>,
    pub(crate) cover: Change<Cover>,
}

impl Edit {
    /// Whether it changes nothing, whatever the file.
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether it changes the cover.
    pub(crate) fn changes_cover(&self) -> bool {
        !self.cover.is_keep()
    }

    /// Whether it names what the library tells albums apart by: written
    /// into some songs of an album and not into the others, it makes two
    /// of it.
    pub(crate) fn refiles(&self) -> bool {
        !(self.release_id.is_keep() && self.album.is_keep() && self.album_artist.is_keep())
    }

    /// The same edit without that.
    pub(crate) fn without_album(self) -> Self {
        Self {
            release_id: Change::Keep,
            album: Change::Keep,
            album_artist: Change::Keep,
            ..self
        }
    }

    /// The same edit with blank text cleared rather than set: a tag of
    /// nothing is no tag. Several values are each said once.
    fn tidied(&self) -> Self {
        let tidy = |change: &Change<String>| match change {
            Change::Set(text) => Change::text(text),
            other => other.clone(),
        };
        let several = |change: &Change<String>| match change {
            Change::Set(text) => {
                super::values::joined([text.as_str()]).map_or(Change::Clear, Change::Set)
            }
            other => other.clone(),
        };
        Self {
            title: tidy(&self.title),
            artist: several(&self.artist),
            album: tidy(&self.album),
            album_artist: several(&self.album_artist),
            genre: several(&self.genre),
            composer: several(&self.composer),
            recording_id: tidy(&self.recording_id),
            release_id: tidy(&self.release_id),
            ..self.clone()
        }
    }
}

/// What a file's tags say in the fields an [`Edit`] names, as they are
/// written in it: a date whole, a number with the zeros it has, and every
/// value of a field that has several (`; ` between them).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Tags {
    pub(crate) title: Option<String>,
    pub(crate) artist: Option<String>,
    pub(crate) album: Option<String>,
    pub(crate) album_artist: Option<String>,
    pub(crate) genre: Option<String>,
    pub(crate) composer: Option<String>,
    pub(crate) date: Option<String>,
    pub(crate) track_number: Option<String>,
    pub(crate) track_total: Option<String>,
    pub(crate) disc_number: Option<String>,
    pub(crate) disc_total: Option<String>,
    pub(crate) recording_id: Option<String>,
    pub(crate) release_id: Option<String>,
    /// What tells the pictures it has embedded from any others, when it
    /// has some.
    pub(crate) cover: Option<Whole>,
}

/// A file as [`inspect_all`] found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Inspected {
    pub(crate) tags: Tags,
    /// Why [`write`] would refuse it, when it would.
    pub(crate) unwritable: Option<String>,
}

/// What [`write`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The file has the new tags.
    Written,
    /// The file said all of it already, and was not touched.
    Unchanged,
}

/// Why a file was not written. Its file is as it was in every case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WriteError {
    /// The file takes no tags from this: it or its folder is read-only,
    /// its kind is one whose tags cannot be written, or its tags cannot
    /// be written back whole. Known from the file and its folder where
    /// they tell, and else from the copy, whose tags did not read back as
    /// meant.
    Unwritable(String),
    /// The edit asks what the file's tags cannot say.
    Invalid(String),
    /// The write was tried and did not come through.
    Failed(String),
    /// The file is not as the save that is taken back left it: it is not
    /// that save's any more.
    Changed,
    /// The file does not say any more what it said when the edit was made.
    Outdated,
    /// It was written, and taken back since: another file of its album
    /// could not be, and what the album is told by goes into all or none.
    TakenBack,
    /// It is not taken back, as another file of its album cannot be.
    Together,
    /// There is no such file any more, though the folder of the library that
    /// it was in is there: it was deleted, and is of no album.
    Gone,
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unwritable(why) | Self::Invalid(why) | Self::Failed(why) => f.write_str(why),
            Self::Changed => f.write_str("The file changed since its tags were saved."),
            Self::Outdated => f.write_str(
                "Its file was changed after it was read here. Look at it again, then save.",
            ),
            Self::TakenBack => f.write_str(
                "It is as it was: what its album is told by goes into every song of it or none.",
            ),
            Self::Together => f.write_str("It stays as the rest of its album does."),
            Self::Gone => f.write_str("The library has no such file any more."),
        }
    }
}

impl std::error::Error for WriteError {}

/// What each of the files at `paths` says in the fields an [`Edit`]
/// names, and whether it can be written; or why it cannot even be read.
/// Writes nothing to the files; it does try their folders, by making a
/// file there and taking it away: each folder once, however many of the
/// files are in it.
pub(crate) fn inspect_all(paths: &[PathBuf]) -> Vec<Result<Inspected, String>> {
    inspect_with(paths, replace::folder_unwritable)
}

/// What the folders tried so far said: why each takes no file, when it
/// takes none.
type Folders = HashMap<PathBuf, Option<String>>;

/// [`inspect_all`], with the trying of a folder given: `try_folder` is
/// asked of a file whose folder was not tried yet.
fn inspect_with(
    paths: &[PathBuf],
    mut try_folder: impl FnMut(&Path) -> Option<String>,
) -> Vec<Result<Inspected, String>> {
    let mut folders = Folders::new();
    paths
        .iter()
        .map(|path| inspected(path, &mut folders, &mut try_folder))
        .collect()
}

fn inspected(
    path: &Path,
    folders: &mut Folders,
    try_folder: &mut impl FnMut(&Path) -> Option<String>,
) -> Result<Inspected, String> {
    guarded(|| {
        let real = std::fs::canonicalize(path).map_err(|error| error.to_string())?;
        let kind = formats::kind(&real)?;
        let (loaded, lossy) = formats::load(&real, kind)?;
        let unwritable = replace::unwritable(&real)
            .or_else(|| {
                let folder = real.parent().unwrap_or(&real);
                folders
                    .entry(folder.to_path_buf())
                    .or_insert_with(|| try_folder(&real))
                    .clone()
            })
            .or(lossy);
        Ok(Inspected {
            tags: loaded.tags(),
            unwritable,
        })
    })
    .unwrap_or_else(|| Err("Its tags cannot be read.".to_owned()))
}

/// Whether `path` is named as the copies [`write`] makes beside the files
/// it writes, and [`inspect_all`] beside those it tries: what comes and
/// goes under such a name is no track, and no folder of them.
pub(crate) fn is_copy(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(replace::maker)
        .is_some()
}

/// What a test has happen or fail in the middle of a write. By default
/// nothing happens, and the copy is put in the file's place by a rename.
struct Hooks<'a> {
    /// Given the copy once it is written, before it is read back.
    copied: &'a dyn Fn(&Path),
    /// Runs once the copy is written and checked, before the file is
    /// looked at a last time.
    meanwhile: &'a dyn Fn(),
    /// The step that puts the copy in the file's place.
    put: &'a dyn Fn(&Path, &Path) -> std::io::Result<()>,
}

impl Default for Hooks<'_> {
    fn default() -> Self {
        Self {
            copied: &|_| (),
            meanwhile: &|| (),
            put: &|from, to| std::fs::rename(from, to),
        }
    }
}

/// Changes the tags of the file at `path` as `edit` says, and nothing
/// else of it. The file is replaced whole or not at all. With `shelf`,
/// what takes the edit back is kept, its pictures there: none of a file
/// that was not written, nor where it could not be kept. A file that does
/// not say what is `expected` of it is not written.
fn write(
    path: &Path,
    edit: &Edit,
    expected: Option<&Tags>,
    shelf: Option<&mut Shelf>,
    hooks: &Hooks,
) -> Result<(Outcome, Option<Kept>), WriteError> {
    guarded(|| written(path, edit, expected, shelf, hooks)).unwrap_or_else(|| Err(gave_up()))
}

/// Gives the file at `path` back the tags it had before the edit `kept`
/// is of, unless something else was done to it since.
fn take_back(path: &Path, kept: &Kept, shelf: &mut Shelf, hooks: &Hooks) -> Result<(), WriteError> {
    guarded(|| taken_back(path, kept, shelf, hooks)).unwrap_or_else(|| Err(gave_up()))
}

fn gave_up() -> WriteError {
    WriteError::Failed("Its tags could not be worked out.".to_owned())
}

fn failed(error: std::io::Error) -> WriteError {
    WriteError::Failed(error.to_string())
}

fn written(
    path: &Path,
    edit: &Edit,
    expected: Option<&Tags>,
    shelf: Option<&mut Shelf>,
    hooks: &Hooks,
) -> Result<(Outcome, Option<Kept>), WriteError> {
    let mut edit = edit.tidied();
    if edit.is_empty() {
        return Ok((Outcome::Unchanged, None));
    }
    for id in [&mut edit.recording_id, &mut edit.release_id] {
        if let Change::Set(id) = id {
            *id = musicbrainz_id(id).ok_or_else(|| {
                WriteError::Invalid(format!("\u{201c}{id}\u{201d} is no MusicBrainz id."))
            })?;
        }
    }
    let mut file = Opened::at(path)?;
    if expected.is_some_and(|expected| *expected != file.loaded.tags()) {
        return Err(WriteError::Outdated);
    }
    let was = file.loaded.snapshot();
    // What cannot be kept, for want of room on the disk, is no reason not
    // to write: what is kept already leaves that room to the file.
    let before = shelf.and_then(|shelf| {
        let before = file.loaded.before(&edit, shelf);
        before.inspect_err(|_| shelf.clear()).ok()
    });
    file.loaded.apply(&edit).map_err(WriteError::Invalid)?;
    let wanted = file.loaded.snapshot();
    if wanted == was {
        return Ok((Outcome::Unchanged, None));
    }
    // Both are sorted: what the edit does not name is to be in the second
    // as it was read, before any of it was put in another form.
    let lost = |said: &formats::Said| {
        !formats::touches(&edit, &said.name) && wanted.binary_search(said).is_err()
    };
    if was.iter().any(lost) {
        return Err(WriteError::Unwritable(CHANGES_OTHERS.to_owned()));
    }
    let modified = file.metadata.modified().ok();
    let real = file.path.clone();
    file.replace(|read_back| read_back == wanted, None, hooks)?;
    let kept = before.and_then(|before| {
        Some(Kept {
            before,
            said: undo::whole(&was),
            modified,
            left: Left::of(&std::fs::metadata(&real).ok()?, undo::whole(&wanted)),
        })
    });
    Ok((Outcome::Written, kept))
}

fn taken_back(
    path: &Path,
    kept: &Kept,
    shelf: &mut Shelf,
    hooks: &Hooks,
) -> Result<(), WriteError> {
    let mut file = Opened::at(path)?;
    if !kept.left.is(&file.metadata) || undo::whole(&file.loaded.snapshot()) != kept.left.said {
        return Err(WriteError::Changed);
    }
    file.loaded.put_back(&kept.before, shelf).map_err(failed)?;
    file.replace(
        |read_back| undo::whole(read_back) == kept.said,
        kept.modified,
        hooks,
    )
}

/// Why the file at `path` would not be given back the tags it had before
/// the edit `kept` is of, as far as it tells without being tried. A file that
/// another program has open is asked again until `patience` ends: it may be
/// one that looks at every file that is written.
fn hindrance(
    path: &Path,
    kept: &Kept,
    folders: &mut Folders,
    patience: &mut Patience,
) -> Option<WriteError> {
    let real = match std::fs::canonicalize(path) {
        Ok(real) => real,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(WriteError::Gone),
        Err(error) => return Some(failed(error)),
    };
    match std::fs::metadata(&real) {
        Ok(metadata) if kept.left.is(&metadata) => {}
        Ok(_) => return Some(WriteError::Changed),
        Err(error) => return Some(failed(error)),
    }
    let folder = real.parent().unwrap_or(&real);
    replace::unwritable(&real)
        .or_else(|| {
            let tried = folders.entry(folder.to_path_buf());
            tried.or_insert_with(|| replace::folder_unwritable(&real)).clone()
        })
        .map(WriteError::Unwritable)
        .or_else(|| {
            patience.lasts(|| replace::held(&real)).then(|| WriteError::Failed(HELD.to_owned()))
        })
}

/// How long what is in the way of a batch of files is waited for: a second,
/// for all of them, from when something first is.
#[derive(Default)]
struct Patience {
    ends: Option<Instant>,
}

impl Patience {
    /// Whether `held` still says so once this ended.
    fn lasts(&mut self, mut held: impl FnMut() -> bool) -> bool {
        const FOR: Duration = Duration::from_secs(1);
        const EVERY: Duration = Duration::from_millis(50);

        while held() {
            let ends = *self.ends.get_or_insert_with(|| Instant::now() + FOR);
            if Instant::now() >= ends {
                return true;
            }
            std::thread::sleep(EVERY);
        }
        false
    }
}

/// The MusicBrainz id `text` is, a UUID in small letters; none when it is
/// anything else, as a list of them. The library tells albums apart by a
/// release's, whatever it says.
fn musicbrainz_id(text: &str) -> Option<String> {
    super::identity::recording_id(text).filter(|id| id.eq_ignore_ascii_case(text))
}

/// A file whose tags are read, to be written with others.
struct Opened {
    /// Where it is itself, not a link to it.
    path: PathBuf,
    /// Of before it was read.
    metadata: Metadata,
    kind: formats::Kind,
    loaded: formats::Loaded,
}

impl Opened {
    fn at(path: &Path) -> Result<Self, WriteError> {
        // A link is followed: the file it names is the one replaced.
        let path = std::fs::canonicalize(path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => WriteError::Gone,
            _ => failed(error),
        })?;
        let metadata = std::fs::metadata(&path).map_err(failed)?;
        let kind = formats::kind(&path).map_err(WriteError::Unwritable)?;
        let (loaded, lossy) = formats::load(&path, kind).map_err(WriteError::Unwritable)?;
        if let Some(why) = lossy {
            return Err(WriteError::Unwritable(why));
        }
        Ok(Self {
            path,
            metadata,
            kind,
            loaded,
        })
    }

    /// Puts a copy with the tags as they are here in the file's place,
    /// once what it says, read back, is what was `meant`. It is as old as
    /// `modified` says, else new.
    fn replace(
        mut self,
        meant: impl FnOnce(&[formats::Said]) -> bool,
        modified: Option<SystemTime>,
        hooks: &Hooks,
    ) -> Result<(), WriteError> {
        let real = &self.path;
        if let Some(why) = replace::unwritable(real) {
            return Err(WriteError::Unwritable(why));
        }

        // Whether the folder takes a copy is told by making it there.
        let mut scratch = replace::Scratch::empty(real).map_err(|error| {
            match replace::refused_by_folder(&error) {
                Some(why) => WriteError::Unwritable(why),
                None => failed(error),
            }
        })?;
        // The tags were read from the file above. Here it is read whole,
        // once: the copy is written from what was read, and is to sound as
        // what was read does.
        let original = std::fs::read(real).map_err(failed)?;
        let mut copy = scratch.holding(&original);
        self.loaded
            .save(&mut copy)
            .map_err(|error| WriteError::Failed(error.to_string()))?;
        copy.end().map_err(failed)?;
        scratch.settle().map_err(failed)?;
        (hooks.copied)(scratch.path());

        // The copy is read as any file is: it is to say what was meant, and
        // sound as the file does.
        let (read_back, lossy) = formats::load(scratch.path(), self.kind).map_err(|error| {
            WriteError::Failed(format!("What was written does not read back: {error}"))
        })?;
        if lossy.is_some() || !meant(&read_back.snapshot()) {
            return Err(WriteError::Unwritable(CHANGES_OTHERS.to_owned()));
        }
        let extension = real.extension().and_then(|extension| extension.to_str());
        if !audio::same(&original, scratch.path(), extension) {
            return Err(WriteError::Failed(
                "What was written does not sound as the file does.".to_owned(),
            ));
        }
        (hooks.meanwhile)();
        // Another program may have written the file since it was read: what
        // it wrote is not this copy's to replace.
        let now = std::fs::metadata(real).map_err(failed)?;
        let before = &self.metadata;
        if now.len() != before.len() || now.modified().ok() != before.modified().ok() {
            return Err(WriteError::Failed(
                "The file changed while its tags were written.".to_owned(),
            ));
        }
        scratch.replace(real, before, modified, hooks.put).map_err(failed)
    }
}

/// Runs `doing`; none when it gave up (a panic of a reader): a file that
/// cannot be read takes nothing with it.
fn guarded<T>(doing: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(doing)).ok()
}
