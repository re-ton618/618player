//! The tag editor's state: which files it is open on, what their tags say
//! (as the files have them, not as the library remembers them), what the
//! user typed over that, and what became of the save. The writing itself
//! is the library's ([`crate::library::tag_writer`]): this only says what
//! to change, a field at a time, and nothing is written before Save.
//!
//! One track is edited whole. Several are edited by what they share: the
//! lists have no selection of several tracks, so several are an album or
//! a playlist, and a field they differ in is left as each has it unless
//! something is typed into it. A track's own title and number are not
//! among the fields of several.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use nsh_core::prelude::SharedString;

use super::playback::Transport;
use super::{Effect, Model, room, thumbnails};
use crate::library::tag_writer::{
    Change, Cover, CoverKind, Date, Edit, Inspected, Outcome, Tags, WriteError,
};
use crate::library::{LibraryCommand, TagEdit, TagsWritten, Track};

/// Whether this build edits tags at all. A phone's music is not this
/// player's to write: Android hands it the files to read only.
pub(super) const OFFERED: bool = !cfg!(target_os = "android");
/// Whether a file that is open cannot be replaced: Windows', which is how
/// a save puts the new file in the old one's place.
const OPEN_FILES_ARE_HELD: bool = cfg!(target_os = "windows");

const HELD: &str = "It is loaded to play, and Windows replaces no file that is open. Stop it or \
                    play something else, then save.";
const ROOM_FILE: &str = "It is a file of the room, which goes when the room does.";
const ABSENT: &str = "Its file is not there.";
/// The files a notice or a report names, at most; the rest are counted.
const MOST_NAMED: usize = 4;

/// A field of the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Genre,
    Date,
    TrackNumber,
    TrackTotal,
    DiscNumber,
    DiscTotal,
    Composer,
}

// `Field::index` is the discriminant: `Field::ALL` must list the fields in
// the order they are declared, or a field would read and write another's tag.
const _: () = {
    let mut index = 0;
    while index < Field::ALL.len() {
        assert!(Field::ALL[index] as usize == index);
        index += 1;
    }
};

impl Field {
    pub(super) const ALL: [Self; 11] = [
        Self::Title,
        Self::Artist,
        Self::Album,
        Self::AlbumArtist,
        Self::Genre,
        Self::Date,
        Self::TrackNumber,
        Self::TrackTotal,
        Self::DiscNumber,
        Self::DiscTotal,
        Self::Composer,
    ];

    /// Where it is in [`Self::ALL`], which lists them as they are declared.
    fn index(self) -> usize {
        self as usize
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Title => "Title",
            Self::Artist => "Artist",
            Self::Album => "Album",
            Self::AlbumArtist => "Album artist",
            Self::Genre => "Genre",
            Self::Date => "Year",
            Self::TrackNumber => "Track",
            Self::TrackTotal => "Tracks",
            Self::DiscNumber => "Disc",
            Self::DiscTotal => "Discs",
            Self::Composer => "Composer",
        }
    }

    /// What its empty field shows.
    fn placeholder(self) -> &'static str {
        match self {
            Self::Date => "2001 or 2001-02-03",
            Self::TrackNumber | Self::DiscNumber => "Number",
            Self::TrackTotal | Self::DiscTotal => "How many in all",
            _ => "None",
        }
    }

    /// Whether several tracks are edited in it: not what is each track's
    /// own.
    pub(super) fn of_several(self) -> bool {
        !matches!(self, Self::Title | Self::TrackNumber)
    }

    fn of(self, tags: &Tags) -> Option<&str> {
        match self {
            Self::Title => &tags.title,
            Self::Artist => &tags.artist,
            Self::Album => &tags.album,
            Self::AlbumArtist => &tags.album_artist,
            Self::Genre => &tags.genre,
            Self::Date => &tags.date,
            Self::TrackNumber => &tags.track_number,
            Self::TrackTotal => &tags.track_total,
            Self::DiscNumber => &tags.disc_number,
            Self::DiscTotal => &tags.disc_total,
            Self::Composer => &tags.composer,
        }
        .as_deref()
    }
}

/// What the files said in a field when the editor opened.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Was {
    /// All of them this; nothing (empty) when none has the tag.
    Same(String),
    /// Not all the same.
    Mixed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    was: Was,
    /// What the field holds now.
    text: String,
}

impl Entry {
    /// Whether the user made it say something else. A field the files
    /// differ in is changed by what is typed into it, and left as each
    /// file has it while it is empty.
    fn touched(&self) -> bool {
        match &self.was {
            Was::Same(was) => self.text.trim() != was.trim(),
            Was::Mixed => !self.text.trim().is_empty(),
        }
    }
}

/// Whether the files have a cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Covered {
    All,
    None,
    Some,
}

/// What is to become of the cover.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CoverChange {
    Keep,
    /// The picture of the file of this name.
    Set { name: String, cover: Cover },
    Clear,
}

/// A file the editor is open on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    track: i64,
    path: PathBuf,
    /// Why it is not written, when it is not: said before anyone types.
    unwritable: Option<String>,
}

impl Target {
    fn name(&self) -> String {
        file_name(&self.path)
    }
}

/// The name the file at `path` is shown by: its own, else all of the
/// path.
pub(super) fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The files' tags are being read.
    Reading,
    Editing,
    /// The library is writing.
    Saving,
    /// Not every file was written: which were, and why the others not.
    Done,
}

/// What became of one file, as the report says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) name: SharedString,
    pub(crate) written: bool,
    /// What was done, or why nothing was.
    pub(crate) said: SharedString,
}

/// What the line under the fields says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    pub(crate) said: SharedString,
    /// Something is wrong: it is shown as a warning.
    pub(crate) warning: bool,
}

/// How far the library is with the files a save sent it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Progress {
    /// How many of them it has done with, written or not.
    done: usize,
    total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Editor {
    /// What it is open on, as its title says it.
    heading: String,
    /// Several tracks are edited by what they share, were they one.
    several: bool,
    targets: Vec<Target>,
    /// Which read of the files, and which pick of a cover, it waits for.
    request: u64,
    stage: Stage,
    entries: [Entry; Field::ALL.len()],
    covered: Covered,
    cover: CoverChange,
    /// Why the picture picked last is no cover.
    cover_refused: Option<String>,
    /// The files that were not sent to be written, and why.
    skipped: Vec<Line>,
    /// How far the save is, while there is one.
    progress: Progress,
    report: Vec<Line>,
    /// How many of the files are written, as of when they were last
    /// looked at: counted there, not by whoever asks.
    writable: usize,
    /// What is wrong with the files, as of then too.
    notice: Option<SharedString>,
    /// What the fields and the cover make as they are now: whether it is
    /// anything to write, or the field that cannot be read and what to
    /// write in it. Made again whenever one of them changes.
    made: Result<bool, (Field, &'static str)>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    editor: Option<Editor>,
    requests: u64,
}

/// The tags of files to read: answered with [`Message::Inspected`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reading {
    pub(crate) request: u64,
    pub(crate) paths: Vec<PathBuf>,
}

