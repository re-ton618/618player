//! Which of MusicBrainz' releases the songs that are looked up are from,
//! and which of its tracks each song is.
//!
//! A song is given the track that is the same recording by its id, or else
//! the one of its title, its place on the album and its length: no two
//! songs the same one, and none a track that is much longer or shorter
//! ([`identity::DURATION_REJECT_MS`]). What is left over on either side has
//! no counterpart.
//!
//! How surely the release is the one ([`Sureness`]) follows from how many
//! of the songs have a counterpart, how well the lengths agree, and whether
//! the artist and the album are called the same. Whatever else speaks for
//! it, a release that is something the songs' tags do not say they are (a
//! concert, a compilation, a remaster) is never taken by itself: only the
//! user says it is that one.

use super::super::identity::{self, DURATION_REJECT_MS, DURATION_SUPPORT_MS};
use super::super::track::VARIOUS_ARTISTS;
use super::{Release, asides, outside_brackets};

/// How alike two titles are, of a hundred, for one to be the other
/// misspelled.
const ALIKE: u32 = 70;
/// How far a release of the songs' own year is before one of another.
const RIGHT_YEAR: i32 = 40;
/// How far one that is something else falls behind, for each such thing.
const CAUTION: i32 = 150;

/// The songs that are looked up, as the library has them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Subject {
    /// They are an album, and not one song of it.
    pub(crate) album: bool,
    pub(crate) title: Option<String>,
    /// Who the album is by, or the song. None for an album of several
    /// artists.
    pub(crate) artist: Option<String>,
    pub(crate) year: Option<u32>,
    /// The release the files say they are from.
    pub(crate) release: Option<String>,
    /// The files say they are a compilation.
    pub(crate) compilation: bool,
    /// How many tracks the files say their album has, where they do: the
    /// library may have only some of them.
    pub(crate) tracks: Option<usize>,
    pub(crate) songs: Vec<Song>,
}

impl Subject {
    /// How many tracks its release is to have.
    pub(crate) fn expected(&self) -> usize {
        self.tracks.unwrap_or(0).max(self.songs.len())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Song {
    pub(crate) title: String,
    pub(crate) disc: Option<u32>,
    pub(crate) number: Option<u32>,
    pub(crate) duration_ms: Option<u64>,
    /// The recording its file says it is.
    pub(crate) recording: Option<String>,
}

/// How surely a release is the one the songs are from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Sureness {
    /// It may be another: only the user takes it.
    Unsure,
    /// Most speaks for it, and nothing against it.
    Likely,
    /// Everything does.
    Sure,
}

/// How the songs and a release go together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Match {
    /// The track each song is: which of [`Release::tracks`], in the order
    /// of the songs.
    pub(crate) counterparts: Vec<Option<usize>>,
    /// The songs that are called something else than their track: given it
    /// by their place and their length alone.
    pub(crate) renamed: Vec<usize>,
    pub(crate) sureness: Sureness,
    /// What speaks against it, in words.
    pub(crate) against: Vec<&'static str>,
    /// Where it goes among others: the higher the better.
    pub(crate) score: i32,
}

impl Match {
    pub(crate) fn matched(&self) -> usize {
        self.counterparts.iter().flatten().count()
    }

    /// Whether every song has a track of its name or its id: another
    /// edition with as many tracks cannot fit better.
    pub(crate) fn fits_by_name(&self) -> bool {
        self.renamed.is_empty() && self.matched() == self.counterparts.len()
    }
}

/// A title ready to be compared with many.
struct Name {
    /// What it is called and which version of it, folded.
    key: Option<String>,
    /// What it is called.
    base: String,
    /// The pairs of letters in that, sorted.
    pairs: Vec<[char; 2]>,
}

impl Name {
    fn of(title: &str) -> Self {
        let (base, _) = identity::name_and_version(&identity::decomposed(title), false);
        let letters: Vec<char> = base.chars().collect();
        let mut pairs: Vec<[char; 2]> = letters.array_windows().copied().collect();
        pairs.sort_unstable();
        Self {
            key: identity::title_key(title),
            base,
            pairs,
        }
    }

