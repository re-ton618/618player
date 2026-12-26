//! Saving tags, whoever changed them, and taking the last save back. All
//! that writes tags does it by [`save`]: which files are not to be written
//! now is asked here, and what follows a save is done here ([`written`]).
//!
//! After a save a notice offers to undo it, for a few seconds, and that is
//! all there is of it: the library keeps what the files said only as long
//! ([`crate::library::tag_writer::Undo`]). The offer ends with the notice,
//! and with the next save. The offer stays while the pointer is on it, as
//! whoever is there is about to press it, and while the tag editor is open
//! over it, as with what it could not write. One that names files that were
//! left as they are stays until it is closed, and offers those again that
//! something passing was in the way of, as a full disk.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use nsh_core::prelude::*;

use super::playback::Transport;
use super::store::Store;
use super::view::file_name;
use super::{Effect, Model, room, thumbnails};
use crate::library::tag_writer::{Outcome, WriteError};
use crate::library::{AlbumTags, LibraryCommand, TagEdit, TagsWritten, Track};

/// Whether a file that is open cannot be replaced: Windows', which is how
/// a save puts the new file in the old one's place.
const OPEN_FILES_ARE_HELD: bool = cfg!(target_os = "windows");

pub(super) const HELD: &str = "It is loaded to play, and Windows replaces no file that is open. \
                               Stop it or play something else, then save.";
const HELD_FROM_UNDO: &str = "It is loaded to play, and Windows replaces no file that is open. \
                              Stop it or play something else, then undo.";
pub(super) const ROOM_FILE: &str = "It is a file of the room, which goes when the room does.";
pub(super) const ABSENT: &str = "Its file is not there.";
/// The files the notice names, at most; the rest are counted.
const MOST_NAMED: usize = 4;

/// How often the notice counts down, and from how much: fifteen
/// seconds.
const TICK: Duration = Duration::from_millis(500);
const TICKS: u32 = 30;
/// What it says of an undo that left no file asks for nothing: five.
const UNDONE_TICKS: u32 = 10;
/// What it has left at least once the pointer goes from it.
const TICKS_LEFT_BEHIND: u32 = 4;

/// What became of a save the user made, or of taking it back.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Notice {
    Saved {
        /// What the library knows the write by.
        ticket: u64,
        /// The tracks whose files were written.
        tracks: Vec<i64>,
        ticks: u32,
    },
    Undoing {
        ticket: u64,
        done: usize,
        total: usize,
        /// The files that are not taken back, and why.
        left: Vec<Left>,
    },
    Undone {
        files: usize,
        left: Vec<Left>,
        ticks: u32,
        /// What the library knows those by that may be taken back yet.
        again: Option<u64>,
        /// The files that were left as another of their album was: the
        /// library would show it as two.
        held_back: Vec<i64>,
        /// It may do so now: some went back, and some could not.
        apart: bool,
    },
}

/// A file that was left as it is, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Left {
    track: i64,
    name: String,
    why: String,
    /// What is in the way may pass: a full disk, a song that plays.
    passes: bool,
}

#[derive(Debug, Clone)]
pub(super) struct State {
    /// Whether a file that is open cannot be replaced.
    pub(super) open_files_are_held: bool,
    tickets: u64,
    /// The last save: the only one that is offered to be taken back.
    latest: Option<u64>,
    /// What was asked of the library and is not done: saves and undos.
    pending: HashSet<u64>,
    notice: Option<Notice>,
    /// The pointer is on the notice.
    hovered: bool,
    /// The tracks a cover was written into whose tags are not read again
    /// yet, and the album each was still shown with then.
    covered: HashMap<i64, String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open_files_are_held: OPEN_FILES_ARE_HELD,
            tickets: 0,
            latest: None,
            pending: HashSet::new(),
            notice: None,
            hovered: false,
            covered: HashMap::new(),
        }
    }
}

