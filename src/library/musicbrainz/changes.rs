//! What a release would change of the tags of the songs that are its
//! tracks: a field at a time, what the file says and what MusicBrainz does,
//! where that is not the same. All of it is taken until the user leaves
//! some of it out.
//!
//! Only what differs is a change. The same name with another kind of
//! apostrophe or dash is the same (what is offered is written with the
//! plain ones, as the tags of most files are), "03" is 3, "2001" is a day
//! of 2001, and an album keeps the year it first came out though the
//! release is a later one. Nothing is ever cleared: where MusicBrainz says
//! nothing the file keeps what it has.
//!
//! The id of the recording is each song's own. The id of the release, the
//! album's title and its artist are the album's: the library files songs by
//! them ([`super::super::track::Fields`]), and some songs with one and some
//! with another would be two albums. The id is written only when it goes
//! into every song of the album ([`Comparison::release_goes`]), and the
//! other two not where the album would come apart by them
//! ([`Comparison::withheld`]). Where another album of the library is told
//! by the same, the two would be one: that is left out until the user takes
//! it ([`Comparison::keep_apart`]).
//!
//! A cover is taken only for the songs that have none: whether another is
//! the better one, the user says.

use std::path::PathBuf;

use super::super::track::AlbumTold;
use super::super::values;
use super::super::tag_writer::{Change as Written, Cover, Date, Edit, Inspected, Tags};
use super::cover::{Embedded, Found, Picture};
use super::matching::Match;
use super::super::TagEdit;
use super::{Release, legible};

/// A tag that MusicBrainz knows of a song.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Date,
    TrackNumber,
    TrackTotal,
    DiscNumber,
    DiscTotal,
    Recording,
    Cover,
}

impl Field {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Title => "Title",
            Self::Artist => "Artist",
            Self::Album => "Album",
            Self::AlbumArtist => "Album artist",
            Self::Date => "Year",
            Self::TrackNumber => "Track",
            Self::TrackTotal => "Tracks",
            Self::DiscNumber => "Disc",
            Self::DiscTotal => "Discs",
            Self::Recording => "Recording ID",
            Self::Cover => "Cover",
        }
    }

    /// Whether it is of the album a song is on, and not of the song.
    fn of_release(self) -> bool {
        !matches!(self, Self::Title | Self::Artist | Self::Recording)
    }

    /// Whether it says the same of every song of an album, so that one line
    /// can say it of them all.
    fn of_album(self) -> bool {
        matches!(
            self,
            Self::Cover
                | Self::Artist
                | Self::Album
                | Self::AlbumArtist
                | Self::Date
                | Self::TrackTotal
                | Self::DiscNumber
                | Self::DiscTotal
        )
    }
}

/// What would become of one field of one song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) field: Field,
    /// What the file says: empty when it says nothing.
    pub(crate) was: String,
    pub(crate) now: String,
    /// The user takes it.
    pub(crate) taken: bool,
}

/// Why nothing of a song changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stays {
    /// The release has no track that is it.
    NoCounterpart,
    /// Its file cannot be written, or was not: why.
    Unwritable(String),
}

/// A song of the library beside the track it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Song {
    pub(crate) track: i64,
    /// What it is called now.
    pub(crate) title: String,
    /// The track it is: "3. Digital Love", and its length.
    pub(crate) counterpart: Option<(String, Option<u64>)>,
    pub(crate) stays: Option<Stays>,
    /// Why its file is not written as long as that is so: it plays.
    pub(crate) refused: Option<&'static str>,
    /// The user wants none of it.
    pub(crate) left: bool,
    pub(crate) changes: Vec<Change>,
    /// The release its file says it is of.
    release: Option<String>,
    /// What its album is told by, as the library has it.
    filed: Filed,
}

/// What the library tells the album of a song by.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Filed {
    pub(crate) release: Option<String>,
    pub(crate) artist: Option<String>,
    pub(crate) album: Option<String>,
    pub(crate) compilation: bool,
    pub(crate) path: PathBuf,
}

impl Filed {
    /// What tells one album from another.
    fn key(&self) -> String {
        let told = AlbumTold {
            release: self.release.as_deref(),
            artist: self.artist.as_deref(),
            compilation: self.compilation,
            path: &self.path,
        };
        told.identity(&self.album.as_deref().unwrap_or_default().to_lowercase())
    }
}

impl Song {
    /// Something may be written into it, and the user lets it.
    pub(crate) fn accepted(&self) -> bool {
        self.stays.is_none() && self.refused.is_none() && !self.left
    }

    /// Whether its file says it is of the release of this id.
    fn is_of(&self, release: &str) -> bool {
        self.release.as_deref().is_some_and(|said| said.eq_ignore_ascii_case(release))
    }

    /// What its album is told by with the changes of these fields written,
    /// and with this release.
    fn filed_with(&self, goes: impl Fn(&Change) -> bool, release: Option<&String>) -> Filed {
        let now = |field| self.change(field).filter(|change| goes(change)).map(|change| &change.now);
        let mut filed = self.filed.clone();
        if let Some(album) = now(Field::Album) {
            filed.album = Some(album.clone());
        }
        if let Some(artists) = now(Field::AlbumArtist) {
            filed.artist = values::split(artists).next().map(str::to_owned);
        }
        if let Some(release) = release {
            filed.release = Some(release.clone());
        }
        filed
    }

    fn change(&self, field: Field) -> Option<&Change> {
        self.changes.iter().find(|change| change.field == field)
    }
}

/// The same change of every song that has a counterpart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shared<'a> {
    pub(crate) was: &'a str,
    pub(crate) now: &'a str,
    /// It is taken for every song.
    pub(crate) taken: bool,
}

/// What a line of the comparison is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Line {
    /// A field that is to say the same of every song, and does now.
    Shared(Field),
    /// The id of the release.
    Release,
    /// A song, over its changes.
    Song(usize),
    Change(usize, Field),
}

/// A song that is looked up, as the library knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Known {
    pub(crate) track: i64,
    pub(crate) title: String,
    pub(crate) filed: Filed,
}

/// What of it is as it was shown when a save was asked for: nothing that
/// was shown as not written is written by that.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    withheld: Vec<Field>,
    release_goes: bool,
}

/// The songs beside a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Comparison {
    pub(crate) songs: Vec<Song>,
    release: String,
    /// The songs are all there are of their album.
    whole_album: bool,
    pub(crate) release_taken: bool,
    cover: Option<Found>,
    /// Nothing tells that the songs are from this release: their files name
    /// no album.
    guessed: bool,
    /// The fields of the album that are not written, as it would come apart
    /// by them. Told again after every change.
    withheld: Vec<Field>,
    /// How it was when a save was asked for, while there is one.
    shown: Option<Shown>,
    /// What tells other albums of the library that the songs could become
    /// one with by what is offered; none until it is looked for.
    met: Option<Vec<String>>,
    /// What was left out for that.
    kept_apart: Vec<&'static str>,
    /// The fields that are shown song by song, though every song's is the
    /// same.
    split: Vec<Field>,
}

