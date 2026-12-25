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
//! The id of the recording is each song's own. The id of the release is
//! the album's: the library files songs by it
//! ([`super::super::track::Fields`]), and some songs with it and some
//! without would be two albums. So it is written only when it goes into
//! every song of the album ([`Comparison::release_goes`]).

use super::super::values;
use super::super::tag_writer::{Change as Written, Cover, Date, Edit, Inspected, Tags};
use super::cover::Found;
use super::matching::Match;
use super::Release;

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
        }
    }

    /// Whether it says the same of every song of an album, so that one line
    /// can say it of them all.
    fn of_album(self) -> bool {
        matches!(
            self,
            Self::Artist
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
    /// Its file cannot be written: why.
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
    /// The release its file says it is from.
    release: Option<String>,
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
    /// The cover.
    Cover,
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
    pub(crate) release: Option<String>,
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
    pub(crate) cover_taken: bool,
    /// The fields that are shown song by song, though every song's is the
    /// same.
    split: Vec<Field>,
}

/// What the user took of a lookup for one song: what a save writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Accepted {
    pub(crate) track: i64,
    pub(crate) edit: Edit,
    /// The ids to write; none where the file's stay as they are.
    pub(crate) recording: Option<String>,
    pub(crate) release: Option<String>,
}

impl Comparison {
    /// `songs`, whose files say `files`, beside `release`, whose tracks
    /// they are as `matched` tells. `whole_album`: the library has no other
    /// song of their album.
    pub(crate) fn of(
        songs: &[Known],
        files: &[Result<Inspected, String>],
        release: &Release,
        matched: &Match,
        whole_album: bool,
    ) -> Self {
        let tracks: Vec<_> = release.tracks().collect();
        let compared = songs.iter().zip(files).zip(&matched.counterparts);
        let songs = compared.map(|((known, file), index)| {
            let track = index.and_then(|index| tracks.get(index).copied());
            let stays = match (file, track) {
                (Err(why), _) => Some(Stays::Unwritable(why.clone())),
                (Ok(file), Some(_)) => file.unwritable.clone().map(Stays::Unwritable),
                (Ok(_), None) => Some(Stays::NoCounterpart),
            };
            let changes = match (file, track, &stays) {
                (Ok(file), Some(track), None) => changes(known, &file.tags, release, track),
                _ => Vec::new(),
            };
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
                release: known.release.clone(),
            }
        });
        Self {
            songs: songs.collect(),
            release: release.id.clone(),
            whole_album,
            release_taken: true,
            cover: None,
            cover_taken: true,
            split: Vec::new(),
        }
    }

    /// The id of the release.
    pub(crate) fn release(&self) -> &str {
        &self.release
    }

    /// The release's cover came.
    pub(crate) fn set_cover(&mut self, cover: Found) {
        self.cover = Some(cover);
    }

    /// The cover, when a song that may be written has another or none.
    pub(crate) fn cover(&self) -> Option<&Found> {
        let cover = self.cover.as_ref()?;
        let other = |(song, has): (&Song, &bool)| song.stays.is_none() && !has;
        self.songs.iter().zip(&cover.has).any(other).then_some(cover)
    }

    /// The id of the release, and the one the songs say they are from (none
    /// when they say none or several), when it is another.
    pub(crate) fn release_change(&self) -> Option<(Option<&str>, &str)> {
        let mut said = self.songs.iter().map(|song| song.release.as_deref());
        let first = said.next().flatten();
        let one = said.all(|other| other == first).then_some(first).flatten();
        (one != Some(self.release.as_str())).then_some((one, self.release.as_str()))
    }

    /// Why the id of the release is not written, though the user takes it:
    /// every song of the album is to say the same, or it is two albums.
    pub(crate) fn release_withheld(&self) -> Option<&'static str> {
        if !self.whole_album {
            Some("Only written when every song of the album is looked up")
        } else if self.songs.iter().any(|song| song.stays.is_some()) {
            Some("Only written when every song of the album has a counterpart")
        } else if self.songs.iter().any(|song| song.left) {
            Some("Only written when no song of the album is left out")
        } else {
            None
        }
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
            taken &= change.taken;
            others += 1;
        }
        (others > 0).then_some(Shared {
            was: &first.was,
            now: &first.now,
            taken,
        })
    }

    /// What there is to show, in its order: what is the album's, then each
    /// song with what is its own.
    pub(crate) fn lines(&self) -> Vec<Line> {
        const OF_ALBUM: [Field; 7] = [
            Field::Album,
            Field::AlbumArtist,
            Field::Artist,
            Field::Date,
            Field::TrackTotal,
            Field::DiscNumber,
            Field::DiscTotal,
        ];
        let mut lines = Vec::new();
        if self.cover().is_some() {
            lines.push(Line::Cover);
        }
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
    pub(crate) fn toggle(&mut self, song: usize, field: Field) {
        let changes = self.songs.get_mut(song).map(|song| &mut song.changes);
        let mut changes = changes.into_iter().flatten();
        if let Some(change) = changes.find(|change| change.field == field) {
            change.taken = !change.taken;
        }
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
    }

    /// What the user took, for each song anything is taken for. This is
    /// what a save writes, and the one place that says so.
    pub(crate) fn accepted(&self) -> Vec<Accepted> {
        let release = self.release_goes().then_some(&self.release);
        let cover = self.cover.as_ref().filter(|_| self.cover_taken);
        let songs = self.songs.iter().enumerate();
        let accepted = songs.filter(|(_, song)| song.accepted()).map(|(index, song)| {
            let taken = |field| song.change(field).filter(|change| change.taken);
            let text = |field| match taken(field) {
                Some(change) => Written::Set(change.now.clone()),
                None => Written::Keep,
            };
            let number = |field| {
                let number = taken(field).and_then(|change| change.now.parse().ok());
                number.map_or(Written::Keep, Written::Set)
            };
            let cover = cover.filter(|cover| cover.has.get(index) == Some(&false));
            let cover: Option<&Cover> = cover.map(|cover| &cover.cover);
            let date = taken(Field::Date).and_then(|change| Date::parse(&change.now));
            Accepted {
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
                    ..Edit::default()
                },
                recording: taken(Field::Recording).map(|change| change.now.clone()),
                release: release.filter(|&id| song.release.as_ref() != Some(id)).cloned(),
            }
        });
        accepted.filter(Accepted::changes_something).collect()
    }
}