impl State {
    /// The ticket of what the library is asked for next.
    fn ticket(&mut self) -> u64 {
        self.tickets += 1;
        self.pending.insert(self.tickets);
        self.tickets
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Message {
    UndoPressed,
    /// The notice was read.
    Closed,
    Hovered(bool),
    Tick,
}

/// What came of asking for a save.
#[derive(Debug, Default)]
pub(super) struct Save {
    /// What the library's events of it carry; none when there was nothing
    /// to write, or no file to write it to.
    pub(super) ticket: Option<u64>,
    /// The tracks whose files are not written now, and why.
    pub(super) refused: Vec<(i64, &'static str)>,
    pub(super) effects: Vec<Effect>,
}

/// Has the library write `edits`, each into the file of its track: how far
/// it is comes as [`crate::library::LibraryEvent::TagsWriting`] of the
/// ticket this gives, and what became of each as
/// [`crate::library::LibraryEvent::TagsWritten`]. The save before it cannot
/// be undone any more. `whole`: they are of one album, which is to stay one
/// ([`LibraryCommand::WriteTags`]).
pub(super) fn save(model: &mut Model, edits: Vec<TagEdit>, whole: bool) -> Save {
    let mut save = Save::default();
    let mut sent = Vec::with_capacity(edits.len());
    for edit in edits {
        match refused(model, edit.track) {
            Some(why) => save.refused.push((edit.track, why)),
            None if edit.edit.is_empty() => {}
            None => sent.push(edit),
        }
    }
    if sent.is_empty() {
        return save;
    }
    let state = &mut model.tag_saves;
    // The library forgets it by itself, as it is told of another.
    if !matches!(state.notice, Some(Notice::Undoing { .. })) {
        state.notice = None;
        state.hovered = false;
    }
    let ticket = state.ticket();
    state.latest = Some(ticket);
    save.ticket = Some(ticket);
    save.effects.push(Effect::Library(LibraryCommand::WriteTags {
        ticket,
        edits: sent,
        whole,
    }));
    save
}

/// Whether a save or an undo was asked for that the library is not done with.
pub(super) fn pending(model: &Model) -> bool {
    !model.tag_saves.pending.is_empty()
}

/// Why the file of the track `id` is not written now, when it is not.
fn refused(model: &Model, id: i64) -> Option<&'static str> {
    match model.track_positions.get(&id) {
        Some(&position) => refusal(model, &model.tracks[position]),
        None => Some(ABSENT),
    }
}

/// Why the tags of `track` are not written at all, when they are not:
/// what the library and the player know of it without reading its file.
pub(super) fn refusal(model: &Model, track: &Track) -> Option<&'static str> {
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
    (model.tag_saves.open_files_are_held && (loaded || queued)).then_some(HELD)
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::UndoPressed => return undo(model),
        Message::Closed => return end(model),
        Message::Hovered(hovered) => {
            let state = &mut model.tag_saves;
            state.hovered = hovered && state.notice.is_some();
            if let Some(Notice::Saved { ticks, .. }) = &mut state.notice
                && !hovered
            {
                *ticks = (*ticks).max(TICKS_LEFT_BEHIND);
            }
        }
        Message::Tick => {
            if !ticking(model) {
                return Vec::new();
            }
            if let Some(Notice::Saved { ticks, .. } | Notice::Undone { ticks, .. }) =
                &mut model.tag_saves.notice
            {
                *ticks = ticks.saturating_sub(1);
                if *ticks == 0 {
                    return end(model);
                }
            }
        }
    }
    Vec::new()
}

/// Takes the last save back, all of it but the files that cannot be
/// written now; or those an undo left that may be taken back yet. The
/// library leaves with a file what would be of another album without it.
fn undo(model: &mut Model) -> Vec<Effect> {
    let (of, tracks, mut left) = match &model.tag_saves.notice {
        Some(Notice::Saved { ticket, tracks, .. }) => (*ticket, tracks.clone(), Vec::new()),
        Some(Notice::Undone {
            left,
            again: Some(ticket),
            held_back,
            ..
        }) => {
            let (again, left): (Vec<Left>, Vec<Left>) =
                left.iter().cloned().partition(|left| left.passes);
            let again = again.into_iter().map(|left| left.track);
            (*ticket, again.chain(held_back.iter().copied()).collect(), left)
        }
        _ => return Vec::new(),
    };
    let mut leave = Vec::new();
    for &track in &tracks {
        if let Some(why) = refused(model, track) {
            let why = if why == HELD { HELD_FROM_UNDO } else { why };
            leave.push(track);
            left.push(Left {
                track,
                name: name(model, track),
                why: why.to_owned(),
                passes: true,
            });
        }
    }
    let total = tracks.len() - leave.len();
    let state = &mut model.tag_saves;
    if total == 0 {
        state.notice = Some(Notice::Undone {
            files: 0,
            left,
            ticks: UNDONE_TICKS,
            again: Some(of),
            held_back: Vec::new(),
            apart: false,
        });
        return Vec::new();
    }
    let ticket = state.ticket();
    state.notice = Some(Notice::Undoing {
        ticket,
        done: 0,
        total,
        left,
    });
    vec![Effect::Library(LibraryCommand::UndoTags { ticket, of, leave })]
}

