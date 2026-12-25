use std::borrow::Cow;
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::opinion::Opinion;
use super::{search, values};

/// What an album without an album artist of its own is filed under, once
/// its tracks disagree about who made it.
pub(crate) const VARIOUS_ARTISTS: &str = "Various Artists";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MetadataState {
    Pending,
    Ready,
    Fallback,
    Failed,
}

impl MetadataState {
    pub(super) fn as_i64(self) -> i64 {
        match self {
            Self::Pending => 0,
            Self::Ready => 1,
            Self::Fallback => 2,
            Self::Failed => 3,
        }
    }

    pub(super) fn from_i64(value: i64) -> Self {
        match value {
            1 => Self::Ready,
            2 => Self::Fallback,
            3 => Self::Failed,
            _ => Self::Pending,
        }
    }
}

/// How finely a file holds its sound, as far as one number tells: what a
/// list shows of it, and the order it sorts in, a lossy stream under every
/// lossless one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Quality {
    /// A lossy stream, by its bitrate in kbps: it has no bit depth.
    Bitrate(u32),
    /// The bits of a sample of a lossless stream.
    Depth(u8),
}

impl fmt::Display for Quality {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bitrate(kbps) => write!(formatter, "{kbps} kbps"),
            Self::Depth(bits) => write!(formatter, "{bits}-bit"),
        }
    }
}

/// The gains that bring a file to ReplayGain's level, in dB, and its peaks,
/// as a share of full scale: its tags', as they are written, or what was
/// measured of it ([`super::loudness`]). What is made of the two is
/// [`super::leveling`]'s.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct ReplayGain {
    pub(crate) track_gain_db: Option<f64>,
    pub(crate) track_peak: Option<f64>,
    pub(crate) album_gain_db: Option<f64>,
    pub(crate) album_peak: Option<f64>,
}

/// What a file's tags and its stream say of it.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Metadata {
    pub(crate) title: String,
    /// Who the file says it is by, every value of it ([`values`]).
    pub(crate) artist: Option<String>,
    /// Its artists by name, where `artist` does not list them: a file may
    /// say "A feat. B" and list A and B beside it.
    pub(crate) artists: Option<String>,
    pub(crate) album: Option<String>,
    /// The first of its album artists as tagged: what the album is told
    /// by ([`Track::album_identity`]).
    pub(crate) album_artist: Option<String>,
    /// Every album artist, where `album_artist` does not list them.
    pub(crate) album_artists: Option<String>,
    /// Every genre ([`values`]), as `composer` is every composer.
    pub(crate) genre: Option<String>,
    pub(crate) composer: Option<String>,
    pub(crate) year: Option<u32>,
    pub(crate) duration_ms: Option<u64>,
    pub(crate) track_number: Option<u32>,
    pub(crate) track_total: Option<u32>,
    pub(crate) disc_number: Option<u32>,
    pub(crate) disc_total: Option<u32>,
    /// The file is flagged as part of a compilation.
    pub(crate) compilation: bool,
    /// The MusicBrainz release the file is tagged as part of.
    pub(crate) release_id: Option<String>,
    /// The ISRC of the recording, twelve letters and digits in upper case.
    pub(crate) isrc: Option<String>,
    /// The MusicBrainz recording the file is tagged as, in lower case.
    pub(crate) recording_id: Option<String>,
    pub(crate) sample_rate: Option<u32>,
    pub(crate) bit_depth: Option<u8>,
    pub(crate) channels: Option<u8>,
    pub(crate) codec: Option<String>,
    pub(crate) bitrate_kbps: Option<u32>,
    pub(crate) replay_gain: ReplayGain,
}

/// Where a track's file is, and what told it apart when it was last seen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileRecord {
    pub(crate) id: i64,
    /// The library folder the file is under; none once that was removed.
    pub(crate) folder_id: Option<i64>,
    pub(crate) path: PathBuf,
    pub(crate) relative_path: PathBuf,
    pub(crate) size: u64,
    pub(crate) modified_ns: i64,
    pub(crate) file_identity: Option<String>,
    /// The file was there at the last scan. An absent track keeps its row
    /// and its id, for the playlists and the queue that name it.
    pub(crate) present: bool,
}