impl Comparison {
    /// `songs`, whose files say `files`, beside `release`, whose tracks
    /// they are as `matched` tells. `whole_album`: the library has no other
    /// song of their album. What is the release's own is left out until the
    /// user takes it where the files name no album.
    pub(crate) fn of(
        songs: &[Known],
        files: &[Result<Inspected, String>],
        release: &Release,
        matched: &Match,
        whole_album: bool,
    ) -> Self {
        let guessed = songs.iter().all(|song| song.filed.album.is_none());
        let tracks: Vec<_> = release.tracks().collect();
        let compared = songs.iter().zip(files).zip(&matched.counterparts);
        let songs = compared.map(|((known, file), index)| {
            let track = index.and_then(|index| tracks.get(index).copied());
            let stays = match (file, track) {
                (Err(why), _) => Some(Stays::Unwritable(why.clone())),
                (Ok(file), Some(_)) => file.unwritable.clone().map(Stays::Unwritable),
                (Ok(_), None) => Some(Stays::NoCounterpart),
            };
            let mut changes = match (file, track, &stays) {
                (Ok(file), Some(track), None) => changes(&file.tags, release, track),
                _ => Vec::new(),
            };
            for change in &mut changes {
                change.taken = !(guessed && change.field.of_release());
            }
            Song {
                track: known.track,
                title: known.title.clone(),
                counterpart: track.map(|(_, track)| {
                    let name = format!("{}. {}", track.position, plain(&track.title));
                    (name, track.length_ms)
                }),
                stays,
                refused: None,
                left: false,
                changes,
                release: file.as_ref().ok().and_then(|file| file.tags.release_id.clone()),
                filed: known.filed.clone(),
            }
        });
        let mut comparison = Self {
            songs: songs.collect(),
            release: release.id.clone(),
            whole_album,
            release_taken: !guessed,
            cover: None,
            guessed,
            withheld: Vec::new(),
            shown: None,
            met: None,
            kept_apart: Vec::new(),
            split: Vec::new(),
        };
        comparison.settle();
        comparison
    }

    /// Whether the files name no album, so that the release is a guess.
    pub(crate) fn guessed(&self) -> bool {
        self.guessed
    }

    /// The id of the release.
    pub(crate) fn release(&self) -> &str {
        &self.release
    }

    /// The release's cover came: a change of each song that has another or
    /// none, taken where there is none.
    pub(crate) fn set_cover(&mut self, cover: Found) {
        let now = sized(&cover.picture);
        for (song, embedded) in self.songs.iter_mut().zip(&cover.songs) {
            let was = match embedded {
                Embedded::Same => continue,
                Embedded::None => String::new(),
                Embedded::Other(picture) => sized(picture),
            };
            let now = match embedded {
                Embedded::Other(was) if was.width > 0 => {
                    let than = match cover.picture.pixels().cmp(&was.pixels()) {
                        std::cmp::Ordering::Less => "smaller",
                        std::cmp::Ordering::Equal => "as large",
                        std::cmp::Ordering::Greater => "larger",
                    };
                    format!("{now}, {than}")
                }
                _ => now.clone(),
            };
            if song.stays.is_none() {
                let change = Change {
                    field: Field::Cover,
                    taken: was.is_empty() && !self.guessed,
                    was,
                    now,
                };
                song.changes.insert(0, change);
            }
        }
        self.cover = Some(cover);
    }

    /// The pictures of a line of the cover: the one the song has, or every
    /// song when `song` is none, and the release's.
    pub(crate) fn pictures(&self, song: Option<usize>) -> Option<(Option<&Picture>, &Picture)> {
        let cover = self.cover.as_ref()?;
        let changed = |song: &Song| song.change(Field::Cover).is_some();
        let song = song.or_else(|| self.songs.iter().position(changed))?;
        let was = match cover.songs.get(song)? {
            Embedded::Other(picture) => Some(picture),
            Embedded::None | Embedded::Same => None,
        };
        Some((was, &cover.picture))
    }

    /// The id of the release, and the one the songs say they are from (none
    /// when they say none or several), when it is another.
    pub(crate) fn release_change(&self) -> Option<(Option<&str>, &str)> {
        if self.songs.iter().all(|song| song.is_of(&self.release)) {
            return None;
        }
        let mut said = self.songs.iter().map(|song| song.release.as_deref());
        let first = said.next().flatten();
        let one = said.all(|other| other == first).then_some(first).flatten();
        Some((one, self.release.as_str()))
    }