/// The notice goes, and with it what it offered.
fn end(model: &mut Model) -> Vec<Effect> {
    let state = &mut model.tag_saves;
    if matches!(state.notice, Some(Notice::Undoing { .. })) {
        return Vec::new();
    }
    state.hovered = false;
    match state.notice.take() {
        Some(
            Notice::Saved { ticket, .. }
            | Notice::Undone {
                again: Some(ticket),
                ..
            },
        ) => {
            vec![Effect::Library(LibraryCommand::ForgetTagUndo(ticket))]
        }
        _ => Vec::new(),
    }
}

fn name(model: &Model, track: i64) -> String {
    model.track_positions.get(&track).map_or_else(
        || "A file the library has no more".to_owned(),
        |&position| file_name(&model.tracks[position].path),
    )
}

/// The library is `done` files into the write `ticket` of `total`.
pub(super) fn writing(model: &mut Model, ticket: u64, done: usize, total: usize) {
    if let Some(Notice::Undoing {
        ticket: undoing,
        done: so_far,
        total: all,
        ..
    }) = &mut model.tag_saves.notice
        && *undoing == ticket
    {
        (*so_far, *all) = (done, total);
    }
}

/// The library wrote tags, or took them back: the covers that are kept of
/// the files a cover was written into are read again, and the notice says
/// what became of it. The tracks themselves come as every change of the
/// library does.
pub(super) fn written(
    model: &mut Model,
    ticket: u64,
    written: &[TagsWritten],
    undoable: bool,
    album: AlbumTags,
) -> Vec<Effect> {
    model.tag_saves.pending.remove(&ticket);
    let mut covers = thumbnails::Written::default();
    for file in written {
        // One that was taken back may have been looked at before.
        let touched = matches!(file.result, Ok(Outcome::Written) | Err(WriteError::TakenBack));
        if file.cover_changed && touched {
            covers.note(file.track, &file.album);
            // Its tags may have been read again already, and say another
            // album: its cover is asked for under that one now.
            let shown = model
                .track_positions
                .get(&file.track)
                .map(|&position| model.tracks[position].album_identity().to_owned());
            if let Some(shown) = shown {
                covers.note(file.track, &shown);
                model.tag_saves.covered.insert(file.track, shown);
            }
        }
    }
    let mut effects = Vec::new();
    if !covers.is_empty() {
        model.playlists.forget_art();
        effects.push(Effect::ForgetCovers(covers));
    }

    let done = |file: &&TagsWritten| file.result == Ok(Outcome::Written);
    if let Some(Notice::Undoing {
        ticket: undoing,
        left,
        ..
    }) = &mut model.tag_saves.notice
        && *undoing == ticket
    {
        let mut left = std::mem::take(left);
        let mut held_back = Vec::new();
        for file in written {
            match &file.result {
                Ok(_) => {}
                Err(WriteError::Together) => held_back.push(file.track),
                Err(why) => left.push(Left {
                    track: file.track,
                    name: name(model, file.track),
                    why: why.to_string(),
                    passes: *why != WriteError::Changed,
                }),
            }
        }
        model.tag_saves.notice = Some(Notice::Undone {
            files: written.iter().filter(done).count(),
            left,
            ticks: UNDONE_TICKS,
            again: undoable.then_some(ticket),
            held_back,
            apart: album == AlbumTags::Apart,
        });
    } else if undoable && model.tag_saves.latest == Some(ticket) {
        let mut tracks: Vec<i64> = written.iter().filter(done).map(|file| file.track).collect();
        tracks.sort_unstable();
        tracks.dedup();
        model.tag_saves.notice = Some(Notice::Saved {
            ticket,
            tracks,
            ticks: TICKS,
        });
    }
    effects
}