/// A picture the user picked for a cover, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picked {
    pub(crate) name: String,
    pub(crate) cover: Cover,
}

#[derive(Debug, Clone)]
pub(crate) enum Message {
    /// The tags of this track are to be edited.
    TrackPressed(i64),
    /// Those of the track the Song Information tab shows.
    CurrentPressed,
    /// Those the tracks of the album of this identity share.
    AlbumPressed(SharedString),
    /// Those the tracks of this playlist share.
    PlaylistPressed(i64),
    /// The files' tags were read, in the order they were asked.
    Inspected {
        request: u64,
        files: Vec<Result<Inspected, String>>,
    },
    Typed(Field, String),
    /// A picture is to be picked for the cover.
    CoverPressed,
    /// None was picked (`None`), or the one picked was read.
    CoverPicked {
        request: u64,
        picked: Option<Result<Picked, String>>,
    },
    CoverRemovePressed,
    /// The cover is to stay as it is after all.
    CoverKeepPressed,
    SavePressed,
    /// Cancel, Escape, a press outside, or Close once it is done.
    Closed,
}

/// Why the tags of `track` are not edited at all, when they are not:
/// what the library and the player know of it without reading its file.
/// `held` is whether a file that is open cannot be replaced.
fn refusal(model: &Model, track: &Track, held: bool) -> Option<&'static str> {
    if !track.present {
        return Some(ABSENT);
    }
    if room::holds_file(&track.path) {
        return Some(ROOM_FILE);
    }
    let loaded = model.playback.transport() != Transport::Stopped
        && model.current_track().is_some_and(|current| current.id == track.id);
    let queued = model
        .playback
        .queued()
        .is_some_and(|(_, path)| path == track.path);
    (held && (loaded || queued)).then_some(HELD)
}

/// Whether a menu offers to edit the tags of `track`: not on a phone, not
/// for a file that is gone, and not for one a room put here.
pub(super) fn offered(track: &Track) -> bool {
    OFFERED && track.present && !room::holds_file(&track.path)
}

/// Whether the Song Information tab offers to edit what it shows: the
/// user's own track, never the track of the room this player is a guest
/// of, which is its host's.
pub(super) fn offered_for_current(model: &Model) -> bool {
    room::showing(model).is_none() && model.current_track().is_some_and(offered)
}

impl State {
    pub(super) fn editor(&self) -> Option<&Editor> {
        self.editor.as_ref()
    }

    fn next_request(&mut self) -> u64 {
        self.requests += 1;
        self.requests
    }
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::TrackPressed(id) => {
            let heading = model
                .playable(id)
                .map(|position| model.tracks[position].title.clone());
            return open(model, heading, vec![id], false);
        }
        Message::CurrentPressed => {
            if !offered_for_current(model) {
                return Vec::new();
            }
            let current = model.current_track().map(|track| (track.id, track.title.clone()));
            if let Some((id, title)) = current {
                return open(model, Some(title), vec![id], false);
            }
        }
        Message::AlbumPressed(album) => {
            let tracks = model.album_tracks(&album);
            let heading = tracks
                .first()
                .and_then(|&id| model.playable(id))
                .and_then(|position| model.tracks[position].album.clone());
            return open(model, heading, tracks, true);
        }
        Message::PlaylistPressed(playlist) => {
            let found = model
                .playlists
                .find(playlist)
                .map(|playlist| (playlist.name.clone(), playlist.tracks.clone()));
            if let Some((name, tracks)) = found {
                let tracks = tracks.into_iter().filter(|&id| model.can_play(id)).collect();
                return open(model, Some(name), tracks, true);
            }
        }
        Message::Inspected { request, files } => {
            if let Some(editor) = model.tag_editor.editor.as_mut()
                && editor.request == request
                && editor.stage == Stage::Reading
                && files.len() == editor.targets.len()
            {
                editor.read(files);
            }
        }
        Message::Typed(field, text) => {
            if let Some(editor) = model.tag_editor.editor.as_mut()
                && editor.stage == Stage::Editing
            {
                editor.entries[field.index()].text = text;
                editor.remake();
            }
        }
        Message::CoverPressed => {
            let request = model.tag_editor.next_request();
            if let Some(editor) = model.tag_editor.editor.as_mut()
                && editor.stage == Stage::Editing
            {
                editor.request = request;
                return vec![Effect::PickCover(request)];
            }
        }
        Message::CoverPicked { request, picked } => {
            if let Some(editor) = model.tag_editor.editor.as_mut()
                && editor.request == request
                && editor.stage == Stage::Editing
            {
                match picked {
                    Some(Ok(Picked { name, cover })) => {
                        editor.cover = CoverChange::Set { name, cover };
                        editor.cover_refused = None;
                        editor.remake();
                    }
                    Some(Err(why)) => editor.cover_refused = Some(why),
                    None => {}
                }
            }
        }
        Message::CoverRemovePressed | Message::CoverKeepPressed => {
            if let Some(editor) = model.tag_editor.editor.as_mut()
                && editor.stage == Stage::Editing
            {
                editor.cover = if matches!(message, Message::CoverRemovePressed) {
                    CoverChange::Clear
                } else {
                    CoverChange::Keep
                };
                editor.cover_refused = None;
                editor.remake();
            }
        }
        Message::SavePressed => return save(model),
        // What the library is writing is written whether this shows or
        // not: it stays, to say what became of it.
        Message::Closed => {
            if model
                .tag_editor
                .editor
                .as_ref()
                .is_some_and(|editor| editor.stage != Stage::Saving)
            {
                model.tag_editor.editor = None;
            }
        }
    }
    Vec::new()
}

/// Opens the editor on `tracks`, those of them the library has files of:
/// their tags are read from the files before anything can be typed.
fn open(model: &mut Model, heading: Option<String>, tracks: Vec<i64>, several: bool) -> Vec<Effect> {
    if !OFFERED || model.tag_editor.editor.is_some() {
        return Vec::new();
    }
    let targets: Vec<Target> = tracks
        .iter()
        .filter_map(|&id| model.track_positions.get(&id))
        .map(|&position| &model.tracks[position])
        .map(|track| Target {
            track: track.id,
            path: track.path.clone(),
            unwritable: refusal(model, track, OPEN_FILES_ARE_HELD).map(str::to_owned),
        })
        .collect();
    if targets.is_empty() {
        return Vec::new();
    }
    let request = model.tag_editor.next_request();
    let paths = targets.iter().map(|target| target.path.clone()).collect();
    let entry = || Entry {
        was: Was::Same(String::new()),
        text: String::new(),
    };
    let mut editor = Editor {
        heading: heading.unwrap_or_default(),
        several,
        targets,
        request,
        stage: Stage::Reading,
        entries: std::array::from_fn(|_| entry()),
        covered: Covered::None,
        cover: CoverChange::Keep,
        cover_refused: None,
        skipped: Vec::new(),
        progress: Progress { done: 0, total: 0 },
        report: Vec::new(),
        writable: 0,
        notice: None,
        made: Ok(false),
    };
    editor.look_at_files();
    model.tag_editor.editor = Some(editor);
    vec![Effect::InspectTags(Reading { request, paths })]
}