    /// Why the id of the release is not written, though the user takes it:
    /// every song of the album is to say the same, or it is two albums.
    pub(crate) fn release_withheld(&self) -> Option<&'static str> {
        if !self.whole_album {
            Some("Only written when every song of the album is looked up")
        } else if self.songs.iter().any(|song| song.stays == Some(Stays::NoCounterpart)) {
            Some("Only written when every song of the album has a counterpart")
        } else if self.songs.iter().any(|song| song.stays.is_some() || song.refused.is_some()) {
            Some("Only written when every song of the album can be written")
        } else if self.songs.iter().any(|song| song.left) {
            Some("Only written when no song of the album is left out")
        } else {
            None
        }
    }

    /// Why a change of `field` is not written, though the user takes it: the
    /// songs it goes into would leave the others of their album.
    pub(crate) fn withheld(&self, field: Field) -> Option<&'static str> {
        const APART: &str = "Only written when it goes into every song of the album";
        let withheld = self.withheld.contains(&field);
        withheld.then(|| self.release_withheld().unwrap_or(APART))
    }

    /// Tells again which fields are withheld, after anything changed: the
    /// fewest without which the album stays one.
    fn settle(&mut self) {
        const TRIED: [&[Field]; 4] = [
            &[],
            &[Field::AlbumArtist],
            &[Field::Album],
            &[Field::Album, Field::AlbumArtist],
        ];
        let shown = self.shown.as_ref().map_or(&[][..], |shown| &shown.withheld);
        let mut tried = TRIED.into_iter().filter(|without| {
            shown.iter().all(|field| without.contains(field))
        });
        let held = tried.find(|without| self.stays_one(without));
        self.withheld = held.unwrap_or(TRIED[3]).to_vec();
    }

    /// Whether the songs are still one album once what is taken is written,
    /// but for the fields `without`; and still that of the songs of it that
    /// are not here.
    fn stays_one(&self, without: &[Field]) -> bool {
        // Songs of no album leave none.
        if self.guessed {
            return true;
        }
        let others = (!self.whole_album).then(|| self.songs.first().map(|song| song.filed.key()));
        let mut keys = self.keys(without);
        let Some(first) = others.flatten().or_else(|| keys.next()) else {
            return true;
        };
        keys.all(|key| key == first)
    }

    /// What the album of each song is told by once what is taken is written,
    /// but for the fields `without`.
    fn keys(&self, without: &[Field]) -> impl Iterator<Item = String> {
        let release = self.release_goes().then_some(&self.release);
        self.songs.iter().map(move |song| {
            let goes = |change: &Change| change.taken && !without.contains(&change.field);
            match song.accepted() {
                true => song.filed_with(goes, release).key(),
                false => song.filed.key(),
            }
        })
    }

    /// Leaves out what would make one album of the songs' and another of the
    /// library's, where the user did not take it knowing that; `other` tells
    /// whether there is one that is told by a key. The fewest that do.
    pub(crate) fn keep_apart(&mut self, other: impl Fn(&str) -> bool) {
        const TRIED: [(bool, &[Field]); 7] = [
            (true, &[]),
            (false, &[Field::AlbumArtist]),
            (false, &[Field::Album]),
            (true, &[Field::AlbumArtist]),
            (true, &[Field::Album]),
            (false, &[Field::Album, Field::AlbumArtist]),
            (true, &[Field::Album, Field::AlbumArtist]),
        ];
        let met = self.could_meet(other);
        if self.guessed || !self.meets(&met) {
            self.met = Some(met);
            return;
        }
        let before = self.parts();
        let mut tried = TRIED.into_iter().map(|(release, fields)| {
            let mut tried = self.clone();
            tried.release_taken &= !release;
            for change in tried.songs.iter_mut().flat_map(|song| &mut song.changes) {
                change.taken &= !fields.contains(&change.field);
            }
            tried.settle();
            tried
        });
        // Without all of it the songs are of the album they are of.
        if let Some(mut apart) = tried.find(|tried| !tried.meets(&met)) {
            let now = apart.parts();
            apart.kept_apart = before.into_iter().filter(|part| !now.contains(part)).collect();
            apart.met = Some(met);
            *self = apart;
        }
    }

    /// Whether it was looked for other albums that the songs could become
    /// one with.
    pub(crate) fn is_placed(&self) -> bool {
        self.met.is_some()
    }

    /// Whether the songs would become one with an album the library did not
    /// have when that was looked for.
    pub(crate) fn meets_anew(&self, other: impl Fn(&str) -> bool) -> bool {
        let known = self.met.as_deref().unwrap_or_default();
        let mut met = self.could_meet(other);
        met.retain(|key| !known.contains(key));
        !self.guessed && self.meets(&met)
    }

    /// What was left out so that the songs do not become one album with
    /// another of the library.
    pub(crate) fn kept_apart(&self) -> &[&'static str] {
        &self.kept_apart
    }

    /// Whether, by what is taken now, they do.
    pub(crate) fn joins(&self) -> bool {
        !self.guessed && self.meets(self.met.as_deref().unwrap_or_default())
    }

    fn meets(&self, met: &[String]) -> bool {
        self.keys(&self.withheld).any(|key| met.contains(&key))
    }

    /// The keys of `other` albums that the songs could have by some of what
    /// is offered.
    fn could_meet(&self, other: impl Fn(&str) -> bool) -> Vec<String> {
        let mut met = Vec::new();
        for song in &self.songs {
            for some in 0..8 {
                let goes = |change: &Change| match change.field {
                    Field::Album => some & 1 != 0,
                    Field::AlbumArtist => some & 2 != 0,
                    _ => false,
                };
                let key = song.filed_with(goes, (some & 4 != 0).then_some(&self.release)).key();
                if !met.contains(&key) && other(&key) {
                    met.push(key);
                }
            }
        }
        met
    }

    /// A save was asked for: what is shown as not written by now is not,
    /// whatever is told of the album meanwhile. Or there is none any more.
    pub(crate) fn hold(&mut self, held: bool) {
        self.shown = held.then(|| Shown {
            withheld: self.withheld.clone(),
            release_goes: self.release_goes(),
        });
        self.settle();
    }

    /// The library files the songs so now, and has other songs of their
    /// album or not.
    pub(crate) fn refile(&mut self, filed: Vec<Filed>, whole_album: bool) {
        for (song, filed) in self.songs.iter_mut().zip(filed) {
            song.filed = filed;
        }
        self.whole_album = whole_album;
        self.settle();
    }

    /// Nothing is written into this song after all: why.
    pub(crate) fn keep_out(&mut self, song: usize, why: String) {
        if let Some(song) = self.songs.get_mut(song) {
            song.stays = Some(Stays::Unwritable(why));
        }
        self.settle();
    }

    /// Why the files of the songs are not written now, each that is not.
    /// Whether that is news.
    pub(crate) fn refuse(&mut self, why: impl IntoIterator<Item = Option<&'static str>>) -> bool {
        let mut news = false;
        for (song, why) in self.songs.iter_mut().zip(why) {
            news |= song.refused != why;
            song.refused = why;
        }
        if news {
            self.settle();
        }
        news
    }

    /// What is written of what the album is told by, in words.
    pub(crate) fn parts(&self) -> Vec<&'static str> {
        let accepted = self.accepted();
        let goes = |of: fn(&Edit) -> bool| accepted.iter().any(|song| of(&song.edit));
        let parts = [
            (goes(|edit| !edit.release_id.is_keep()), "the release ID"),
            (goes(|edit| !edit.album.is_keep()), "the album's title"),
            (goes(|edit| !edit.album_artist.is_keep()), "the album artist"),
        ];
        parts.into_iter().filter(|(goes, _)| *goes).map(|(_, part)| part).collect()
    }

    /// Whether the id of the release is written.
    fn release_goes(&self) -> bool {
        self.release_taken
            && self.shown.as_ref().is_none_or(|shown| shown.release_goes)
            && self.release_change().is_some()
            && self.release_withheld().is_none()
    }

    /// The change of `field` that every song with a counterpart has alike:
    /// one line says it of them all, unless the user has it song by song.
    pub(crate) fn shared(&self, field: Field) -> Option<Shared<'_>> {
        if !field.of_album() || self.split.contains(&field) {
            return None;
        }
        let mut songs = self.songs.iter().filter(|song| song.stays.is_none());
        let first = songs.next()?.change(field)?;
        let mut taken = first.taken;
        let mut others = 0;
        for song in songs {
            let change = song.change(field)?;
            if (&change.was, &change.now) != (&first.was, &first.now) {
                return None;
            }
            // Two pictures of one size are still two.
            if field == Field::Cover && !self.one_picture() {
                return None;
            }
            taken &= change.taken;
            others += 1;
        }
        (others > 0).then_some(Shared {
            was: &first.was,
            now: &first.now,
            taken,
        })
    }

    /// Whether every song whose cover would change has the same one.
    fn one_picture(&self) -> bool {
        let Some(cover) = &self.cover else {
            return false;
        };
        let songs = self.songs.iter().zip(&cover.songs);
        let mut had = songs.filter(|(song, _)| song.change(Field::Cover).is_some());
        let first = had.next().map(|(_, had)| had);
        had.all(|(_, had)| Some(had) == first)
    }

    /// What there is to show, in its order: what is the album's, then each
    /// song with what is its own.
    pub(crate) fn lines(&self) -> Vec<Line> {
        const OF_ALBUM: [Field; 8] = [
            Field::Cover,
            Field::Album,
            Field::AlbumArtist,
            Field::Artist,
            Field::Date,
            Field::TrackTotal,
            Field::DiscNumber,
            Field::DiscTotal,
        ];
        let mut lines = Vec::new();
        let shared = OF_ALBUM.into_iter().filter(|&field| self.shared(field).is_some());
        let shared: Vec<Field> = shared.collect();
        lines.extend(shared.iter().copied().map(Line::Shared));
        if self.release_change().is_some() {
            lines.push(Line::Release);
        }
        for (index, song) in self.songs.iter().enumerate() {
            lines.push(Line::Song(index));
            let own = song.changes.iter().map(|change| change.field);
            let own = own.filter(|field| !shared.contains(field));
            lines.extend(own.map(|field| Line::Change(index, field)));
        }
        lines
    }

    /// The change of a song's field is taken, or left out again.
    /// Not of a song that is left as it is: nothing would show of it.
    pub(crate) fn toggle(&mut self, song: usize, field: Field) {
        let song = self.songs.get_mut(song).filter(|song| !song.left);
        let mut changes = song.into_iter().flat_map(|song| &mut song.changes);
        if let Some(change) = changes.find(|change| change.field == field) {
            change.taken = !change.taken;
        }
        self.settle();
    }

    /// The id of the release is taken, or left out again.
    pub(crate) fn toggle_release(&mut self) {
        self.release_taken = !self.release_taken;
        self.settle();
    }

    /// So is the change of a field that all songs share.
    pub(crate) fn toggle_shared(&mut self, field: Field) {
        let Some(taken) = self.shared(field).map(|shared| shared.taken) else {
            return;
        };
        for change in self.songs.iter_mut().flat_map(|song| &mut song.changes) {
            if change.field == field {
                change.taken = !taken;
            }
        }
        self.settle();
    }

    /// A field all songs share is shown under each of them from here on.
    pub(crate) fn split(&mut self, field: Field) {
        if self.shared(field).is_some() {
            self.split.push(field);
        }
    }

    /// A song is left as it is, or not after all.
    pub(crate) fn toggle_song(&mut self, song: usize) {
        if let Some(song) = self.songs.get_mut(song) {
            song.left = !song.left;
        }
        self.settle();
    }

    /// What the user took, for each song anything is taken for. This is
    /// what a save writes, and the one place that says so.
    pub(crate) fn accepted(&self) -> Vec<TagEdit> {
        let release = self.release_goes().then_some(&self.release);
        let cover: Option<&Cover> = self.cover.as_ref().map(|cover| &cover.cover);
        let songs = self.songs.iter().filter(|song| song.accepted());
        let accepted = songs.map(|song| {
            let taken = |field| {
                let change = song.change(field).filter(|change| change.taken);
                change.filter(|_| !self.withheld.contains(&field))
            };
            let text = |field| match taken(field) {
                Some(change) => Written::Set(change.now.clone()),
                None => Written::Keep,
            };
            let number = |field| {
                let number = taken(field).and_then(|change| change.now.parse().ok());
                number.map_or(Written::Keep, Written::Set)
            };
            let cover = cover.filter(|_| taken(Field::Cover).is_some());
            let date = taken(Field::Date).and_then(|change| Date::parse(&change.now));
            let release = release.filter(|id| !song.is_of(id));
            TagEdit {
                track: song.track,
                edit: Edit {
                    title: text(Field::Title),
                    artist: text(Field::Artist),
                    album: text(Field::Album),
                    album_artist: text(Field::AlbumArtist),
                    date: date.map_or(Written::Keep, Written::Set),
                    track_number: number(Field::TrackNumber),
                    track_total: number(Field::TrackTotal),
                    disc_number: number(Field::DiscNumber),
                    disc_total: number(Field::DiscTotal),
                    cover: cover.cloned().map_or(Written::Keep, Written::Set),
                    recording_id: text(Field::Recording),
                    release_id: release.cloned().map_or(Written::Keep, Written::Set),
                    ..Edit::default()
                },
                expected: None,
            }
        });
        accepted.filter(|song| !song.edit.is_empty()).collect()
    }
}