/// The tags of tracks were read again. A file whose cover was written may
/// be of another album by them: what is kept as that album's cover may be
/// from before, from when an earlier save, or its undo, had the file say
/// the same.
pub(super) fn read(model: &mut Model, tracks: impl Iterator<Item = i64>) -> Vec<Effect> {
    if model.tag_saves.covered.is_empty() {
        return Vec::new();
    }
    let mut covers = thumbnails::Written::default();
    for track in tracks {
        if let Some(shown) = model.tag_saves.covered.remove(&track)
            && let Some(&position) = model.track_positions.get(&track)
            && model.tracks[position].album_identity() != shown
        {
            covers.note(track, model.tracks[position].album_identity());
        }
    }
    if covers.is_empty() {
        return Vec::new();
    }
    model.playlists.forget_art();
    vec![Effect::ForgetCovers(covers)]
}

/// Whether the notice counts down.
fn ticking(model: &Model) -> bool {
    let passes = match &model.tag_saves.notice {
        Some(Notice::Saved { .. }) => !model.tag_saves.hovered,
        // The pointer is still where it pressed Undo.
        Some(Notice::Undone { left, .. }) => left.is_empty(),
        Some(Notice::Undoing { .. }) | None => false,
    };
    passes && !covered(model)
}

/// Whether the mini player hides the notice, or what tags are edited in is
/// open over it: it cannot be pressed there.
fn covered(model: &Model) -> bool {
    model.mini.shows()
        || model.tag_editor.editor().is_some()
        || model.musicbrainz.look().is_some()
}

/// Whether an album or the like is open over the window: the edited song
/// may have been opened from it, and the notice is over that then.
pub(super) fn under_panel(model: &Model) -> bool {
    super::selection::over_the_window(model).is_some()
}

