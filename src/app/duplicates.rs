//! What the Duplicates tab shows: the songs the library has more than one
//! file of, as the library found them last (`crate::library::duplicates`),
//! which copies of each the user means to remove, and what came of
//! removing them.
//!
//! Of a group that is surely one song every copy but the best is chosen
//! to go until the user says otherwise; of one that only may be, none is,
//! and those groups are not listed until the user asks for them. Whatever
//! is chosen, one copy of a group always stays ([`State::toggle`]).
//!
//! Removing is in three steps, each of which may leave a copy where it
//! is: the user is asked once, for all of them, with how many files go
//! and how much room that makes; the library gives what belonged to each
//! (its places in playlists, its listens and its plays) to the copy that
//! stays, for those whose files are still as they were scanned; and only
//! then are the files removed, the way a track's menu deletes one
//! (`super::deletion`). The queue plays the copy that stays from then on.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use super::asking::Asking;
use super::room::{Answer, Stage};
use super::{playback, Effect, Model};
use crate::library::{
    DuplicateGroup, Duplicates, LibraryCommand, LibraryEvent, MatchLevel, Merge, Merged, Refusal,
    Seen, Track,
};

/// How many batches of tags are read between two looks for duplicates:
/// about a thousand files.
const BATCHES: u32 = 16;

/// Names a group among those of its kind: the lowest id of its copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Key {
    /// It is one of the groups that only may be one song.
    pub(super) possible: bool,
    pub(super) first: i64,
}

/// A line of the tab's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Line {
    /// The title over the groups of a kind.
    Section { possible: bool },
    Group(Key),
    /// The copy at this place of the group.
    Copy(Key, usize),
}

/// The copies of a group the user chose to remove, and the group as it
/// was then: it holds for no other.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mark {
    of: Vec<i64>,
    remove: BTreeSet<i64>,
}

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// The groups that only may be one song are listed, or no longer.
    PossibleShown(bool),
    /// A copy is to stay if it was to go, and to go if it was to stay.
    CopyPressed(Key, i64),
    /// Every copy of the group stays.
    KeepAllPressed(Key),
    /// The copies of the group are not one song: it is found no more.
    NotDuplicatesPressed(Key),
    /// The groups that were dismissed are found again.
    RestoreDismissedPressed,
    /// The copies chosen to go are to be removed, once the user is sure.
    RemovePressed,
    /// The user is sure.
    Confirmed(Vec<Merge>),
    /// The files of these tracks were removed, and those of the others
    /// were not, each with why: the library is told of those, which are
    /// tracks of their own again.
    FilesRemoved {
        gone: Vec<i64>,
        left: Vec<(i64, String)>,
    },
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    /// What the library found last; nothing until it first told.
    found: Option<Arc<Duplicates>>,
    /// How it stands with the duplicates asked for: they are behind once
    /// the library changed.
    pub(super) asking: Asking<()>,
    /// The batches of tags read since the duplicates were last asked for
    /// on their account.
    batches: u32,
    /// The groups that only may be one song are listed.
    possible_shown: bool,
    marks: HashMap<Key, Mark>,
    /// Where each group is among those of its kind.
    places: HashMap<Key, usize>,
    lines: Vec<Line>,
    /// How many copies are chosen to go, and the bytes of their files.
    chosen: (usize, u64),
    /// Copies are being removed: nothing else is until they are.
    removing: bool,
    /// Why the library would not let go of each copy it kept back of the
    /// removal under way.
    refused: Vec<Refusal>,
    /// What came of the last removal.
    said: Option<String>,
}

impl State {
    pub(super) fn found(&self) -> Option<&Arc<Duplicates>> {
        self.found.as_ref()
    }

    /// The groups that were found, a kind at a time: those that are
    /// surely one song, then, told as such, those that only may be.
    fn kinds(&self) -> impl Iterator<Item = (bool, &[DuplicateGroup])> {
        self.found
            .iter()
            .flat_map(|found| [(false, &found.sure[..]), (true, &found.possible[..])])
    }

    pub(super) fn lines(&self) -> &[Line] {
        &self.lines
    }

    pub(super) fn possible_shown(&self) -> bool {
        self.possible_shown
    }

    /// How many copies are chosen to go, and the bytes of their files.
    pub(super) fn chosen(&self) -> (usize, u64) {
        self.chosen
    }

    pub(super) fn removing(&self) -> bool {
        self.removing
    }

    pub(super) fn said(&self) -> Option<&str> {
        self.said.as_deref()
    }

    pub(super) fn group(&self, key: Key) -> Option<&DuplicateGroup> {
        let found = self.found.as_ref()?;
        let groups = if key.possible {
            &found.possible
        } else {
            &found.sure
        };
        groups.get(*self.places.get(&key)?)
    }

    /// Whether the copy `track` of `group` is chosen to go: as the user
    /// chose, and until then every copy but the best of a group that is
    /// surely one song, and none of one that only may be.
    pub(super) fn goes(&self, key: Key, group: &DuplicateGroup, track: i64) -> bool {
        match self.marks.get(&key) {
            Some(mark) => mark.remove.contains(&track),
            None => !key.possible && track != group.suggested(),
        }
    }

