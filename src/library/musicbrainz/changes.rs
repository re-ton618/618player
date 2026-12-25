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
//! ([`Comparison::withheld`]).
//!
//! A cover is taken only for the songs that have none: whether another is
//! the better one, the user says.

use super::super::values;
use super::super::tag_writer::{Change as Written, Cover, Date, Edit, Inspected, Tags};
use super::cover::{Embedded, Found, Picture};
use super::matching::Match;
use super::Release;
use super::super::TagEdit;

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
    /// The user wants none of it.
    pub(crate) left: bool,
    pub(crate) changes: Vec<Change>,
    /// What its album is told by, as the library has it.
    filed: Filed,
}

/// What the library tells the album of a song by
/// ([`super::super::track::Fields`]): a release's id, else an artist and a
/// title. Two songs of one album have what is not here in common.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Filed {
    pub(crate) release: Option<String>,
    pub(crate) artist: Option<String>,
    pub(crate) album: Option<String>,
}

impl Filed {
    /// What tells one album from another.
    fn key(&self) -> (Option<String>, Option<String>, String) {
        let lower = |text: &Option<String>| text.as_deref().map(str::to_lowercase);
        match &self.release {
            Some(release) => (Some(release.to_lowercase()), None, String::new()),
            None => (None, lower(&self.artist), lower(&self.album).unwrap_or_default()),
        }
    }
}

impl Song {
    /// Something may be written into it, and the user lets it.
    pub(crate) fn accepted(&self) -> bool {
        self.stays.is_none() && !self.left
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
    pub(crate) recording: Option<String>,
    pub(crate) filed: Filed,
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
                (Ok(file), Some(track), None) => changes(known, &file.tags, release, track),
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
                left: false,
                changes,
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
        let mut said = self.songs.iter().map(|song| song.filed.release.as_deref());
        let first = said.next().flatten();
        let one = said.all(|other| other == first).then_some(first).flatten();
        (one != Some(self.release.as_str())).then_some((one, self.release.as_str()))
    }

    /// Why the id of the release is not written, though the user takes it:
    /// every song of the album is to say the same, or it is two albums.
    pub(crate) fn release_withheld(&self) -> Option<&'static str> {
        if !self.whole_album {
            Some("Only written when every song of the album is looked up")
        } else if self.songs.iter().any(|song| song.stays == Some(Stays::NoCounterpart)) {
            Some("Only written when every song of the album has a counterpart")
        } else if self.songs.iter().any(|song| song.stays.is_some()) {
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
        let held = TRIED.into_iter().find(|without| self.stays_one(without));
        self.withheld = held.unwrap_or(TRIED[3]).to_vec();
    }

    /// Whether the songs are still one album once what is taken is written,
    /// but for the fields `without`; and still that of the songs of it that
    /// are not here.
    fn stays_one(&self, without: &[Field]) -> bool {
        self.one_album(without, &[])
    }

    /// [`Self::stays_one`], with the songs of these places not written.
    fn one_album(&self, without: &[Field], unwritten: &[usize]) -> bool {
        // Songs of no album leave none.
        if self.guessed {
            return true;
        }
        let release = self.release_goes().then_some(&self.release);
        let mut keys = self.songs.iter().enumerate().map(|(index, song)| {
            let mut filed = song.filed.clone();
            if song.accepted() && !unwritten.contains(&index) {
                let now = |field| {
                    let change = song.change(field).filter(|change| change.taken);
                    change.filter(|_| !without.contains(&field)).map(|change| &change.now)
                };
                if let Some(album) = now(Field::Album) {
                    filed.album = Some(album.clone());
                }
                if let Some(artists) = now(Field::AlbumArtist) {
                    filed.artist = values::split(artists).next().map(str::to_owned);
                }
                if let Some(release) = release {
                    filed.release = Some(release.clone());
                }
            }
            filed.key()
        });
        let others = (!self.whole_album).then(|| self.songs.first().map(|song| song.filed.key()));
        let Some(first) = others.flatten().or_else(|| keys.next()) else {
            return true;
        };
        keys.all(|key| key == first)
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

    /// Whether anything the album is told by is written.
    pub(crate) fn refiles(&self) -> bool {
        self.accepted().iter().any(|song| {
            let edit = &song.edit;
            !(edit.release_id.is_keep() && edit.album.is_keep() && edit.album_artist.is_keep())
        })
    }

    /// Whether the album came apart when all that is taken was written but
    /// into the songs of these places.
    pub(crate) fn apart_without(&self, unwritten: &[usize]) -> bool {
        !self.one_album(&self.withheld, unwritten)
    }

    /// Whether the cover goes into any song.
    pub(crate) fn writes_cover(&self) -> bool {
        self.accepted().iter().any(|song| song.edit.changes_cover())
    }

    pub(crate) fn found_cover(&self) -> Option<&Found> {
        self.cover.as_ref()
    }

    /// Whether the id of the release is written.
    fn release_goes(&self) -> bool {
        self.release_taken && self.release_change().is_some() && self.release_withheld().is_none()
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
            let release = release.filter(|&id| song.filed.release.as_ref() != Some(id));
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
    known: &Known,
    tags: &Tags,
    release: &Release,
    (disc, track): (&super::Disc, &super::Track),
) -> Vec<Change> {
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
            &known.recording,
            Some(track.recording.clone())
                .filter(|id| !id.is_empty() && known.recording.as_ref() != Some(id)),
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
/// album's first year, else that year. A file that says either has it.
fn dated(was: &Option<String>, release: &Release) -> Option<String> {
    let of_release = release.date.as_deref();
    let first = release.first_date.as_deref().and_then(|date| date.get(..4));
    let now = match (of_release, first) {
        (Some(date), Some(first)) if !date.starts_with(first) => first,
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
                recording: None,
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
            recording: None,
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