/// What the notice says, while there is one.
pub(super) fn said(model: &Model) -> Option<SharedString> {
    let files = |count: usize| match count {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    let said = match model.tag_saves.notice.as_ref()? {
        Notice::Saved { tracks, .. } if tracks.len() == 1 => "Tags saved".to_owned(),
        Notice::Saved { tracks, .. } => format!("Tags saved in {}", files(tracks.len())),
        Notice::Undoing { total: 1, .. } | Notice::Undoing { done: 0, .. } => {
            "Undoing\u{2026}".to_owned()
        }
        Notice::Undoing { done, total, .. } => format!("Undoing {done} of {total}\u{2026}"),
        Notice::Undone {
            files: count,
            left,
            held_back,
            apart,
            ..
        } => {
            let undone = match count {
                0 => "Not undone.".to_owned(),
                _ => format!("Undone in {}.", files(*count)),
            };
            let mut said = match (count, left.len()) {
                (0, 0) => "Not undone. What the tags were is not known any more.".to_owned(),
                (_, 0) => "Undone. The tags are as they were.".to_owned(),
                (_, _) if !held_back.is_empty() => {
                    // What is in the way of the rest may be there for good.
                    let next = if left.iter().any(|left| left.passes) {
                        ""
                    } else {
                        " Undo undoes the others all the same."
                    };
                    format!(
                        "{undone} {} left as they are, as an album would be shown as two without \
                         these files.{next}",
                        files(held_back.len() + left.len())
                    )
                }
                (_, _) if *apart => {
                    format!("{undone} Without these files an album may be shown as two:")
                }
                (0, 1) => "Not undone. The file was left as it is.".to_owned(),
                (0, _) => "Not undone. The files were left as they are.".to_owned(),
                (_, 1) => format!("{undone} This one was left as it is:"),
                (_, _) => format!("{undone} These were left as they are:"),
            };
            for Left { name, why, .. } in left.iter().take(MOST_NAMED) {
                said.push_str(&format!("\n{name}: {why}"));
            }
            if left.len() > MOST_NAMED {
                said.push_str(&format!("\nAnd {} more.", left.len() - MOST_NAMED));
            }
            said
        }
    };
    Some(said.into())
}

/// Whether the notice offers to undo the save, or what is left of it.
pub(super) fn undoable(model: &Model) -> bool {
    matches!(
        model.tag_saves.notice,
        Some(Notice::Saved { .. } | Notice::Undone { again: Some(_), .. })
    )
}

/// Whether the notice stays until it is closed.
pub(super) fn stays(model: &Model) -> bool {
    matches!(&model.tag_saves.notice, Some(Notice::Undone { left, .. }) if !left.is_empty())
}

/// Has the notice count down while it does.
pub(super) fn bind(store: Store) {
    let ticking = store.select(ticking);
    effect(move || {
        if ticking.get() {
            set_interval(TICK, move || {
                store.dispatch(super::Message::TagSaves(Message::Tick));
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::app::{Message as AppMessage, tag_editor, update as update_app};
    use crate::library::tag_writer::{Change, Edit};
    use crate::library::{LibraryEvent, test_track};

    fn app(count: i64) -> Model {
        let mut app = Model::default();
        let tracks = (1..=count)
            .map(|id| {
                test_track(id, PathBuf::from(format!("/music/album/{id}.flac")), Some("album"))
            })
            .collect();
        let _ = app.set_tracks(tracks);
        app
    }

    fn edits(tracks: &[i64]) -> Vec<TagEdit> {
        let edit = |&track: &i64| TagEdit {
            track,
            edit: Edit {
                title: Change::Set(format!("Title {track}")),
                ..Edit::default()
            },
            expected: None,
        };
        tracks.iter().map(edit).collect()
    }

    fn file(track: i64, result: Result<Outcome, WriteError>) -> TagsWritten {
        TagsWritten {
            track,
            album: "an album".to_owned(),
            result,
            cover_changed: false,
        }
    }

    fn told(app: &mut Model, ticket: u64, written: Vec<TagsWritten>, undoable: bool) {
        let event = LibraryEvent::TagsWritten {
            ticket,
            written,
            undoable,
            album: AlbumTags::AsAsked,
        };
        let _ = update_app(app, AppMessage::LibraryEvent(event));
    }

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        update_app(app, AppMessage::TagSaves(message))
    }

    /// Saves the titles of `tracks`, whose files are all written.
    fn saved(app: &mut Model, tracks: &[i64]) -> u64 {
        let ticket = save(app, edits(tracks), false).ticket.expect("there is something to write");
        let files = tracks.iter().map(|&track| file(track, Ok(Outcome::Written)));
        told(app, ticket, files.collect(), true);
        ticket
    }

    fn says(app: &Model) -> Option<String> {
        said(app).map(|said| said.to_string())
    }

    fn library(effects: &[Effect]) -> Vec<String> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Library(command) => Some(format!("{command:?}")),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_save_is_offered_to_be_undone_for_fifteen_seconds() {
        let mut app = app(3);
        let ticket = saved(&mut app, &[1, 2]);
        assert_eq!(says(&app).as_deref(), Some("Tags saved in 2 files"));
        assert!(undoable(&app));
        assert_eq!(TICK * TICKS, Duration::from_secs(15));
        for _ in 1..TICKS {
            assert!(library(&send(&mut app, Message::Tick)).is_empty());
        }
        assert!(undoable(&app));
        // With the notice goes what the library keeps for it.
        let effects = send(&mut app, Message::Tick);
        assert_eq!(library(&effects), [format!("ForgetTagUndo({ticket})")]);
        assert_eq!(says(&app), None);
        assert!(send(&mut app, Message::UndoPressed).is_empty());
    }

    #[test]
    fn the_offer_waits_for_the_pointer_on_it() {
        let mut app = app(3);
        saved(&mut app, &[1]);
        assert_eq!(says(&app).as_deref(), Some("Tags saved"));
        for _ in 1..TICKS {
            let _ = send(&mut app, Message::Tick);
        }
        let _ = send(&mut app, Message::Hovered(true));
        assert!(!ticking(&app));
        for _ in 0..100 {
            let _ = send(&mut app, Message::Tick);
        }
        assert!(undoable(&app));
        // It does not go from under a pointer that just slipped off it.
        let _ = send(&mut app, Message::Hovered(false));
        for _ in 1..TICKS_LEFT_BEHIND {
            let _ = send(&mut app, Message::Tick);
        }
        assert!(undoable(&app));
        let _ = send(&mut app, Message::Tick);
        assert!(!undoable(&app));
    }

    #[test]
    fn the_offer_is_over_an_open_album_and_waits_under_the_editor_and_behind_the_mini_player() {
        let mut app = app(3);
        let album: SharedString = app.tracks[0].album_identity().to_owned().into();
        let _ = update_app(&mut app, AppMessage::AlbumPressed(album));
        assert!(app.albums.opened().is_some());
        saved(&mut app, &[1]);
        assert!(under_panel(&app) && ticking(&app));
        let editor = tag_editor::Message::TrackPressed(1);
        let _ = update_app(&mut app, AppMessage::TagEditor(editor));
        assert!(app.tag_editor.editor().is_some() && !ticking(&app));
        let _ = update_app(&mut app, AppMessage::TagEditor(tag_editor::Message::Closed));
        for ticks in [false, true] {
            let _ = update_app(&mut app, AppMessage::Mini(crate::app::mini::Message::Toggled));
            assert_eq!(ticking(&app), ticks);
        }
        let _ = update_app(&mut app, AppMessage::AlbumClosed);
        assert!(!under_panel(&app) && ticking(&app));
    }

    #[test]
    fn only_the_last_save_is_offered() {
        let mut app = app(3);
        let first = save(&mut app, edits(&[1]), false).ticket.unwrap();
        let second = save(&mut app, edits(&[2]), false).ticket.unwrap();
        // The library let go of the first as it was told of the second.
        told(&mut app, first, vec![file(1, Ok(Outcome::Written))], true);
        assert_eq!(says(&app), None);
        told(&mut app, second, vec![file(2, Ok(Outcome::Written))], true);
        assert!(undoable(&app));
        // The next save ends the offer before it is written.
        assert!(save(&mut app, edits(&[3]), false).ticket.is_some());
        assert_eq!(says(&app), None);
    }

    #[test]
    fn a_save_that_cannot_be_undone_whole_offers_nothing() {
        let mut app = app(3);
        let ticket = save(&mut app, edits(&[1]), false).ticket.unwrap();
        told(&mut app, ticket, vec![file(1, Ok(Outcome::Written))], false);
        assert_eq!(says(&app), None);
    }

    #[test]
    fn an_edit_of_nothing_and_one_of_a_file_that_is_gone_are_not_sent() {
        let mut app = app(3);
        saved(&mut app, &[1]);
        app.tracks[1].present = false;
        let mut asked = edits(&[2, 99]);
        asked.push(TagEdit {
            track: 3,
            edit: Edit::default(),
            expected: None,
        });
        let save = save(&mut app, asked, false);
        assert_eq!(save.ticket, None);
        assert_eq!(save.refused, [(2, ABSENT), (99, ABSENT)]);
        assert!(save.effects.is_empty());
        // Nothing was saved: what was before can still be undone.
        assert!(undoable(&app));
    }

    #[test]
    fn an_undo_names_the_files_it_left_until_it_is_closed() {
        let mut app = app(3);
        let of = saved(&mut app, &[1, 2, 3]);
        // One went since, and is not asked for.
        let gone = app.track_positions[&3];
        app.tracks[gone].present = false;
        let effects = send(&mut app, Message::UndoPressed);
        let ticket = of + 1;
        assert_eq!(
            library(&effects),
            [format!("UndoTags {{ ticket: {ticket}, of: {of}, leave: [3] }}")]
        );
        assert!(!undoable(&app));
        assert_eq!(says(&app).as_deref(), Some("Undoing\u{2026}"));
        // Pressed again, it does nothing; nor does it go meanwhile.
        assert!(send(&mut app, Message::UndoPressed).is_empty());
        assert!(send(&mut app, Message::Closed).is_empty());
        let event = LibraryEvent::TagsWriting {
            ticket,
            done: 1,
            total: 2,
            again: false,
        };
        let _ = update_app(&mut app, AppMessage::LibraryEvent(event));
        assert_eq!(says(&app).as_deref(), Some("Undoing 1 of 2\u{2026}"));

        let files = vec![file(2, Err(WriteError::Changed)), file(1, Ok(Outcome::Written))];
        told(&mut app, ticket, files, true);
        let expected = "Undone in 1 file. These were left as they are:\n\
                        3.flac: Its file is not there.\n2.flac: The file changed since its tags were saved.";
        assert_eq!(says(&app).as_deref(), Some(expected));
        assert!(stays(&app) && !ticking(&app));

        // The one that was gone is back: that one is offered yet.
        app.tracks[gone].present = true;
        assert!(undoable(&app));
        let effects = send(&mut app, Message::UndoPressed);
        let next = ticket + 1;
        assert_eq!(
            library(&effects),
            [format!("UndoTags {{ ticket: {next}, of: {ticket}, leave: [] }}")]
        );
        let full = WriteError::Failed("No space left on device".to_owned());
        told(&mut app, next, vec![file(3, Err(full))], true);
        assert!(undoable(&app) && stays(&app));
        let effects = send(&mut app, Message::Closed);
        assert_eq!(library(&effects), [format!("ForgetTagUndo({next})")]);
        assert_eq!(says(&app), None);
    }

    #[test]
    fn an_undo_that_left_nothing_says_so_and_goes_by_itself() {
        let mut app = app(3);
        saved(&mut app, &[1]);
        let effects = send(&mut app, Message::UndoPressed);
        assert_eq!(library(&effects).len(), 1);
        told(&mut app, 2, vec![file(1, Ok(Outcome::Written))], false);
        assert_eq!(says(&app).as_deref(), Some("Undone. The tags are as they were."));
        assert!(!stays(&app) && !undoable(&app));
        // The pointer is where it pressed Undo, and that keeps nothing.
        let _ = send(&mut app, Message::Hovered(true));
        for _ in 0..UNDONE_TICKS {
            assert!(library(&send(&mut app, Message::Tick)).is_empty());
        }
        assert_eq!(says(&app), None);
    }

    #[test]
    fn covers_are_read_again_after_a_save_and_after_its_undo() {
        let mut app = app(3);
        let ticket = save(&mut app, edits(&[1]), false).ticket.unwrap();
        for (ticket, undoable) in [(ticket, true), (ticket + 1, false)] {
            let event = LibraryEvent::TagsWritten {
                ticket,
                written: vec![TagsWritten {
                    cover_changed: true,
                    ..file(1, Ok(Outcome::Written))
                }],
                undoable,
                album: AlbumTags::AsAsked,
            };
            let effects = update_app(&mut app, AppMessage::LibraryEvent(event));
            assert!(effects.iter().any(|effect| matches!(effect, Effect::ForgetCovers(_))));
            let _ = send(&mut app, Message::UndoPressed);
        }
    }

    #[test]
    fn a_cover_is_read_again_under_the_album_an_undo_gives_its_song_back() {
        let mut app = app(3);
        let first = app.tracks[app.track_positions[&1]].clone();
        let old = first.album_identity().to_owned();
        // The library reads the tags of track 1 again: of this release.
        let reads = |app: &mut Model, release: &str| {
            let mut read = first.clone();
            if !release.is_empty() {
                let mut update = crate::library::test_update(1, "Title 1");
                update.metadata.release_id = Some(release.to_owned());
                read.apply(update);
            }
            let identity = read.album_identity().to_owned();
            let event = LibraryEvent::MetadataBatch(vec![read]);
            (identity, update_app(app, AppMessage::LibraryEvent(event)))
        };
        let forgets = |effects: &[Effect], album: &str| {
            let mut covers = thumbnails::Written::default();
            covers.note(1, album);
            effects.contains(&Effect::ForgetCovers(covers))
        };
        let written = |app: &mut Model, ticket, undoable| {
            let event = LibraryEvent::TagsWritten {
                ticket,
                written: vec![TagsWritten {
                    album: app.tracks[app.track_positions[&1]].album_identity().to_owned(),
                    cover_changed: true,
                    ..file(1, Ok(Outcome::Written))
                }],
                undoable,
                album: AlbumTags::AsAsked,
            };
            update_app(app, AppMessage::LibraryEvent(event))
        };

        let ticket = save(&mut app, edits(&[1]), false).ticket.unwrap();
        // The rows still show the old album, and ask for its cover again:
        // what they get is the new one.
        assert!(forgets(&written(&mut app, ticket, true), &old));
        let (new, effects) = reads(&mut app, "5f1d3b7c-1111-4222-8333-444455556666");
        assert_ne!(new, old);
        assert!(forgets(&effects, &new));

        let _ = send(&mut app, Message::UndoPressed);
        assert!(forgets(&written(&mut app, ticket + 1, false), &new));
        let (back, effects) = reads(&mut app, "");
        assert_eq!(back, old);
        assert!(forgets(&effects, &old));
        // And that is all: no other read asks for covers.
        assert!(!reads(&mut app, "").1.iter().any(|e| matches!(e, Effect::ForgetCovers(_))));
    }

    #[test]
    fn a_song_that_plays_and_what_it_holds_back_of_its_album_are_said_and_offered_again() {
        let mut app = app(3);
        app.tag_saves.open_files_are_held = true;
        let of = saved(&mut app, &[1, 2, 3]);
        app.sync_listings();
        let listing = crate::app::Listing::Library;
        let _ = update_app(&mut app, AppMessage::TrackPressed(listing, 3));
        assert_eq!(app.current_track().map(|track| track.id), Some(3));

        // The library tells what is of its album.
        let effects = send(&mut app, Message::UndoPressed);
        let ticket = of + 1;
        assert_eq!(
            library(&effects),
            [format!("UndoTags {{ ticket: {ticket}, of: {of}, leave: [3] }}")]
        );
        let together = |track| file(track, Err(WriteError::Together));
        told(&mut app, ticket, vec![together(1), together(2)], true);
        let said = says(&app).unwrap();
        assert!(said.starts_with("Not undone. 3 files left as they are, as an album"), "{said}");
        assert!(said.contains("3.flac: It is loaded to play") && said.contains("Stop it"), "{said}");
        assert!(!said.contains("all the same") && undoable(&app));

        // Let go, all of them are undone.
        app.tag_saves.open_files_are_held = false;
        let effects = send(&mut app, Message::UndoPressed);
        let next = ticket + 1;
        assert_eq!(
            library(&effects),
            [format!("UndoTags {{ ticket: {next}, of: {ticket}, leave: [] }}")]
        );
    }

    #[test]
    fn a_file_that_changed_for_good_holds_the_others_back_once_and_says_what_that_means() {
        let mut app = app(3);
        let of = saved(&mut app, &[1, 2, 3]);
        let _ = send(&mut app, Message::UndoPressed);
        let files = vec![
            file(2, Err(WriteError::Changed)),
            file(1, Err(WriteError::Together)),
            file(3, Err(WriteError::Together)),
        ];
        told(&mut app, of + 1, files, true);
        let said = says(&app).unwrap();
        assert!(said.contains("shown as two") && said.contains("others all the same"), "{said}");
        assert!(said.contains("2.flac: The file changed"), "{said}");
        assert_eq!(library(&send(&mut app, Message::UndoPressed)).len(), 1);
        let files = [1, 3].map(|track| file(track, Ok(Outcome::Written)));
        told(&mut app, of + 2, files.into(), false);
        let said = says(&app).unwrap();
        assert!(said.starts_with("Undone in 2 files. This one was left as it is:\n2.flac"), "{said}");
        assert!(!undoable(&app));
    }

    #[test]
    fn what_was_asked_of_the_library_is_pending_until_it_is_done() {
        let mut app = app(3);
        assert!(!pending(&app));
        let ticket = save(&mut app, edits(&[1]), false).ticket.unwrap();
        let second = save(&mut app, edits(&[2]), false).ticket.unwrap();
        told(&mut app, ticket, vec![file(1, Ok(Outcome::Written))], false);
        assert!(pending(&app));
        told(&mut app, second, vec![file(2, Ok(Outcome::Written))], true);
        assert!(!pending(&app));
        let _ = send(&mut app, Message::UndoPressed);
        assert!(pending(&app));
        told(&mut app, second + 1, vec![file(2, Ok(Outcome::Written))], false);
        assert!(!pending(&app));
    }

    #[test]
    fn an_undo_the_library_knows_nothing_of_is_not_said_to_be_done() {
        let mut app = app(3);
        let of = saved(&mut app, &[1]);
        let _ = send(&mut app, Message::UndoPressed);
        told(&mut app, of + 1, Vec::new(), false);
        assert!(says(&app).unwrap().starts_with("Not undone."));
    }
}