    /// The library's event changes what the duplicates are. While a
    /// library is being read its tags come in many small batches: the
    /// duplicates follow every [`BATCHES`] of them, and the end.
    pub(super) fn library_changed(&mut self, event: &LibraryEvent) {
        match event {
            LibraryEvent::Loaded(_) | LibraryEvent::Changed(_) | LibraryEvent::Complete => {
                self.asking.stale();
            }
            LibraryEvent::MetadataBatch(_) => {
                self.batches += 1;
                if self.batches >= BATCHES {
                    self.batches = 0;
                    self.asking.stale();
                }
            }
            _ => {}
        }
    }

    /// Whether to ask the library for its duplicates now: those shown are
    /// behind, or there are none, and none are on their way.
    pub(super) fn ask(&mut self) -> bool {
        !self.removing && self.asking.ask((), self.found.is_some())
    }

    /// The library's duplicates came back. What the user chose of a group
    /// holds while the group has the copies it had.
    fn answered(&mut self, found: Box<Duplicates>, size_of: impl Fn(i64) -> u64) {
        self.asking.answered();
        let found: Arc<Duplicates> = Arc::from(found);
        self.places.clear();
        for (possible, groups) in [(false, &found.sure), (true, &found.possible)] {
            for (at, group) in groups.iter().enumerate() {
                let first = group.first();
                self.places.insert(Key { possible, first }, at);
            }
        }
        let places = &self.places;
        self.marks.retain(|key, mark| {
            let groups = if key.possible {
                &found.possible
            } else {
                &found.sure
            };
            places
                .get(key)
                .is_some_and(|&at| sorted(&groups[at].tracks) == mark.of)
        });
        self.found = Some(found);
        self.lay_out();
        self.count(size_of);
    }

    /// Makes the lines of what was found. They are the same whatever is
    /// chosen: only what is found, and whether the groups that only may
    /// be one song are listed, changes them.
    fn lay_out(&mut self) {
        let mut lines = Vec::new();
        for (possible, groups) in self.kinds() {
            if groups.is_empty() {
                continue;
            }
            lines.push(Line::Section { possible });
            if possible && !self.possible_shown {
                continue;
            }
            for group in groups {
                let key = Key {
                    possible,
                    first: group.first(),
                };
                lines.push(Line::Group(key));
                lines.extend((0..group.tracks.len()).map(|copy| Line::Copy(key, copy)));
            }
        }
        self.lines = lines;
    }

    /// Counts what is chosen. A copy that is in a group of each kind is
    /// counted once.
    fn count(&mut self, size_of: impl Fn(i64) -> u64) {
        let mut going: HashSet<i64> = HashSet::new();
        for (possible, groups) in self.kinds() {
            for group in groups {
                let key = Key {
                    possible,
                    first: group.first(),
                };
                let chosen = group.tracks.iter().filter(|&&track| self.goes(key, group, track));
                going.extend(chosen);
            }
        }
        self.chosen = (going.len(), going.iter().map(|&track| size_of(track)).sum());
    }

    /// Chooses the copy `track` of the group to go if it was to stay, and
    /// to stay if it was to go. The last copy that stays cannot be chosen
    /// to go: one of a group always stays.
    fn toggle(&mut self, key: Key, track: i64) {
        let Some(group) = self.group(key) else {
            return;
        };
        if !group.tracks.contains(&track) {
            return;
        }
        let mut remove: BTreeSet<i64> = group
            .tracks
            .iter()
            .copied()
            .filter(|&copy| self.goes(key, group, copy))
            .collect();
        if !remove.remove(&track) {
            remove.insert(track);
        }
        if remove.len() >= group.tracks.len() {
            return;
        }
        let of = sorted(&group.tracks);
        self.marks.insert(key, Mark { of, remove });
    }

    /// Chooses every copy of the group to stay.
    fn keep_all(&mut self, key: Key) {
        if let Some(group) = self.group(key) {
            let mark = Mark {
                of: sorted(&group.tracks),
                remove: BTreeSet::new(),
            };
            self.marks.insert(key, mark);
        }
    }

    /// Lists the groups that only may be one song, or no longer. What was
    /// chosen of them is forgotten when they go: nothing that is not
    /// shown is removed.
    fn show_possible(&mut self, shown: bool) {
        self.possible_shown = shown;
        if !shown {
            self.marks.retain(|key, _| !key.possible);
        }
        self.lay_out();
    }