    /// How alike they are, of a hundred: all of it for two titles that
    /// fold to one, by the pairs of letters they share otherwise; and less
    /// than [`ALIKE`] for two versions of one song.
    fn likeness(&self, other: &Self) -> u32 {
        if self.key.is_some() && self.key == other.key {
            return 100;
        }
        if self.base == other.base {
            return if self.base.is_empty() { 0 } else { ALIKE - 20 };
        }
        let (left, right) = (&self.pairs, &other.pairs);
        let all = left.len() + right.len();
        let (mut at, mut shared) = ((0, 0), 0);
        while let (Some(a), Some(b)) = (left.get(at.0), right.get(at.1)) {
            shared += usize::from(a == b);
            at.0 += usize::from(a <= b);
            at.1 += usize::from(b <= a);
        }
        // Never as sure as the same title.
        (shared * 2 * 95).checked_div(all).map_or(0, |like| like as u32)
    }
}

/// How well one song and one track go together, when they may at all; and
/// whether they do by place and length alone, called something else.
fn kinship(song: (&Song, &Name), track: (u32, &super::Track, &Name)) -> Option<(i32, bool)> {
    let ((song, name), (disc, track, other)) = (song, track);
    if song.recording.as_deref() == Some(track.recording.as_str()) {
        return Some((10_000, false));
    }
    let apart = song.duration_ms.zip(track.length_ms).map(|(a, b)| a.abs_diff(b));
    if apart.is_some_and(|apart| apart > DURATION_REJECT_MS) {
        return None;
    }
    let near = apart.is_some_and(|apart| apart <= DURATION_SUPPORT_MS);
    let there = song.number == Some(track.position) && song.disc.unwrap_or(1) == disc;
    let like = name.likeness(other);
    // A song called something else is the track in its place only when its
    // length says so too: a title in another script, or no title.
    if like < ALIKE && !(near && there) {
        return None;
    }
    let closeness = apart.map_or(0, |apart| (DURATION_REJECT_MS - apart) / 200);
    let places = i32::from(there) * 60 + i32::from(near) * 100;
    Some((like as i32 * 4 + places + closeness as i32, like < ALIKE))
}

/// The track of `release` each song of `subject` is, the surest pairs
/// first; and the songs that are called something else than theirs.
fn pair(subject: &Subject, release: &Release) -> (Vec<Option<usize>>, Vec<usize>) {
    let names: Vec<Name> = subject.songs.iter().map(|song| Name::of(&song.title)).collect();
    let mut pairs = Vec::new();
    for (index, (disc, track)) in release.tracks().enumerate() {
        let other = Name::of(&track.title);
        for (at, song) in subject.songs.iter().zip(&names).enumerate() {
            if let Some((kinship, renamed)) = kinship(song, (disc.position, track, &other)) {
                pairs.push((std::cmp::Reverse(kinship), at, index, renamed));
            }
        }
    }
    pairs.sort_unstable();
    let mut counterparts = vec![None; subject.songs.len()];
    let mut taken = vec![false; release.tracks().count()];
    let mut called_else = Vec::new();
    for (_, at, index, renamed) in pairs {
        if counterparts[at].is_none() && !taken[index] {
            counterparts[at] = Some(index);
            taken[index] = true;
            called_else.extend(renamed.then_some(at));
        }
    }
    called_else.sort_unstable();
    (counterparts, called_else)
}