/// A track of the library: a handle of its [`Fields`]. The library's thread
/// and the app's model each hold every track, and share the fields until
/// one of them writes to its own, which is then a copy.
#[derive(Debug, Clone)]
pub(crate) struct Track(Arc<Fields>);

impl Deref for Track {
    type Target = Fields;

    fn deref(&self) -> &Fields {
        &self.0
    }
}

impl DerefMut for Track {
    /// Copies the fields when they are shared: not to be asked for a write
    /// that changes nothing.
    fn deref_mut(&mut self) -> &mut Fields {
        Arc::make_mut(&mut self.0)
    }
}

/// What is known of a [`Track`].
#[derive(Debug, Clone)]
pub(crate) struct Fields {
    pub(crate) id: i64,
    pub(crate) folder_id: Option<i64>,
    pub(crate) path: PathBuf,
    pub(crate) relative_path: PathBuf,
    pub(crate) size: u64,
    pub(crate) modified_ns: i64,
    pub(crate) file_identity: Option<String>,
    pub(crate) present: bool,
    pub(crate) title: String,
    /// As shown; [`Self::artists`] tells them apart.
    pub(crate) artist: Option<String>,
    artists: Option<Box<str>>,
    pub(crate) album: Option<String>,
    /// The first as tagged; [`Self::album_artists`] tells them all.
    pub(crate) album_artist: Option<String>,
    album_artists: Option<Box<str>>,
    /// As shown; [`Self::genres`] tells them apart.
    pub(crate) genre: Option<String>,
    pub(crate) composer: Option<String>,
    pub(crate) year: Option<u32>,
    pub(crate) duration_ms: Option<u64>,
    pub(crate) track_number: Option<u32>,
    pub(crate) track_total: Option<u32>,
    pub(crate) disc_number: Option<u32>,
    pub(crate) disc_total: Option<u32>,
    pub(crate) compilation: bool,
    pub(crate) release_id: Option<String>,
    /// What tells the recording whatever file it is in
    /// ([`super::identity`]): its ISRC, and its MusicBrainz recording id.
    pub(crate) isrc: Option<String>,
    pub(crate) recording_id: Option<String>,
    pub(crate) sample_rate: Option<u32>,
    pub(crate) bit_depth: Option<u8>,
    pub(crate) channels: Option<u8>,
    pub(crate) codec: Option<String>,
    pub(crate) bitrate_kbps: Option<u32>,
    pub(crate) replay_gain: ReplayGain,
    pub(crate) metadata_state: MetadataState,
    pub(crate) metadata_error: Option<String>,
    /// How many times the track was listened to: played for at least the
    /// share of it the user set.
    pub(crate) play_count: u32,
    /// When the last listen that counted started, in milliseconds since
    /// 1970: none without one, though plays from before listens were kept
    /// may be counted.
    pub(crate) last_played_ms: Option<i64>,
    /// What the user thinks of the track: no tag, and nothing a reading of
    /// its tags changes.
    pub(crate) opinion: Opinion,
    /// The title, the artist, the album and the rest that is searched, in
    /// lower case, a line each; and where the first four end, the fourth
    /// being the artists where the second does not list them.
    search_key: Box<str>,
    title_end: usize,
    artist_end: usize,
    album_end: usize,
    artists_end: usize,
    /// The search key folded, for a search to pass over accents and
    /// punctuation ([`super::search`]).
    search_text: Box<str>,
    album_identity: Box<str>,
}

impl Track {
    /// A track known by its file alone, titled after it.
    pub(super) fn fallback(file: FileRecord, metadata_state: MetadataState) -> Self {
        let metadata = Metadata {
            title: fallback_title(&file.path),
            ..Metadata::default()
        };
        Self::new(file, metadata, metadata_state, None)
    }