    /// What is chosen, as the library is asked to do it: of each group
    /// with a copy to go, the best copy that stays and those that go, as
    /// `track` has them now. A copy `held` is left out, and counted. A
    /// group of which no copy stays is left whole, though none can be
    /// chosen so.
    fn merges<'a>(
        &self,
        track: impl Fn(i64) -> Option<&'a Track>,
        held: impl Fn(i64) -> bool,
    ) -> (Vec<Merge>, usize) {
        let mut merges = Vec::new();
        let mut asked: HashSet<i64> = HashSet::new();
        let mut left = 0;
        for (possible, groups) in self.kinds() {
            if possible && !self.possible_shown {
                continue;
            }
            for group in groups {
                let key = Key {
                    possible,
                    first: group.first(),
                };
                let goes = |copy: &&i64| self.goes(key, group, **copy);
                let keep = group.tracks.iter().find(|copy| !goes(copy));
                let Some(keep) = keep.and_then(|&keep| track(keep)) else {
                    continue;
                };
                let mut remove = Vec::new();
                for &copy in group.tracks.iter().filter(goes) {
                    if held(copy) {
                        left += 1;
                    } else if let Some(copy) = track(copy)
                        && asked.insert(copy.id)
                    {
                        remove.push(Seen::of(copy));
                    }
                }
                if !remove.is_empty() {
                    merges.push(Merge {
                        keep: Seen::of(keep),
                        remove,
                    });
                }
            }
        }
        (merges, left)
    }
}

fn sorted(tracks: &[i64]) -> Vec<i64> {
    let mut tracks = tracks.to_vec();
    tracks.sort_unstable();
    tracks
}

/// How sure a match is, in plain words.
pub(super) const fn said(level: MatchLevel) -> &'static str {
    match level {
        MatchLevel::Exact => "Same recording",
        MatchLevel::Strong => "Very likely the same",
        MatchLevel::Weak => "Possibly the same",
    }
}

/// "1 copy", "3 copies".
pub(super) fn copies(count: usize) -> String {
    if count == 1 {
        "1 copy".to_owned()
    } else {
        format!("{count} copies")
    }
}

/// Where `count` copies that were not removed are left, as said of them.
fn where_left(count: usize) -> &'static str {
    if count == 1 {
        "where it is"
    } else {
        "where they are"
    }
}

/// Tells whether an open room may be reading the file of a track, which
/// is then left where it is. A host sends the files of what its queue
/// plays and of what follows; a guest sends those it asked its host to
/// queue, which this player keeps by their paths alone, so while one is
/// still asked for or being sent every file stays.
///
/// The queue is gone through here, once, for however many tracks are
/// asked about.
fn held(model: &Model) -> impl Fn(i64) -> bool {
    let (every, queued): (bool, HashSet<i64>) = match model.room.stage() {
        Stage::Hosting => {
            let queued = model.queue.entries().iter().map(|entry| entry.track_id);
            (false, queued.collect())
        }
        Stage::Guest => {
            let sending = model
                .room
                .asked_for()
                .iter()
                .any(|own| matches!(own.answer, Answer::Asked | Answer::Sending(_)));
            (sending, HashSet::new())
        }
        Stage::Outside | Stage::Opening | Stage::Asking => (false, HashSet::new()),
    };
    move |track| every || queued.contains(&track)
}

/// `merges` without the copies an open room may be reading, and how many
/// those are.
fn unheld(model: &Model, merges: Vec<Merge>) -> (Vec<Merge>, usize) {
    let held = held(model);
    let mut left = 0;
    let merges = merges
        .into_iter()
        .filter_map(|mut merge| {
            let before = merge.remove.len();
            merge.remove.retain(|seen| !held(seen.id));
            left += before - merge.remove.len();
            (!merge.remove.is_empty()).then_some(merge)
        })
        .collect();
    (merges, left)
}

fn size_of(model: &Model) -> impl Fn(i64) -> u64 + '_ {
    |track| {
        model
            .track_positions
            .get(&track)
            .map_or(0, |&position| model.tracks[position].size)
    }
}

/// Counts what is chosen again after it changed.
fn recount(model: &mut Model) {
    let mut state = std::mem::take(&mut model.duplicates);
    state.count(size_of(model));
    model.duplicates = state;
}

const ROOM_HOLDS: &str = "an open room may be sending their files";

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::PossibleShown(shown) => {
            model.duplicates.show_possible(shown);
            recount(model);
        }
        Message::CopyPressed(key, track) => {
            if !model.duplicates.removing {
                model.duplicates.toggle(key, track);
                recount(model);
            }
        }
        Message::KeepAllPressed(key) => {
            if !model.duplicates.removing {
                model.duplicates.keep_all(key);
                recount(model);
            }
        }
        Message::NotDuplicatesPressed(key) => {
            if let Some(group) = model.duplicates.group(key) {
                let tracks = group.tracks.clone();
                model.duplicates.marks.remove(&key);
                model.duplicates.asking.wait(());
                return vec![Effect::Library(LibraryCommand::DismissDuplicates(tracks))];
            }
        }
        Message::RestoreDismissedPressed => {
            model.duplicates.asking.wait(());
            return vec![Effect::Library(LibraryCommand::RestoreDismissedDuplicates)];
        }
        Message::RemovePressed => {
            if model.duplicates.removing {
                return Vec::new();
            }
            let track = |id: i64| model.playable(id).map(|position| &model.tracks[position]);
            let (merges, left) = model.duplicates.merges(track, held(model));
            let going: Vec<i64> = merges
                .iter()
                .flat_map(|merge| merge.remove.iter().map(|seen| seen.id))
                .collect();
            // What a room holds is said now: it is not asked about.
            model.duplicates.said = (left > 0).then(|| {
                format!(
                    "{} left {} for now: {ROOM_HOLDS}. Try again once the room is left.",
                    copies(left),
                    where_left(left)
                )
            });
            if going.is_empty() {
                return Vec::new();
            }
            let bytes = going.iter().map(|&id| size_of(model)(id)).sum();
            return vec![Effect::ConfirmDuplicates {
                merges,
                copies: going.len(),
                bytes,
                mode: model.deletion,
            }];
        }
        Message::Confirmed(merges) => {
            if model.duplicates.removing {
                return Vec::new();
            }
            // The room may have opened while the user was asked.
            let (merges, _) = unheld(model, merges);
            if merges.is_empty() {
                return Vec::new();
            }
            model.duplicates.removing = true;
            return vec![Effect::Library(LibraryCommand::MergeDuplicates(merges))];
        }
        Message::FilesRemoved { gone, left } => {
            let stayed: Vec<i64> = left.iter().map(|(track, _)| *track).collect();
            let mut effects = files_removed(model, gone, left, None);
            if !stayed.is_empty() {
                effects.push(Effect::Library(LibraryCommand::DuplicatesLeft(stayed)));
            }
            return effects;
        }
    }
    Vec::new()
}