/// How many tags `edit` changes.
pub(crate) fn count(edit: &Edit) -> usize {
    let texts = [
        &edit.title,
        &edit.artist,
        &edit.album,
        &edit.album_artist,
        &edit.recording_id,
        &edit.release_id,
    ];
    let numbers = [
        &edit.track_number,
        &edit.track_total,
        &edit.disc_number,
        &edit.disc_total,
    ];
    texts.iter().filter(|change| !change.is_keep()).count()
        + numbers.iter().filter(|change| !change.is_keep()).count()
        + usize::from(!edit.date.is_keep())
        + usize::from(!edit.cover.is_keep())
}

/// What the track of `release` says of a song that its file, which says
/// `tags`, does not.
fn changes(
    tags: &Tags,
    release: &Release,
    (disc, track): (&super::Disc, &super::Track),
) -> Vec<Change> {
    // What nobody sees of a name is no difference, and may turn the way the
    // rest of a line is read.
    let read = |text: &Option<String>| text.as_deref().map(legible);
    let tags = &Tags {
        title: read(&tags.title),
        artist: read(&tags.artist),
        album: read(&tags.album),
        album_artist: read(&tags.album_artist),
        recording_id: read(&tags.recording_id),
        ..tags.clone()
    };
    let artist = if track.artist.is_empty() {
        (release.artist.as_str(), &release.artists[..])
    } else {
        (track.artist.as_str(), &track.artists[..])
    };
    let discs = release.discs.len() as u32;
    // That the only disc is the first of one is no news of a file that
    // says nothing of discs.
    let several = release.whole && discs > 1;
    let of_disc = |tag: &Option<String>, number| match tag {
        None if !several => None,
        tag => numbered(tag, number),
    };
    let found = [
        (Field::Title, &tags.title, texted(&tags.title, &track.title)),
        (Field::Artist, &tags.artist, credited(&tags.artist, artist)),
        (Field::Album, &tags.album, texted(&tags.album, &release.title)),
        (
            Field::AlbumArtist,
            &tags.album_artist,
            credited(&tags.album_artist, (release.artist.as_str(), &release.artists[..])),
        ),
        (Field::Date, &tags.date, dated(&tags.date, release)),
        (
            Field::TrackNumber,
            &tags.track_number,
            numbered(&tags.track_number, track.position),
        ),
        (
            Field::TrackTotal,
            &tags.track_total,
            numbered(&tags.track_total, disc.track_count),
        ),
        (Field::DiscNumber, &tags.disc_number, of_disc(&tags.disc_number, disc.position)),
        (
            Field::DiscTotal,
            &tags.disc_total,
            of_disc(&tags.disc_total, discs).filter(|_| release.whole),
        ),
        (
            Field::Recording,
            &tags.recording_id,
            Some(track.recording.clone()).filter(|id| {
                let said = tags.recording_id.as_deref();
                !id.is_empty() && !said.is_some_and(|said| said.eq_ignore_ascii_case(id))
            }),
        ),
    ];
    found
        .into_iter()
        .filter_map(|(field, was, now)| {
            Some(Change {
                field,
                was: was.as_deref().unwrap_or_default().trim().to_owned(),
                now: now?,
                taken: true,
            })
        })
        .collect()
}