/// What `release` is that the tags of the songs do not say of them. `same`
/// is whether it is called as their album is and every song agrees with it
/// in its length: a concert album is one then, whether its tags say
/// "live" or not. A remaster is told by nothing but its name and its year.
fn cautions(subject: &Subject, release: &Release, counterparts: &[Option<usize>], same: bool) -> Vec<&'static str> {
    let folded = |text: &str| identity::fold_text(&identity::decomposed(text));
    // The version a title names in brackets or after a dash: "Demon Days"
    // and "Live Through This" name none.
    let version = |title: &str| folded(&asides(title));
    let says = |text: &str, words: &[&str]| text.split(' ').any(|word| words.contains(&word));
    let of_all = |texts: &[String], words: &[&str]| {
        !texts.is_empty() && texts.iter().all(|text| says(text, words))
    };
    let ours = subject.title.as_deref().unwrap_or_default();
    let titles: Vec<String> = subject.songs.iter().map(|song| folded(&song.title)).collect();
    // Anywhere in our names it may say what theirs is.
    let we_say = |words: &[&str]| says(&folded(ours), words) || of_all(&titles, words);
    let is = |kind: &str| release.also.iter().any(|also| also == kind);
    let notes: Vec<String> = {
        let tracks: Vec<_> = release.tracks().collect();
        let found = counterparts.iter().flatten().filter_map(|&index| tracks.get(index));
        found
            .map(|(_, track)| format!("{} {}", folded(&track.note), version(&track.title)))
            .collect()
    };
    let note = format!("{} {}", folded(&release.note), version(&release.title));
    let they_say = |words: &[&str]| says(&note, words) || of_all(&notes, words);

    let mut against = Vec::new();
    if !same {
        let live = is("Live") || they_say(&["live"]);
        let versions: Vec<String> = subject.songs.iter().map(|song| version(&song.title)).collect();
        if live && !we_say(&["live"]) {
            against.push("A live recording");
        } else if !live && (says(&version(ours), &["live"]) || of_all(&versions, &["live"])) {
            against.push("Not a live recording");
        }
        if is("Compilation") && !subject.compilation {
            against.push("A compilation");
        }
        const MIXED: [&str; 6] = ["remix", "remixes", "remixed", "mix", "mixes", "mixed"];
        if (is("Remix") || is("DJ-mix") || is("Mixtape/Street") || they_say(&MIXED[..3]))
            && !we_say(&MIXED)
        {
            against.push("Remixed or mixed");
        }
        const DEMO: [&str; 2] = ["demo", "demos"];
        if (is("Demo") || they_say(&DEMO)) && !we_say(&DEMO) {
            against.push("A demo");
        }
    }
    let of_its_year = subject.year.is_some() && subject.year == release.year();
    let remastered = |text: &str| folded(text).split(' ').any(|word| word.starts_with("remaster"));
    let theirs = remastered(&release.note) || remastered(&release.title);
    let known = remastered(ours) || !titles.is_empty() && titles.iter().all(|title| remastered(title));
    if theirs && !known && !of_its_year {
        against.push("A remaster");
    }
    if release.status.as_deref() == Some("Bootleg") && !same {
        against.push("A bootleg");
    }
    against
}

/// Whether two names are one album's or one artist's, when both are known.
fn agree(ours: Option<String>, theirs: Option<String>) -> Option<bool> {
    ours.zip(theirs).map(|(ours, theirs)| ours == theirs)
}

/// Whether two albums are called the same: folded, their editions alike,
/// and whatever else one says in brackets, as "Discovery [FLAC]" does. That
/// one is another version counts: "(Live)", "(Remixes)".
fn same_album(ours: &str, theirs: &str) -> bool {
    if identity::album_key(ours) == identity::album_key(theirs) {
        return true;
    }
    let bare = |title: &str| {
        let version = identity::name_and_version(&identity::decomposed(title), true).1;
        let name = identity::fold_text(&identity::decomposed(&outside_brackets(title)));
        (name, version)
    };
    let (ours, theirs) = (bare(ours), bare(theirs));
    ours == theirs && !ours.0.is_empty()
}