impl Accepted {
    fn changes_something(&self) -> bool {
        !self.edit.is_empty() || self.recording.is_some() || self.release.is_some()
    }

    /// How many tags it changes.
    pub(crate) fn count(&self) -> usize {
        let edit = &self.edit;
        let texts = [&edit.title, &edit.artist, &edit.album, &edit.album_artist];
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
            + usize::from(self.recording.is_some())
            + usize::from(self.release.is_some())
    }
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
    let same = was.as_deref().is_some_and(|was| plain(was.trim()) == now);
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
        values::split(&plain(was)).eq(values::split(&listed))
    });
    (!same && !listed.is_empty()).then_some(listed)
}

fn numbered(was: &Option<String>, now: u32) -> Option<String> {
    let same = was.as_deref().and_then(|was| was.trim().parse().ok()) == Some(now);
    (now > 0 && !same).then(|| now.to_string())
}

fn dated(was: &Option<String>, release: &Release) -> Option<String> {
    let now = release.date.as_ref()?;
    let was = was.as_deref().unwrap_or_default().trim();
    if was.is_empty() {
        return Some(now.clone());
    }
    let less_or_more = was.starts_with(now.as_str()) || now.starts_with(was);
    let first = release.first_date.as_ref().and_then(|date| date.get(..4));
    let first = first.is_some_and(|year| was.starts_with(year));
    (!less_or_more && !first).then(|| now.clone())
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
                release: None,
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
        assert!(accepted.iter().all(|song| song.edit.is_empty() && song.count() == 2));
        assert_eq!(accepted[0].recording.as_deref(), Some(ONE_MORE_TIME_ID));
        assert_eq!(accepted[13].release.as_deref(), Some(DISCOVERY_CD_ID));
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
        assert_eq!(was("2005"), Some("2021-11-12".to_owned()));
        assert_eq!(was(""), Some("2021-11-12".to_owned()));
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
            let ids = accepted.iter().filter(|song| song.release.is_some());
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
        comparison.release_taken = false;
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

    #[test]
    fn the_cover_goes_into_the_songs_that_have_another() {
        let mut comparison = compared(DISCOVERY_CD, files(), true);
        assert_eq!(comparison.cover(), None);
        let picture = |shade: u8| {
            let mut written = std::io::Cursor::new(Vec::new());
            let pixels = image::RgbImage::from_pixel(8, 8, image::Rgb([shade; 3]));
            pixels.write_to(&mut written, image::ImageFormat::Png).unwrap();
            written.into_inner()
        };
        let mut found = super::super::cover::compare(picture(9), &[]).unwrap();
        assert_eq!((found.picture.width, found.picture.height), (8, 8));
        found.has = vec![true; 14];
        comparison.set_cover(found.clone());
        assert_eq!(comparison.cover(), None, "every song has it");
        found.has[3] = false;
        comparison.set_cover(found);
        assert_eq!(comparison.lines()[0], Line::Cover);
        let covers = |comparison: &Comparison| {
            let accepted = comparison.accepted().into_iter();
            let with = accepted.filter(|song| song.edit.changes_cover());
            with.map(|song| song.track).collect::<Vec<_>>()
        };
        assert_eq!(covers(&comparison), [4]);
        comparison.cover_taken = false;
        assert!(covers(&comparison).is_empty());
    }

    #[test]
    fn what_is_no_picture_is_no_cover() {
        let compare = |bytes: &[u8]| super::super::cover::compare(bytes.to_vec(), &[]);
        assert!(compare(b"<html>").is_err());
        assert!(compare(&[]).is_err());
        assert!(compare(&vec![0; 9 << 20]).is_err());
    }
}