/// How large a picture is, in words.
fn sized(picture: &Picture) -> String {
    match (picture.width, picture.height) {
        (0, _) | (_, 0) => "One that cannot be shown".to_owned(),
        (width, height) => format!("{width} \u{d7} {height}, {} KB", picture.bytes.div_ceil(1_024)),
    }
}

/// Whether two names are written the same, a letter with its accent in one
/// character or in two.
fn alike(left: &str, right: &str) -> bool {
    let whole = icu_normalizer::ComposingNormalizerBorrowed::new_nfc();
    whole.normalize(left) == whole.normalize(right)
}

/// `text` with the plain apostrophes, quotes, dashes and dots of a
/// keyboard, in place of the ones MusicBrainz is set in.
fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '\u{2018}' | '\u{2019}' | '\u{2bc}' | '\u{2032}' => plain.push('\''),
            '\u{201c}' | '\u{201d}' | '\u{2033}' => plain.push('"'),
            '\u{2010}'..='\u{2015}' | '\u{2212}' => plain.push('-'),
            '\u{2026}' => plain.push_str("..."),
            '\u{a0}' => plain.push(' '),
            letter => plain.push(letter),
        }
    }
    plain
}

fn texted(was: &Option<String>, now: &str) -> Option<String> {
    let now = plain(now);
    let same = was.as_deref().is_some_and(|was| alike(&plain(was.trim()), &now));
    (!now.is_empty() && !same).then_some(now)
}

/// As [`texted`], of artists: each of those credited is a value of the tag
/// ([`values`]), so that the library files the song under each. A file that
/// has the credit as it is written ("A feat. B") says the same already.
fn credited(was: &Option<String>, (now, each): (&str, &[String])) -> Option<String> {
    let listed = each.iter().map(|name| plain(name)).collect::<Vec<_>>();
    let listed = listed.join(values::BETWEEN);
    texted(was, now)?;
    let same = was.as_deref().is_some_and(|was| {
        let was = plain(was);
        let (mut was, mut now) = (values::split(&was), values::split(&listed));
        was.by_ref().zip(now.by_ref()).all(|(was, now)| alike(was, now))
            && was.next().is_none()
            && now.next().is_none()
    });
    (!same && !listed.is_empty()).then_some(listed)
}

fn numbered(was: &Option<String>, now: u32) -> Option<String> {
    let same = was.as_deref().and_then(|was| was.trim().parse().ok()) == Some(now);
    (now > 0 && !same).then(|| now.to_string())
}

/// The year of the album: the day this release came out when it is of the
/// album's first year, else that year. A file that says either has it. Of a
/// release that names no day, the year alone: ID3v2.3 has no month without
/// one.
fn dated(was: &Option<String>, release: &Release) -> Option<String> {
    let of_release = release.date.as_deref();
    let first = release.first_date.as_deref().and_then(|date| date.get(..4));
    let now = match (of_release, first) {
        (Some(date), Some(first)) if !date.starts_with(first) => first,
        (Some(date), _) if date.len() == "2001-02".len() => &date[..4],
        (Some(date), _) => date,
        (None, first) => first?,
    };
    let was = was.as_deref().unwrap_or_default().trim();
    let says = |date: &str| was.starts_with(date) || date.starts_with(was);
    let same = !was.is_empty()
        && (of_release.is_some_and(says) || first.is_some_and(says));
    (!same).then(|| now.to_owned())
}

#[cfg(test)]
mod tests {
    use super::super::answers::*;
    use super::super::matching::tests::album_of;
    use super::super::matching::weigh;
    use super::*;

    const RELEASE: &str = "Discovery";

    /// The files of the CD, tagged as MusicBrainz has it; without ids.
    fn files() -> Vec<Tags> {
        let release = whole(DISCOVERY_CD);
        let tags = release.tracks().map(|(_, track)| Tags {
            title: Some(track.title.clone()),
            artist: Some("Daft Punk".to_owned()),
            album: Some(RELEASE.to_owned()),
            album_artist: Some("Daft Punk".to_owned()),
            date: Some("2001".to_owned()),
            track_number: Some(format!("{:02}", track.position)),
            track_total: Some("14".to_owned()),
            ..Tags::default()
        });
        tags.collect()
    }

    fn compared(answer: &str, files: Vec<Tags>, whole_album: bool) -> Comparison {
        compared_with(answer, files, whole_album, |_| {})
    }

    fn compared_with(
        answer: &str,
        files: Vec<Tags>,
        whole_album: bool,
        change: impl FnOnce(&mut Vec<Result<Inspected, String>>),
    ) -> Comparison {
        let release = whole(answer);
        let mut subject = album_of(answer);
        subject.songs.truncate(files.len());
        while subject.songs.len() < files.len() {
            subject.songs.push(super::super::matching::Song {
                title: "Bonus".to_owned(),
                ..Default::default()
            });
        }
        let known: Vec<Known> = (1..)
            .zip(&subject.songs)
            .map(|(track, song)| Known {
                track,
                title: song.title.clone(),
                filed: Filed {
                    album: Some(RELEASE.to_owned()),
                    ..Filed::default()
                },
            })
            .collect();
        let inspected = files.into_iter().map(|tags| {
            Ok(Inspected {
                tags,
                unwritable: None,
            })
        });
        let mut inspected = inspected.collect();
        change(&mut inspected);
        let matched = weigh(&subject, &release);
        Comparison::of(&known, &inspected, &release, &matched, whole_album)
    }

    fn fields(comparison: &Comparison, song: usize) -> Vec<Field> {
        comparison.songs[song].changes.iter().map(|change| change.field).collect()
    }

    #[test]
    fn files_that_say_all_of_it_gain_the_ids_and_nothing_else() {
        let comparison = compared(DISCOVERY_CD, files(), true);
        for song in 0..14 {
            assert_eq!(fields(&comparison, song), [Field::Recording]);
        }
        assert_eq!(comparison.release_change(), Some((None, DISCOVERY_CD_ID)));
        let accepted = comparison.accepted();
        assert_eq!(accepted.len(), 14);
        assert!(accepted.iter().all(|song| super::count(&song.edit) == 2));
        assert_eq!(accepted[0].edit.recording_id, Written::Set(ONE_MORE_TIME_ID.to_owned()));
        assert_eq!(accepted[13].edit.release_id, Written::Set(DISCOVERY_CD_ID.to_owned()));
    }