/// The library's duplicates came back.
pub(super) fn found(model: &mut Model, found: Box<Duplicates>) {
    let mut state = std::mem::take(&mut model.duplicates);
    state.answered(found, size_of(model));
    model.duplicates = state;
}

/// The library gave what belonged to the copies that go to those that
/// stay. The queue plays the copy that stays from here on, the plays are
/// where the library put them, and the files are removed next; with none
/// to remove, the removal ends here.
pub(super) fn merged(model: &mut Model, merged: Merged) -> Vec<Effect> {
    let Merged {
        removals,
        refused,
        plays,
        failed,
    } = merged;
    for removal in &removals {
        let at = |track: i64| model.track_positions.get(&track).copied();
        if let (Some(gone), Some(kept)) = (at(removal.track), at(removal.into)) {
            let last = model.tracks[gone].last_played_ms;
            if last > model.tracks[kept].last_played_ms {
                model.tracks[kept].last_played_ms = last;
            }
        }
    }
    for (track, count) in plays {
        if let Some(&position) = model.track_positions.get(&track) {
            let track = &mut model.tracks[position];
            track.play_count = count;
            // Its listens are the other copy's.
            if count == 0 {
                track.last_played_ms = None;
            }
        }
    }
    let current = model.queue.current().map(|entry| entry.track_id);
    let mut effects = Vec::new();
    // No copy that goes is a copy that stays (`duplicates::checked`
    // refuses those), so one look per entry leads it all the way.
    let into: HashMap<i64, i64> = removals
        .iter()
        .map(|removal| (removal.track, removal.into))
        .collect();
    model.queue.repoint(&into);
    if current.is_some_and(|current| into.contains_key(&current)) {
        effects.extend(play_kept_copy(model));
    }
    model.duplicates.refused = refused.into_iter().map(|(_, why)| why).collect();
    if removals.is_empty() {
        effects.extend(files_removed(model, Vec::new(), Vec::new(), failed));
        return effects;
    }
    model.plays_changed();
    effects.push(Effect::RemoveDuplicateFiles {
        removals,
        mode: model.deletion,
    });
    effects
}

/// The queue's current entry was of a copy that goes and is of the copy
/// that stays now: that one is loaded where the other was, playing or
/// paused as it was, so that the player has the other's file no more.
/// While a room has the engine, it is only shown.
fn play_kept_copy(model: &mut Model) -> Vec<Effect> {
    let transport = model.playback.transport();
    if transport == playback::Transport::Stopped || model.room.holds_engine() {
        return model.show_current();
    }
    let Some(position) = model.current_position() else {
        return model.reconcile_current_track();
    };
    let at = model.playback.position_ms();
    let track = &model.tracks[position];
    let artwork = model.playback.select(track);
    let cue = model.playback.cue(track, at);
    let mut effects: Vec<Effect> = artwork.map(Effect::LoadArtwork).into_iter().collect();
    effects.push(Effect::Player(cue));
    if transport == playback::Transport::Playing {
        effects.extend(model.playback.toggle().map(Effect::Player));
    }
    effects
}

/// " 2 copies left where they are: {reason}." for each reason there is,
/// in the order they first come.
fn say_left<Reason: AsRef<str>>(said: &mut String, reasons: impl Iterator<Item = Reason>) {
    let mut counted: Vec<(Reason, usize)> = Vec::new();
    for reason in reasons {
        match counted.iter_mut().find(|(known, _)| known.as_ref() == reason.as_ref()) {
            Some((_, count)) => *count += 1,
            None => counted.push((reason, 1)),
        }
    }
    for (reason, count) in counted {
        let reason = reason.as_ref();
        said.push_str(&format!(" {} left {}: {reason}.", copies(count), where_left(count)));
    }
}