/// Sends what was changed to be written into every file that can be.
fn save(model: &mut Model) -> Vec<Effect> {
    let Some(editor) = model.tag_editor.editor.as_ref() else {
        return Vec::new();
    };
    if editor.stage != Stage::Editing {
        return Vec::new();
    }
    let Ok(edit) = editor.edit() else {
        return Vec::new();
    };
    if edit.is_empty() {
        model.tag_editor.editor = None;
        return Vec::new();
    }
    // A track may have come to play since the editor opened.
    let refused: Vec<Option<String>> = editor
        .targets
        .iter()
        .map(|target| {
            let known = model.track_positions.get(&target.track);
            let track = known.map(|&position| &model.tracks[position]);
            match track {
                Some(track) => refusal(model, track, OPEN_FILES_ARE_HELD).map(str::to_owned),
                None => Some(ABSENT.to_owned()),
            }
            .or_else(|| target.unwritable.clone())
        })
        .collect();
    let editor = model.tag_editor.editor.as_mut().expect("the editor is open");
    let mut edits = Vec::new();
    editor.skipped.clear();
    for (target, refused) in editor.targets.iter().zip(refused) {
        match refused {
            Some(why) => editor.skipped.push(Line {
                name: target.name().into(),
                written: false,
                said: why.into(),
            }),
            None => edits.push(TagEdit {
                track: target.track,
                edit: edit.clone(),
            }),
        }
    }
    if edits.is_empty() {
        let report = std::mem::take(&mut editor.skipped);
        editor.done(report);
        return Vec::new();
    }
    editor.stage = Stage::Saving;
    editor.progress = Progress {
        done: 0,
        total: edits.len(),
    };
    vec![Effect::Library(LibraryCommand::WriteTags(edits))]
}

/// The library is `done` files into a write of `total`: the editor says
/// so while that write is its own.
pub(super) fn writing(model: &mut Model, done: usize, total: usize) {
    if let Some(editor) = model.tag_editor.editor.as_mut()
        && editor.stage == Stage::Saving
        && editor.progress.total == total
    {
        editor.progress.done = done.min(total);
    }
}

/// The library wrote tags, for the editor or for whoever else asked: the
/// covers that are kept of the files a cover was written into are read
/// again, and the editor closes when all it sent was written, else says
/// what was not. The tracks themselves come as every change of the
/// library does.
pub(super) fn written(model: &mut Model, written: Vec<TagsWritten>) -> Vec<Effect> {
    let mut covers = thumbnails::Written::default();
    for file in &written {
        if file.cover_changed && file.result == Ok(Outcome::Written) {
            covers.note(file.track, &file.album);
            // Its tags may have been read again already, and say another
            // album: its cover is asked for under that one now.
            if let Some(&position) = model.track_positions.get(&file.track) {
                covers.note(file.track, model.tracks[position].album_identity());
            }
        }
    }
    let mut effects = Vec::new();
    if !covers.is_empty() {
        model.playlists.forget_art();
        effects.push(Effect::ForgetCovers(covers));
    }
    let Some(editor) = model.tag_editor.editor.as_mut() else {
        return effects;
    };
    if editor.stage != Stage::Saving {
        return effects;
    }
    let mut targets: HashMap<i64, &Target> = HashMap::with_capacity(editor.targets.len());
    for target in &editor.targets {
        // A track that is there twice is named as it is first.
        targets.entry(target.track).or_insert(target);
    }
    if !written.iter().all(|file| targets.contains_key(&file.track)) {
        return effects;
    }
    let mut report = std::mem::take(&mut editor.skipped);
    report.extend(written.iter().map(|file| {
        let name = match (targets.get(&file.track), &file.path) {
            (Some(target), _) => target.name(),
            (None, Some(path)) => file_name(path),
            (None, None) => String::new(),
        };
        let (written, said) = match &file.result {
            Ok(Outcome::Written) => (true, "Written.".to_owned()),
            Ok(Outcome::Unchanged) => (true, "It said all of it already.".to_owned()),
            Err(WriteError::Unwritable(why) | WriteError::Invalid(why)) => (false, why.clone()),
            Err(WriteError::Failed(why)) => (false, format!("The write failed: {why}")),
        };
        Line {
            name: name.into(),
            written,
            said: said.into(),
        }
    }));
    if report.iter().all(|line| line.written) {
        model.tag_editor.editor = None;
    } else {
        // What was not written first.
        report.sort_by_key(|line| line.written);
        editor.done(report);
    }
    effects
}

impl Editor {
    /// Takes what the files say, in the order of the targets.
    fn read(&mut self, files: Vec<Result<Inspected, String>>) {
        let mut read: Vec<(Tags, bool)> = Vec::new();
        for (target, file) in self.targets.iter_mut().zip(files) {
            match file {
                Ok(inspected) => {
                    if target.unwritable.is_none() {
                        target.unwritable = inspected.unwritable;
                    }
                    read.push((inspected.tags, target.unwritable.is_none()));
                }
                Err(why) => {
                    target.unwritable.get_or_insert(why);
                }
            }
        }
        // What is edited is what the files that are written share; with
        // none, what all of them say is still shown.
        let any_writable = read.iter().any(|(_, writable)| *writable);
        let shown: Vec<&Tags> = read
            .iter()
            .filter(|(_, writable)| *writable || !any_writable)
            .map(|(tags, _)| tags)
            .collect();
        for field in Field::ALL {
            let mut said = shown.iter().map(|tags| field.of(tags).unwrap_or("").trim());
            let first = said.next().unwrap_or("");
            let entry = &mut self.entries[field.index()];
            if said.all(|other| other == first) {
                entry.was = Was::Same(first.to_owned());
                entry.text = first.to_owned();
            } else {
                entry.was = Was::Mixed;
                entry.text = String::new();
            }
        }
        let covers = shown.iter().filter(|tags| tags.cover).count();
        self.covered = match covers {
            0 => Covered::None,
            count if count == shown.len() => Covered::All,
            _ => Covered::Some,
        };
        self.stage = Stage::Editing;
        self.look_at_files();
        self.remake();
    }

    /// A save ended with not every file written: `report` says which.
    fn done(&mut self, report: Vec<Line>) {
        self.report = report;
        self.stage = Stage::Done;
        self.look_at_files();
    }

    /// Counts the files that are written and says what is wrong with the
    /// others, for [`Self::writable`] and [`Self::notice`] to hand out:
    /// wherever what is known of the files, or the stage, changes.
    fn look_at_files(&mut self) {
        self.writable = self.count_writable();
        self.notice = self.said_of_files().map(SharedString::from);
    }

    /// Makes the edit again, for [`Self::invalid`], [`Self::status`] and
    /// [`Self::savable`] to hand out: wherever a field or the cover
    /// changes.
    fn remake(&mut self) {
        self.made = self.edit().map(|edit| !edit.is_empty());
    }

    /// The fields this editor has.
    pub(crate) fn fields(&self) -> impl Iterator<Item = Field> + use<> {
        let several = self.several;
        Field::ALL
            .into_iter()
            .filter(move |field| !several || field.of_several())
    }