    #[test]
    fn only_what_really_differs_is_a_change() {
        let changed = |change: fn(&mut Tags)| {
            let mut files = files();
            change(&mut files[3]);
            let comparison = compared(DISCOVERY_CD, files, true);
            let changes = comparison.songs[3].changes.iter();
            let changes = changes.filter(|change| change.field != Field::Recording);
            changes.map(|change| (change.field, change.was.clone(), change.now.clone())).collect::<Vec<_>>()
        };
        let set = |text: &str| Some(text.to_owned());
        assert_eq!(changed(|_| {}), []);
        assert_eq!(changed(|tags| tags.date = Some("2001-02-26".to_owned())), []);
        assert_eq!(changed(|tags| tags.track_number = Some("4".to_owned())), []);
        assert_eq!(changed(|tags| tags.disc_number = Some("1".to_owned())), []);
        assert_eq!(
            changed(|tags| tags.title = Some("Harder Better Faster Stronger".to_owned())),
            [(
                Field::Title,
                "Harder Better Faster Stronger".to_owned(),
                "Harder, Better, Faster, Stronger".to_owned()
            )]
        );
        assert_eq!(
            changed(|tags| {
                tags.date = Some("1999".to_owned());
                tags.track_number = None;
                tags.disc_number = Some("2".to_owned());
            }),
            [
                (Field::Date, "1999".to_owned(), "2001-02-26".to_owned()),
                (Field::TrackNumber, String::new(), "4".to_owned()),
                (Field::DiscNumber, "2".to_owned(), "1".to_owned()),
            ]
        );
        // Another apostrophe is no other name, and what is offered has the
        // keyboard's.
        assert_eq!(texted(&set("Don't Stop"), "Don\u{2019}t Stop"), None);
        assert_eq!(texted(&set("Dont Stop"), "Don\u{2019}t\u{2026}"), set("Don't..."));
        assert_eq!(texted(&set("x"), ""), None, "nothing is cleared");
    }

    #[test]
    fn a_reissue_does_not_take_the_albums_year() {
        let mut release = whole(DISCOVERY_CD);
        release.date = Some("2021-11-12".to_owned());
        let was = |date: &str| dated(&Some(date.to_owned()), &release);
        assert_eq!(was("2001"), None);
        assert_eq!(was("2001-03-12"), None);
        assert_eq!(was("2021"), None, "the reissue's own is no mistake");
        assert_eq!(was("2005").as_deref(), Some("2001"));
        assert_eq!(was("").as_deref(), Some("2001"), "the album's first year");
        release.first_date = None;
        assert_eq!(dated(&None, &release).as_deref(), Some("2021-11-12"));
        release.date = None;
        assert_eq!(dated(&None, &release), None);
    }

    #[test]
    fn each_artist_is_a_value_and_a_file_with_the_credit_says_as_much() {
        let each = ["Daft Punk".to_owned(), "Busta Rhymes".to_owned()];
        let now = ("Daft Punk feat. Busta Rhymes", &each[..]);
        let was = |artist: &str| credited(&Some(artist.to_owned()), now);
        assert_eq!(was("Daft Punk; Busta Rhymes"), None);
        assert_eq!(was("Daft Punk feat. Busta Rhymes"), None);
        assert_eq!(was("Daft Punk").as_deref(), Some("Daft Punk; Busta Rhymes"));
    }

    #[test]
    fn a_set_of_discs_numbers_them_and_counts_each_by_itself() {
        let comparison = compared(DISCOVERY_VINYL, files(), true);
        let now = |song: usize, field| {
            comparison.songs[song].change(field).map(|change| change.now.as_str())
        };
        assert_eq!((now(0, Field::DiscNumber), now(0, Field::DiscTotal)), (Some("1"), Some("2")));
        assert_eq!((now(7, Field::DiscNumber), now(7, Field::TrackNumber)), (Some("2"), Some("1")));
        assert_eq!(now(7, Field::TrackTotal), Some("7"));
    }

    #[test]
    fn a_change_every_song_shares_is_one_line_until_it_is_asked_for_by_song() {
        let mut files = files();
        for tags in &mut files {
            tags.album = Some("Discovery [FLAC]".to_owned());
        }
        files[2].date = None;
        let mut comparison = compared(DISCOVERY_CD, files, true);
        let lines = comparison.lines();
        assert_eq!(lines[..2], [Line::Shared(Field::Album), Line::Release]);
        // One song's own is under it, and so is what is each song's.
        assert_eq!(
            lines[6..9],
            [Line::Song(2), Line::Change(2, Field::Date), Line::Change(2, Field::Recording)]
        );
        comparison.toggle_shared(Field::Album);
        assert_eq!(comparison.shared(Field::Album).map(|shared| shared.taken), Some(false));
        assert!(comparison.accepted().iter().all(|song| song.edit.album.is_keep()));

        comparison.split(Field::Album);
        assert_eq!(comparison.shared(Field::Album), None);
        assert!(comparison.lines().contains(&Line::Change(13, Field::Album)));
        comparison.toggle(13, Field::Album);
        let accepted = comparison.accepted();
        assert!(accepted[12].edit.album.is_keep());
        assert_eq!(accepted[13].edit.album, Written::Set(RELEASE.to_owned()));
    }

    #[test]
    fn a_song_with_no_counterpart_or_that_cannot_be_written_stays_as_it_is() {
        let mut files = files();
        files.push(Tags::default());
        let comparison = compared_with(DISCOVERY_CD, files, true, |files| {
            files[1].as_mut().unwrap().unwritable = Some("It is read-only.".to_owned());
            files[2] = Err("Its tags cannot be read.".to_owned());
        });
        assert_eq!(comparison.songs[14].stays, Some(Stays::NoCounterpart));
        assert!(matches!(&comparison.songs[1].stays, Some(Stays::Unwritable(why)) if why == "It is read-only."));
        assert!(matches!(&comparison.songs[2].stays, Some(Stays::Unwritable(_))));
        let accepted: Vec<i64> = comparison.accepted().iter().map(|song| song.track).collect();
        assert_eq!(accepted, [1].into_iter().chain(4..=14).collect::<Vec<_>>());
    }

    #[test]
    fn the_id_of_the_release_goes_into_every_song_of_the_album_or_into_none() {
        let written = |comparison: &Comparison| {
            let accepted = comparison.accepted();
            let ids = accepted.iter().filter(|song| !song.edit.release_id.is_keep());
            (ids.count(), comparison.release_withheld().is_some())
        };
        let mut comparison = compared(DISCOVERY_CD, files(), true);
        assert_eq!(written(&comparison), (14, false));
        // A field left out leaves the song of the album; the song left out
        // does not.
        comparison.toggle(5, Field::Recording);
        assert_eq!(written(&comparison), (14, false));
        comparison.toggle_song(5);
        assert_eq!(written(&comparison), (0, true));
        assert_eq!(comparison.accepted().len(), 13);
        comparison.toggle_song(5);
        assert_eq!(written(&comparison), (14, false));
        comparison.toggle_release();
        assert_eq!(written(&comparison), (0, false));

        // One song of an album that has more, one with no counterpart, and
        // one that cannot be written.
        assert_eq!(written(&compared(DISCOVERY_CD, files()[..1].to_vec(), false)), (0, true));
        let mut more = files();
        more.push(Tags::default());
        assert_eq!(written(&compared(DISCOVERY_CD, more, true)), (0, true));
        let locked = compared_with(DISCOVERY_CD, files(), true, |files| {
            files[9].as_mut().unwrap().unwritable = Some("No.".to_owned());
        });
        assert_eq!(written(&locked), (0, true));
    }

    /// A picture of `side` pixels, as a PNG.
    fn picture(side: u32, shade: u8) -> Vec<u8> {
        let mut written = std::io::Cursor::new(Vec::new());
        let pixels = image::RgbImage::from_pixel(side, side, image::Rgb([shade; 3]));
        pixels.write_to(&mut written, image::ImageFormat::Png).unwrap();
        written.into_inner()
    }