    pub(super) fn new(
        file: FileRecord,
        metadata: Metadata,
        metadata_state: MetadataState,
        metadata_error: Option<String>,
    ) -> Self {
        let mut fields = Fields {
            id: file.id,
            folder_id: file.folder_id,
            path: file.path,
            relative_path: file.relative_path,
            size: file.size,
            modified_ns: file.modified_ns,
            file_identity: file.file_identity,
            present: file.present,
            title: String::new(),
            artist: None,
            artists: None,
            album: None,
            album_artist: None,
            album_artists: None,
            genre: None,
            composer: None,
            year: None,
            duration_ms: None,
            track_number: None,
            track_total: None,
            disc_number: None,
            disc_total: None,
            compilation: false,
            release_id: None,
            isrc: None,
            recording_id: None,
            sample_rate: None,
            bit_depth: None,
            channels: None,
            codec: None,
            bitrate_kbps: None,
            replay_gain: ReplayGain::default(),
            metadata_state,
            metadata_error,
            play_count: 0,
            last_played_ms: None,
            opinion: Opinion::default(),
            search_key: Box::default(),
            title_end: 0,
            artist_end: 0,
            album_end: 0,
            artists_end: 0,
            search_text: Box::default(),
            album_identity: Box::default(),
        };
        fields.set_metadata(metadata);
        Self(Arc::new(fields))
    }
}

impl Fields {
    pub(crate) fn apply(&mut self, update: TrackUpdate) {
        debug_assert_eq!(self.id, update.id);
        self.metadata_state = update.metadata_state;
        self.metadata_error = update.metadata_error;
        self.set_metadata(update.metadata);
    }

    fn set_metadata(&mut self, metadata: Metadata) {
        self.title = metadata.title;
        self.artist = metadata.artist;
        self.artists = metadata.artists.map(String::into_boxed_str);
        self.album = metadata.album;
        self.album_artist = metadata.album_artist;
        self.album_artists = metadata.album_artists.map(String::into_boxed_str);
        self.genre = metadata.genre;
        self.composer = metadata.composer;
        self.year = metadata.year;
        self.duration_ms = metadata.duration_ms;
        self.track_number = metadata.track_number;
        self.track_total = metadata.track_total;
        self.disc_number = metadata.disc_number;
        self.disc_total = metadata.disc_total;
        self.compilation = metadata.compilation;
        self.release_id = metadata.release_id;
        self.isrc = metadata.isrc;
        self.recording_id = metadata.recording_id;
        self.sample_rate = metadata.sample_rate;
        self.bit_depth = metadata.bit_depth;
        self.channels = metadata.channels;
        self.codec = metadata.codec;
        self.bitrate_kbps = metadata.bitrate_kbps;
        self.replay_gain = metadata.replay_gain;
        self.rebuild_keys();
    }

    pub(crate) fn matches_fingerprint(&self, size: u64, modified_ns: i64) -> bool {
        self.size == size && self.modified_ns == modified_ns
    }

    pub(super) fn relocate(&mut self, path: PathBuf, relative_path: PathBuf) {
        let title_uses_filename = self.title == fallback_title(&self.path);
        self.path = path;
        self.relative_path = relative_path;
        if title_uses_filename {
            self.title = fallback_title(&self.path);
        }
        self.rebuild_keys();
    }

    pub(crate) fn search_key(&self) -> &str {
        &self.search_key
    }

    pub(super) fn search_text(&self) -> &str {
        &self.search_text
    }

    pub(crate) fn title_key(&self) -> &str {
        &self.search_key[..self.title_end]
    }

    pub(crate) fn artist_key(&self) -> &str {
        &self.search_key[self.title_end + 1..self.artist_end]
    }

    pub(crate) fn album_key(&self) -> &str {
        &self.search_key[self.artist_end + 1..self.album_end]
    }

    /// Everyone the track is by, each by name: "A feat. B" is one, unless
    /// the file lists them.
    pub(crate) fn artists(&self) -> impl Iterator<Item = &str> {
        let listed = self.artists.as_deref().or(self.artist.as_deref());
        listed.into_iter().flat_map(values::split)
    }

    /// [`Self::artists`] in lower case, as one text of [`values`].
    pub(crate) fn artists_key(&self) -> &str {
        match &self.search_key[self.album_end + 1..self.artists_end] {
            "" => self.artist_key(),
            listed => listed,
        }
    }

    /// Every album artist, as one text of [`values`].
    pub(crate) fn shown_album_artist(&self) -> Option<&str> {
        self.album_artists.as_deref().or(self.album_artist.as_deref())
    }

    /// Everyone the track's album is by, each by name.
    pub(crate) fn album_artists(&self) -> impl Iterator<Item = &str> {
        self.shown_album_artist().into_iter().flat_map(values::split)
    }