    pub(crate) fn stage(&self) -> Stage {
        self.stage
    }

    pub(crate) fn title(&self) -> String {
        let of = if self.heading.trim().is_empty() {
            String::new()
        } else {
            format!(": {}", self.heading.trim())
        };
        if self.several {
            let tracks = match self.targets.len() {
                1 => "1 track".to_owned(),
                count => format!("{count} tracks"),
            };
            format!("Edit tags of {tracks}{of}")
        } else {
            format!("Edit tags{of}")
        }
    }

    pub(crate) fn text(&self, field: Field) -> &str {
        &self.entries[field.index()].text
    }

    pub(crate) fn placeholder(&self, field: Field) -> &'static str {
        match self.entries[field.index()].was {
            Was::Mixed => "Mixed: left as each file has it",
            Was::Same(_) => field.placeholder(),
        }
    }

    /// Whether Save changes the field.
    pub(crate) fn touched(&self, field: Field) -> bool {
        self.entries[field.index()].touched()
    }

    /// How many of the files are written.
    fn writable(&self) -> usize {
        self.writable
    }

    fn count_writable(&self) -> usize {
        self.targets
            .iter()
            .filter(|target| target.unwritable.is_none())
            .count()
    }

    /// Whether anything can be typed: its files are read, and one of
    /// them at least can be written.
    pub(crate) fn editable(&self) -> bool {
        self.stage == Stage::Editing && self.writable() > 0
    }

    /// What is wrong with the files, said before anyone types: which of
    /// them are not written, and why.
    pub(crate) fn notice(&self) -> Option<SharedString> {
        self.notice.clone()
    }

    fn said_of_files(&self) -> Option<String> {
        if self.stage == Stage::Reading {
            return None;
        }
        let unwritable: Vec<(String, &str)> = self
            .targets
            .iter()
            .filter_map(|target| Some((target.name(), target.unwritable.as_deref()?)))
            .collect();
        match (unwritable.as_slice(), self.targets.len()) {
            ([], _) => None,
            ([(_, why)], 1) => Some(format!("This file's tags cannot be edited. {why}")),
            (unwritable, all) => {
                let mut said = if unwritable.len() == all {
                    "None of these files can be written.".to_owned()
                } else {
                    format!(
                        "{} of these {all} files cannot be written and will be left as they are.",
                        unwritable.len()
                    )
                };
                for (name, why) in unwritable.iter().take(MOST_NAMED) {
                    said.push_str(&format!("\n{name}: {why}"));
                }
                if unwritable.len() > MOST_NAMED {
                    said.push_str(&format!("\nAnd {} more.", unwritable.len() - MOST_NAMED));
                }
                Some(said)
            }
        }
    }

    /// What the cover's line says.
    pub(crate) fn cover_said(&self) -> String {
        match &self.cover {
            CoverChange::Set { name, cover } => {
                let kind = match cover.kind() {
                    CoverKind::Png => "PNG",
                    CoverKind::Jpeg => "JPEG",
                };
                let size = cover.data().len().div_ceil(1024);
                format!("New: {name} ({kind}, {size} KB)")
            }
            CoverChange::Clear => "Will be removed".to_owned(),
            CoverChange::Keep => match (self.covered, self.several) {
                (Covered::All, false) => "Has a cover",
                (Covered::None, false) => "No cover",
                (Covered::All, true) => "All have a cover",
                (Covered::None, true) => "None has a cover",
                (Covered::Some, _) => "Some have a cover: left as each file has it",
            }
            .to_owned(),
        }
    }

    pub(crate) fn cover_touched(&self) -> bool {
        self.cover != CoverChange::Keep
    }

    /// Whether there is a cover to remove.
    pub(crate) fn cover_removable(&self) -> bool {
        self.covered != Covered::None && self.cover != CoverChange::Clear
    }

    /// The edit the fields make, or the field that cannot be read and
    /// what to write in it.
    fn edit(&self) -> Result<Edit, (Field, &'static str)> {
        let typed = |field: Field| {
            let entry = &self.entries[field.index()];
            let offered = !self.several || field.of_several();
            (offered && entry.touched()).then(|| entry.text.trim())
        };
        let text = |field: Field| typed(field).map_or(Change::Keep, Change::text);
        let number = |field: Field| match typed(field) {
            None => Ok(Change::Keep),
            Some("") => Ok(Change::Clear),
            Some(text) => match text.parse::<u32>() {
                Ok(number) if number > 0 => Ok(Change::Set(number)),
                _ => Err((field, "is a whole number, 1 at least.")),
            },
        };
        let date = match typed(Field::Date) {
            None => Change::Keep,
            Some("") => Change::Clear,
            Some(text) => Change::Set(
                Date::parse(text)
                    .ok_or((Field::Date, "is written 2001, 2001-02 or 2001-02-03."))?,
            ),
        };
        Ok(Edit {
            title: text(Field::Title),
            artist: text(Field::Artist),
            album: text(Field::Album),
            album_artist: text(Field::AlbumArtist),
            genre: text(Field::Genre),
            composer: text(Field::Composer),
            date,
            track_number: number(Field::TrackNumber)?,
            track_total: number(Field::TrackTotal)?,
            disc_number: number(Field::DiscNumber)?,
            disc_total: number(Field::DiscTotal)?,
            cover: match &self.cover {
                CoverChange::Keep => Change::Keep,
                CoverChange::Set { cover, .. } => Change::Set(cover.clone()),
                CoverChange::Clear => Change::Clear,
            },
        })
    }

    /// The field that cannot be saved as it is written.
    pub(crate) fn invalid(&self) -> Option<Field> {
        self.made.err().map(|(field, _)| field)
    }

    /// How many things Save changes: the fields that say something else
    /// than the files do, and the cover when another is picked or it is to
    /// go. Counted whether or not what was typed can be saved as it is.
    pub(crate) fn changes(&self) -> usize {
        let fields = self.fields().filter(|field| self.touched(*field)).count();
        fields + usize::from(self.cover_touched())
    }

    /// What the row of Save says it does, while there is something to
    /// save: how many changes, and to what. One track is named by its
    /// title as the field has it now; several are counted.
    pub(crate) fn save_said(&self) -> String {
        let changes = match self.changes() {
            1 => "1 change".to_owned(),
            count => format!("{count} changes"),
        };
        let title = self.text(Field::Title).trim();
        let to = if self.several {
            match self.writable() {
                1 => "1 track".to_owned(),
                count => format!("{count} tracks"),
            }
        } else if !title.is_empty() {
            title.to_owned()
        } else if !self.heading.trim().is_empty() {
            self.heading.trim().to_owned()
        } else {
            "this track".to_owned()
        };
        format!("Save {changes} to {to}")
    }

    /// What the line under the fields says, when there is something to
    /// say: that the files are read or written, what became of a save, or
    /// what is wrong with what was typed or picked.
    pub(crate) fn status(&self) -> Option<Status> {
        let (said, warning) = match self.stage {
            Stage::Reading => ("Reading the tags\u{2026}".to_owned(), false),
            Stage::Saving => {
                let said = match self.progress {
                    Progress { done: 0, .. } => "Writing\u{2026}".to_owned(),
                    Progress { done, total } => format!("Writing {done} of {total}\u{2026}"),
                };
                (said, false)
            }
            Stage::Done => {
                let written = self.report.iter().filter(|line| line.written).count();
                let said = match (written, self.report.len()) {
                    (0, 1) => "The file was not written. It is as it was.".to_owned(),
                    (0, _) => "No file was written. All are as they were.".to_owned(),
                    (written, all) => format!(
                        "{written} of {all} files were written. The others are as they were."
                    ),
                };
                (said, true)
            }
            Stage::Editing => match (&self.cover_refused, self.made) {
                (Some(why), _) => (format!("That picture is no cover. {why}"), true),
                (None, Err((field, why))) => (format!("{} {why}", field.label()), true),
                (None, Ok(_)) => return None,
            },
        };
        Some(Status {
            said: said.into(),
            warning,
        })
    }

    /// Whether Save has something to write, and can.
    pub(crate) fn savable(&self) -> bool {
        self.editable() && self.made == Ok(true)
    }

    pub(crate) fn report(&self) -> &[Line] {
        &self.report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Message as AppMessage, update as update_app};
    use crate::library::{LibraryEvent, Playlist, test_track};

    fn app(count: i64) -> Model {
        let mut app = Model::default();
        let tracks = (1..=count)
            .map(|id| {
                test_track(id, PathBuf::from(format!("/music/album/{id}.flac")), Some("album"))
            })
            .collect();
        let _ = app.set_tracks(tracks);
        app.sync_listings();
        app
    }

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        update_app(app, AppMessage::TagEditor(message))
    }

    fn tags(title: &str, artist: &str, genre: Option<&str>) -> Tags {
        Tags {
            title: Some(title.to_owned()),
            artist: Some(artist.to_owned()),
            album: Some("Album".to_owned()),
            genre: genre.map(str::to_owned),
            date: Some("2001-02-03".to_owned()),
            track_number: Some("03".to_owned()),
            ..Tags::default()
        }
    }

    fn readable(tags: Tags) -> Result<Inspected, String> {
        Ok(Inspected {
            tags,
            unwritable: None,
        })
    }

    /// The read `effects` ask for.
    fn reading(effects: &[Effect]) -> Reading {
        effects
            .iter()
            .find_map(|effect| match effect {
                Effect::InspectTags(reading) => Some(reading.clone()),
                _ => None,
            })
            .expect("the tags are read")
    }

    /// The edits `effects` send to the library.
    fn sent(effects: &[Effect]) -> Vec<TagEdit> {
        effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Library(LibraryCommand::WriteTags(edits)) => Some(edits.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// Opens the editor on track 1, whose file says `said`.
    fn opened_on_one(app: &mut Model, said: Tags) {
        let read = reading(&send(app, Message::TrackPressed(1)));
        assert_eq!(read.paths, [PathBuf::from("/music/album/1.flac")]);
        let _ = send(
            app,
            Message::Inspected {
                request: read.request,
                files: vec![readable(said)],
            },
        );
    }

    /// Opens the editor on the album of three tracks, whose files say
    /// `said`.
    fn opened_on_album(app: &mut Model, said: [Result<Inspected, String>; 3]) {
        let album = app.tracks[0].album_identity().to_owned();
        let read = reading(&send(app, Message::AlbumPressed(album.into())));
        assert_eq!(read.paths.len(), 3);
        let _ = send(
            app,
            Message::Inspected {
                request: read.request,
                files: said.into(),
            },
        );
    }

    fn editor(app: &Model) -> &Editor {
        app.tag_editor.editor().expect("the editor is open")
    }

    fn type_in(app: &mut Model, field: Field, text: &str) {
        let _ = send(app, Message::Typed(field, text.to_owned()));
    }

    fn written(track: i64, result: Result<Outcome, WriteError>) -> TagsWritten {
        TagsWritten {
            track,
            path: Some(PathBuf::from(format!("/music/album/{track}.flac"))),
            album: String::new(),
            result,
            cover_changed: false,
        }
    }

    /// What the line under the fields is to say.
    fn status(said: &str, warning: bool) -> Option<Status> {
        Some(Status {
            said: said.to_owned().into(),
            warning,
        })
    }

    fn told(app: &mut Model, files: Vec<TagsWritten>) -> Vec<Effect> {
        update_app(app, AppMessage::LibraryEvent(LibraryEvent::TagsWritten(files)))
    }

    fn told_writing(app: &mut Model, done: usize, total: usize) {
        let event = LibraryEvent::TagsWriting { done, total };
        let _ = update_app(app, AppMessage::LibraryEvent(event));
    }

    #[test]
    fn a_save_says_how_many_of_its_files_are_written_so_far() {
        let mut app = app(3);
        opened_on_album(
            &mut app,
            ["One", "Two", "Three"].map(|title| readable(tags(title, "Singer", None))),
        );
        // Nothing is being written yet: nothing is said of it.
        told_writing(&mut app, 1, 3);
        assert_eq!(editor(&app).status(), None);

        type_in(&mut app, Field::Album, "New Album");
        assert_eq!(sent(&send(&mut app, Message::SavePressed)).len(), 3);
        assert_eq!(editor(&app).status(), status("Writing\u{2026}", false));
        told_writing(&mut app, 1, 3);
        assert_eq!(editor(&app).status(), status("Writing 1 of 3\u{2026}", false));
        // A write of other files than these is not this save's.
        told_writing(&mut app, 4, 5);
        assert_eq!(editor(&app).status(), status("Writing 1 of 3\u{2026}", false));
        told_writing(&mut app, 3, 3);
        assert_eq!(editor(&app).status(), status("Writing 3 of 3\u{2026}", false));
    }

    #[test]
    fn the_save_row_counts_the_changes_and_names_the_track_by_its_title_as_typed() {
        let mut app = app(3);
        opened_on_one(&mut app, tags("Song", "Singer", Some("Ambient")));

        type_in(&mut app, Field::Album, "New Album");
        assert_eq!(editor(&app).save_said(), "Save 1 change to Song");
        type_in(&mut app, Field::Genre, "Rock");
        type_in(&mut app, Field::Title, " Other Song ");
        assert_eq!(editor(&app).changes(), 3);
        assert_eq!(editor(&app).save_said(), "Save 3 changes to Other Song");
        // Typed back to what the file says, it is no change.
        type_in(&mut app, Field::Genre, "Ambient");
        assert_eq!(editor(&app).save_said(), "Save 2 changes to Other Song");
        // A title that is to be cleared names nothing: the track is named
        // as the editor was opened on it.
        type_in(&mut app, Field::Title, "");
        assert_eq!(editor(&app).save_said(), "Save 2 changes to Track 001");
    }

    #[test]
    fn a_track_is_shown_as_its_file_says_and_nothing_is_written_before_save() {
        let mut app = app(3);
        opened_on_one(&mut app, tags("Song", "Singer", Some("Ambient")));

        let shown = editor(&app);
        assert_eq!(shown.title(), "Edit tags: Track 001");
        assert_eq!(shown.fields().count(), Field::ALL.len());
        assert_eq!(shown.text(Field::Title), "Song");
        assert_eq!(shown.text(Field::Date), "2001-02-03");
        assert_eq!(shown.text(Field::TrackNumber), "03");
        assert_eq!(shown.text(Field::Composer), "");
        assert!(!shown.savable());
        assert_eq!(shown.status(), None);
        assert_eq!(shown.changes(), 0);

        // Typing writes nothing.
        let effects = send(&mut app, Message::Typed(Field::Title, "New Song".to_owned()));
        assert!(sent(&effects).is_empty());
        type_in(&mut app, Field::Genre, "  ");
        type_in(&mut app, Field::Composer, "Writer");
        type_in(&mut app, Field::TrackTotal, "12");
        // Typed, and typed back.
        type_in(&mut app, Field::Artist, "Other");
        type_in(&mut app, Field::Artist, "Singer");
        let shown = editor(&app);
        assert!(shown.touched(Field::Title) && !shown.touched(Field::Artist));
        assert!(shown.savable());

        let edits = sent(&send(&mut app, Message::SavePressed));

        assert_eq!(
            edits,
            [TagEdit {
                track: 1,
                edit: Edit {
                    title: Change::Set("New Song".to_owned()),
                    genre: Change::Clear,
                    composer: Change::Set("Writer".to_owned()),
                    track_total: Change::Set(12),
                    ..Edit::default()
                },
            }]
        );
        assert_eq!(editor(&app).stage(), Stage::Saving);
        // It stays until the library answers, and closes when all is
        // written.
        let _ = send(&mut app, Message::Closed);
        assert!(app.tag_editor.editor().is_some());
        let _ = told(&mut app, vec![written(1, Ok(Outcome::Written))]);
        assert!(app.tag_editor.editor().is_none());
    }

    #[test]
    fn cancel_writes_nothing_and_so_does_a_save_of_nothing() {
        let mut app = app(3);
        opened_on_one(&mut app, tags("Song", "Singer", None));
        type_in(&mut app, Field::Title, "New Song");
        assert!(sent(&send(&mut app, Message::Closed)).is_empty());
        assert!(app.tag_editor.editor().is_none());

        opened_on_one(&mut app, tags("Song", "Singer", None));
        assert!(sent(&send(&mut app, Message::SavePressed)).is_empty());
        assert!(app.tag_editor.editor().is_none());
    }

    #[test]
    fn what_cannot_be_read_as_a_date_or_a_number_is_not_saved() {
        let mut app = app(1);
        opened_on_one(&mut app, tags("Song", "Singer", None));

        for (field, text, said) in [
            (Field::Date, "last year", "Year is written 2001, 2001-02 or 2001-02-03."),
            (Field::TrackNumber, "0", "Track is a whole number, 1 at least."),
            (Field::DiscTotal, "two", "Discs is a whole number, 1 at least."),
        ] {
            let was = editor(&app).text(field).to_owned();
            type_in(&mut app, field, text);
            let shown = editor(&app);
            assert_eq!(shown.invalid(), Some(field));
            assert_eq!(shown.status(), status(said, true));
            assert!(!shown.savable());
            assert!(sent(&send(&mut app, Message::SavePressed)).is_empty());
            assert_eq!(editor(&app).stage(), Stage::Editing);
            type_in(&mut app, field, &was);
        }
        // A year alone, and a date emptied.
        type_in(&mut app, Field::Date, "1999");
        let edit = editor(&app).edit().unwrap();
        assert_eq!(edit.date, Change::Set(Date::parse("1999").unwrap()));
        type_in(&mut app, Field::Date, "");
        assert_eq!(editor(&app).edit().unwrap().date, Change::Clear);
    }

    #[test]
    fn several_tracks_are_edited_by_what_they_share() {
        let mut app = app(3);
        opened_on_album(
            &mut app,
            [
                readable(tags("One", "Singer", Some("Ambient"))),
                readable(tags("Two", "Singer", Some("Drone"))),
                readable(tags("Three", "Singer", None)),
            ],
        );

        let shown = editor(&app);
        assert_eq!(shown.title(), "Edit tags of 3 tracks: album");
        // Not what is each track's own.
        let fields: Vec<Field> = shown.fields().collect();
        assert!(!fields.contains(&Field::Title) && !fields.contains(&Field::TrackNumber));
        assert_eq!(fields.len(), Field::ALL.len() - 2);
        assert_eq!(shown.text(Field::Artist), "Singer");
        assert_eq!(shown.text(Field::Genre), "");
        assert_eq!(shown.placeholder(Field::Genre), "Mixed: left as each file has it");
        assert_eq!(shown.placeholder(Field::Composer), "None");
        assert!(!shown.savable());

        // The field they differ in stays as each has it; so do the title
        // and the number, whatever those fields hold.
        type_in(&mut app, Field::Artist, "Band");
        type_in(&mut app, Field::Title, "Never");
        type_in(&mut app, Field::TrackNumber, "9");
        let edits = sent(&send(&mut app, Message::SavePressed));

        let edit = Edit {
            artist: Change::Set("Band".to_owned()),
            ..Edit::default()
        };
        assert_eq!(
            edits,
            [1, 2, 3].map(|track| TagEdit {
                track,
                edit: edit.clone()
            })
        );
    }

    #[test]
    fn a_field_the_tracks_differ_in_is_changed_only_by_what_is_typed_into_it() {
        let mut app = app(3);
        let said = || {
            [
                readable(tags("One", "Singer", Some("Ambient"))),
                readable(tags("Two", "Singer", Some("Drone"))),
                readable(tags("Three", "Singer", None)),
            ]
        };
        opened_on_album(&mut app, said());
        type_in(&mut app, Field::Genre, "Noise");
        let edits = sent(&send(&mut app, Message::SavePressed));
        assert_eq!(edits.len(), 3);
        assert!(edits.iter().all(|edit| edit.edit
            == Edit {
                genre: Change::Set("Noise".to_owned()),
                ..Edit::default()
            }));
        let _ = told(&mut app, (1..=3).map(|id| written(id, Ok(Outcome::Written))).collect());

        // Typed and emptied again, it is left alone: nothing clears what
        // was never shown.
        opened_on_album(&mut app, said());
        type_in(&mut app, Field::Genre, "Noise");
        type_in(&mut app, Field::Genre, "");
        assert!(!editor(&app).touched(Field::Genre));
        assert!(!editor(&app).savable());
    }

    #[test]
    fn a_playlist_is_edited_as_the_tracks_of_it_that_are_there() {
        let mut app = app(3);
        let _ = update_app(
            &mut app,
            AppMessage::LibraryEvent(LibraryEvent::Playlists(vec![Playlist {
                id: 7,
                name: "Mix".to_owned(),
                tracks: vec![3, 99, 1],
            }])),
        );

        let read = reading(&send(&mut app, Message::PlaylistPressed(7)));

        assert_eq!(
            read.paths,
            ["/music/album/3.flac", "/music/album/1.flac"].map(PathBuf::from)
        );
        assert_eq!(editor(&app).title(), "Edit tags of 2 tracks: Mix");
        // One of nothing opens nothing.
        let _ = send(&mut app, Message::Closed);
        assert!(send(&mut app, Message::PlaylistPressed(8)).is_empty());
        assert!(send(&mut app, Message::AlbumPressed("no such album".into())).is_empty());
        assert!(app.tag_editor.editor().is_none());
    }

    #[test]
    fn a_file_that_cannot_be_written_is_said_to_be_before_anything_is_typed() {
        let mut app = app(3);
        let read = reading(&send(&mut app, Message::TrackPressed(1)));
        let _ = send(
            &mut app,
            Message::Inspected {
                request: read.request,
                files: vec![Ok(Inspected {
                    tags: tags("Song", "Singer", None),
                    unwritable: Some("The file is read-only.".to_owned()),
                })],
            },
        );

        let shown = editor(&app);
        assert_eq!(
            shown.notice().as_deref(),
            Some("This file's tags cannot be edited. The file is read-only.")
        );
        // Its tags are shown all the same.
        assert_eq!(shown.text(Field::Title), "Song");
        assert!(!shown.editable() && !shown.savable());
        type_in(&mut app, Field::Title, "New Song");
        assert!(sent(&send(&mut app, Message::SavePressed)).is_empty());
        let _ = send(&mut app, Message::Closed);

        // A file that does not read at all.
        let read = reading(&send(&mut app, Message::TrackPressed(2)));
        let _ = send(
            &mut app,
            Message::Inspected {
                request: read.request,
                files: vec![Err("Tags cannot be written to this kind of file.".to_owned())],
            },
        );
        assert_eq!(
            editor(&app).notice().as_deref(),
            Some("This file's tags cannot be edited. Tags cannot be written to this kind of file.")
        );
        assert!(!editor(&app).editable());
    }

    #[test]
    fn the_files_of_several_that_cannot_be_written_are_named_and_left_out() {
        let mut app = app(3);
        opened_on_album(
            &mut app,
            [
                readable(tags("One", "Singer", None)),
                Ok(Inspected {
                    tags: tags("Two", "Other", None),
                    unwritable: Some("The file is read-only.".to_owned()),
                }),
                readable(tags("Three", "Singer", None)),
            ],
        );

        let shown = editor(&app);
        assert_eq!(
            shown.notice().as_deref(),
            Some(
                "1 of these 3 files cannot be written and will be left as they are.\n\
                 2.flac: The file is read-only."
            )
        );
        // What is shared is what the files that are written share.
        assert_eq!(shown.text(Field::Artist), "Singer");
        type_in(&mut app, Field::Album, "New Album");
        assert_eq!(editor(&app).status(), None);
        assert_eq!(editor(&app).save_said(), "Save 1 change to 2 tracks");
        let edits = sent(&send(&mut app, Message::SavePressed));
        assert_eq!(edits.iter().map(|edit| edit.track).collect::<Vec<_>>(), [1, 3]);

        // One of the two fails: the editor stays, and says which.
        let failed = Err(WriteError::Failed("No space left on device".to_owned()));
        let _ = told(&mut app, vec![written(1, Ok(Outcome::Written)), written(3, failed)]);

        let shown = editor(&app);
        assert_eq!(shown.stage(), Stage::Done);
        assert_eq!(
            shown.status(),
            status("1 of 3 files were written. The others are as they were.", true)
        );
        let report: Vec<(String, bool, String)> = shown
            .report()
            .iter()
            .map(|line| (line.name.to_string(), line.written, line.said.to_string()))
            .collect();
        assert_eq!(
            report,
            [
                ("2.flac".to_owned(), false, "The file is read-only.".to_owned()),
                (
                    "3.flac".to_owned(),
                    false,
                    "The write failed: No space left on device".to_owned()
                ),
                ("1.flac".to_owned(), true, "Written.".to_owned()),
            ]
        );
        let _ = send(&mut app, Message::Closed);
        assert!(app.tag_editor.editor().is_none());
    }

    #[test]
    fn a_failed_write_is_never_taken_for_a_save() {
        let mut app = app(1);
        opened_on_one(&mut app, tags("Song", "Singer", None));
        type_in(&mut app, Field::Title, "New Song");
        let _ = send(&mut app, Message::SavePressed);

        let refused = Err(WriteError::Unwritable("The file is read-only.".to_owned()));
        let _ = told(&mut app, vec![written(1, refused)]);

        let shown = editor(&app);
        assert_eq!(shown.stage(), Stage::Done);
        assert_eq!(
            shown.status(),
            status("The file was not written. It is as it was.", true)
        );
        assert_eq!(shown.report()[0].name, "1.flac");
        assert_eq!(shown.report()[0].said, "The file is read-only.");
    }

    /// What the editor keeps of its files and of its form is what it
    /// would make of them now.
    fn kept_is_fresh(app: &Model) {
        let editor = editor(app);
        assert_eq!(editor.writable(), editor.count_writable());
        assert_eq!(editor.notice().as_deref(), editor.said_of_files().as_deref());
        assert_eq!(editor.made, editor.edit().map(|edit| !edit.is_empty()));
    }

    #[test]
    fn what_the_editor_keeps_of_its_files_and_its_form_is_never_stale() {
        let cover = Cover::from_bytes(
            std::fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src/library/tag_writer/fixtures/cover.png"),
            )
            .unwrap(),
        )
        .unwrap();
        let mut app = app(3);
        let album = app.tracks[0].album_identity().to_owned();
        let read = reading(&send(&mut app, Message::AlbumPressed(album.into())));
        kept_is_fresh(&app);
        assert_eq!(editor(&app).notice(), None);

        // The tags are read: one of the files cannot be written.
        let files = vec![
            readable(tags("One", "Singer", None)),
            Ok(Inspected {
                tags: tags("Two", "Singer", None),
                unwritable: Some("The file is read-only.".to_owned()),
            }),
            readable(tags("Three", "Singer", None)),
        ];
        let request = read.request;
        let _ = send(&mut app, Message::Inspected { request, files });
        kept_is_fresh(&app);
        assert!(editor(&app).notice().is_some());
        assert!(editor(&app).editable() && !editor(&app).savable());

        // Typed: what cannot be saved, what can, and what the files say.
        type_in(&mut app, Field::Date, "soon");
        kept_is_fresh(&app);
        assert_eq!(editor(&app).invalid(), Some(Field::Date));
        assert!(!editor(&app).savable());
        type_in(&mut app, Field::Date, "2002");
        kept_is_fresh(&app);
        assert_eq!(editor(&app).invalid(), None);
        assert!(editor(&app).savable());
        type_in(&mut app, Field::Date, "2001-02-03");
        kept_is_fresh(&app);
        assert!(!editor(&app).savable());

        // A cover picked, removed, and left after all.
        let effects = send(&mut app, Message::CoverPressed);
        let Some(Effect::PickCover(request)) = effects.first() else {
            panic!("{effects:?}");
        };
        let picked = Some(Ok(Picked {
            name: "cover.png".to_owned(),
            cover,
        }));
        let request = *request;
        let _ = send(&mut app, Message::CoverPicked { request, picked });
        kept_is_fresh(&app);
        assert!(editor(&app).savable());
        let _ = send(&mut app, Message::CoverRemovePressed);
        kept_is_fresh(&app);
        assert!(editor(&app).savable());
        let _ = send(&mut app, Message::CoverKeepPressed);
        kept_is_fresh(&app);
        assert!(!editor(&app).savable());

        // A save, while it is written and once it ended with a file left.
        type_in(&mut app, Field::Album, "New Album");
        kept_is_fresh(&app);
        assert_eq!(sent(&send(&mut app, Message::SavePressed)).len(), 2);
        kept_is_fresh(&app);
        let failed = Err(WriteError::Failed("No space left on device".to_owned()));
        let _ = told(&mut app, vec![written(1, Ok(Outcome::Written)), written(3, failed)]);
        assert_eq!(editor(&app).stage(), Stage::Done);
        kept_is_fresh(&app);

        // Opened again, on a file that can be written, and saved again.
        let _ = send(&mut app, Message::Closed);
        opened_on_one(&mut app, tags("Song", "Singer", None));
        kept_is_fresh(&app);
        assert_eq!(editor(&app).notice(), None);
        assert!(!editor(&app).savable());
        type_in(&mut app, Field::TrackTotal, "none");
        kept_is_fresh(&app);
        assert_eq!(editor(&app).invalid(), Some(Field::TrackTotal));
        type_in(&mut app, Field::TrackTotal, "12");
        kept_is_fresh(&app);
        assert_eq!(sent(&send(&mut app, Message::SavePressed)).len(), 1);
        kept_is_fresh(&app);
        let refused = Err(WriteError::Unwritable("The file is read-only.".to_owned()));
        let _ = told(&mut app, vec![written(1, refused)]);
        assert_eq!(editor(&app).stage(), Stage::Done);
        kept_is_fresh(&app);
    }

    #[test]
    fn a_cover_is_picked_removed_or_left() {
        let cover = Cover::from_bytes(
            std::fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src/library/tag_writer/fixtures/cover.png"),
            )
            .unwrap(),
        )
        .unwrap();
        let mut app = app(1);
        opened_on_one(
            &mut app,
            Tags {
                cover: true,
                ..tags("Song", "Singer", None)
            },
        );
        assert_eq!(editor(&app).cover_said(), "Has a cover");
        assert!(editor(&app).cover_removable());

        let effects = send(&mut app, Message::CoverPressed);
        let Some(Effect::PickCover(request)) = effects.first() else {
            panic!("{effects:?}");
        };
        let request = *request;
        // No picture: it says why, and the cover stays.
        let picked = Some(Err("It is neither a PNG nor a JPEG picture.".to_owned()));
        let _ = send(&mut app, Message::CoverPicked { request, picked });
        assert_eq!(
            editor(&app).status(),
            status(
                "That picture is no cover. It is neither a PNG nor a JPEG picture.",
                true
            )
        );
        assert!(!editor(&app).cover_touched());
        // None picked.
        let _ = send(&mut app, Message::CoverPicked { request, picked: None });
        assert!(!editor(&app).cover_touched());

        let picked = Some(Ok(Picked {
            name: "front.png".to_owned(),
            cover: cover.clone(),
        }));
        let _ = send(&mut app, Message::CoverPicked { request, picked });
        assert_eq!(editor(&app).cover_said(), "New: front.png (PNG, 1 KB)");
        assert_eq!(editor(&app).edit().unwrap().cover, Change::Set(cover));

        let _ = send(&mut app, Message::CoverRemovePressed);
        assert_eq!(editor(&app).cover_said(), "Will be removed");
        assert_eq!(editor(&app).edit().unwrap().cover, Change::Clear);
        let _ = send(&mut app, Message::CoverKeepPressed);
        assert!(!editor(&app).savable());

        // A cover that was written has the kept ones read again.
        let _ = send(&mut app, Message::CoverRemovePressed);
        let _ = send(&mut app, Message::SavePressed);
        let effects = told(
            &mut app,
            vec![TagsWritten {
                album: "another".to_owned(),
                cover_changed: true,
                ..written(1, Ok(Outcome::Written))
            }],
        );
        // Those of its track alone: under the album it was of, and the
        // one it is of now.
        let mut covers = thumbnails::Written::default();
        covers.note(1, "another");
        covers.note(1, app.tracks[app.track_positions[&1]].album_identity());
        assert!(effects.contains(&Effect::ForgetCovers(covers)));
        let effects = told(&mut app, vec![written(1, Ok(Outcome::Written))]);
        assert!(!effects.iter().any(|effect| matches!(effect, Effect::ForgetCovers(_))));
    }

    #[test]
    fn a_track_that_plays_is_written_unless_an_open_file_cannot_be_replaced() {
        let mut app = app(3);
        let listing = crate::app::Listing::Library;
        let _ = update_app(&mut app, AppMessage::TrackPressed(listing, 1));
        assert_eq!(app.current_track().map(|track| track.id), Some(1));
        let (playing, queued, other) = (&app.tracks[0], &app.tracks[1], &app.tracks[2]);
        assert_eq!(app.playback.queued().map(|(_, path)| path), Some(queued.path.as_path()));

        // Where a rename leaves the open file to who has it open.
        for track in [playing, queued, other] {
            assert_eq!(refusal(&app, track, false), None);
        }
        // Where it does not: Windows.
        assert_eq!(refusal(&app, playing, true), Some(HELD));
        assert_eq!(refusal(&app, queued, true), Some(HELD));
        assert_eq!(refusal(&app, other, true), None);

        // Saving the track that plays changes nothing of what plays.
        opened_on_one(&mut app, tags("Song", "Singer", None));
        type_in(&mut app, Field::Title, "New Song");
        let effects = send(&mut app, Message::SavePressed);
        assert!(!effects.iter().any(|effect| matches!(effect, Effect::Player(_))));
        if OPEN_FILES_ARE_HELD {
            assert!(sent(&effects).is_empty());
            assert_eq!(editor(&app).report()[0].said, HELD);
        } else {
            assert_eq!(sent(&effects).len(), 1);
        }
    }

    #[test]
    fn a_file_that_is_gone_and_a_guests_room_track_are_not_offered() {
        let mut app = app(2);
        assert!(offered(&app.tracks[0]));
        assert!(!offered_for_current(&app));
        let listing = crate::app::Listing::Library;
        let _ = update_app(&mut app, AppMessage::TrackPressed(listing, 1));
        assert!(offered_for_current(&app));

        let mut gone = app.tracks[1].clone();
        gone.present = false;
        assert!(!offered(&gone));
        assert_eq!(refusal(&app, &gone, false), Some(ABSENT));
        // What a room put here is the room's.
        let mut sent = app.tracks[1].clone();
        sent.path = room::files_root().join("1-1/7/asked-1-0.flac");
        assert!(!offered(&sent));
        assert_eq!(refusal(&app, &sent, false), Some(ROOM_FILE));
    }
}