    fn found(bytes: Vec<u8>) -> Found {
        super::super::cover::compare(bytes, &[]).unwrap()
    }

    #[test]
    fn a_cover_is_taken_for_the_songs_without_one_and_offered_to_the_others() {
        let covers = |comparison: &Comparison| {
            let accepted = comparison.accepted().into_iter();
            let with = accepted.filter(|song| song.edit.changes_cover());
            with.map(|song| song.track).collect::<Vec<_>>()
        };
        let mut cover = found(picture(16, 9));
        let other = Embedded::Other(found(picture(8, 200)).picture);

        // Every song has it, or none does.
        cover.songs = vec![Embedded::Same; 14];
        let mut comparison = compared(DISCOVERY_CD, files(), true);
        comparison.set_cover(cover.clone());
        assert_eq!(comparison.pictures(None), None);
        cover.songs = vec![Embedded::None; 14];
        let mut comparison = compared(DISCOVERY_CD, files(), true);
        comparison.set_cover(cover.clone());
        assert_eq!(comparison.lines()[0], Line::Shared(Field::Cover));
        assert_eq!(covers(&comparison), (1..=14).collect::<Vec<_>>());

        // One the songs have stays until the user says otherwise, whatever
        // its size, for all of them or for one.
        cover.songs = vec![other.clone(); 14];
        let mut comparison = compared(DISCOVERY_CD, files(), true);
        comparison.set_cover(cover.clone());
        assert!(covers(&comparison).is_empty());
        let shared = comparison.shared(Field::Cover).unwrap();
        assert!(shared.now.ends_with(", larger"), "{}", shared.now);
        comparison.split(Field::Cover);
        comparison.toggle(4, Field::Cover);
        assert_eq!(covers(&comparison), [5]);

        // Some have one: each song says so itself.
        cover.songs[3] = Embedded::None;
        cover.songs[7] = Embedded::Same;
        let mut comparison = compared(DISCOVERY_CD, files(), true);
        comparison.set_cover(cover);
        assert_eq!(comparison.shared(Field::Cover), None);
        assert_eq!(fields(&comparison, 7), [Field::Recording]);
        assert_eq!(covers(&comparison), [4]);
        assert!(comparison.pictures(Some(0)).unwrap().0.is_some());
        assert!(comparison.pictures(Some(3)).unwrap().0.is_none());
    }

    #[test]
    fn a_smaller_cover_is_said_to_be_smaller() {
        let mut cover = found(picture(8, 9));
        cover.songs = vec![Embedded::Other(found(picture(16, 9)).picture); 14];
        let mut comparison = compared(DISCOVERY_CD, files(), true);
        comparison.set_cover(cover);
        assert!(comparison.shared(Field::Cover).unwrap().now.ends_with(", smaller"));
    }

    /// The albums the library would have of the songs once what is taken
    /// is written: by its own rule, over tracks as it has them.
    fn albums_after(comparison: &Comparison, others: &[Filed]) -> usize {
        let accepted = comparison.accepted();
        let songs = comparison.songs.iter().map(|song| {
            let mut filed = song.filed.clone();
            if let Some(written) = accepted.iter().find(|written| written.track == song.track) {
                if let Written::Set(album) = &written.edit.album {
                    filed.album = Some(album.clone());
                }
                if let Written::Set(artist) = &written.edit.album_artist {
                    filed.artist = Some(artist.clone());
                }
                if let Written::Set(release) = &written.edit.release_id {
                    filed.release = Some(release.clone());
                }
            }
            filed
        });
        let identities = songs.chain(others.iter().cloned()).map(|filed| {
            let path = std::path::PathBuf::from("/music/album/x.flac");
            let mut track = crate::library::test_track(1, path, filed.album.as_deref());
            let mut metadata = crate::library::track::Metadata {
                title: track.title.clone(),
                album: filed.album,
                album_artist: filed.artist,
                release_id: filed.release,
                ..Default::default()
            };
            metadata.duration_ms = Some(1);
            track.apply(crate::library::TrackUpdate {
                id: 1,
                metadata,
                metadata_state: crate::library::MetadataState::Ready,
                metadata_error: None,
            });
            track.album_identity().to_owned()
        });
        identities.collect::<std::collections::HashSet<_>>().len()
    }

    #[test]
    fn what_is_taken_never_makes_two_albums_of_one() {
        // Files with another title and no album artist, as many are.
        let untidy = |count: usize| {
            let mut files = files();
            for tags in &mut files {
                tags.album = Some("Discovery [FLAC]".to_owned());
                tags.album_artist = None;
            }
            files.resize(count, Tags {
                album: Some("Discovery [FLAC]".to_owned()),
                ..Tags::default()
            });
            files
        };
        let filed = Filed {
            album: Some("Discovery [FLAC]".to_owned()),
            ..Filed::default()
        };
        let of = |count: usize, whole: bool| {
            let mut comparison = compared(DISCOVERY_CD, untidy(count), whole);
            for song in &mut comparison.songs {
                song.filed = filed.clone();
            }
            comparison.settle();
            comparison
        };
        let writes = |comparison: &Comparison| {
            let accepted = comparison.accepted();
            accepted.iter().any(|song| {
                !song.edit.album.is_keep() || !song.edit.album_artist.is_keep()
            })
        };

        // All of it, or a bonus track that stays, or one song of it.
        let all = of(14, true);
        assert!(writes(&all) && all.withheld(Field::Album).is_none());
        assert_eq!(albums_after(&all, &[]), 1);
        let bonus = of(15, true);
        assert!(!writes(&bonus));
        assert_eq!(bonus.withheld(Field::AlbumArtist), bonus.release_withheld());
        assert_eq!(albums_after(&bonus, &[]), 1);
        let one = of(1, false);
        assert!(!writes(&one) && one.withheld(Field::Album).is_some());
        assert_eq!(albums_after(&one, std::slice::from_ref(&filed)), 1);
        // What is each song's own is written all the same.
        assert_eq!(bonus.accepted().len(), 14);

        // Whatever is left out by hand.
        let mut comparison = of(14, true);
        comparison.toggle_song(2);
        assert!(!writes(&comparison));
        assert_eq!(albums_after(&comparison, &[]), 1);
        comparison.toggle_song(2);
        comparison.toggle_release();
        assert!(writes(&comparison));
        assert_eq!(albums_after(&comparison, &[]), 1);
        comparison.split(Field::AlbumArtist);
        comparison.toggle(5, Field::AlbumArtist);
        assert_eq!(comparison.withheld(Field::Album), None);
        assert!(comparison.withheld(Field::AlbumArtist).is_some_and(|why| why.contains("every song")));
        assert_eq!(albums_after(&comparison, &[]), 1);
        // With the id in every song it does not matter.
        comparison.toggle_release();
        assert_eq!(comparison.withheld(Field::AlbumArtist), None);
        assert_eq!(albums_after(&comparison, &[]), 1);

        // Another case is no other album.
        let mut case = of(1, false);
        for song in &mut case.songs {
            song.filed.album = Some("DISCOVERY".to_owned());
            song.changes.retain(|change| change.field != Field::AlbumArtist);
        }
        case.settle();
        assert_eq!(case.withheld(Field::Album), None);
    }