    /// Every genre the track is of; none of an untagged one.
    pub(crate) fn genres(&self) -> impl Iterator<Item = &str> {
        self.genre.as_deref().into_iter().flat_map(values::split)
    }

    /// Names the album the track is of: equal for two tracks of one
    /// album, empty for a track of none. [`album_identity`] tells how it
    /// is derived.
    pub(crate) fn album_identity(&self) -> &str {
        &self.album_identity
    }

    /// What the file is, as a listener names it ("FLAC", "MP3"): what its
    /// stream is coded as, or its extension while that is not known.
    pub(crate) fn format(&self) -> Option<Cow<'_, str>> {
        match &self.codec {
            Some(codec) => Some(Cow::Borrowed(codec)),
            None => self
                .path
                .extension()
                .and_then(|extension| extension.to_str())
                .filter(|extension| !extension.is_empty())
                .map(|extension| Cow::Owned(extension.to_uppercase())),
        }
    }

    /// How finely the file holds its sound: its bit depth, or the bitrate
    /// of a stream that has none (MP3, AAC, Opus).
    pub(crate) fn quality(&self) -> Option<Quality> {
        self.bit_depth
            .map(Quality::Depth)
            .or(self.bitrate_kbps.map(Quality::Bitrate))
    }

    pub(crate) fn formatted_duration(&self) -> String {
        let Some(milliseconds) = self.duration_ms else {
            return String::new();
        };
        let seconds = milliseconds / 1_000;
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }

    fn rebuild_keys(&mut self) {
        let lowered = |value: Option<&str>| value.unwrap_or_default().to_lowercase();
        let mut key = self.title.to_lowercase();
        self.title_end = key.len();
        key.push('\n');
        key.push_str(&lowered(self.artist.as_deref()));
        self.artist_end = key.len();
        key.push('\n');
        key.push_str(&lowered(self.album.as_deref()));
        self.album_end = key.len();
        key.push('\n');
        key.push_str(&lowered(self.artists.as_deref()));
        self.artists_end = key.len();
        for rest in [
            lowered(self.shown_album_artist()),
            lowered(self.genre.as_deref()),
            lowered(self.composer.as_deref()),
        ] {
            key.push('\n');
            key.push_str(&rest);
        }
        let tags_end = key.len();
        key.push('\n');
        key.push_str(&self.relative_path.to_string_lossy().to_lowercase());
        let (tags, path) = key.split_at(tags_end);
        self.search_text = search::text_of(tags, path).into_boxed_str();
        self.search_key = key.into_boxed_str();
        self.album_identity = album_identity(self).into_boxed_str();
    }
}

/// The album a track is of, told from its own tags and folder, so that no
/// other track has to be looked at. The first that applies:
///
/// 1. no album title: no album;
/// 2. a MusicBrainz release id: that release;
/// 3. an album artist: that artist's album of that title;
/// 4. the compilation flag: the compilation of that title;
/// 5. otherwise the album of that title in the track's folder (the folder
///    above a disc folder such as "CD 2"), whoever its tracks are by.
///
/// The last rule is what keeps an untagged compilation one album rather
/// than one per track artist, and two same-titled albums apart.
fn album_identity(track: &Fields) -> String {
    AlbumTold {
        release: track.release_id.as_deref(),
        artist: track.album_artist.as_deref(),
        compilation: track.compilation,
        path: &track.path,
    }
    .identity(track.album_key())
}

/// What tells the album of a track, beside its title.
pub(crate) struct AlbumTold<'a> {
    pub(crate) release: Option<&'a str>,
    /// The first of the album artists.
    pub(crate) artist: Option<&'a str>,
    pub(crate) compilation: bool,
    pub(crate) path: &'a Path,
}

impl AlbumTold<'_> {
    /// What the album called `album`, in lower case, is told by
    /// ([`Track::album_identity`]).
    pub(crate) fn identity(&self, album: &str) -> String {
        if album.is_empty() {
            return String::new();
        }
        if let Some(release) = self.release {
            return format!("release\n{}", release.to_lowercase());
        }
        if let Some(artist) = self.artist {
            return format!("artist\n{}\n{album}", artist.to_lowercase());
        }
        if self.compilation {
            return format!("compilation\n{album}");
        }
        format!(
            "folder\n{}\n{album}",
            album_folder(self.path).to_string_lossy().to_lowercase(),
        )
    }
}