/// The removal ended: the tracks whose files are gone go absent, as one
/// deleted from its menu does, and what came of it all is said. The
/// copies `left` were merged and their files stayed; with `failed`, why
/// the library merged nothing.
fn files_removed(
    model: &mut Model,
    gone: Vec<i64>,
    left: Vec<(i64, String)>,
    failed: Option<String>,
) -> Vec<Effect> {
    let freed: u64 = gone.iter().map(|&id| size_of(model)(id)).sum();
    let mut effects = Vec::new();
    for &track in &gone {
        effects.extend(model.file_deleted(track));
    }
    let refused = std::mem::take(&mut model.duplicates.refused);
    let mut said = match (gone.len(), failed) {
        (0, None) => "No copy was removed.".to_owned(),
        (0, Some(error)) => {
            format!("No copy was removed: the library did not take it ({error}).")
        }
        (count, _) => format!(
            "Removed {}, freeing {}. What was theirs in playlists, play counts and listening \
             history is now with the copies that stayed.",
            copies(count),
            super::view::file_size(freed)
        ),
    };
    // Those left by the disk were merged before, those the library
    // refused were not: they are told apart.
    if !left.is_empty() {
        say_left(&mut said, left.into_iter().map(|(_, why)| why));
        said.push_str(
            " What was theirs in playlists, play counts and listening history is with the \
             copies that stayed all the same.",
        );
    }
    say_left(&mut said, refused.iter().map(|why| why.said()));
    let state = &mut model.duplicates;
    state.said = Some(said);
    state.removing = false;
    state.asking.stale();
    effects
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::app::tabs;
    use crate::app::{update as app_update, Message as AppMessage};
    use crate::audio;
    use crate::library::{test_track, Removal};

    fn song(id: i64, file: &str, codec: &str, bits: Option<u8>, kbps: Option<u32>) -> Track {
        let mut track = test_track(id, PathBuf::from(format!("/music/{file}")), Some("album"));
        track.title = "Song".to_owned();
        track.duration_ms = Some(200_000);
        track.codec = Some(codec.to_owned());
        track.bit_depth = bits;
        track.bitrate_kbps = kbps;
        track.size = 1_000 * id as u64;
        track
    }

    /// A library of one song three times (a FLAC, 1, and two MP3s, 2 and
    /// 3) and another track, 4, with the Duplicates tab showing.
    fn app() -> Model {
        let mut app = Model::default();
        let mut other = song(4, "other.flac", "FLAC", Some(16), None);
        other.title = "Other".to_owned();
        let _ = app.set_tracks(vec![
            song(1, "a/song.flac", "FLAC", Some(16), None),
            song(2, "b/song.mp3", "MP3", None, Some(320)),
            song(3, "c/song.mp3", "MP3", None, Some(128)),
            other,
        ]);
        app
    }

    fn group(level: MatchLevel, tracks: &[i64]) -> DuplicateGroup {
        DuplicateGroup {
            level,
            tracks: tracks.to_vec(),
        }
    }

    fn tell(app: &mut Model, sure: Vec<DuplicateGroup>, possible: Vec<DuplicateGroup>) {
        let found = Duplicates {
            sure,
            possible,
            files: 4,
            ..Duplicates::default()
        };
        let event = LibraryEvent::Duplicates(Box::new(found));
        let _ = app_update(app, AppMessage::LibraryEvent(event));
    }

    fn press(app: &mut Model, message: Message) -> Vec<Effect> {
        app_update(app, AppMessage::Duplicates(message))
    }

    const SURE: Key = Key {
        possible: false,
        first: 1,
    };
    const POSSIBLE: Key = Key {
        possible: true,
        first: 3,
    };

    /// What pressing Remove asks the user to confirm.
    fn asked(app: &mut Model) -> Option<(Vec<Merge>, usize, u64)> {
        press(app, Message::RemovePressed)
            .into_iter()
            .find_map(|effect| match effect {
                Effect::ConfirmDuplicates {
                    merges,
                    copies,
                    bytes,
                    ..
                } => Some((merges, copies, bytes)),
                _ => None,
            })
    }

    fn removes(merges: &[Merge]) -> Vec<(i64, Vec<i64>)> {
        merges
            .iter()
            .map(|merge| {
                let remove = merge.remove.iter().map(|seen| seen.id).collect();
                (merge.keep.id, remove)
            })
            .collect()
    }

    fn removal(app: &Model, track: i64, into: i64) -> Removal {
        let file = |id: i64| {
            let track = &app.tracks[app.track_positions[&id]];
            (track.path.clone(), track.size, track.modified_ns)
        };
        Removal {
            track,
            into,
            file: file(track),
            kept_file: file(into),
        }
    }

    #[test]
    fn the_tab_asks_the_library_while_it_shows_and_again_when_the_library_changes() {
        let mut app = app();
        let asks = |effects: Vec<Effect>| {
            effects
                .iter()
                .filter(|effect| **effect == Effect::Library(LibraryCommand::FindDuplicates))
                .count()
        };
        assert_eq!(asks(app_update(&mut app, AppMessage::SearchChanged(String::new()))), 0);
        let open = AppMessage::Tabs(tabs::Message::Open(tabs::Kind::Duplicates));
        assert_eq!(asks(app_update(&mut app, open)), 1);
        assert!(app.duplicates.found().is_none());
        // One at a time.
        assert_eq!(asks(app_update(&mut app, AppMessage::SearchChanged(String::new()))), 0);
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2, 3])], Vec::new());
        assert!(app.duplicates.found().is_some());
        assert_eq!(asks(app_update(&mut app, AppMessage::SearchChanged(String::new()))), 0);

        let changed = LibraryEvent::Changed(vec![song(5, "d/song.mp3", "MP3", None, Some(96))]);
        assert_eq!(asks(app_update(&mut app, AppMessage::LibraryEvent(changed))), 1);
    }

    #[test]
    fn duplicates_the_library_failed_at_are_not_waited_for_nor_asked_for_again_until_it_changes() {
        let mut app = app();
        let asks = |effects: Vec<Effect>| {
            effects
                .iter()
                .filter(|effect| **effect == Effect::Library(LibraryCommand::FindDuplicates))
                .count()
        };
        let open = || AppMessage::Tabs(tabs::Message::Open(tabs::Kind::Duplicates));
        let failed = || AppMessage::LibraryEvent(LibraryEvent::Failed("disk I/O error".to_owned()));
        let idle = || AppMessage::SearchChanged(String::new());
        assert_eq!(asks(app_update(&mut app, open())), 1);

        // Not asked again by itself, whatever is dispatched.
        assert_eq!(asks(app_update(&mut app, failed())), 0);
        assert_eq!(asks(app_update(&mut app, idle())), 0);
        assert_eq!(asks(app_update(&mut app, failed())), 0);
        // The library changed: asked again, once.
        let changed = LibraryEvent::Changed(vec![song(5, "d/song.mp3", "MP3", None, Some(96))]);
        assert_eq!(asks(app_update(&mut app, AppMessage::LibraryEvent(changed))), 1);
        assert_eq!(asks(app_update(&mut app, idle())), 0);

        // It fails again; hidden and shown again, the tab asks again.
        let _ = app_update(&mut app, failed());
        let close = AppMessage::Tabs(tabs::Message::Close(tabs::Kind::Duplicates));
        assert_eq!(asks(app_update(&mut app, close)), 0);
        assert_eq!(asks(app_update(&mut app, open())), 1);

        // What failed was something else: the duplicates come, and are
        // taken.
        let _ = app_update(&mut app, failed());
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2, 3])], Vec::new());
        assert!(app.duplicates.found().is_some());
        assert_eq!(asks(app_update(&mut app, idle())), 0);
    }

    #[test]
    fn sure_groups_are_chosen_but_for_their_best_copy_and_possible_ones_not_at_all() {
        let mut app = app();
        tell(
            &mut app,
            vec![group(MatchLevel::Exact, &[1, 2])],
            vec![group(MatchLevel::Weak, &[3, 4])],
        );
        // The possible group is a title alone until it is asked for.
        assert_eq!(
            app.duplicates.lines(),
            [
                Line::Section { possible: false },
                Line::Group(SURE),
                Line::Copy(SURE, 0),
                Line::Copy(SURE, 1),
                Line::Section { possible: true },
            ]
        );
        assert_eq!(app.duplicates.chosen(), (1, 2_000));
        let (merges, copies, bytes) = asked(&mut app).unwrap();
        assert_eq!(removes(&merges), [(1, vec![2])]);
        assert_eq!((copies, bytes), (1, 2_000));

        // Shown, nothing of it is chosen until the user chooses.
        let _ = press(&mut app, Message::PossibleShown(true));
        assert_eq!(app.duplicates.lines().len(), 8);
        assert_eq!(app.duplicates.chosen(), (1, 2_000));
        let _ = press(&mut app, Message::CopyPressed(POSSIBLE, 4));
        assert_eq!(app.duplicates.chosen(), (2, 6_000));
        assert_eq!(
            removes(&asked(&mut app).unwrap().0),
            [(1, vec![2]), (3, vec![4])]
        );

        // Hidden again, what was chosen of it is chosen no more.
        let _ = press(&mut app, Message::PossibleShown(false));
        let _ = press(&mut app, Message::PossibleShown(true));
        assert_eq!(app.duplicates.chosen(), (1, 2_000));
    }

    #[test]
    fn one_copy_of_a_group_always_stays_whatever_is_pressed() {
        let mut app = app();
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2, 3])], Vec::new());
        assert_eq!(removes(&asked(&mut app).unwrap().0), [(1, vec![2, 3])]);

        // The best copy cannot go too: it is the last that stays.
        let _ = press(&mut app, Message::CopyPressed(SURE, 1));
        assert_eq!(removes(&asked(&mut app).unwrap().0), [(1, vec![2, 3])]);

        // Another may stay, and then the best may go: the next best of
        // those that stay takes what was theirs.
        let _ = press(&mut app, Message::CopyPressed(SURE, 3));
        assert_eq!(removes(&asked(&mut app).unwrap().0), [(1, vec![2])]);
        let _ = press(&mut app, Message::CopyPressed(SURE, 1));
        assert_eq!(removes(&asked(&mut app).unwrap().0), [(3, vec![1, 2])]);
        let _ = press(&mut app, Message::CopyPressed(SURE, 3));
        assert_eq!(removes(&asked(&mut app).unwrap().0), [(3, vec![1, 2])]);

        // A copy of no such group is nothing.
        let _ = press(&mut app, Message::CopyPressed(SURE, 4));
        assert_eq!(removes(&asked(&mut app).unwrap().0), [(3, vec![1, 2])]);

        let _ = press(&mut app, Message::KeepAllPressed(SURE));
        assert_eq!(asked(&mut app), None);
        assert_eq!(app.duplicates.chosen(), (0, 0));
    }

    #[test]
    fn what_is_chosen_holds_while_the_group_has_the_copies_it_had() {
        let mut app = app();
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2, 3])], Vec::new());
        let _ = press(&mut app, Message::KeepAllPressed(SURE));
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2, 3])], Vec::new());
        assert_eq!(app.duplicates.chosen(), (0, 0));
        // Another group by now: the choice was not of it.
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2])], Vec::new());
        assert_eq!(app.duplicates.chosen(), (1, 2_000));
    }

    #[test]
    fn a_dismissed_group_is_the_library_s_to_forget() {
        let mut app = app();
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2, 3])], Vec::new());
        assert_eq!(
            press(&mut app, Message::NotDuplicatesPressed(SURE)),
            [Effect::Library(LibraryCommand::DismissDuplicates(vec![1, 2, 3]))]
        );
        assert_eq!(
            press(&mut app, Message::RestoreDismissedPressed),
            [Effect::Library(LibraryCommand::RestoreDismissedDuplicates)]
        );
    }

    #[test]
    fn a_removal_merges_first_and_removes_the_files_the_library_lets_go() {
        let mut app = app();
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2, 3])], Vec::new());
        let (merges, ..) = asked(&mut app).unwrap();
        assert_eq!(
            press(&mut app, Message::Confirmed(merges.clone())),
            [Effect::Library(LibraryCommand::MergeDuplicates(merges.clone()))]
        );
        // Nothing else is removed, or chosen, until this is done.
        assert!(app.duplicates.removing());
        assert_eq!(asked(&mut app), None);
        assert!(press(&mut app, Message::Confirmed(merges)).is_empty());

        // The library let one copy go and held one back.
        app.tracks[1].last_played_ms = Some(500);
        let merged = Merged {
            removals: vec![removal(&app, 2, 1)],
            refused: vec![(3, Refusal::Changed)],
            plays: vec![(1, 7), (2, 0)],
            failed: None,
        };
        let event = LibraryEvent::DuplicatesMerged(Box::new(merged));
        let effects = app_update(&mut app, AppMessage::LibraryEvent(event));
        assert!(effects.contains(&Effect::RemoveDuplicateFiles {
            removals: vec![removal(&app, 2, 1)],
            mode: app.deletion,
        }));
        assert_eq!(app.tracks[0].play_count, 7);
        assert_eq!(app.tracks[1].play_count, 0);
        assert_eq!(app.tracks[0].last_played_ms, Some(500));
        assert_eq!(app.tracks[1].last_played_ms, None);
        assert!(app.tracks[1].present);

        let done = Message::FilesRemoved {
            gone: vec![2],
            left: Vec::new(),
        };
        let _ = press(&mut app, done);
        assert!(!app.tracks[1].present);
        assert!(app.tracks[0].present && app.tracks[2].present);
        assert!(!app.duplicates.removing());
        let said = app.duplicates.said().unwrap();
        assert!(said.starts_with("Removed 1 copy, freeing 2.0 KB."), "{said}");
        assert!(said.contains("1 copy left where it is: its file changed"), "{said}");
    }

    #[test]
    fn a_merge_the_library_refused_removes_no_file() {
        let mut app = app();
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2])], Vec::new());
        let (merges, ..) = asked(&mut app).unwrap();
        let _ = press(&mut app, Message::Confirmed(merges));
        let merged = Merged {
            refused: vec![(2, Refusal::Gone)],
            ..Merged::default()
        };
        let event = LibraryEvent::DuplicatesMerged(Box::new(merged));
        let effects = app_update(&mut app, AppMessage::LibraryEvent(event));
        assert!(!effects
            .iter()
            .any(|effect| matches!(effect, Effect::RemoveDuplicateFiles { .. })));
        assert!(!app.duplicates.removing());
        assert!(app.duplicates.said().unwrap().starts_with("No copy was removed."));
        assert!(app.tracks.iter().all(|track| track.present));
    }

    #[test]
    fn the_queue_plays_the_copy_that_stays_where_the_removed_one_was() {
        let mut app = app();
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2])], Vec::new());
        // The MP3 plays, 40 seconds in, and is queued once more behind.
        app.queue.replace([4, 2, 2], 1);
        let _ = app.play_current();
        let _ = app.playback.seek(40_000);
        let path = |id: i64| app.tracks[app.track_positions[&id]].path.clone();
        let (flac, mp3): (PathBuf, PathBuf) = (path(1), path(2));

        let merged = Merged {
            removals: vec![removal(&app, 2, 1)],
            ..Merged::default()
        };
        let event = LibraryEvent::DuplicatesMerged(Box::new(merged));
        let effects = app_update(&mut app, AppMessage::LibraryEvent(event));
        let queued: Vec<i64> = app.queue.entries().iter().map(|entry| entry.track_id).collect();
        assert_eq!(queued, [4, 1, 1]);
        assert_eq!(app.queue.current_index(), Some(1));
        // The copy that stays is loaded where the other was, and plays;
        // behind it the player holds it once more, not the file that goes.
        let commands: Vec<&audio::Command> = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Player(command) => Some(command),
                _ => None,
            })
            .collect();
        assert!(matches!(
            commands[0],
            audio::Command::Cue { path, position, .. }
                if *path == flac && position.as_millis() == 40_000
        ));
        assert!(matches!(commands[1], audio::Command::Play));
        assert!(matches!(commands[2], audio::Command::Queue { path, .. } if *path == flac));
        assert_eq!(app.playback.transport(), playback::Transport::Playing);
        assert_eq!(app.current_track().map(|track| track.id), Some(1));
        // Its file gone, nothing more happens to what plays.
        let done = Message::FilesRemoved {
            gone: vec![2],
            left: Vec::new(),
        };
        let effects = press(&mut app, done);
        assert!(!effects.iter().any(|effect| matches!(effect, Effect::Player(_))));
        assert!(!mp3.as_os_str().is_empty());
    }

    #[test]
    fn a_file_that_was_not_removed_is_said_and_its_track_stays() {
        let mut app = app();
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2])], Vec::new());
        let done = Message::FilesRemoved {
            gone: Vec::new(),
            left: vec![(2, "the system has no trash here".to_owned())],
        };
        let _ = press(&mut app, done);
        assert!(app.tracks[1].present);
        assert_eq!(
            app.duplicates.said(),
            Some(
                "No copy was removed. 1 copy left where it is: the system has no trash here. \
                 What was theirs in playlists, play counts and listening history is with the \
                 copies that stayed all the same."
            )
        );
    }

    #[test]
    fn the_library_is_told_of_exactly_the_copies_whose_files_were_left() {
        let mut app = app();
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2, 3])], Vec::new());
        let told = |effects: Vec<Effect>| -> Vec<Vec<i64>> {
            effects
                .into_iter()
                .filter_map(|effect| match effect {
                    Effect::Library(LibraryCommand::DuplicatesLeft(tracks)) => Some(tracks),
                    _ => None,
                })
                .collect()
        };
        let done = Message::FilesRemoved {
            gone: vec![2],
            left: vec![(3, "the system has no trash here".to_owned())],
        };
        assert_eq!(told(press(&mut app, done)), [vec![3]]);
        // Where their history went is said right after them.
        let said = app.duplicates.said().unwrap();
        assert!(
            said.ends_with(
                "1 copy left where it is: the system has no trash here. What was theirs in \
                 playlists, play counts and listening history is with the copies that stayed \
                 all the same."
            ),
            "{said}"
        );

        // With none left the library is told nothing, nor is it of the
        // copies it refused itself, which it never merged.
        let done = Message::FilesRemoved {
            gone: vec![3],
            left: Vec::new(),
        };
        assert!(told(press(&mut app, done)).is_empty());
        let merged = Merged {
            refused: vec![(2, Refusal::Changed)],
            failed: Some("disk full".to_owned()),
            ..Merged::default()
        };
        let event = LibraryEvent::DuplicatesMerged(Box::new(merged));
        assert!(told(app_update(&mut app, AppMessage::LibraryEvent(event))).is_empty());
        assert_eq!(
            app.duplicates.said(),
            Some(
                "No copy was removed: the library did not take it (disk full). 1 copy left \
                 where it is: its file changed since it was scanned."
            )
        );
    }

    #[test]
    fn a_host_s_queued_copies_stay_while_its_room_is_open() {
        let mut app = app();
        tell(&mut app, vec![group(MatchLevel::Strong, &[1, 2, 3])], Vec::new());
        app.queue.replace([2], 0);
        app.room = crate::app::room::tests::hosting();
        // The copy the room may be sending is left out of what is asked.
        assert_eq!(removes(&asked(&mut app).unwrap().0), [(1, vec![3])]);
        // And of what was confirmed before the room opened.
        let stale = vec![Merge {
            keep: Seen::of(&app.tracks[0]),
            remove: vec![Seen::of(&app.tracks[1])],
        }];
        assert!(press(&mut app, Message::Confirmed(stale)).is_empty());
        assert!(!app.duplicates.removing());

        app.queue.replace([2, 3], 0);
        assert_eq!(asked(&mut app), None);
        assert!(app.duplicates.said().unwrap().contains("an open room"));
    }
}