    #[test]
    fn of_a_song_that_names_no_album_only_what_is_its_own_is_taken() {
        let release = whole(DISCOVERY_CD);
        let mut subject = album_of(DISCOVERY_CD);
        subject.album = false;
        subject.title = None;
        subject.songs.truncate(1);
        let known = [Known {
            track: 1,
            title: "one more time".to_owned(),
            filed: Filed::default(),
        }];
        let file = Ok(Inspected {
            tags: Tags {
                title: Some("one more time".to_owned()),
                ..Tags::default()
            },
            unwritable: None,
        });
        let matched = weigh(&subject, &release);
        let mut comparison = Comparison::of(&known, &[file], &release, &matched, false);
        let mut cover = found(picture(8, 9));
        cover.songs = vec![Embedded::None];
        comparison.set_cover(cover);
        assert!(comparison.guessed());
        let taken = comparison.songs[0].changes.iter().filter(|change| change.taken);
        let taken: Vec<_> = taken.map(|change| change.field).collect();
        assert_eq!(taken, [Field::Title, Field::Artist, Field::Recording]);
        // The rest is there to take, and is written once it is.
        comparison.toggle(0, Field::Album);
        let accepted = comparison.accepted();
        assert_eq!(accepted[0].edit.album, Written::Set(RELEASE.to_owned()));
        assert!(accepted[0].edit.date.is_keep() && !accepted[0].edit.changes_cover());
    }

    #[test]
    fn a_song_that_is_left_out_keeps_what_was_taken_of_it() {
        let mut comparison = compared(DISCOVERY_CD, files(), true);
        comparison.toggle_song(0);
        comparison.toggle(0, Field::Recording);
        comparison.toggle_song(0);
        assert!(!comparison.accepted()[0].edit.recording_id.is_keep());
    }

    #[test]
    fn a_release_that_names_no_day_gives_its_year_alone() {
        let mut release = whole(DISCOVERY_CD);
        release.date = Some("2001-02".to_owned());
        assert_eq!(dated(&None, &release).as_deref(), Some("2001"));
        assert_eq!(dated(&Some("2001".to_owned()), &release), None);
        release.first_date = None;
        assert_eq!(dated(&Some("1999".to_owned()), &release).as_deref(), Some("2001"));
    }

    #[test]
    fn a_mark_nobody_sees_and_an_id_in_capitals_are_no_difference() {
        let mut files = files();
        for tags in &mut files {
            tags.release_id = Some(DISCOVERY_CD_ID.to_uppercase());
        }
        files[0].title = Some("\u{202e}One More\u{200b} Time\u{200f}".to_owned());
        files[0].recording_id = Some(ONE_MORE_TIME_ID.to_uppercase());
        files[1].title = Some("Aero\u{202e}!".to_owned());
        let comparison = compared(DISCOVERY_CD, files, true);
        assert_eq!(fields(&comparison, 0), []);
        assert_eq!(comparison.songs[1].change(Field::Title).unwrap().was, "Aero!");
        assert_eq!(comparison.release_change(), None);
        assert!(comparison.accepted().iter().all(|song| song.edit.release_id.is_keep()));
    }

    #[test]
    fn what_would_make_one_album_of_two_is_left_out_until_the_user_takes_it() {
        let of = |others: &[Filed]| {
            let mut files = files();
            for tags in &mut files {
                tags.album_artist = None;
            }
            let mut comparison = compared(DISCOVERY_CD, files, true);
            for song in &mut comparison.songs {
                song.filed.path = "/music/flac/1.flac".into();
            }
            let keys: Vec<String> = others.iter().map(Filed::key).collect();
            comparison.keep_apart(|key| keys.iter().any(|other| other == key));
            comparison
        };
        let other = |release: Option<&str>, artist: Option<&str>| Filed {
            release: release.map(str::to_owned),
            artist: artist.map(str::to_owned),
            album: Some(RELEASE.to_owned()),
            path: "/music/mp3/1.mp3".into(),
            ..Filed::default()
        };
        // Neither the same release nor the same artist's.
        assert!(of(&[]).kept_apart().is_empty());
        assert!(of(&[other(None, Some("Another"))]).kept_apart().is_empty());
        // The same release: without its id the artist tells it, which is
        // another than the folder.
        let mut same = of(&[other(Some(DISCOVERY_CD_ID), None)]);
        assert_eq!(same.kept_apart(), ["the release ID"]);
        assert_eq!(same.parts(), ["the album artist"]);
        // With the artist's album of that title there too, neither.
        let both = of(&[other(Some(DISCOVERY_CD_ID), None), other(None, Some("Daft Punk"))]);
        assert_eq!(both.kept_apart(), ["the release ID", "the album artist"]);
        assert!(both.parts().is_empty());
        // Only the id tells them apart: with that left out by hand they are
        // one, which is said and the user's to choose.
        let mut artist = of(&[other(None, Some("Daft Punk"))]);
        assert!(artist.kept_apart().is_empty() && !artist.joins());
        artist.toggle_release();
        assert!(artist.joins());
        assert!(!artist.meets_anew(|key| key == other(None, Some("Daft Punk")).key()));
        assert!(!same.joins());
        same.toggle_release();
        assert_eq!(same.parts(), ["the release ID", "the album artist"]);
        assert!(same.joins());
    }

    #[test]
    fn nothing_that_was_shown_as_not_written_is_once_a_save_was_asked_for() {
        let mut comparison = compared(DISCOVERY_CD, files(), false);
        assert!(comparison.parts().is_empty());
        comparison.hold(true);
        comparison.refile(comparison.songs.iter().map(|song| song.filed.clone()).collect(), true);
        assert!(comparison.parts().is_empty());
        comparison.hold(false);
        assert_eq!(comparison.parts(), ["the release ID"]);
    }

    #[test]
    fn a_letter_and_its_accent_are_the_same_in_one_character_or_two() {
        let was = |text: &str| Some(text.to_owned());
        assert_eq!(texted(&was("Jo\u{301}ga"), "J\u{f3}ga"), None);
        assert_eq!(texted(&was("Joga"), "J\u{f3}ga").as_deref(), Some("J\u{f3}ga"));
        let each = ["Bj\u{f6}rk".to_owned(), "B".to_owned()];
        let now = ("Bj\u{f6}rk & B", &each[..]);
        assert_eq!(credited(&was("Bjo\u{308}rk; B"), now), None);
        assert!(credited(&was("Bjo\u{308}rk"), now).is_some());
    }

    #[test]
    fn what_is_no_picture_is_no_cover() {
        let compare = |bytes: &[u8]| super::super::cover::compare(bytes.to_vec(), &[]);
        assert!(compare(b"<html>").is_err());
        assert!(compare(&[]).is_err());
        assert!(compare(&vec![0; 9 << 20]).is_err());
    }
}