/// The folder an album's files are in: the file's own, or the one above
/// it when that is a disc of a set.
fn album_folder(path: &Path) -> &Path {
    let Some(folder) = path.parent() else {
        return path;
    };
    let is_disc = folder
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_disc_folder);
    match folder.parent() {
        Some(above) if is_disc => above,
        _ => folder,
    }
}

/// "CD1", "Disc 2", "disk-03".
fn is_disc_folder(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    ["cd", "disc", "disk"].iter().any(|prefix| {
        name.strip_prefix(prefix).is_some_and(|number| {
            let number = number.trim_start_matches([' ', '-', '_', '.']);
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
    })
}

#[derive(Debug, Clone)]
pub(crate) struct TrackUpdate {
    pub(crate) id: i64,
    pub(crate) metadata: Metadata,
    pub(crate) metadata_state: MetadataState,
    pub(crate) metadata_error: Option<String>,
}

pub(super) fn fallback_title(path: &Path) -> String {
    path.file_stem().or_else(|| path.file_name()).map_or_else(
        || path.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A present track at "/music/{relative}".
    pub(crate) fn track_at(id: i64, relative: &str, metadata: Metadata) -> Track {
        Track::new(
            FileRecord {
                id,
                folder_id: Some(1),
                path: PathBuf::from(format!("/music/{relative}")),
                relative_path: PathBuf::from(relative),
                size: 1,
                modified_ns: 1,
                file_identity: None,
                present: true,
            },
            metadata,
            MetadataState::Ready,
            None,
        )
    }

    fn of_album(relative: &str, album: &str, change: impl FnOnce(&mut Metadata)) -> Track {
        let mut metadata = Metadata {
            title: "Title".into(),
            album: Some(album.into()),
            ..Metadata::default()
        };
        change(&mut metadata);
        track_at(1, relative, metadata)
    }

    #[test]
    fn a_track_tells_its_format_and_how_finely_it_is_kept() {
        let of = |relative: &str, change: fn(&mut Metadata)| {
            let mut metadata = Metadata::default();
            change(&mut metadata);
            track_at(1, relative, metadata)
        };
        let told = |track: &Track| track.quality().map(|quality| quality.to_string());
        let flac = of("a.flac", |metadata| {
            metadata.codec = Some("FLAC".into());
            metadata.bit_depth = Some(24);
            metadata.bitrate_kbps = Some(2_900);
        });
        assert_eq!(flac.format().as_deref(), Some("FLAC"));
        assert_eq!(told(&flac).as_deref(), Some("24-bit"));

        let mp3 = of("b.mp3", |metadata| {
            metadata.codec = Some("MP3".into());
            metadata.bitrate_kbps = Some(320);
        });
        assert_eq!(told(&mp3).as_deref(), Some("320 kbps"));
        // A lossy stream is under every lossless one.
        let cd = of("c.flac", |metadata| metadata.bit_depth = Some(16));
        assert!(mp3.quality() < cd.quality());

        // A file whose stream is not read yet is named by its extension.
        let unread = of("d.ogg", |_| {});
        assert_eq!(unread.format().as_deref(), Some("OGG"));
        assert_eq!(unread.quality(), None);
    }

    #[test]
    fn fallback_title_uses_file_stem() {
        assert_eq!(
            fallback_title(Path::new("Artist/Track Name.flac")),
            "Track Name"
        );
    }

    #[test]
    fn search_key_contains_metadata_and_path() {
        let track = track_at(
            1,
            "Artist/Album/file.mp3",
            Metadata {
                title: "Title".into(),
                artist: Some("Artist".into()),
                album: Some("Album".into()),
                album_artist: Some("Ensemble".into()),
                genre: Some("Baroque".into()),
                composer: Some("Telemann".into()),
                ..Metadata::default()
            },
        );

        for part in [
            "title",
            "ensemble",
            "baroque",
            "telemann",
            "artist/album/file.mp3",
        ] {
            assert!(track.search_key().contains(part), "{part}");
        }
    }

    #[test]
    fn a_track_tells_each_of_its_values_and_a_search_finds_them_all() {
        let track = track_at(
            1,
            "1.flac",
            Metadata {
                title: "Title".into(),
                artist: Some("Björk feat. Thom".into()),
                artists: Some("Björk; Thom Yorke".into()),
                album: Some("Album".into()),
                album_artist: Some("First".into()),
                album_artists: Some("First; Second".into()),
                genre: Some("Rock; Pop".into()),
                ..Metadata::default()
            },
        );
        assert_eq!(track.artists().collect::<Vec<_>>(), ["Björk", "Thom Yorke"]);
        assert_eq!(track.album_artists().collect::<Vec<_>>(), ["First", "Second"]);
        assert_eq!(track.genres().collect::<Vec<_>>(), ["Rock", "Pop"]);
        assert_eq!(track.artist_key(), "björk feat. thom");
        assert_eq!(track.artists_key(), "björk; thom yorke");
        assert_eq!(track.album_key(), "album");
        for typed in ["bjork feat thom", "thom yorke", "second", "pop"] {
            assert!(search::Words::of(typed).finds(&track), "{typed}");
        }
        // The album is told by the first album artist, as it always was.
        assert_eq!(track.album_identity(), "artist\nfirst\nalbum");

        let plain = track_at(
            2,
            "2.flac",
            Metadata {
                artist: Some("A; B".into()),
                album_artist: Some("C".into()),
                ..Metadata::default()
            },
        );
        assert_eq!(plain.artists().collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!(plain.artists_key(), "a; b");
        assert_eq!(plain.album_artists().collect::<Vec<_>>(), ["C"]);
        assert_eq!(plain.genres().count(), 0);
    }

    #[test]
    fn duration_is_formatted_without_allocating_ui_state() {
        let mut track = track_at(1, "file.mp3", Metadata::default());
        track.duration_ms = Some(245_500);

        assert_eq!(track.formatted_duration(), "4:05");
    }

    #[test]
    fn an_album_is_told_by_release_then_album_artist_then_flag_then_folder() {
        let untitled = track_at(1, "a/1.flac", Metadata::default());
        assert_eq!(untitled.album_identity(), "");

        // An album artist joins folders and keeps same-titled albums apart.
        let by = |relative: &str, artist: &str| {
            of_album(relative, "Greatest Hits", |metadata| {
                metadata.album_artist = Some(artist.into());
            })
        };
        assert_eq!(
            by("x/1.flac", "Queen").album_identity(),
            by("y/2.flac", "QUEEN").album_identity()
        );
        assert_ne!(
            by("x/1.flac", "Queen").album_identity(),
            by("x/2.flac", "ABBA").album_identity()
        );

        // A release id tells two editions of one title by one artist apart.
        let edition = |release: &str| {
            of_album("x/1.flac", "Greatest Hits", |metadata| {
                metadata.album_artist = Some("Queen".into());
                metadata.release_id = Some(release.into());
            })
        };
        assert_ne!(
            edition("1981").album_identity(),
            edition("2011").album_identity()
        );

        // Flagged tracks are one compilation wherever they are.
        let flagged =
            |relative: &str| of_album(relative, "Now 1", |metadata| metadata.compilation = true);
        assert_eq!(
            flagged("x/1.flac").album_identity(),
            flagged("y/2.flac").album_identity()
        );

        // With none of these the folder decides, whoever the artist is.
        let plain = |relative: &str, artist: &str| {
            of_album(relative, "Live", |metadata| {
                metadata.artist = Some(artist.into());
            })
        };
        assert_eq!(
            plain("Mix/1.flac", "One").album_identity(),
            plain("Mix/2.flac", "Two").album_identity()
        );
        assert_ne!(
            plain("Mix/1.flac", "One").album_identity(),
            plain("Other/1.flac", "One").album_identity()
        );
    }

    #[test]
    fn disc_folders_belong_to_the_album_above_them() {
        let disc = |relative: &str| of_album(relative, "Box", |_| {});
        assert_eq!(
            disc("Box/CD1/1.flac").album_identity(),
            disc("Box/Disc 2/1.flac").album_identity()
        );
        assert_ne!(
            disc("Box/CD1/1.flac").album_identity(),
            disc("Box/Bonus/1.flac").album_identity()
        );
        for name in ["cd1", "CD 12", "Disc-2", "disk_03"] {
            assert!(is_disc_folder(name), "{name}");
        }
        for name in ["CD", "Discovery", "cd one", "1"] {
            assert!(!is_disc_folder(name), "{name}");
        }
    }
}