/// How `subject` and `release` go together, by the tracks the release has;
/// by its name, its year and how many tracks it has where it has none here.
pub(crate) fn weigh(subject: &Subject, release: &Release) -> Match {
    let (counterparts, renamed) = pair(subject, release);
    let matched = counterparts.iter().flatten().count();
    let songs = subject.songs.len();
    let tracks: Vec<_> = release.tracks().collect();
    let pairs = || {
        let paired = subject.songs.iter().zip(&counterparts);
        paired.filter_map(|(song, index)| Some((song, tracks.get((*index)?)?)))
    };

    let album = subject.title.as_deref().map(|title| same_album(title, &release.title));
    let several = release.artist.eq_ignore_ascii_case(VARIOUS_ARTISTS);
    let credited = match pairs().next() {
        // A song on a compilation is its own artist's.
        Some((_, (_, track))) if !subject.album => &track.artist,
        _ => &release.artist,
    };
    let artist = match &subject.artist {
        Some(artist) => agree(identity::artist_key(artist), identity::artist_key(credited)),
        // An album of several artists, or of one nobody named.
        None => (several && subject.compilation).then_some(true),
    };
    let by_id = subject.release.as_deref() == Some(release.id.as_str());

    let mut apart = pairs().filter_map(|(song, (_, track))| {
        Some(song.duration_ms?.abs_diff(track.length_ms?))
    });
    let timed = apart.clone().count();
    let near = timed > 0 && apart.clone().all(|apart| apart <= DURATION_SUPPORT_MS);
    let all = matched == songs && songs > 0;
    let same = album == Some(true) && all && near;
    let mut against = cautions(subject, release, &counterparts, same);
    let speaks_against = !against.is_empty();
    if artist == Some(false) {
        against.push("Another artist");
    }
    if album == Some(false) {
        against.push("Another title");
    }
    if !renamed.is_empty() {
        against.push("A song is called something else");
    }

    // All of the release, or all the library has of one of as many tracks.
    let count = release.track_count as usize;
    let complete = !subject.album || matched == count || subject.tracks == Some(count);
    let sureness = if by_id && all && near && renamed.is_empty() {
        Sureness::Sure
    } else if speaks_against || artist == Some(false) || release.tracks().next().is_none() {
        Sureness::Unsure
    } else if all
        && near
        && complete
        && renamed.is_empty()
        && artist == Some(true)
        && album == Some(true)
    {
        Sureness::Sure
    } else if subject.album {
        let most = matched * 5 >= songs * 4;
        // Without its name, by what is on it: four songs in a row are of
        // no other.
        let told = album == Some(true) || (all && near && complete && songs >= 4);
        if most && near && told { Sureness::Likely } else { Sureness::Unsure }
    } else if all && near && album != Some(false) && artist == Some(true) {
        Sureness::Likely
    } else {
        Sureness::Unsure
    };

    // In parts of what there is of each, the most telling first.
    let part = |some: usize, whole: usize, most: i32| {
        (some as i32 * most).checked_div(whole as i32).unwrap_or(0)
    };
    let mut score = part(matched, songs, 400);
    if subject.album {
        let expected = subject.expected();
        score += part(expected.min(count), expected.max(count), 150);
    }
    let placed = pairs().filter(|(song, (disc, track))| {
        song.number == Some(track.position) && song.disc.unwrap_or(1) == disc.position
    });
    score += part(placed.count(), songs, 50);
    let far: u64 = apart.by_ref().map(|apart| apart.min(DURATION_REJECT_MS)).sum();
    let furthest = timed as u64 * DURATION_REJECT_MS;
    score += (far * 100).checked_div(furthest).map_or(0, |far| 100 - far as i32);
    score += match artist {
        Some(true) => 80,
        Some(false) => -80,
        None => 0,
    };
    score += match album {
        Some(true) => 120,
        Some(false) => -120,
        None => 0,
    };
    if subject.year.is_some() {
        if subject.year == release.year() {
            score += RIGHT_YEAR;
        } else if subject.year == release.first_year() {
            score += RIGHT_YEAR / 2;
        }
    }
    score -= against.len() as i32 * CAUTION;
    if release.status.as_deref() == Some("Official") {
        score += 15;
    }
    // Files are seldom made of a cassette or a record.
    let of_files = |format: &str| format.contains("CD") || format.contains("Digital");
    let formats = release.discs.iter().filter_map(|disc| disc.format.as_deref());
    if formats.clone().next().is_some() && formats.clone().all(of_files) {
        score += 10;
    }
    if by_id {
        score += 500;
    }
    Match {
        counterparts,
        renamed,
        sureness,
        against,
        score,
    }
}

/// How two releases as good as each other go: the one that came out first,
/// where the day is known, so that the same one is found every time.
pub(crate) fn earlier(left: &Release, right: &Release) -> std::cmp::Ordering {
    let known = |release: &Release| {
        let date = release.date.clone().unwrap_or_default();
        (date.len() < 10, date, release.id.clone())
    };
    known(left).cmp(&known(right))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::answers::*;
    use super::*;

    /// The songs of `answer`'s release as well tagged files have them.
    pub(crate) fn album_of(answer: &str) -> Subject {
        let release = whole(answer);
        let songs = release.tracks().map(|(disc, track)| Song {
            title: track.title.clone(),
            disc: Some(disc.position),
            number: Some(track.position),
            duration_ms: track.length_ms.map(|length| length + 700),
            recording: None,
        });
        Subject {
            album: true,
            title: Some(release.title.clone()),
            artist: Some(release.artist.clone()),
            year: release.year(),
            songs: songs.collect(),
            ..Subject::default()
        }
    }

    fn one_of(mut album: Subject, at: usize) -> Subject {
        album.album = false;
        album.songs = vec![album.songs.swap_remove(at)];
        album
    }

    /// The release of `answer` with another id, and `change`d.
    fn like(answer: &str, change: impl FnOnce(&mut Release)) -> Release {
        let mut release = whole(answer);
        release.id = "11111111-2222-4333-8444-555555555555".to_owned();
        change(&mut release);
        release
    }

    #[test]
    fn a_whole_album_is_surely_its_release_song_by_song() {
        let album = album_of(DISCOVERY_CD);
        let matched = weigh(&album, &whole(DISCOVERY_CD));
        assert_eq!(matched.sureness, Sureness::Sure);
        assert_eq!(matched.counterparts, (0..14).map(Some).collect::<Vec<_>>());
        assert!(matched.against.is_empty());
        // Its edition on records has the same songs on other discs, and
        // comes after.
        let vinyl = weigh(&album, &whole(DISCOVERY_VINYL));
        assert_eq!(vinyl.matched(), 14);
        assert!(vinyl.score < matched.score);
    }

    #[test]
    fn some_songs_of_an_album_that_say_how_many_it_has_are_surely_of_it() {
        let mut album = album_of(DISCOVERY_CD);
        album.songs.truncate(5);
        let cd = whole(DISCOVERY_CD);
        let unsaid = weigh(&album, &cd);
        assert_eq!(unsaid.sureness, Sureness::Likely);
        album.tracks = Some(14);
        assert_eq!(album.expected(), 14);
        let said = weigh(&album, &cd);
        assert_eq!(said.sureness, Sureness::Sure);
        assert!(said.score > unsaid.score);
        album.tracks = Some(20);
        assert_eq!(weigh(&album, &cd).sureness, Sureness::Likely);
    }

    #[test]
    fn songs_are_told_by_title_and_length_whatever_their_order_and_spelling() {
        let mut album = album_of(DISCOVERY_CD);
        album.songs.swap(0, 9);
        for song in &mut album.songs {
            song.number = None;
        }
        album.songs[1].title = "aerodinamic".to_owned();
        album.songs[3].title = "Harder Better Faster Stronger (Remastered 2021)".to_owned();
        let matched = weigh(&album, &whole(DISCOVERY_CD));
        let mut order: Vec<_> = (0..14).map(Some).collect();
        order.swap(0, 9);
        assert_eq!(matched.counterparts, order);
        assert_eq!(matched.sureness, Sureness::Sure);
    }

    #[test]
    fn a_song_in_another_script_is_the_one_in_its_place_of_its_length() {
        let mut album = album_of(DISCOVERY_CD);
        album.songs[4].title = "\u{30af}\u{30ec}\u{30c3}\u{30bb}\u{30f3}".to_owned();
        let matched = weigh(&album, &whole(DISCOVERY_CD));
        assert_eq!((matched.counterparts[4], &matched.renamed[..]), (Some(4), &[4][..]));
        // Of another length, or in another place, it is nobody.
        album.songs[4].duration_ms = Some(216_000);
        assert_eq!(weigh(&album, &whole(DISCOVERY_CD)).counterparts[4], None);
    }

    #[test]
    fn an_edition_with_another_bonus_track_is_never_certain() {
        // Ours ends with a song of about the length of what theirs does.
        let mut album = album_of(DISCOVERY_CD);
        album.songs[13].title = "Horizon".to_owned();
        let theirs = whole(DISCOVERY_CD);
        for release in [None, Some(DISCOVERY_CD_ID.to_owned())] {
            album.release = release;
            let matched = weigh(&album, &theirs);
            assert_eq!((matched.matched(), &matched.renamed[..]), (14, &[13][..]));
            assert_eq!(matched.sureness, Sureness::Likely);
            assert_eq!(matched.against, ["A song is called something else"]);
            assert!(!matched.fits_by_name());
        }
        // The edition that has it goes before.
        let right = like(DISCOVERY_CD, |release| {
            release.discs[0].tracks[13].title = "Horizon".to_owned();
        });
        let better = weigh(&album, &right);
        assert_eq!(better.sureness, Sureness::Sure);
        assert!(better.fits_by_name());
    }

    #[test]
    fn a_word_of_a_name_is_no_version_of_it() {
        // Called as they are, with lengths that leave it open.
        let told = |title: &str, change: fn(&mut Release)| {
            let mut release = like(DISCOVERY_CD, change);
            release.title = title.to_owned();
            let mut song = one_of(album_of(DISCOVERY_CD), 0);
            song.title = None;
            weigh(&song, &release).against
        };
        for title in ["Demon Days", "Live Through This", "Remixology", "Alive", "Demolition"] {
            assert!(told(title, |_| {}).is_empty(), "{title}");
        }
        assert_eq!(told("Discovery (Demos)", |_| {}), ["A demo"]);
        assert_eq!(told("Discovery (Live)", |_| {}), ["A live recording"]);
        assert_eq!(told("Discovery (Remixes)", |_| {}), ["Remixed or mixed"]);
        assert_eq!(told("X", |release| release.note = "live, 1999".to_owned()), ["A live recording"]);
        // Nor is ours.
        let mut album = album_of(DISCOVERY_CD);
        album.title = Some("Live Through This".to_owned());
        let studio = like(DISCOVERY_CD, |release| release.title = "Live Through That".to_owned());
        assert!(!weigh(&album, &studio).against.contains(&"Not a live recording"));
    }

    #[test]
    fn a_song_the_release_has_not_has_no_counterpart_and_two_never_share_one() {
        let mut album = album_of(DISCOVERY_CD);
        album.songs.push(Song {
            title: "Digital Love".to_owned(),
            duration_ms: Some(298_900),
            ..Song::default()
        });
        album.songs.push(Song {
            title: "Aerodynamic (Slum Village Remix)".to_owned(),
            number: Some(15),
            duration_ms: Some(217_000),
            ..Song::default()
        });
        let matched = weigh(&album, &whole(DISCOVERY_CD));
        assert_eq!(matched.counterparts[2], Some(2));
        assert_eq!(matched.counterparts[14..], [None, None]);
        assert_eq!(matched.sureness, Sureness::Likely, "14 of 16 are of it");
        // The other way round, a library with only some of its songs.
        album.songs.truncate(5);
        assert_eq!(weigh(&album, &whole(DISCOVERY_CD)).sureness, Sureness::Likely);
    }

    #[test]
    fn an_id_in_the_file_goes_before_its_title_and_its_length() {
        let cd = whole(DISCOVERY_CD);
        let mut song = one_of(album_of(DISCOVERY_CD), 0);
        song.songs[0] = Song {
            title: "Track 7".to_owned(),
            duration_ms: Some(1_000),
            recording: Some(cd.discs[0].tracks[6].recording.clone()),
            ..Song::default()
        };
        assert_eq!(weigh(&song, &cd).counterparts, [Some(6)]);

        let mut album = album_of(DISCOVERY_CD);
        album.title = Some("Something else".to_owned());
        assert_ne!(weigh(&album, &cd).sureness, Sureness::Sure);
        album.release = Some(DISCOVERY_CD_ID.to_owned());
        assert_eq!(weigh(&album, &cd).sureness, Sureness::Sure);
    }

    #[test]
    fn a_concert_a_compilation_or_a_remaster_is_never_taken_by_itself() {
        // The songs of an album, found on releases of the same songs that
        // are something else.
        let mut album = album_of(DISCOVERY_CD);
        let sureness = |album: &Subject, release: &Release| {
            let matched = weigh(album, release);
            (matched.sureness, matched.against)
        };
        let remaster = like(DISCOVERY_CD, |release| {
            release.note = "2021 remastered edition".to_owned();
            release.date = Some("2021".to_owned());
        });
        assert_eq!(sureness(&album, &remaster), (Sureness::Unsure, vec!["A remaster"]));
        album.year = Some(2021);
        assert_eq!(sureness(&album, &remaster).0, Sureness::Sure, "its year says so");

        for (kind, said) in [
            ("Live", "A live recording"),
            ("Compilation", "A compilation"),
            ("Remix", "Remixed or mixed"),
        ] {
            let other = like(DISCOVERY_CD, |release| {
                release.title = "Discovery Again".to_owned();
                release.also = vec![kind.to_owned()];
            });
            let (sure, against) = sureness(&album, &other);
            assert_eq!(sure, Sureness::Unsure);
            assert!(against.contains(&said), "{against:?}");
        }
        // The same name, and lengths that are not: a concert of the album.
        let concert = like(DISCOVERY_CD, |release| {
            release.also = vec!["Live".to_owned()];
            for track in &mut release.discs[0].tracks {
                track.length_ms = track.length_ms.map(|length| length + 6_000);
            }
        });
        assert_eq!(sureness(&album, &concert).0, Sureness::Unsure);
    }

    #[test]
    fn a_concert_album_is_one_though_its_tags_do_not_say_live() {
        let album = album_of(ALIVE);
        assert_eq!(weigh(&album, &whole(ALIVE)).sureness, Sureness::Sure);
        // And a song that says so is no studio recording.
        let mut song = one_of(album_of(DISCOVERY_CD), 0);
        song.title = None;
        song.songs[0].title = "One More Time (Live)".to_owned();
        let studio = weigh(&song, &whole(DISCOVERY_CD));
        assert_eq!(studio.sureness, Sureness::Unsure);
    }

    #[test]
    fn the_releases_of_a_search_go_by_name_tracks_and_year() {
        let album = album_of(DISCOVERY_CD);
        let mut releases = found(DISCOVERY_SEARCH);
        releases.extend(found(ALIVE_SEARCH));
        releases.reverse();
        releases.sort_by(|left, right| {
            let score = |release| std::cmp::Reverse(weigh(&album, release).score);
            score(left).cmp(&score(right)).then_with(|| earlier(left, right))
        });
        assert_eq!(releases[0].date.as_deref(), Some("2001-02-26"));
        assert!(releases[..12].iter().all(|release| release.year() == Some(2001)));
        // Of one year, the records and the cassette after the discs.
        let format = |release: &Release| release.discs[0].format.clone().unwrap_or_default();
        assert!(releases[..10].iter().all(|release| format(release) == "CD"));
        assert_ne!(format(&releases[10]), "CD");
        // The eight of a concert and the one of remixes come last.
        assert!(releases[releases.len() - 9..].iter().all(|release| !release.also.is_empty()));
        // A name alone is sure of nothing.
        assert!(releases.iter().all(|release| weigh(&album, release).sureness == Sureness::Unsure));
    }

    #[test]
    fn a_song_is_looked_for_on_its_album_before_any_other_release_it_is_on() {
        let mut song = one_of(album_of(DISCOVERY_CD), 0);
        let releases = found(ONE_MORE_TIME_SEARCH);
        let best = |song: &Subject| {
            let weighed = releases.iter().map(|release| (weigh(song, release), release));
            weighed.max_by_key(|(matched, _)| matched.score).unwrap()
        };
        let (matched, release) = best(&song);
        assert_eq!((release.title.as_str(), matched.sureness), ("Discovery", Sureness::Sure));
        song.title = Some("Greatest Hits".to_owned());
        assert_eq!(best(&song).1.title, "Greatest Hits");
        // With no album in its tags it is on no compilation, concert or mix.
        song.title = None;
        let (matched, release) = best(&song);
        assert!(release.also.is_empty(), "{release:?}");
        assert_eq!(matched.sureness, Sureness::Likely);
        // The remix of it, by its length, is not it.
        song.songs[0].title = "One More Time (Uwe Heinrich Adler remix)".to_owned();
        song.songs[0].duration_ms = Some(338_000);
        assert_eq!(best(&song).1.title, "Re-Discovery");
    }

    #[test]
    fn an_album_is_called_the_same_whatever_a_file_adds_in_brackets() {
        for ours in ["Discovery", "discovery [FLAC]", "Discovery (2001) {CD}", "Discovery (Deluxe)"] {
            assert!(same_album(ours, "Discovery"), "{ours}");
        }
        for ours in ["Discovery (Live)", "Re-Discovery", "Discovery 2", "[FLAC]", ""] {
            assert!(!same_album(ours, "Discovery"), "{ours}");
        }
        let mut album = album_of(DISCOVERY_CD);
        album.title = Some("Discovery [FLAC]".to_owned());
        album.songs.push(Song {
            title: "Home Demo".to_owned(),
            duration_ms: Some(95_000),
            ..Song::default()
        });
        let matched = weigh(&album, &whole(DISCOVERY_CD));
        assert_eq!((matched.sureness, matched.matched()), (Sureness::Likely, 14));
    }

    #[test]
    fn another_artists_song_of_the_same_name_is_not_it() {
        let mut album = album_of(DISCOVERY_CD);
        album.artist = Some("Electric Light Orchestra".to_owned());
        let matched = weigh(&album, &whole(DISCOVERY_CD));
        assert_eq!((matched.sureness, matched.against), (Sureness::Unsure, vec!["Another artist"]));
    }
}
