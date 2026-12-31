#[cfg_attr(not(target_os = "android"), allow(dead_code, reason = "a computer lets the app read every folder"))]
mod access;
mod albums;
mod artists;
mod asking;
mod backup;
mod bar;
mod crossfade;
mod dates;
mod deletion;
mod duplicates;
mod equalizer;
mod folders;
mod friends;
mod genres;
mod input;
mod interruption;
mod jump;
mod keybinds;
mod layout;
mod leveling;
mod links;
mod listening;
mod listing;
mod lists;
mod lyric_finder;
mod lyrics;
mod lyrics_lookup;
mod media_session;
mod mini;
mod mixes_tab;
mod mobile;
mod mornye;
mod leaving;
mod musicbrainz;
mod opinions;
#[cfg_attr(
    target_os = "android",
    allow(dead_code, reason = "a phone's system switches its outputs")
)]
mod output_device;
mod playback;
mod playlists;
#[cfg_attr(
    target_os = "android",
    allow(dead_code, reason = "a phone's bar has badges of its own")
)]
mod quality;
mod queue;
mod room;
#[cfg_attr(not(target_os = "android"), allow(dead_code, reason = "a computer shows no notification"))]
mod room_shade;
mod selection;
mod session;
mod settings_tab;
mod sleep_timer;
mod smart;
mod stats_tab;
mod status;
mod store;
mod sync;
mod tab_store;
mod tabs;
mod tag_editor;
mod tag_saves;
mod thumbnails;
mod view;
mod visualizer;
mod volume_style;
mod waveform;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use nsh_core::geometry::{Points, Size};
use nsh_core::prelude::SharedString;

use crate::audio;
use crate::library::rules::Field;
use crate::library::{
    Catalog, Folder, LibraryCommand, LibraryEvent, Listen, Moment, Period, SortColumn,
    SortDirection, Track,
};

pub(crate) use layout::Layout;
use listing::Listing;
pub(crate) use store::Store;

/// The full window's content, in the layout the app runs in: the desktop's
/// views and the phone's share the store, and nothing else.
pub(crate) fn root() -> impl nsh_core::prelude::IntoElement {
    use nsh_core::prelude::IntoElement as _;
    let store = store::store();
    watch_window(store);
    match Layout::current() {
        Layout::Desktop => {
            mini::hide_full_window(store);
            view::root().into_element()
        }
        Layout::Mobile => mobile::root().into_element(),
    }
}

pub(crate) use view::mini::attributes as mini_attributes;

/// The content of the mini player's window.
pub(crate) fn mini_root() -> impl nsh_core::prelude::IntoElement {
    watch_window(store::store());
    view::mini::root()
}

/// What the app does as the window whose content calls this comes to the
/// front, and when it is to.
fn watch_window(store: Store) {
    crate::diagnostics::watch_window();
    let window = nsh_core::element::desktop::current_window();
    window.on_focus_change(move |focused| {
        if focused {
            store.dispatch(Message::Links(links::Message::Focused));
        }
    });
    // The app was opened once more, from its launcher or by a link: it runs
    // once, so the window it has, of the two the one that shows, is what was
    // asked for.
    nsh_core::element::desktop::on_reopen(move || {
        if store.peek(|model| model.mini.shows()) != window.is_main() {
            window.focus();
        }
    });
}

/// Tracks in a row the player may fail on before the queue gives up.
const MAX_PLAYBACK_FAILURES: u8 = 5;
/// How far into a track "previous" starts it again instead of leaving it.
const RESTART_AFTER_MS: u64 = 3_000;
/// How far the position moves before it is saved again while a track
/// plays: what a crash can lose of it. A pause, a change of track and
/// quitting save where it is at once.
const POSITION_SAVE_STEP_MS: u64 = 15_000;

/// The player's state, free of any UI: `update` changes it, and the store
/// carries out the [`Effect`]s it returns.
#[derive(Clone)]
pub(crate) struct Model {
    /// Every track the library knows, the absent ones too: what names
    /// them (the queue) can still tell what they were.
    tracks: Vec<Track>,
    track_positions: HashMap<i64, usize>,
    /// Where in `tracks` each listing's rows are: the present tracks,
    /// searched, in its order. A listing that is behind and does not
    /// show has none.
    listed: [Vec<usize>; Listing::COUNT],
    /// The listings whose rows are behind the tracks, the search or their
    /// order. They are sorted when their tab shows or a press reads them
    /// ([`Self::sync_listings`]), not when they fall behind.
    stale: [bool; Listing::COUNT],
    /// How high the page of each listing that opens over the window is: of
    /// those that are open the highest is in front ([`Self::raise`]).
    layers: [u32; Listing::COUNT],
    /// Tags came in since the tracks last changed: what the end of a scan
    /// sorts the listings again for.
    retagged: bool,
    /// The folders the library is made of.
    folders: Vec<Folder>,
    /// The library is not yet as its folders are: at first, and while one
    /// that came or went is read.
    reads_folders: bool,
    /// The albums and album artists of the present tracks, while Settings
    /// tells what the library holds; empty while behind.
    catalog: Catalog,
    /// The catalog is behind the tracks ([`Self::sync_catalog`]).
    stale_catalog: bool,
    search_query: String,
    /// What the search offers as one types, and the command typed in it.
    bar: bar::State,
    sort_column: SortColumn,
    sort_direction: SortDirection,
    tabs: tabs::State,
    /// The tabs of a phone that show the page of what was chosen in them,
    /// not what there is to choose from ([`mobile`]).
    pages: Vec<tabs::Kind>,
    /// The category the Settings tab shows.
    settings_category: settings_tab::Category,
    /// The theme the app is drawn in, when it follows no album art.
    theme: crate::theme::Id,
    /// Whether the theme follows the current track's album art: one of
    /// the themes, picked for the cover's colors (the Settings tab).
    adaptive_theme: bool,
    /// What Discord and VRChat show of what plays (the Settings tab).
    status: status::State,
    /// The Mornye that fetches music, and what was last asked of it (the
    /// Settings tab).
    mornye: mornye::State,
    /// How the lists of tracks are drawn (the Settings tab).
    list_preferences: lists::Preferences,
    /// The list whose columns the Settings tab shows.
    settings_list: lists::List,
    /// How dates are written (the Settings tab).
    dates: dates::Format,
    /// Where a track's file the user deletes goes (the Settings tab).
    deletion: deletion::Mode,
    /// How the playback bar shows the volume (the Settings tab).
    volume_style: volume_style::Style,
    /// How many seconds a song comes in over the end of the one before it
    /// (Settings > Playback); none when it is off.
    crossfade: u8,
    /// The output device what plays is heard on (the Settings tab).
    output_device: output_device::State,
    /// Whether the seek bar is drawn as the shape of the track's sound
    /// (the Settings tab).
    waveform: bool,
    /// The quality box of the playback bar (the Settings tab).
    quality: quality::State,
    /// The keys that work the workspace and the playback (the Settings
    /// tab).
    keybinds: keybinds::Keybinds,
    /// The action whose key the next keystroke is to be
    /// ([`Self::rebinding`]).
    rebinding: Option<keybinds::Action>,
    /// The list of views a key opened, and where the one picked goes.
    opening: Option<input::Spot>,
    /// When the settings were last backed up, and what came of the last
    /// backup, import or copy of them (the Settings tab).
    backup: backup::Status,
    playback: playback::State,
    /// What the Equalizer tab sets, and the presets it offers.
    equalizer: equalizer::State,
    /// What the Equalizer tab tells of the filter list that was last read,
    /// until another is, the mode or the preset changes, or the filters
    /// are reset. It stays while filters are added and taken out: rows
    /// that moved under the pointer then would take the next press.
    equalizer_notice: Option<equalizer::Notice>,
    /// The tracks that play one after another, and which of them is
    /// current.
    queue: queue::State,
    /// The tracks whose files are being deleted, one after another: none of
    /// them is what plays next ([`Self::can_play`]), though its file may
    /// still be there.
    deleting: HashSet<i64>,
    /// Which rows of the lists are selected.
    selection: selection::State,
    /// The room friends are let into, or the one of a friend's this player
    /// is in (the Listen Together tab).
    room: room::State,
    /// What a phone's notification of it asks.
    room_shade: room_shade::State,
    /// What a phone lets the app read of the music on it.
    access: access::State,
    /// The links the system opens the app with.
    links: links::State,
    /// The friends this player trusts, and which of them have a room open.
    friends: friends::State,
    /// Tracks in a row the player failed on.
    playback_failures: u8,
    /// Where in the current track the last run was, until the library has
    /// told what it knows and the track can be loaded there.
    resume_at: Option<u64>,
    /// What of the session was last given out to be saved.
    saved: Saved,
    /// The day it is here, as it was last looked at ([`smart::sync`]).
    day: Option<chrono::NaiveDate>,
    /// The user's playlists, and what the Playlists tab shows of them.
    playlists: playlists::State,
    /// The tag editor, while it is open.
    tag_editor: tag_editor::State,
    /// What is looked up on MusicBrainz, while that is open.
    leaving: leaving::State,
    musicbrainz: musicbrainz::State,
    /// The mini player, which may show in place of the full window.
    mini: mini::State,
    /// The last save of tags, while it can be undone.
    tag_saves: tag_saves::State,
    /// What the Albums tab shows, and the album open over the window.
    albums: albums::State,
    /// What the Artists tab shows, and the artist open over the window.
    artists: artists::State,
    /// What the Genres tab shows, and the genre open over the window.
    genres: genres::State,
    /// The current track's lyrics, which the Now Playing tab shows.
    lyrics: lyrics::State,
    /// Looking them up online for a track that has none (the Settings
    /// tab turns it on).
    lyrics_lookup: lyrics_lookup::State,
    /// What the Lyric Finder tab shows.
    lyric_finder: lyric_finder::State,
    /// What the Stats tab shows.
    stats: stats_tab::State,
    /// The songs the library has more than one file of, and what is
    /// chosen of them (the Duplicates tab).
    duplicates: duplicates::State,
    /// The sync with another device of the user's (the Sync tab).
    sync: sync::State,
    /// The timer that pauses what plays, whether its tab is open or not.
    sleep_timer: sleep_timer::State,
    /// What a call or another app that has the sound left of playback.
    interruption: interruption::State,
    /// What the Mixes tab shows, and the mix open over the window.
    mixes: mixes_tab::State,
    /// Where the Folders tab is among the library's folders.
    folder_tab: folders::State,
    /// When each listen under way started, by its serial: what names it
    /// in the library.
    listens: HashMap<u64, Moment>,
    /// The time and the time zone now.
    clock: fn() -> Moment,
}

/// What tells that the session differs from the one that was saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Saved {
    queue_revision: u64,
    volume: u8,
    position_ms: u64,
    playing: bool,
}

impl Default for Model {
    fn default() -> Self {
        let mut model = Self {
            tracks: Vec::new(),
            track_positions: HashMap::new(),
            listed: Default::default(),
            stale: [false; Listing::COUNT],
            layers: [0; Listing::COUNT],
            retagged: false,
            folders: Vec::new(),
            reads_folders: true,
            catalog: Catalog::default(),
            stale_catalog: false,
            search_query: String::new(),
            bar: bar::State::default(),
            // The newest first: what was just added is what is looked for.
            sort_column: SortColumn::Added,
            sort_direction: SortDirection::Descending,
            tabs: tabs::State::default(),
            pages: Vec::new(),
            settings_category: settings_tab::Category::default(),
            theme: crate::theme::Id::default(),
            adaptive_theme: false,
            status: status::State::default(),
            mornye: mornye::State::default(),
            list_preferences: lists::Preferences::default(),
            settings_list: lists::List::default(),
            dates: dates::Format::default(),
            deletion: deletion::Mode::default(),
            volume_style: volume_style::Style::default(),
            crossfade: 0,
            output_device: output_device::State::default(),
            waveform: false,
            quality: quality::State::default(),
            keybinds: keybinds::Keybinds::default(),
            rebinding: None,
            opening: None,
            backup: backup::Status::default(),
            playback: playback::State::default(),
            equalizer: equalizer::State::default(),
            equalizer_notice: None,
            queue: queue::State::default(),
            deleting: HashSet::new(),
            selection: selection::State::default(),
            room: room::State::default(),
            links: links::State::default(),
            friends: friends::State::default(),
            playback_failures: 0,
            resume_at: None,
            saved: Saved::default(),
            day: None,
            playlists: playlists::State::default(),
            tag_editor: tag_editor::State::default(),
            leaving: leaving::State::default(),
            mini: mini::State::default(),
            musicbrainz: musicbrainz::State::default(),
            tag_saves: tag_saves::State::default(),
            albums: albums::State::default(),
            artists: artists::State::default(),
            genres: genres::State::default(),
            lyrics: lyrics::State::default(),
            lyrics_lookup: lyrics_lookup::State::default(),
            lyric_finder: lyric_finder::State::default(),
            stats: stats_tab::State::default(),
            duplicates: duplicates::State::default(),
            sync: sync::State::default(),
            room_shade: room_shade::State::default(),
            access: access::State::default(),
            sleep_timer: sleep_timer::State::default(),
            interruption: interruption::State::default(),
            mixes: mixes_tab::State::default(),
            folder_tab: folders::State::default(),
            listens: HashMap::new(),
            clock: Moment::now,
        };
        model.saved = model.unsaved();
        model
    }
}

#[derive(Debug, Clone)]
enum Message {
    LibraryEvent(LibraryEvent),
    SearchChanged(String),
    /// What the search offers was gone through, taken or dismissed.
    Bar(bar::Message),
    SortChanged(SortColumn),
    /// A row of a listing was pressed: its track plays, with the list as
    /// it is shown as the queue.
    TrackPressed(Listing, i64),
    /// The tracks are to play right after the current one, in this order.
    PlayNextPressed(Vec<i64>),
    /// The tracks are to play after everything queued, in this order.
    AddToQueuePressed(Vec<i64>),
    /// A row of the queue was pressed, the entry of this key: it plays.
    QueueEntryPressed(u64),
    QueueRemovePressed(u64),
    /// The entry of `key` is to go to place `to` of the queue.
    QueueMovePressed {
        key: u64,
        to: usize,
    },
    QueueClearPressed,
    ShufflePressed,
    /// Shuffle was chosen on or off (the Settings tab).
    ShuffleChosen(bool),
    /// Repeat goes on to its next mode: off, all, one.
    RepeatPressed,
    /// A repeat mode was chosen (the Settings tab).
    RepeatChosen(queue::Repeat),
    ArtworkLoaded {
        request_id: u64,
        result: Result<Option<SharedString>, String>,
    },
    PlayPausePressed,
    PreviousPressed,
    NextPressed,
    /// The user moved the position, to this many milliseconds.
    PositionChanged(u64),
    Player(audio::Event),
    /// The user asked to add a folder to the library.
    AddFolderPressed,
    /// The folder the user chose to add.
    FolderPicked(PathBuf),
    /// The user took the folder of this id out of the library.
    RemoveFolderPressed(i64),
    VolumeChanged(u8),
    /// The equalizer is to play, or not (the Equalizer tab).
    EqualizerChosen(bool),
    /// The level is to make room for what the bands lift, or not.
    EqualizerHeadroomChosen(bool),
    /// Peaks over full scale are to be held to it, or not.
    EqualizerLimiterChosen(bool),
    /// The equalizer is to have this many bands.
    EqualizerLayoutChosen(equalizer::Layout),
    /// The compressor is to play, or not.
    EqualizerCompressorChosen(bool),
    /// The compressor's threshold, ratio, attack or release was moved.
    EqualizerCompressionChanged(equalizer::Compression),
    /// The preamp was moved, to this many tenths of a dB.
    EqualizerPreampChanged(i16),
    /// The bass or the treble was moved, to this many tenths of a dB.
    EqualizerBassChanged(i16),
    EqualizerTrebleChanged(i16),
    /// The balance was moved, to this many percent: left below 0.
    EqualizerBalanceChanged(i8),
    /// The band was moved, to this many tenths of a dB.
    EqualizerBandChanged(usize, i16),
    /// The filters are to play in place of the bands, or the bands in
    /// place of the filters.
    EqualizerModeChosen(bool),
    /// A filter is to be added after the others.
    EqualizerFilterAdded,
    /// The filter at this place is to go.
    EqualizerFilterRemoved(usize),
    /// The filter at this place was set to this: one of its sliders was
    /// moved, or one of its values was chosen or typed.
    EqualizerFilterChanged(usize, equalizer::Filter),
    /// What plays, the bands or the filters, is to be brought back to rest.
    EqualizerReset,
    /// The user asked for a filter list to be read from a file.
    EqualizerImportPressed,
    /// The file the user chose was read, or could not be: its name, then
    /// its text or what went wrong.
    EqualizerFiltersRead {
        name: String,
        text: Result<String, String>,
    },
    /// A move of the preamp, a band, the bass, the treble, the balance,
    /// one of the compressor's settings or one of a filter's ended.
    EqualizerSettled,
    /// The preset of this name is to give the equalizer its sound.
    EqualizerPresetChosen(SharedString),
    /// The equalizer's sound is to be kept as a preset of this name.
    EqualizerPresetKept(String),
    /// The kept preset of this name is to go.
    EqualizerPresetForgotten(SharedString),
    Tabs(tabs::Message),
    /// The tab of `kind` of a phone is to show the page of what was chosen
    /// in it (`open`), or what there is to choose from.
    PageTurned {
        kind: tabs::Kind,
        open: bool,
    },
    /// The Settings tab is to show this category.
    SettingsCategoryPressed(settings_tab::Category),
    /// A theme was chosen (the Settings tab).
    ThemeChosen(crate::theme::Id),
    /// The theme is to follow the album art, or not (the Settings tab).
    AdaptiveThemeChosen(bool),
    /// The share of a track, in percent, to hear before it counts as
    /// listened to (the Settings tab).
    ListenPercentChosen(u8),
    /// What Discord or VRChat shows of what plays was chosen (the Settings
    /// tab), or VRChat was found or lost.
    #[cfg_attr(target_os = "android", allow(dead_code, reason = "no app shows a phone's music"))]
    Status(status::Message),
    /// The app is to pair with the Mornye at this address, which shows this
    /// PIN (the Settings tab).
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "a phone pairs with no Mornye")
    )]
    MornyePairPressed {
        address: String,
        pin: String,
    },
    /// What came of pairing with Mornye.
    MornyePaired(Result<crate::platform::mornye::Paired, String>),
    /// The Mornye paired with is to be forgotten (the Settings tab).
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "a phone pairs with no Mornye")
    )]
    MornyeForgetPressed,
    /// What was typed in the Mornye tab was entered: a link is Mornye's to
    /// fetch, anything else is searched for.
    MornyeEntered(String),
    /// What the search for these words found.
    MornyeSearched(String, Result<Vec<crate::platform::mornye::Found>, String>),
    /// Mornye is to fetch the found track the catalog calls this (the
    /// Mornye tab).
    MornyeFetchPressed(String),
    /// What came of asking Mornye for a link or a found track: how many
    /// tracks it queued.
    MornyeQueued(Result<usize, String>),
    /// Mornye was not running when it was asked: it is being opened first.
    MornyeOpening,
    /// The Mornye on this computer is to be opened (the Mornye tab).
    MornyeOpenPressed,
    /// What came of opening Mornye.
    MornyeOpened(Result<(), String>),
    /// What Mornye told of its downloads, the newest last.
    MornyeWatched(Result<Vec<crate::platform::mornye::Download>, String>),
    /// A track Mornye fetched is to play, with the rest it fetched as the
    /// queue (the Mornye tab).
    MornyeTrackPressed(i64),
    /// The Listen Together tab was used, or what it asked for came back.
    Room(room::Message),
    /// How much the rows of the lists show (the Settings tab).
    ListDensityChosen(lists::Density),
    /// The Settings tab is to show the columns of this list.
    SettingsListPressed(lists::List),
    /// The list is to show the column, after the ones it shows, or to
    /// hide it (the Settings tab).
    ListColumnToggled(lists::List, lists::Column),
    /// The column is to go a place earlier or later in the list (the
    /// Settings tab).
    ListColumnMoved {
        list: lists::List,
        column: lists::Column,
        earlier: bool,
    },
    /// The list is to show the columns it had at first (the Settings tab).
    ListColumnsReset(lists::List),
    /// How dates are to be written (the Settings tab).
    DateFormatChosen(dates::Format),
    /// Where a track's file the user deletes is to go (the Settings tab).
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "a phone deletes no files")
    )]
    DeletionChosen(deletion::Mode),
    /// How the playback bar is to show the volume (the Settings tab).
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "a phone's bar has no volume")
    )]
    VolumeStyleChosen(volume_style::Style),
    /// The output devices are looked at, or one is chosen (the Settings
    /// tab).
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "a phone's system switches its outputs")
    )]
    OutputDevice(output_device::Message),
    /// Whether the seek bar is to be drawn as a waveform (the Settings tab).
    WaveformChosen(bool),
    /// Whether the playback bar is to have the quality box (the Settings
    /// tab).
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "a phone's bar has badges of its own")
    )]
    QualityBoxChosen(bool),
    /// The keys are to change (the Settings tab).
    Keybinds(keybinds::Message),
    /// A key of this action was pressed, the workspace laid out as large
    /// as `area`.
    KeyPressed {
        action: keybinds::Action,
        area: Size<Points>,
    },
    /// A view was picked from the list a key opened.
    ViewPicked {
        kind: tabs::Kind,
        area: Size<Points>,
    },
    /// The list of views a key opened is to close, none picked.
    ViewPickClosed,
    /// The user asked for a newer version of the app (the Settings tab).
    CheckForUpdatesPressed,
    /// A playlist file was asked for, or what was asked of one came back.
    Playlists(playlists::Message),
    /// The editor of a playlist that fills itself was used, or its menu.
    Smart(smart::Message),
    /// The Playlists tab is to show the playlist of this id.
    PlaylistChosen(i64),
    /// The naming prompt is to ask for a new playlist's name; the
    /// playlist will hold these tracks.
    NewPlaylistPressed(Vec<i64>),
    /// The naming prompt is to ask for a new name for this playlist.
    RenamePlaylistPressed(i64),
    /// The user said to delete the playlist of this id, and was sure.
    DeletePlaylistConfirmed(i64),
    AddToPlaylistPressed {
        playlist: i64,
        tracks: Vec<i64>,
    },
    /// The tracks are to leave the playlist the Playlists tab shows.
    RemoveFromPlaylistPressed(Vec<i64>),
    PromptNameChanged(String),
    PromptConfirmed,
    PromptCancelled,
    PlaylistArtworkLoaded {
        request_id: u64,
        result: Result<Option<SharedString>, String>,
    },
    /// A tile of the Albums tab was pressed, or "Go to Album" in a song's
    /// menu: the album of this identity opens over the window.
    AlbumPressed(SharedString),
    /// The open album is to close.
    AlbumClosed,
    /// The album is to play from its first track, as the queue.
    AlbumPlayPressed(SharedString),
    /// The album's tracks are to play right after the current one
    /// (`next`), or after everything queued.
    AlbumQueuePressed {
        album: SharedString,
        next: bool,
    },
    /// How large the Albums tab's covers are (the Settings tab).
    AlbumSizeChosen(albums::Size),
    /// The order the Albums tab's albums are in (the Settings tab).
    AlbumOrderChosen(albums::Order),
    /// The open album is to show its cover, or not (the Settings tab).
    AlbumCoverChosen(bool),
    /// A tile of the Artists tab was pressed, or "Go to Artist" in a song's
    /// menu: the artist of this key opens over the window.
    ArtistPressed(SharedString),
    /// The open artist is to close.
    ArtistClosed,
    /// The Mixes tab was used, or the mix open over the window.
    Mixes(mixes_tab::Message),
    /// The Folders tab was used.
    Folders(folders::Message),
    /// The Genres tab was used, or the genre open over the window.
    Genres(genres::Message),
    /// The artist's songs are to play from the first, as the queue.
    ArtistPlayPressed(SharedString),
    /// The artist's songs are to play right after the current one
    /// (`next`), or after everything queued.
    ArtistQueuePressed {
        artist: SharedString,
        next: bool,
    },
    /// How large the Artists tab's covers are (the Settings tab).
    ArtistSizeChosen(albums::Size),
    /// The order the Artists tab's artists are in (the Settings tab).
    ArtistOrderChosen(artists::Order),
    /// How a credit of more than one artist is read (the Settings tab).
    ArtistCreditsChosen(artists::Credits),
    /// Whether a track's album artist is on it too (the Settings tab).
    ArtistAlbumArtistsChosen(bool),
    /// The order of the open artist's songs (the Settings tab).
    ArtistSongOrderChosen(artists::SongOrder),
    /// The open artist is to show a cover, or not (the Settings tab).
    ArtistCoverChosen(bool),
    LyricsLoaded {
        request_id: u64,
        result: Result<Option<crate::library::Lyrics>, String>,
    },
    /// The Stats tab is to show this period.
    StatsPeriodChosen(Period),
    /// The listening history is to be written out as CSV (the Stats tab).
    ExportListensPressed,
    /// A track of the Stats tab's top tracks was pressed: it plays, with
    /// them as the queue.
    StatsTrackPressed(i64),
    /// The track's file is to show in the system's file manager.
    ShowTrackInFolderPressed(i64),
    /// The folder of the album `identity` names is to show in the system's
    /// file manager.
    ShowAlbumInFolderPressed(SharedString),
    /// The tracks' files are to be deleted, as the user chose in Settings.
    #[cfg_attr(
        target_os = "android",
        allow(dead_code, reason = "a phone deletes no files")
    )]
    DeleteFilesPressed(Vec<i64>),
    /// The files of the tracks of these ids are being deleted from here on:
    /// the user is sure.
    DeletionStarted(Vec<i64>),
    /// That is over; those that were not told as deleted are still there.
    DeletionEnded(Vec<i64>),
    /// The files of the tracks of these ids were deleted.
    FilesDeleted(Vec<i64>),
    /// Rows of a list were selected, or what is selected is to be let go
    /// or edited.
    Selection(selection::Message),
    /// The Duplicates tab was used, or what it asked for came back.
    Duplicates(duplicates::Message),
    /// Another device is synced with (the Sync tab).
    Sync(sync::Message),
    /// What the user thinks of tracks was said: a favourite, or stars.
    Opinions(opinions::Message),
    /// Looking up lyrics was turned on or off (the Settings tab), or what
    /// it asked for came back.
    LyricsLookup(lyrics_lookup::Message),
    /// The Lyric Finder tab was used, or its index told something.
    LyricFinder(lyric_finder::Message),
    /// Every setting is to be backed up to a file the user chooses.
    BackUpPressed,
    /// A backup the user chooses is to be taken up.
    BackupImportPressed,
    /// The preferences a friend may take up are to go on the clipboard.
    ShareCopyPressed,
    /// The preferences on the clipboard are to be taken up.
    ShareImportPressed,
    /// The settings were backed up at this moment, or why not.
    BackedUp(Result<(Moment, Option<PathBuf>), String>),
    /// The shared preferences went on the clipboard, or did not.
    PreferencesCopied(bool),
    /// A backup or shared preferences were taken up, their files written
    /// over the settings' own, or why not.
    SettingsImported {
        kind: backup::Kind,
        result: Result<Box<backup::Restored>, String>,
    },
    /// The sleep timer was set or called off, or is to look at the clock.
    SleepTimer(sleep_timer::Message),
    /// What is told of trusted friends, or what was chosen of them.
    Friends(friends::Message),
    /// Songs are to play as loud as each other (the Settings tab).
    Leveling(leveling::Message),
    /// Songs are to come in this many seconds over the end of the one
    /// before (the Settings tab).
    CrossfadeChosen(u8),
    /// The sound was taken from outside the app, or is its own again.
    Interruption(interruption::Message),
    /// The notification of the room was used, or the app looked at.
    #[cfg_attr(
        not(target_os = "android"),
        allow(dead_code, reason = "a computer shows no notification")
    )]
    RoomShade(room_shade::Message),
    /// A phone told whether the music on it can be read, or a folder of it.
    #[cfg_attr(
        not(target_os = "android"),
        allow(dead_code, reason = "a computer lets the app read every folder")
    )]
    Access(access::Message),
    /// The tag editor was asked for or used, or what it asked for came
    /// back.
    TagEditor(tag_editor::Message),
    Leaving(leaving::Message),
    /// The mini player is to come or to go, or something of it was chosen in
    /// Settings.
    Mini(mini::Message),
    /// A song or an album is to be looked up on MusicBrainz, or what that
    /// asked for came back.
    MusicBrainz(musicbrainz::Message),
    TagSaves(tag_saves::Message),
    /// The system opened the app with a link.
    Links(links::Message),
    /// The window is about to close.
    Closing,
}

/// What an update asks of the world outside the model.
#[derive(Debug, PartialEq, Eq)]
enum Effect {
    LoadArtwork(playback::ArtworkRequest),
    /// Reads the artwork the Playlists tab shows.
    LoadPlaylistArtwork(playlists::ArtworkRequest),
    /// Reads or writes a playlist file; what came of it comes back as a
    /// [`playlists::Message`].
    PlaylistFile(playlists::FileRequest),
    /// Reads the current track's lyrics.
    LoadLyrics(lyrics::Request),
    /// What looking up lyrics asks for.
    LyricsLookup(lyrics_lookup::Work),
    /// What the Lyric Finder asks of its index.
    LyricFinder(lyric_finder::Work),
    /// What looking a song or an album up asks for.
    MusicBrainz(musicbrainz::Work),
    ScrollToTop(Listing),
    /// Scrolls the listing's list to have this row in its middle.
    ScrollToRow(Listing, usize),
    Player(audio::Command),
    /// Plays a short sound that tells the user something happened.
    Chime(audio::Chime),
    /// Shows the system's folder dialog; the choice comes back as
    /// [`Message::FolderPicked`].
    PickFolder,
    /// Asks whether the files of a copy an older version made of a folder
    /// are to go too, now that the library is without it; a yes comes back
    /// as [`access::Message::CopyDeletionConfirmed`].
    ConfirmCopyDeletion(PathBuf),
    /// Deletes the files of such a copy.
    DeleteCopy(PathBuf),
    /// Says that a room was closed as nobody came ([`room_shade`]).
    RoomClosedAlone,
    Library(LibraryCommand),
    /// Reads the tags of files as they have them, for the tag editor.
    InspectTags(tag_editor::Reading),
    /// Shows the system's file dialog for a picture; the one picked comes
    /// back read, as [`tag_editor::Message::CoverPicked`] of this request.
    PickCover(u64),
    /// The covers the lists keep of these are read again: their files'
    /// were written. Every other cover is kept.
    ForgetCovers(thumbnails::Written),
    /// Keeps the workspace, as its file holds it, for the next launch.
    SaveWorkspace(String),
    /// Saves the session for the next launch, soon and off the UI thread.
    SaveSession(session::Session),
    /// Saves the session before the app goes: waited for.
    FlushSession(session::Session),
    /// Keeps what was chosen of the theme for the next launch. The store
    /// draws the app in it as the model changes (`Store::follow_artwork`).
    SaveTheme(crate::theme::Choice),
    /// Keeps the listening threshold, in percent, for the next launch.
    SaveListenPercent(u8),
    /// Keeps the equalizer and its presets for the next launch.
    SaveEqualizer(equalizer::State),
    /// Shows the system's file dialog for a filter list and reads the
    /// file chosen; its text comes back as
    /// [`Message::EqualizerFiltersRead`].
    PickFilters,
    /// Shows what plays on Discord as chosen or takes it down, and keeps the
    /// choice.
    ShareOnDiscord(crate::status::discord::Preferences),
    /// The same in VRChat.
    ShareInVrchat(crate::status::vrchat::Preferences),
    /// Pairs with the Mornye at the address, which shows the PIN, and keeps
    /// it; what came of it comes back as [`Message::MornyePaired`].
    PairWithMornye {
        address: String,
        pin: String,
    },
    /// Forgets the Mornye paired with.
    ForgetMornye,
    /// Asks the Mornye paired with to download what the link names; how
    /// many tracks it queued comes back as [`Message::MornyeQueued`].
    QueueInMornye(String),
    /// Searches the catalog for the words; what it found comes back as
    /// [`Message::MornyeSearched`].
    SearchForMornye(String),
    /// Asks the Mornye paired with to download the found track; how many
    /// tracks it queued comes back as [`Message::MornyeQueued`].
    FetchInMornye(crate::platform::mornye::Found),
    /// Searches the catalog for a song that played in a room; what it has
    /// comes back as [`room::getting::Message::Searched`].
    SearchForRoom {
        get: u64,
        query: String,
    },
    /// Asks the Mornye paired with for that song, as it was found; how many
    /// tracks it queued comes back as [`room::getting::Message::Asked`].
    FetchForRoom {
        get: u64,
        found: crate::platform::mornye::Found,
    },
    /// Asks the Mornye paired with for its downloads after this long; they
    /// come back as [`Message::MornyeWatched`].
    WatchMornye(std::time::Duration),
    /// Opens the Mornye on this computer; what came of it comes back as
    /// [`Message::MornyeOpened`].
    OpenMornye,
    /// Asks the link of the room this player opens, hosts, asks to be let
    /// into or is in; what the link tells comes back as
    /// [`room::Message::Linked`].
    Room(crate::platform::room::Command),
    /// Reads the cover of the track at `path` as a room shows one to its
    /// guests; what came of it comes back as [`room::Message::CoverRead`].
    LoadRoomCover { track: i64, path: PathBuf },
    /// Waits, a moment at most, until the link has left the room and those
    /// in it were told: for when the app is about to go.
    AwaitRoomLeft,
    /// What a link asks takes a yes once this much time went by
    /// ([`links::Message::Ready`]).
    ReadyLink { turn: u64, after: std::time::Duration },
    /// Asks for what is to be done about trusted friends; what is told of
    /// them comes back as [`friends::Message::Told`].
    Friends(crate::platform::room::friends::Command),
    /// Asks the user whether to trust the friend, who is called so, no more;
    /// when they are sure it comes back as
    /// [`friends::Message::RemoveConfirmed`].
    ConfirmFriendRemoval {
        friend: crate::platform::room::friends::FriendId,
        called: String,
    },
    /// Keeps what was chosen of trusted friends for the next launch.
    SaveFriendsChoices(friends::Choices),
    /// The cells that say yes to somebody in the room take a press once this
    /// much time went by ([`room::Message::Settled`]).
    SettleRoom { turn: u64, after: std::time::Duration },
    /// The next question to a phone's user may be shown once this much time
    /// went by ([`room_shade::Message::Rested`]).
    RestQuestions { turn: u64, after: std::time::Duration },
    /// The room of this session stands still, and is looked at again once
    /// this much time went by ([`room::Message::StoodStill`]).
    WatchRoomStill { session: u64, after: std::time::Duration },
    /// Keeps what this player calls itself in a room for the next launch.
    SaveRoomName(String),
    /// Keeps what played in the rooms this player was in for the next
    /// launch.
    SaveRoomPlayed(Vec<crate::platform::room::Song>),
    /// Keeps whether the guests of this player's rooms may keep what
    /// plays for the next launch.
    SaveRoomKeeping(bool),
    SaveRoomVotes(room::Threshold),
    /// Keeps whether this player plays its own copy of what a room plays
    /// for the next launch.
    SaveRoomOwn(bool),
    /// Keeps how late this device's output is taken to be, in
    /// milliseconds, for the next launch.
    SaveRoomDelay(i32),
    /// Asks the user whether to leave the room of this session with this
    /// many tracks of it not kept, which go with it; when they are sure it
    /// comes back as [`room::Message::LeaveConfirmed`].
    ConfirmRoomLeave { session: u64, unkept: usize },
    /// Removes the files a room sent, which are in this folder.
    ClearRoomFiles(PathBuf),
    /// Reads what the file of a room's track says of itself: its tags, its
    /// kind and its cover. It comes back as [`room::Message::TrackRead`].
    ReadRoomTrack {
        session: u64,
        track: u32,
        path: PathBuf,
    },
    /// Copies the file of a room's track into `folder` as `name` and its
    /// kind; what came of it comes back as [`room::Message::TrackKept`].
    KeepRoomTrack {
        session: u64,
        track: u32,
        from: PathBuf,
        folder: PathBuf,
        name: String,
        extension: &'static str,
    },
    /// A room's track was kept, or a guest's put in the library: the
    /// library looks for it where its folders are not watched.
    RoomTrackKept,
    /// Tells, after this long, that what became of what this player asked
    /// its room's host to queue as `request` was shown long enough; it
    /// comes back as [`room::Message::AnswerSeen`].
    ForgetRoomAnswer {
        session: u64,
        request: u32,
        after: std::time::Duration,
    },
    /// Puts the file a guest of this player's room sent for a track it
    /// called `title`, which is at `from`, in the library's `folder`,
    /// under a name made of the file's own tags; what came of it comes
    /// back as [`room::Message::RequestFiled`].
    FileRoomRequest {
        session: u64,
        key: u64,
        index: u32,
        from: PathBuf,
        folder: PathBuf,
        title: String,
    },
    /// Keeps how the lists are drawn for the next launch.
    SaveListPreferences(lists::Preferences),
    /// Keeps how dates are written for the next launch.
    SaveDates(dates::Format),
    /// Keeps where deleted files go for the next launch.
    SaveDeletion(deletion::Mode),
    /// Keeps how the volume is shown for the next launch.
    SaveVolumeStyle(volume_style::Style),
    /// Keeps what was chosen of the mini player for the next launch.
    SaveMiniPreferences(mini::Preferences),
    /// Looks for the output devices there are; they come back as
    /// [`output_device::Message::Listed`].
    ListOutputDevices,
    /// Keeps the chosen output device for the next launch.
    SaveOutputDevice(Option<audio::Device>),
    /// Keeps how songs are evened out for the next launch.
    SaveLeveling(crate::library::Leveling),
    /// Keeps the seconds songs overlap by for the next launch.
    SaveCrossfade(u8),
    /// Keeps whether the seek bar is a waveform for the next launch.
    SaveWaveform(bool),
    /// Keeps the folder the songs of a sync are put in for the next launch.
    SaveSyncFolder(PathBuf),
    /// Keeps whether the quality box shows for the next launch.
    SaveQualityBox(bool),
    /// Keeps the user's keys for the next launch.
    SaveKeybinds(keybinds::Keybinds),
    /// Gives the pane that shows the tab the keyboard.
    FocusPane(tabs::Kind),
    /// Makes the line of the pane that shows the tab bright, for a moment.
    LightPane(tabs::Kind),
    /// Gives the search field the keyboard, what it holds selected.
    FocusSearch,
    /// The dock area's group of this id fills the workspace; with none, no
    /// group does.
    ZoomPane(Option<u64>),
    /// Keeps how the Albums tab is shown for the next launch.
    SaveAlbumPreferences(albums::Preferences),
    /// Scrolls the Albums tab's grid to its top.
    ScrollAlbumsToTop,
    /// Keeps how the Artists tab is shown for the next launch.
    SaveArtistPreferences(artists::Preferences),
    /// Scrolls the Artists tab's grid to its top.
    ScrollArtistsToTop,
    /// Scrolls the Genres tab's grid to its top.
    ScrollGenresToTop,
    /// Shows the file or folder at the path selected in the system's file
    /// manager.
    ShowInFolder(PathBuf),
    /// Deletes these files as `mode` says: one to the trash at once, or for
    /// good once the user is sure; several, wherever they go, once the user
    /// is sure of them all. Those that are gone come back as
    /// [`Message::FilesDeleted`]; what kept the others is told the user.
    DeleteFiles {
        files: Vec<deletion::File>,
        mode: deletion::Mode,
    },
    /// Asks the user whether these copies of songs the library has more
    /// than once are to be removed: how many files, how many bytes, and
    /// where they go. A yes comes back as
    /// [`duplicates::Message::Confirmed`].
    ConfirmDuplicates {
        merges: Vec<crate::library::Merge>,
        copies: usize,
        bytes: u64,
        mode: deletion::Mode,
    },
    /// Removes the files of copies whose playlists and listens the copies
    /// that stay have by now, as `mode` says, each only if it and the file
    /// of the copy that stays are still as they were scanned. What came
    /// of it comes back as [`duplicates::Message::FilesRemoved`].
    RemoveDuplicateFiles {
        removals: Vec<crate::library::Removal>,
        mode: deletion::Mode,
    },
    /// What a sync with another device asks for.
    Sync(sync::Work),
    /// Shows the system's save dialog and writes a backup of every setting
    /// and these folders where the user chose; what came of it comes back
    /// as [`Message::BackedUp`].
    BackUp {
        folders: Vec<PathBuf>,
        playlists: Vec<backup::SmartPlaylist>,
        at: Moment,
    },
    /// Shows the system's open dialog for a backup and takes it up; it
    /// comes back as [`Message::SettingsImported`].
    PickBackup,
    /// Puts the preferences a friend may take up and these folders on the
    /// clipboard; it comes back as [`Message::PreferencesCopied`].
    CopyPreferences(Vec<PathBuf>),
    /// Takes up the preferences on the clipboard; they come back as
    /// [`Message::SettingsImported`].
    PastePreferences,
    /// Asks for a newer version of the app and shows what came of it.
    CheckForUpdates,
    /// Closes the app, as its window's close button does.
    Quit,
    /// Waits a moment for the library to write what it was sent: the app
    /// is closing.
    SyncLibrary,
    /// The app goes on without its window for tags that are being written,
    /// ahead of whatever else the library does, and says when it did for
    /// long: the closing of this turn.
    StayForTags(u64),
    /// It has its window again, and ends with that.
    OpenAgain,
    /// It ends, with nothing left to wait for.
    End,
}

/// Takes `message`, and with it keeps two promises whatever it was: the
/// player has queued behind the loaded track what the queue says comes
/// next (or nothing), which is what makes every transition gapless; and a
/// session that differs from the saved one is given out to be saved.
fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let closing = matches!(message, Message::Closing);
    if let Message::LibraryEvent(event) = &message {
        model.mornye.library_changed();
        model.lyrics_lookup.library_changed(event);
        model.duplicates.library_changed(event);
        model.lyric_finder.library_changed(event);
    }
    let (held, tuned) = (model.room.holds_engine(), model.room.tuned());
    let had_guests = interruption::has_guests(model);
    let (had_panel, in_mini) = (mini::has_panel(model), model.mini.shows());
    let mut effects = model.handle(message);
    // What the guests of a room voted away is skipped as its host skips.
    if !closing && room::voted_out(model) {
        model.playback.vote_away();
        effects.extend(model.handle(Message::NextPressed));
    }
    effects.extend(links::settle(model));
    model.share_engine(held, tuned, &mut effects);
    effects.extend(interruption::settle(model, had_guests));
    // A room left as the app goes: its link is told first, and waited for
    // last, once the rest of what closing waits for is done.
    let leave = Effect::Room(crate::platform::room::Command::Leave);
    let leaves_room = closing && effects.contains(&leave);
    if closing {
        model.playback.flush_listen();
    }
    effects.extend(model.record_listens());
    if closing {
        // The window is not to wait for what the app goes on for.
        if !model.leaving.is_away() {
            effects.push(Effect::SyncLibrary);
        }
        // A move of the equalizer that never ended.
        effects.extend(model.save_equalizer());
    }
    mini::sync(model, had_panel, in_mini);
    model.sync_catalog();
    model.sync_albums();
    model.sync_artists();
    genres::sync(model);
    smart::sync(model);
    model.sync_listings();
    selection::sync(model);
    musicbrainz::sync(model);
    effects.extend(model.sync_stats());
    effects.extend(model.sync_duplicates());
    effects.extend(sync::sync(model));
    effects.extend(mixes_tab::sync(model));
    effects.extend(model.sync_queued());
    effects.extend(leveling::sync(model));
    effects.extend(model.sync_playlist_artwork());
    effects.extend(model.sync_lyrics());
    effects.extend(lyric_finder::sync(model));
    effects.extend(lyrics_lookup::sync(model));
    effects.extend(model.sync_mornye());
    effects.extend(room::sync(model));
    effects.extend(room::watch_rows(model));
    effects.extend(room_shade::watch(model));
    effects.extend(friends::sync(model));
    effects.extend(model.save_session(closing));
    match leaves_room {
        true if model.leaving.is_away() => model.leaving.leaves_room(),
        true => effects.push(Effect::AwaitRoomLeft),
        false => {}
    }
    effects.extend(leaving::settle(model));
    effects
}

impl Model {
    fn handle(&mut self, message: Message) -> Vec<Effect> {
        match message {
            Message::LibraryEvent(event) => match event {
                // What a room's guests sent is queued once its files are
                // tracks of the library.
                LibraryEvent::Loaded(tracks) => {
                    let mut effects = self.set_tracks(tracks);
                    effects.extend(room::take_in(self));
                    return effects;
                }
                LibraryEvent::Changed(tracks) => {
                    let mut effects = self.merge_tracks(tracks);
                    effects.extend(room::take_in(self));
                    return effects;
                }
                LibraryEvent::Opinions(told) => opinions::take(self, &told),
                LibraryEvent::Settled { ticket, listens } => return sync::settled(self, ticket, listens),
                LibraryEvent::Folders(folders) => {
                    self.folders = folders;
                    self.reads_folders = true;
                    self.folder_tab.library_changed();
                    self.mark_stale(Listing::Folder);
                }
                LibraryEvent::MetadataBatch(tracks) => {
                    let current = self.queue.current().map(|entry| entry.track_id);
                    let mut current_track_updated = false;
                    let read: Vec<i64> = tracks.iter().map(|track| track.id).collect();

                    for track in tracks {
                        let id = track.id;
                        if let Some(&position) = self.track_positions.get(&id) {
                            self.take_track(position, track);
                            self.retagged = true;
                            current_track_updated |= Some(id) == current;
                        }
                    }

                    let mut effects = tag_saves::read(self, read.into_iter());
                    if current_track_updated {
                        effects.extend(self.reconcile_current_track());
                    }
                    return effects;
                }
                LibraryEvent::Complete => {
                    self.reads_folders = false;
                    // Tags that came in batches sorted nothing again: the
                    // end of the scan does, once, and only for them.
                    if self.retagged {
                        self.tracks_changed();
                    }
                    self.stats.stale();
                    self.mixes.stale();
                }
                LibraryEvent::Stats(report) => self.stats.answered(report),
                LibraryEvent::Analysis(progress) => self.mixes.progressed(progress),
                LibraryEvent::Mixes(mixes) => {
                    let (tracks, positions) = (&self.tracks, &self.track_positions);
                    let track = |id: i64| positions.get(&id).map(|&position| &tracks[position]);
                    self.mixes.answered(*mixes, track);
                    // The open mix may be another than it was, or gone.
                    self.mark_stale(Listing::Mix);
                }
                LibraryEvent::Loudness { whole, gains } => {
                    self.playback.leveling.take(whole, gains);
                }
                LibraryEvent::Scan(scan) => self.playback.leveling.scanned(scan),
                LibraryEvent::Exported(done) => {
                    if let Err(error) = &done {
                        eprintln!("Listening history export failed: {error}");
                    }
                    self.stats.exported = Some(done);
                }
                LibraryEvent::Playlists(list) => {
                    let shown = self.playlists.chosen().map(|playlist| playlist.id);
                    self.playlists.set(list);
                    self.mark_stale(Listing::Playlist);
                    if self.playlists.chosen().map(|playlist| playlist.id) != shown {
                        return vec![Effect::ScrollToTop(Listing::Playlist)];
                    }
                }
                LibraryEvent::PlaylistImported { ticket, made } => {
                    self.playlists.imported(ticket, made);
                }
                LibraryEvent::Duplicates(found) => duplicates::found(self, found),
                LibraryEvent::DuplicatesMerged(merged) => {
                    return duplicates::merged(self, *merged);
                }
                // What the library holds of a guest's request is queued
                // as the request is taken.
                LibraryEvent::Held { ticket, tracks } => {
                    let mut effects = room::handing::take_over(self, ticket, &tracks);
                    effects.extend(self.room.held(ticket, tracks));
                    effects.extend(room::take_in(self));
                    return effects;
                }
                LibraryEvent::TagsWriting {
                    ticket,
                    done,
                    total,
                    again,
                } => {
                    tag_editor::writing(self, ticket, done, total);
                    tag_saves::writing(self, ticket, done, total);
                    musicbrainz::writing(self, ticket, done, total, again);
                }
                LibraryEvent::TagsWritten {
                    ticket,
                    written,
                    undoable,
                    album,
                } => {
                    tag_editor::written(self, ticket, &written);
                    musicbrainz::written(self, ticket, &written, undoable, album);
                    return tag_saves::written(self, ticket, &written, undoable, album);
                }
                LibraryEvent::LyricsLookup { track, lookup } => {
                    lyrics_lookup::told(self, track, lookup);
                }
                LibraryEvent::Failed(error) => {
                    crate::platform::report_error(&format!("Library failed: {error}"));
                    // Whatever it failed at, no tab waits for it.
                    self.stats.asking.failed();
                    self.mixes.asking.failed();
                    self.duplicates.asking.failed();
                }
            },
            Message::SearchChanged(text) => return bar::typed(self, text),
            Message::Bar(message) => return bar::update(self, message),
            Message::SortChanged(column) => {
                if self.sort_column == column {
                    self.sort_direction = self.sort_direction.toggled();
                } else {
                    self.sort_column = column;
                    self.sort_direction = SortDirection::Ascending;
                }
                // Only the library is in the order the user chose.
                self.mark_stale(Listing::Library);
                return vec![Effect::ScrollToTop(Listing::Library)];
            }
            // Picked for the room's host to queue: nothing plays here.
            Message::TrackPressed(Listing::Request, track_id) => {
                let effects = room::request_track(self, track_id);
                self.mark_stale(Listing::Request);
                return effects;
            }
            Message::TrackPressed(listing, track_id) => {
                let listed = self.listed_tracks(listing);
                return self.play_listed(listed, track_id);
            }
            Message::PlayNextPressed(tracks) => self.enqueue(self.known(tracks), true),
            Message::AddToQueuePressed(tracks) => self.enqueue(self.known(tracks), false),
            Message::QueueEntryPressed(key) => {
                let entry = self
                    .queue
                    .index_of(key)
                    .filter(|&index| self.can_play(self.queue.entries()[index].track_id));
                if let Some(index) = entry {
                    self.playback_failures = 0;
                    self.queue.go_to(index);
                    return self.play_current();
                }
            }
            Message::QueueRemovePressed(key) => {
                if self.queue.remove(key) == queue::Removed::Current {
                    return self.leave_removed_track();
                }
            }
            Message::QueueMovePressed { key, to } => self.queue.move_to(key, to),
            Message::QueueClearPressed => {
                // What is loaded stays, as the whole of the queue.
                let loaded = self.playback.transport() != playback::Transport::Stopped;
                self.queue.clear(loaded);
                if !loaded {
                    return vec![Effect::Player(self.playback.clear())];
                }
            }
            Message::ShufflePressed => self.queue.set_shuffle(!self.queue.shuffled()),
            Message::ShuffleChosen(on) => {
                if on != self.queue.shuffled() {
                    self.queue.set_shuffle(on);
                }
            }
            Message::RepeatPressed => self.queue.set_repeat(self.queue.repeat().next()),
            Message::RepeatChosen(mode) => self.queue.set_repeat(mode),
            Message::ArtworkLoaded { request_id, result } => {
                return match self.playback.loaded(request_id, result) {
                    playback::ArtworkEffect::None => Vec::new(),
                    playback::ArtworkEffect::Load { request, error } => {
                        if let Some(error) = error {
                            eprintln!("Album artwork failed: {error}");
                        }
                        vec![Effect::LoadArtwork(request)]
                    }
                    playback::ArtworkEffect::Missing { error } => {
                        if let Some(error) = error {
                            eprintln!("Album artwork failed: {error}");
                        }
                        Vec::new()
                    }
                };
            }
            Message::PlayPausePressed => {
                if self.interruption.let_go() {
                    return Vec::new();
                }
                // A guest's bar is its room's: it stops and starts
                // listening. There is nothing to stop while nothing plays.
                if self.room.silent() && self.room.listening() {
                    return Vec::new();
                }
                if let Some(effects) = self.room.toggle() {
                    return effects;
                }
                if let Some(command) = self.playback.toggle() {
                    return vec![Effect::Player(command)];
                }
                // Stopped: the current track again, else the queue from
                // where it is, else the list from its top.
                self.playback_failures = 0;
                if self.queue.is_empty() {
                    let listed = self.listed_tracks(Listing::Library);
                    self.queue.replace(listed, 0);
                }
                return self.play_from_current();
            }
            // What plays in a room, and where it is, is its host's word.
            Message::PreviousPressed | Message::NextPressed | Message::PositionChanged(_)
                if self.room.tuned() => {}
            Message::PreviousPressed => {
                let previous = self.queue.preceding(|id| self.can_play(id));
                let stopped = self.playback.transport() == playback::Transport::Stopped;
                let restart = self.playback.position_ms() > RESTART_AFTER_MS || previous.is_none();
                if !stopped && restart {
                    return self
                        .playback
                        .seek(0)
                        .map(Effect::Player)
                        .into_iter()
                        .collect();
                }
                if let Some(index) = previous {
                    self.queue.go_to(index);
                    return self.play_current();
                }
            }
            Message::NextPressed => {
                if let Some(index) = self.queue.following(|id| self.can_play(id)) {
                    self.queue.go_to(index);
                    return self.play_current();
                }
            }
            Message::PositionChanged(position_ms) => {
                return self
                    .playback
                    .seek(position_ms)
                    .map(Effect::Player)
                    .into_iter()
                    .collect();
            }
            Message::Player(
                event @ (audio::Event::Started { ticket, .. }
                | audio::Event::Position { ticket, .. }
                | audio::Event::Finished { ticket }
                | audio::Event::Failed { ticket, .. }
                | audio::Event::Waiting { ticket, .. }),
            ) if room::State::owns(ticket) => return self.room.report(event),
            Message::Player(audio::Event::Output(opened)) => {
                return output_device::opened(self, opened);
            }
            Message::Player(event) => match self.playback.report(event) {
                playback::Report::Handled => {}
                playback::Report::Advanced(key) => {
                    self.playback_failures = 0;
                    if let Some(index) = self.queue.index_of(key) {
                        self.queue.go_to(index);
                    }
                    let mut effects = self.show_current();
                    effects.extend(self.tune_in());
                    return effects;
                }
                // Either way the current track is over, and the player
                // does not have behind it what comes next.
                playback::Report::Finished | playback::Report::Strayed => {
                    self.playback_failures = 0;
                    // Its own song played to its end, and the room is heard
                    // from here on: its own music goes on after it one day.
                    if self.room.tunes_in() {
                        let next = self.queue.upcoming(|id| self.can_play(id));
                        if let Some(index) = next {
                            self.queue.go_to(index);
                        }
                        let mut effects = vec![Effect::Player(self.playback.stop())];
                        effects.extend(self.show_current());
                        effects.extend(self.tune_in());
                        return effects;
                    }
                    return match self.queue.upcoming(|id| self.can_play(id)) {
                        Some(index) => {
                            self.queue.go_to(index);
                            self.play_current()
                        }
                        None => vec![Effect::Player(self.playback.stop())],
                    };
                }
                playback::Report::Failed(error) => {
                    crate::platform::report_error(&format!("Playback failed: {error}"));
                    // A track that was only loaded (as at launch) starts
                    // nothing else by failing.
                    if self.playback.transport() == playback::Transport::Paused {
                        return vec![Effect::Player(self.playback.stop())];
                    }
                    self.playback_failures += 1;
                    if self.playback_failures >= MAX_PLAYBACK_FAILURES {
                        self.playback_failures = 0;
                        return vec![Effect::Player(self.playback.stop())];
                    }
                    // An unplayable file does not end the queue.
                    return self.play_following_or_stop();
                }
            },
            Message::AddFolderPressed => {
                self.access.forget_unread();
                return vec![Effect::PickFolder];
            }
            Message::FolderPicked(path) => {
                return vec![Effect::Library(LibraryCommand::AddFolder(path))];
            }
            Message::RemoveFolderPressed(id) => {
                let mut effects = vec![Effect::Library(LibraryCommand::RemoveFolder(id))];
                effects.extend(access::folder_removed(self, id));
                return effects;
            }
            Message::VolumeChanged(volume) => {
                self.playback.set_volume(volume);
                return vec![Effect::Player(audio::Command::Volume(
                    self.playback.volume(),
                ))];
            }
            Message::EqualizerChosen(enabled) => {
                return self.tune(true, |equalizer| equalizer.enable(enabled));
            }
            Message::EqualizerHeadroomChosen(headroom) => {
                return self.tune(true, |equalizer| equalizer.set_headroom(headroom));
            }
            Message::EqualizerLimiterChosen(limiter) => {
                return self.tune(true, |equalizer| equalizer.set_limiter(limiter));
            }
            Message::EqualizerLayoutChosen(layout) => {
                return self.tune(true, |equalizer| equalizer.set_layout(layout));
            }
            Message::EqualizerCompressorChosen(compressor) => {
                return self.tune(true, |equalizer| equalizer.set_compressor(compressor));
            }
            // A drag moves it many times: it is kept once, when it ends.
            Message::EqualizerCompressionChanged(compression) => {
                return self.tune(false, |equalizer| equalizer.set_compression(compression));
            }
            Message::EqualizerPreampChanged(gain) => {
                return self.tune(false, |equalizer| equalizer.set_preamp(gain));
            }
            Message::EqualizerBassChanged(gain) => {
                return self.tune(false, |equalizer| equalizer.set_bass(gain));
            }
            Message::EqualizerTrebleChanged(gain) => {
                return self.tune(false, |equalizer| equalizer.set_treble(gain));
            }
            Message::EqualizerBalanceChanged(balance) => {
                return self.tune(false, |equalizer| equalizer.set_balance(balance));
            }
            Message::EqualizerBandChanged(band, gain) => {
                return self.tune(false, |equalizer| equalizer.set_band(band, gain));
            }
            Message::EqualizerModeChosen(parametric) => {
                self.equalizer_notice = None;
                return self.tune(true, |equalizer| equalizer.set_parametric(parametric));
            }
            Message::EqualizerFilterAdded => {
                return self.tune(true, equalizer::State::add_filter);
            }
            Message::EqualizerFilterRemoved(index) => {
                return self.tune(true, |equalizer| equalizer.remove_filter(index));
            }
            Message::EqualizerFilterChanged(index, filter) => {
                return self.tune(false, |equalizer| equalizer.set_filter(index, filter));
            }
            Message::EqualizerReset => {
                self.equalizer_notice = None;
                return self.tune(true, equalizer::State::reset);
            }
            Message::EqualizerImportPressed => return vec![Effect::PickFilters],
            Message::EqualizerFiltersRead { name, text } => {
                let list = match text {
                    Ok(text) => equalizer::import::parse(&text),
                    Err(error) => {
                        self.equalizer_notice = Some(equalizer::Notice {
                            said: format!("{name} could not be read: {error}").into(),
                            warning: true,
                        });
                        return Vec::new();
                    }
                };
                let effects = self.tune(true, |equalizer| equalizer.import(&list));
                self.equalizer_notice = Some(equalizer::Notice {
                    said: list.said(&name, self.equalizer.filters_room()).into(),
                    warning: list.filters.is_empty() || list.left_out() > 0,
                });
                return effects;
            }
            Message::EqualizerSettled => return self.save_equalizer().into_iter().collect(),
            Message::EqualizerPresetChosen(name) => {
                self.equalizer_notice = None;
                return self.tune(true, |equalizer| equalizer.choose(&name));
            }
            Message::EqualizerPresetKept(name) => {
                return self.tune(true, |equalizer| equalizer.keep(&name));
            }
            Message::EqualizerPresetForgotten(name) => {
                return self.tune(true, |equalizer| equalizer.forget(&name));
            }
            Message::Tabs(message) => return self.arrange(message),
            Message::PageTurned { kind, open } => {
                self.pages.retain(|&page| page != kind);
                if open {
                    self.pages.push(kind);
                }
            }
            Message::Keybinds(message) => return keybinds::handle(self, message),
            Message::KeyPressed { action, area } => return self.key_pressed(action, area),
            Message::ViewPicked { kind, area } => return self.view_picked(kind, area),
            Message::ViewPickClosed => self.opening = None,
            Message::SettingsCategoryPressed(category) => self.settings_category = category,
            Message::ThemeChosen(theme) => {
                if self.theme != theme {
                    self.theme = theme;
                    return vec![Effect::SaveTheme(self.theme_choice())];
                }
            }
            Message::AdaptiveThemeChosen(adaptive) => {
                if self.adaptive_theme != adaptive {
                    self.adaptive_theme = adaptive;
                    return vec![Effect::SaveTheme(self.theme_choice())];
                }
            }
            Message::ListenPercentChosen(percent) => {
                let before = self.playback.listen_percent();
                self.playback.set_listen_percent(percent);
                if self.playback.listen_percent() != before {
                    return vec![Effect::SaveListenPercent(self.playback.listen_percent())];
                }
            }
            Message::Status(message) => return status::update(self, message),
            Message::MornyePairPressed { address, pin } => {
                return self.mornye.pair(address, pin).into_iter().collect();
            }
            Message::MornyePaired(result) => self.mornye.pairing_ended(result),
            Message::MornyeForgetPressed => return self.mornye.forget().into_iter().collect(),
            Message::MornyeEntered(typed) => {
                return self.mornye.enter(&typed).into_iter().collect();
            }
            Message::MornyeSearched(query, result) => self.mornye.searched(query, result),
            Message::MornyeFetchPressed(id) => {
                return self.mornye.fetch(&id).into_iter().collect();
            }
            Message::MornyeQueued(result) => self.mornye.queued(result),
            Message::MornyeOpening => self.mornye.opening(),
            Message::MornyeOpenPressed => return self.mornye.open().into_iter().collect(),
            Message::MornyeOpened(result) => self.mornye.opened(result),
            Message::MornyeWatched(result) => self.mornye.watched(result),
            Message::Room(message) => {
                let picked = (self.room.picking(), self.room.pick_query().to_owned());
                let mut effects = match message {
                    room::Message::PlaylistPicked(playlist) => {
                        room::request_playlist(self, playlist)
                    }
                    room::Message::Get(message) => room::getting::update(self, message),
                    room::Message::Linked(event) => self.hear_room(event),
                    message => self.room.update(message),
                };
                // What a guest picks a track from is listed anew when it
                // opens, closes or is searched.
                if picked.0 != self.room.picking() || picked.1 != self.room.pick_query() {
                    self.mark_stale(Listing::Request);
                    effects.push(Effect::ScrollToTop(Listing::Request));
                }
                effects.extend(room::take_in(self));
                if effects.contains(&Effect::RoomTrackKept) {
                    let home = access::home(self.folders.iter(), None);
                    effects.extend(home.and_then(|home| access::adopt(self, &home)));
                }
                return effects;
            }
            Message::MornyeTrackPressed(track_id) => {
                let fetched = self.mornye.fetched();
                return self.play_listed(fetched, track_id);
            }
            Message::ListDensityChosen(density) => {
                if self.list_preferences.density != density {
                    self.list_preferences.density = density;
                    return self.save_list_preferences();
                }
            }
            Message::SettingsListPressed(list) => self.settings_list = list,
            Message::ListColumnToggled(list, column) => {
                if self.list_preferences.toggle(list, column) {
                    return self.save_list_preferences();
                }
            }
            Message::ListColumnMoved {
                list,
                column,
                earlier,
            } => {
                if self.list_preferences.shift(list, column, earlier) {
                    return self.save_list_preferences();
                }
            }
            Message::ListColumnsReset(list) => {
                if self.list_preferences.reset(list) {
                    return self.save_list_preferences();
                }
            }
            Message::DateFormatChosen(format) => {
                if self.dates != format {
                    self.dates = format;
                    return vec![Effect::SaveDates(format)];
                }
            }
            Message::DeletionChosen(mode) => {
                if self.deletion != mode {
                    self.deletion = mode;
                    return vec![Effect::SaveDeletion(mode)];
                }
            }
            Message::VolumeStyleChosen(style) => {
                if self.volume_style != style {
                    self.volume_style = style;
                    return vec![Effect::SaveVolumeStyle(style)];
                }
            }
            Message::OutputDevice(message) => return output_device::update(self, message),
            Message::WaveformChosen(shown) => {
                if self.waveform != shown {
                    self.waveform = shown;
                    return vec![Effect::SaveWaveform(shown)];
                }
            }
            Message::QualityBoxChosen(shown) => {
                if self.quality.shown != shown {
                    self.quality.shown = shown;
                    return vec![Effect::SaveQualityBox(shown)];
                }
            }
            Message::BackUpPressed => {
                return vec![Effect::BackUp {
                    folders: self.folder_paths(),
                    playlists: self.smart_playlists().collect(),
                    at: (self.clock)(),
                }];
            }
            Message::BackupImportPressed => return vec![Effect::PickBackup],
            Message::ShareCopyPressed => {
                return vec![Effect::CopyPreferences(self.folder_paths())];
            }
            Message::ShareImportPressed => return vec![Effect::PastePreferences],
            Message::BackedUp(done) => match done {
                Ok((at, to)) => {
                    self.backup.last = Some(at);
                    self.backup.said = to.map(backup::Said::Saved);
                }
                Err(why) => {
                    self.backup.said = Some(backup::Said::Failed(backup::Kind::Backup, why));
                }
            },
            Message::PreferencesCopied(copied) => {
                self.backup.said = Some(if copied {
                    backup::Said::Copied
                } else {
                    backup::Said::Failed(backup::Kind::Share, "Couldn't copy".to_owned())
                });
            }
            Message::SettingsImported { kind, result } => match result {
                Ok(restored) => {
                    self.backup.said = Some(backup::Said::Imported(kind));
                    return self.take_up_settings(*restored);
                }
                Err(why) => self.backup.said = Some(backup::Said::Failed(kind, why)),
            },
            Message::CheckForUpdatesPressed => return vec![Effect::CheckForUpdates],
            Message::Playlists(message) => return playlists::update(self, message),
            Message::Smart(message) => return smart::update(self, message),
            Message::PlaylistChosen(id) => {
                if self.playlists.choose(id) {
                    self.mark_stale(Listing::Playlist);
                    return vec![Effect::ScrollToTop(Listing::Playlist)];
                }
            }
            Message::NewPlaylistPressed(tracks) => {
                self.playlists.prompt = Some(playlists::Prompt {
                    purpose: playlists::Purpose::Create(tracks),
                    name: String::new(),
                });
            }
            Message::RenamePlaylistPressed(id) => {
                if let Some(playlist) = self.playlists.find(id) {
                    self.playlists.prompt = Some(playlists::Prompt {
                        purpose: playlists::Purpose::Rename(id),
                        name: playlist.name.clone(),
                    });
                }
            }
            Message::DeletePlaylistConfirmed(playlist) => {
                return vec![Effect::Library(LibraryCommand::DeletePlaylist(playlist))];
            }
            Message::AddToPlaylistPressed { playlist, tracks } => {
                let tracks = self.known(tracks);
                if !tracks.is_empty() && !self.playlists.refuses(playlist) {
                    return vec![Effect::Library(LibraryCommand::AddToPlaylist {
                        playlist,
                        tracks,
                    })];
                }
            }
            Message::RemoveFromPlaylistPressed(tracks) => {
                if let Some(playlist) = self.playlists.chosen() {
                    let playlist = playlist.id;
                    if self.playlists.refuses(playlist) {
                        return Vec::new();
                    }
                    self.selection.left(Listing::Playlist, &tracks);
                    return vec![Effect::Library(LibraryCommand::RemoveFromPlaylist {
                        playlist,
                        tracks,
                    })];
                }
            }
            Message::PromptNameChanged(name) => {
                if let Some(prompt) = &mut self.playlists.prompt {
                    prompt.name = name;
                }
            }
            Message::PromptConfirmed => return self.confirm_prompt(),
            Message::PromptCancelled => self.playlists.prompt = None,
            Message::PlaylistArtworkLoaded { request_id, result } => {
                self.playlists.art_loaded(request_id, result);
            }
            Message::AlbumPressed(album) => {
                let another = self.albums.open(album);
                self.raise(Listing::Album);
                if another {
                    self.mark_stale(Listing::Album);
                    return vec![Effect::ScrollToTop(Listing::Album)];
                }
            }
            Message::AlbumClosed => {
                if self.albums.close() {
                    self.mark_stale(Listing::Album);
                }
            }
            Message::AlbumPlayPressed(album) => {
                let listed = self.album_tracks(&album);
                if let Some(&first) = listed.first() {
                    return self.play_listed(listed, first);
                }
            }
            Message::AlbumQueuePressed { album, next } => {
                let listed = self.album_tracks(&album);
                self.enqueue(listed, next);
            }
            Message::AlbumSizeChosen(size) => {
                if self.albums.preferences.size != size {
                    self.albums.preferences.size = size;
                    return self.save_album_preferences();
                }
            }
            Message::AlbumOrderChosen(order) => {
                if self.albums.preferences.order != order {
                    self.albums.preferences.order = order;
                    self.albums.mark_stale();
                    let mut effects = self.save_album_preferences();
                    effects.push(Effect::ScrollAlbumsToTop);
                    return effects;
                }
            }
            Message::AlbumCoverChosen(shown) => {
                if self.albums.preferences.cover != shown {
                    self.albums.preferences.cover = shown;
                    return self.save_album_preferences();
                }
            }
            Message::ArtistPressed(artist) => {
                let another = self.artists.open(artist);
                self.raise(Listing::Artist);
                if another {
                    self.mark_stale(Listing::Artist);
                    return vec![Effect::ScrollToTop(Listing::Artist)];
                }
            }
            Message::ArtistClosed => {
                if self.artists.close() {
                    self.mark_stale(Listing::Artist);
                }
            }
            Message::Mixes(message) => return mixes_tab::update(self, message),
            Message::Folders(message) => return folders::update(self, message),
            Message::Genres(message) => return genres::update(self, message),
            Message::ArtistPlayPressed(artist) => {
                let listed = self.artist_tracks(&artist);
                if let Some(&first) = listed.first() {
                    return self.play_listed(listed, first);
                }
            }
            Message::ArtistQueuePressed { artist, next } => {
                let listed = self.artist_tracks(&artist);
                self.enqueue(listed, next);
            }
            Message::ArtistSizeChosen(size) => {
                if self.artists.preferences.size != size {
                    self.artists.preferences.size = size;
                    return self.save_artist_preferences();
                }
            }
            Message::ArtistOrderChosen(order) => {
                if self.artists.preferences.order != order {
                    self.artists.preferences.order = order;
                    self.artists.mark_stale();
                    self.genres.mark_stale();
                    let mut effects = self.save_artist_preferences();
                    effects.push(Effect::ScrollArtistsToTop);
                    effects.push(Effect::ScrollGenresToTop);
                    return effects;
                }
            }
            Message::ArtistCreditsChosen(credits) => {
                if self.artists.preferences.credits != credits {
                    self.artists.preferences.credits = credits;
                    return self.artist_credits_changed();
                }
            }
            Message::ArtistAlbumArtistsChosen(counted) => {
                if self.artists.preferences.album_artists != counted {
                    self.artists.preferences.album_artists = counted;
                    return self.artist_credits_changed();
                }
            }
            Message::ArtistSongOrderChosen(order) => {
                if self.artists.preferences.songs != order {
                    self.artists.preferences.songs = order;
                    self.mark_stale(Listing::Artist);
                    self.mark_stale(Listing::Genre);
                    let mut effects = self.save_artist_preferences();
                    effects.push(Effect::ScrollToTop(Listing::Artist));
                    effects.push(Effect::ScrollToTop(Listing::Genre));
                    return effects;
                }
            }
            Message::ArtistCoverChosen(shown) => {
                if self.artists.preferences.cover != shown {
                    self.artists.preferences.cover = shown;
                    return self.save_artist_preferences();
                }
            }
            Message::LyricsLoaded { request_id, result } => {
                self.lyrics.loaded(request_id, result);
            }
            Message::StatsPeriodChosen(period) => self.stats.choose(period),
            Message::StatsTrackPressed(track_id) => {
                let listed = self.stats.report().map_or_else(Vec::new, |report| {
                    report
                        .top_tracks
                        .iter()
                        .filter_map(|entry| entry.track_id)
                        .collect()
                });
                return self.play_listed(listed, track_id);
            }
            Message::ExportListensPressed => {
                let Some(directory) = crate::platform::export_dir() else {
                    self.stats.exported = Some(Err("there is no folder to export to".to_owned()));
                    return Vec::new();
                };
                let day = (self.clock)().local().format("%Y-%m-%d");
                let path = directory.join(format!("618player-listening-history-{day}.csv"));
                return vec![Effect::Library(LibraryCommand::ExportListens(path))];
            }
            Message::ShowTrackInFolderPressed(track_id) => {
                if let Some(&position) = self.track_positions.get(&track_id) {
                    return vec![Effect::ShowInFolder(self.tracks[position].path.clone())];
                }
            }
            Message::ShowAlbumInFolderPressed(album) => {
                if let Some(folder) = self.album_folder(&album) {
                    return vec![Effect::ShowInFolder(folder)];
                }
            }
            Message::DeleteFilesPressed(tracks) => {
                let files: Vec<deletion::File> = tracks
                    .into_iter()
                    .filter_map(|id| self.playable(id))
                    .map(|position| {
                        let track = &self.tracks[position];
                        deletion::File {
                            track: track.id,
                            path: track.path.clone(),
                            title: track.title.clone(),
                        }
                    })
                    .collect();
                if !files.is_empty() {
                    return vec![Effect::DeleteFiles {
                        files,
                        mode: self.deletion,
                    }];
                }
            }
            Message::DeletionStarted(tracks) => self.deleting.extend(tracks),
            Message::DeletionEnded(tracks) => {
                for track in &tracks {
                    self.deleting.remove(track);
                }
            }
            Message::FilesDeleted(tracks) => return self.files_deleted(&tracks),
            Message::Selection(message) => return selection::update(self, message),
            Message::Duplicates(message) => return duplicates::update(self, message),
            Message::Sync(message) => return sync::update(self, message),
            Message::Opinions(message) => return opinions::update(self, message),
            Message::LyricsLookup(message) => return lyrics_lookup::update(self, message),
            Message::LyricFinder(message) => return lyric_finder::update(self, message),
            Message::TagEditor(message) => return tag_editor::update(self, message),
            Message::Leaving(message) => return leaving::update(self, message),
            Message::Mini(message) => return mini::update(self, message),
            Message::MusicBrainz(message) => return musicbrainz::update(self, message),
            Message::TagSaves(message) => return tag_saves::update(self, message),
            Message::Links(message) => return links::update(self, message),
            // The session is given out by `update`, which also waits for
            // the room to be left.
            Message::Closing => return self.room.close(),
            Message::SleepTimer(message) => return sleep_timer::update(self, message),
            Message::Friends(message) => return friends::update(self, message),
            Message::Leveling(message) => return leveling::update(self, message),
            Message::CrossfadeChosen(seconds) => return crossfade::choose(self, seconds),
            Message::Interruption(message) => return interruption::update(self, message),
            Message::RoomShade(message) => return room_shade::update(self, message),
            Message::Access(message) => return access::update(self, message),
        }

        Vec::new()
    }

    /// Has `change` set the equalizer: the player is told the curve when
    /// it is another, and what changed is kept for the next launch, at once
    /// (`settled`) or when the move it is part of ends.
    fn tune(
        &mut self,
        settled: bool,
        change: impl FnOnce(&mut equalizer::State) -> bool,
    ) -> Vec<Effect> {
        let before = self.equalizer.curve();
        change(&mut self.equalizer);
        let curve = self.equalizer.curve();
        let mut effects = Vec::new();
        if curve != before {
            effects.push(Effect::Player(audio::Command::Equalizer(curve)));
        }
        if settled {
            effects.extend(self.save_equalizer());
        }
        effects
    }

    /// The equalizer, to be saved when it changed since it last was.
    fn save_equalizer(&mut self) -> Option<Effect> {
        self.equalizer
            .take_unsaved()
            .then(|| Effect::SaveEqualizer(self.equalizer.clone()))
    }

    /// How the lists are drawn changed: it is kept for the next launch.
    fn save_list_preferences(&self) -> Vec<Effect> {
        vec![Effect::SaveListPreferences(self.list_preferences.clone())]
    }

    /// How the Albums tab is shown changed: it is kept for the next launch.
    fn save_album_preferences(&self) -> Vec<Effect> {
        vec![Effect::SaveAlbumPreferences(self.albums.preferences)]
    }

    /// How the Artists tab is shown changed: it is kept for the next
    /// launch.
    fn save_artist_preferences(&self) -> Vec<Effect> {
        vec![Effect::SaveArtistPreferences(self.artists.preferences)]
    }

    /// Who the tracks are read as crediting changed: the artists are made
    /// again, and the open one's songs with them.
    fn artist_credits_changed(&mut self) -> Vec<Effect> {
        self.artists.tracks_changed();
        self.mark_stale(Listing::Artist);
        let mut effects = self.save_artist_preferences();
        effects.push(Effect::ScrollArtistsToTop);
        effects
    }

    /// Rearranges the workspace: what changed of it is kept and shown.
    fn arrange(&mut self, message: tabs::Message) -> Vec<Effect> {
        let zoomed = self.tabs.zoomed();
        let mut effects = Vec::new();
        if self.tabs.update(message).persist {
            effects.push(Effect::SaveWorkspace(tab_store::text(&self.tabs)));
        }
        if self.tabs.zoomed() != zoomed {
            effects.push(Effect::ZoomPane(self.tabs.zoomed()));
        }
        folders::tabs_changed(self);
        effects
    }

    /// The action the next keystroke is for, while the page that asked for
    /// it shows: one left behind must not keep the keys from working.
    fn rebinding(&self) -> Option<keybinds::Action> {
        self.rebinding.filter(|_| {
            self.settings_category == settings_tab::Category::Keybinds
                && self.tabs.shows(tabs::Kind::Settings)
        })
    }

    /// The paths of the folders the library is made of.
    fn folder_paths(&self) -> Vec<PathBuf> {
        self.folders.iter().map(|folder| folder.path.clone()).collect()
    }

    /// Takes up the settings a backup or shared preferences wrote, as a
    /// launch would, and adds the folders of theirs the library lacks.
    fn take_up_settings(&mut self, restored: backup::Restored) -> Vec<Effect> {
        let backup::Restored {
            theme,
            status,
            list_preferences,
            dates,
            deletion,
            volume_style,
            mini,
            waveform,
            quality_box,
            equalizer,
            leveling,
            crossfade,
            listen_percent,
            albums,
            artists,
            keybinds,
            tabs,
            folders,
            playlists,
        } = restored;
        let mut effects = Vec::new();
        // Its file is written already; the store draws the app in it.
        self.theme = theme.id;
        self.adaptive_theme = theme.adaptive;
        effects.extend(status::update(self, status::Message::DiscordChosen(status.discord)));
        effects.extend(status::update(self, status::Message::VrchatChosen(status.vrchat)));
        self.list_preferences = list_preferences;
        self.dates = dates;
        self.deletion = deletion;
        self.volume_style = volume_style;
        self.mini.preferences = mini;
        // The mini player's window reads them as it opens.
        self.mini.gives_way();
        self.crossfade = crossfade;
        self.waveform = waveform;
        self.quality.shown = quality_box;
        self.keybinds = keybinds;
        self.playback.set_listen_percent(listen_percent);
        effects.extend(leveling::choose(self, leveling));
        self.albums.preferences = albums;
        self.albums.mark_stale();
        self.artists.preferences = artists;
        self.artists.tracks_changed();
        self.genres.mark_stale();
        if let Some(tabs) = tabs {
            self.tabs = match Layout::current() {
                Layout::Mobile => tabs.stacked(),
                Layout::Desktop => tabs,
            };
        }
        self.mark_all_stale();
        self.equalizer_notice = None;
        effects.extend(self.tune(false, move |state| {
            *state = equalizer;
            true
        }));
        for folder in folders {
            if !self.folders.iter().any(|known| known.path == folder) {
                effects.push(Effect::Library(LibraryCommand::AddFolder(folder)));
            }
        }
        // One that is here already is not made twice, and none takes the
        // place of another of its name.
        let here: Vec<_> = self.smart_playlists().collect();
        for playlist in playlists.into_iter().filter(|playlist| !here.contains(playlist)) {
            let backup::SmartPlaylist { name, smart } = playlist;
            effects.push(Effect::Library(LibraryCommand::CreateSmartPlaylist { name, smart }));
        }
        effects
    }

    /// The playlists that fill themselves, as a backup holds them.
    fn smart_playlists(&self) -> impl Iterator<Item = backup::SmartPlaylist> {
        self.playlists.list().iter().filter_map(|playlist| {
            Some(backup::SmartPlaylist {
                name: playlist.name.clone(),
                smart: playlist.smart.clone()?,
            })
        })
    }

    /// `listed` plays, in its order, up next (`next`) or after everything
    /// queued.
    fn enqueue(&mut self, listed: Vec<i64>, next: bool) {
        if next {
            self.queue.play_next(listed);
        } else {
            for track_id in listed {
                self.queue.add(track_id);
            }
        }
    }

    /// What the user chose of the theme, as it is kept.
    fn theme_choice(&self) -> crate::theme::Choice {
        crate::theme::Choice {
            id: self.theme,
            adaptive: self.adaptive_theme,
        }
    }

    /// The model at start: the workspace's tabs and the session as they
    /// were saved.
    fn restored() -> Self {
        let theme = crate::theme::saved();
        let mut model = Self {
            theme: theme.id,
            adaptive_theme: theme.adaptive,
            status: status::State::restored(),
            mornye: mornye::State::restored(),
            lyrics_lookup: lyrics_lookup::State::restored(),
            room: room::State::restored(),
            friends: friends::State::restored(),
            list_preferences: lists::saved(),
            dates: dates::saved(),
            deletion: deletion::saved(),
            volume_style: volume_style::saved(),
            mini: mini::State::restored(),
            crossfade: crossfade::saved(),
            sync: sync::State::restored(),
            output_device: output_device::State::restored(),
            waveform: waveform::saved(),
            quality: quality::State::restored(quality::saved()),
            keybinds: keybinds::saved(),
            backup: backup::Status {
                last: backup::last_backup(),
                said: None,
            },
            equalizer: equalizer::saved(),
            ..Self::default()
        };
        model.playback.set_listen_percent(listening::saved());
        model.playback.leveling.restore(leveling::saved());
        model.albums.preferences = albums::saved();
        model.artists.preferences = artists::saved();
        match tab_store::load() {
            Ok(Some(tabs)) => model.tabs = tabs,
            Ok(None) => {}
            Err(error) => eprintln!("Workspace restore failed: {error}"),
        }
        if Layout::current() == Layout::Mobile {
            model.tabs = std::mem::take(&mut model.tabs).stacked();
        }
        // Shuffles differ from one run to the next.
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |since| since.as_nanos() as u64);
        match session::load() {
            Ok(Some(session)) => model.restore(session, seed),
            Ok(None) => model.queue = queue::State::seeded(seed),
            Err(error) => {
                eprintln!("Session restore failed: {error}");
                model.queue = queue::State::seeded(seed);
            }
        }
        model.saved = model.unsaved();
        model
    }

    /// Takes up a saved session. Its current track is loaded once the
    /// library has told what it knows ([`Self::set_tracks`]).
    fn restore(&mut self, session: session::Session, seed: u64) {
        self.playback.set_volume(session.volume);
        self.queue = queue::State::restored(
            session.order,
            session.unshuffled,
            session.current,
            session.repeat,
            seed,
        );
        self.resume_at = self.queue.current().map(|_| session.position_ms);
        self.saved = self.unsaved();
    }

    /// The session as it would be saved now.
    fn session(&self) -> session::Session {
        let ids = |entries: &[queue::Entry]| entries.iter().map(|entry| entry.track_id).collect();
        session::Session {
            volume: self.playback.volume(),
            repeat: self.queue.repeat(),
            order: ids(self.queue.entries()),
            unshuffled: self.queue.unshuffled().map(ids),
            current: self.queue.current_index(),
            position_ms: self.unsaved().position_ms,
        }
    }

    fn unsaved(&self) -> Saved {
        Saved {
            queue_revision: self.queue.revision(),
            volume: self.playback.volume(),
            // Until the track is loaded where the last run left it, that
            // is still where it is.
            position_ms: self
                .resume_at
                .unwrap_or_else(|| self.playback.position_ms()),
            playing: self.playback.transport() == playback::Transport::Playing,
        }
    }

    /// Gives the session out to be saved when it differs from the saved
    /// one by more than a position that is under way: the queue, the
    /// current track, shuffle, repeat or the volume changed, playback
    /// halted somewhere else, or moved [`POSITION_SAVE_STEP_MS`] on.
    /// `closing` saves whatever differs, and waits for it.
    fn save_session(&mut self, closing: bool) -> Option<Effect> {
        let now = self.unsaved();
        let halted = self.saved.playing && !now.playing;
        let moved = now.position_ms.abs_diff(self.saved.position_ms);
        let due = now.queue_revision != self.saved.queue_revision
            || now.volume != self.saved.volume
            || moved >= POSITION_SAVE_STEP_MS
            || (halted && moved > 0);
        self.saved.playing = now.playing;
        if closing {
            self.saved = now;
            return Some(Effect::FlushSession(self.session()));
        }
        due.then(|| {
            self.saved = now;
            Effect::SaveSession(self.session())
        })
    }

    /// Hands the library what the player has had heard, stamped with when
    /// each listen started, and counts the plays among it here too.
    fn record_listens(&mut self) -> Vec<Effect> {
        let heard = self.playback.take_heard();
        if heard.is_empty() {
            return Vec::new();
        }
        let now = (self.clock)();
        let mut counted = false;
        // The stats are worked out again for a play or an end, not for
        // every word of a listen under way.
        let mut told = false;
        let mut effects = Vec::with_capacity(heard.len());
        for heard in heard {
            let started = *self
                .listens
                .entry(heard.serial)
                .or_insert_with(|| now.earlier(heard.heard_ms));
            if heard.end.is_some() {
                self.listens.remove(&heard.serial);
            }
            told |= heard.counts_now || heard.end.is_some();
            if heard.counts_now {
                counted = true;
                if let Some(&position) = self.track_positions.get(&heard.track_id) {
                    let track = &mut self.tracks[position];
                    track.play_count = track.play_count.saturating_add(1);
                    track.last_played_ms = track.last_played_ms.max(Some(started.utc_ms));
                }
            }
            effects.push(Effect::Library(LibraryCommand::RecordListen(Listen {
                track_id: heard.track_id,
                started,
                heard_ms: heard.heard_ms,
                counted: heard.counted,
                end: heard.end,
            })));
        }
        if counted {
            self.plays_changed();
        }
        if told {
            self.stats.stale();
        }
        effects
    }

    /// Gives Mornye's downloads that ended the library's tracks they
    /// became, and asks Mornye how far its downloads are while its tab
    /// shows or something that played in a room is had from it.
    fn sync_mornye(&mut self) -> Option<Effect> {
        self.mornye.match_tracks(&self.tracks);
        room::getting::follow(self);
        self.mornye.watch(self.on_screen(tabs::Kind::Mornye) || room::getting(self))
    }

    /// Asks the library for the Stats tab's stats while it shows and they
    /// are not up to date.
    fn sync_stats(&mut self) -> Option<Effect> {
        if !self.tabs.shows(tabs::Kind::Stats) {
            // Shown again, it asks for what the library failed at.
            self.stats.asking.again();
            return None;
        }
        let today = (self.clock)().local().date();
        self.stats
            .ask(today)
            .map(|period| Effect::Library(LibraryCommand::Stats(period)))
    }

    /// Asks the library for its duplicates while the Duplicates tab shows
    /// and those it shows are behind.
    fn sync_duplicates(&mut self) -> Option<Effect> {
        if !self.tabs.shows(tabs::Kind::Duplicates) {
            // Shown again, it asks for what the library failed at.
            self.duplicates.asking.again();
            return None;
        }
        self.duplicates
            .ask()
            .then_some(Effect::Library(LibraryCommand::FindDuplicates))
    }

    /// The naming prompt's name, when it has one, makes the playlist or
    /// renames it, and the prompt goes.
    fn confirm_prompt(&mut self) -> Vec<Effect> {
        let Some(prompt) = self.playlists.prompt.take() else {
            return Vec::new();
        };
        let name = prompt.name.trim().to_owned();
        if name.is_empty() {
            self.playlists.prompt = Some(prompt);
            return Vec::new();
        }
        let command = match prompt.purpose {
            playlists::Purpose::Create(tracks) => LibraryCommand::CreatePlaylist { name, tracks },
            playlists::Purpose::Rename(playlist) => {
                LibraryCommand::RenamePlaylist { playlist, name }
            }
        };
        vec![Effect::Library(command)]
    }

    /// Has the Playlists tab's artwork be of the first track of its
    /// playlist that is there.
    fn sync_playlist_artwork(&mut self) -> Option<Effect> {
        let first = self
            .playlists
            .chosen()
            .and_then(|playlist| playlist.tracks.iter().find_map(|&id| self.playable(id)))
            .map(|position| self.tracks[position].path.clone());
        self.playlists
            .show_art(first.as_deref())
            .map(Effect::LoadPlaylistArtwork)
    }

    /// Has the lyrics be of the current track.
    fn sync_lyrics(&mut self) -> Option<Effect> {
        let path = self.current_track().map(|track| track.path.clone());
        self.lyrics.show(path.as_deref()).map(Effect::LoadLyrics)
    }

    /// What the Playlists tab's header tells of its playlist.
    fn playlist_summary(&self) -> Option<playlists::Summary> {
        self.playlists.chosen().map(|playlist| {
            playlists::Summary::of(playlist, |id| {
                self.track_positions
                    .get(&id)
                    .map(|&position| &self.tracks[position])
            })
        })
    }

    /// Takes what the room's link tells. A friend whom the user wants let in
    /// is, and nobody is called to answer for that.
    fn hear_room(&mut self, event: crate::platform::room::Event) -> Vec<Effect> {
        let friend = friends::lets_in(self, &event);
        let mut effects = friends::sees_gone(self, &event);
        let (before, gave) = (self.room.stage(), self.room.is_given_away());
        effects.extend(self.room.update(room::Message::Linked(event)));
        if self.room.stage() != before {
            // What the notification asked was of the guest, or the host.
            self.room_shade.forgets();
        }
        let hosted = before == room::Stage::Hosting;
        if hosted && self.room.stage() == room::Stage::Guest {
            let playing = self.playback.transport() == playback::Transport::Playing;
            // One who only lost the room asked for no sound.
            self.room.tune_in_after(playing, gave && self.interruption.lets_sound());
        }
        friends::recognise(self);
        let waits = |peer: &u64| self.room.asking().iter().any(|person| person.id == *peer);
        if let Some(peer) = friend.filter(waits) {
            effects.retain(|effect| *effect != Effect::Chime(audio::Chime::JoinRequest));
            effects.extend(self.room.let_in(peer));
        }
        effects
    }

    /// Has a player that hosted the room hear it, now that its own song is
    /// over.
    fn tune_in(&mut self) -> Vec<Effect> {
        match self.room.tunes_in() {
            true => self.room.update(room::Message::ListenPressed),
            false => Vec::new(),
        }
    }

    /// The engine plays one thing: the user's own track or, for a guest
    /// that listens to its room, the room's. A track of the user's that is
    /// started takes the engine from the room, which is listened to no
    /// more; a room that begins to be listened to (it was not `tuned`
    /// before) pauses the user's own track where it is, whether what plays
    /// there can be heard yet or not; and when the room gives the engine
    /// up (it was `held` and no longer is), the user's own track is loaded
    /// again where it was, paused.
    fn share_engine(&mut self, held: bool, tuned: bool, effects: &mut Vec<Effect>) {
        let loads = |wanted: fn(&audio::Command) -> bool| {
            let wanted = |effect: &Effect| matches!(effect, Effect::Player(command) if wanted(command));
            effects.iter().any(wanted)
        };
        let own = loads(|command| {
            matches!(command, audio::Command::Load { .. } | audio::Command::Cue { .. })
        });
        let rooms = loads(|command| matches!(command, audio::Command::Stream { .. }));
        let playing = self.playback.transport() == playback::Transport::Playing;
        if own {
            self.room.tune_out();
        } else if rooms {
            if playing {
                // The engine drops it for the room's track.
                let _ = self.playback.toggle();
            }
        } else if !tuned && self.room.tuned() {
            if playing {
                effects.extend(self.playback.toggle().map(Effect::Player));
            }
        } else if held && !self.room.holds_engine() {
            let own = self
                .current_position()
                .filter(|_| self.playback.transport() != playback::Transport::Stopped);
            let back = match own {
                Some(position) => {
                    let at = self.playback.position_ms();
                    self.playback.cue(&self.tracks[position], at)
                }
                None => audio::Command::Stop,
            };
            effects.push(Effect::Player(back));
        }
    }

    /// Has the player hold, behind the loaded track, the one the queue
    /// says comes next, or nothing when none does or nothing is loaded.
    fn sync_queued(&mut self) -> Option<Effect> {
        // Behind the last song of its own comes the room.
        let loaded = self.playback.transport() != playback::Transport::Stopped && !self.room.tunes_in();
        let upcoming = loaded
            .then(|| self.queue.upcoming(|id| self.can_play(id)))
            .flatten()
            .map(|index| self.queue.entries()[index]);
        let command = match upcoming {
            Some(entry) => {
                let track = &self.tracks[self.track_positions[&entry.track_id]];
                let fade = crossfade::over_end(self, track);
                if self.playback.queued() == Some((entry.key, track.path.as_path()))
                    && self.playback.queued_fade() == Some(fade)
                {
                    return None;
                }
                self.playback.queue(track, entry.key, fade)
            }
            None => self.playback.unqueue(),
        };
        command.map(Effect::Player)
    }

    fn set_tracks(&mut self, tracks: Vec<Track>) -> Vec<Effect> {
        self.tracks = tracks;
        self.track_positions = self
            .tracks
            .iter()
            .enumerate()
            .map(|(position, track)| (track.id, position))
            .collect();
        self.tracks_changed();

        // The track the last run ended on, loaded where it was and paused.
        if let Some(position_ms) = self.resume_at.take() {
            return self.cue_current(position_ms);
        }
        self.reconcile_current_track()
    }

    /// Loads the queue's current track where it is to go on, paused.
    fn cue_current(&mut self, position_ms: u64) -> Vec<Effect> {
        let Some(position) = self.current_position() else {
            return Vec::new();
        };
        let track = &self.tracks[position];
        let artwork = self.playback.select(track);
        let cue = self.playback.cue(track, position_ms);
        artwork
            .map(Effect::LoadArtwork)
            .into_iter()
            .chain([Effect::Player(cue)])
            .collect()
    }

    /// Takes tracks that are new or differ from what the library told
    /// before: moved, changed, back or gone absent.
    fn merge_tracks(&mut self, tracks: Vec<Track>) -> Vec<Effect> {
        for track in tracks {
            match self.track_positions.get(&track.id) {
                Some(&position) => self.take_track(position, track),
                None => {
                    self.track_positions.insert(track.id, self.tracks.len());
                    self.tracks.push(track);
                }
            }
        }
        self.tracks_changed();
        self.reconcile_current_track()
    }

    /// Puts `track`, as the library has it now, in place of the one at
    /// `position`.
    fn take_track(&mut self, position: usize, mut track: Track) {
        // Counts only grow: a change told before a listen reached the
        // library does not take it back.
        let known = &self.tracks[position];
        if known.play_count > track.play_count {
            track.play_count = known.play_count;
        }
        if known.last_played_ms > track.last_played_ms {
            track.last_played_ms = known.last_played_ms;
        }
        // Nor does it take back what was said of the track since.
        let latest = track.opinion.latest(self.tracks[position].opinion);
        if latest != track.opinion {
            track.opinion = latest;
        }
        self.tracks[position] = track;
    }

    /// The track of this id, whether its file is there or not.
    fn track(&self, track_id: i64) -> Option<&Track> {
        self.track_positions
            .get(&track_id)
            .map(|&position| &self.tracks[position])
    }

    /// Where the track of this id is in `tracks`, when its file is there.
    fn playable(&self, track_id: i64) -> Option<usize> {
        self.track_positions
            .get(&track_id)
            .copied()
            .filter(|&position| self.tracks[position].present)
    }

    /// Whether the track may be played next: its file is there, and is not
    /// about to go.
    fn can_play(&self, track_id: i64) -> bool {
        self.playable(track_id).is_some() && !self.deleting.contains(&track_id)
    }

    /// Follows the current track through a change of the library: its
    /// artwork is read again when it differs, and a track that is gone
    /// is left for the next one when it was playing, else dropped by the
    /// player. It keeps its place in the queue either way.
    fn reconcile_current_track(&mut self) -> Vec<Effect> {
        if self.queue.current().is_none() || self.current_position().is_some() {
            return self.show_current();
        }
        match self.playback.transport() {
            playback::Transport::Playing => self.play_following_or_stop(),
            playback::Transport::Paused => vec![Effect::Player(self.playback.stop())],
            playback::Transport::Stopped => Vec::new(),
        }
    }

    /// Has the playback bar show the queue's current track: its artwork
    /// is read when it is another's.
    fn show_current(&mut self) -> Vec<Effect> {
        let Some(position) = self.current_position() else {
            return Vec::new();
        };
        self.playback
            .select(&self.tracks[position])
            .map(Effect::LoadArtwork)
            .into_iter()
            .collect()
    }

    /// Starts the queue's current track, which can be played.
    fn play_current(&mut self) -> Vec<Effect> {
        let Some(position) = self.current_position() else {
            return Vec::new();
        };
        let track = &self.tracks[position];
        let artwork = self.playback.select(track);
        let load = self.playback.play(track);
        artwork
            .map(Effect::LoadArtwork)
            .into_iter()
            .chain([Effect::Player(load)])
            .collect()
    }

    /// Starts the queue's current track, or the next after it that can be
    /// played; with none, nothing.
    fn play_from_current(&mut self) -> Vec<Effect> {
        if self.current_position().is_none() {
            let Some(index) = self.queue.following(|id| self.can_play(id)) else {
                return Vec::new();
            };
            self.queue.go_to(index);
        }
        self.play_current()
    }

    /// Moves on from a track that cannot be played to the next that can;
    /// after the last, playback stops.
    fn play_following_or_stop(&mut self) -> Vec<Effect> {
        match self.queue.following(|id| self.can_play(id)) {
            Some(index) => {
                self.queue.go_to(index);
                self.play_current()
            }
            None => vec![Effect::Player(self.playback.stop())],
        }
    }

    /// The current entry was taken out of the queue, which made the one
    /// behind it current: that one plays on when the removed one was
    /// playing, and otherwise waits to be played.
    fn leave_removed_track(&mut self) -> Vec<Effect> {
        if self.queue.current().is_none() {
            return vec![Effect::Player(self.playback.clear())];
        }
        if self.playback.transport() == playback::Transport::Playing {
            let effects = self.play_from_current();
            if !effects.is_empty() {
                return effects;
            }
        }
        let stop = Effect::Player(self.playback.stop());
        std::iter::once(stop).chain(self.show_current()).collect()
    }

    /// The files of the tracks were deleted: the tracks go absent at once,
    /// out of every list and every selection, before the library notices,
    /// and when one of them was playing the next one plays, or playback
    /// stops after the last.
    fn files_deleted(&mut self, tracks: &[i64]) -> Vec<Effect> {
        let mut any = false;
        for &track_id in tracks {
            if let Some(position) = self.playable(track_id) {
                self.tracks[position].present = false;
                any = true;
            }
        }
        if !any {
            return Vec::new();
        }
        for listing in Listing::ALL {
            self.selection.left(listing, tracks);
        }
        self.tracks_changed();
        self.reconcile_current_track()
    }

    /// Those of `tracks` the library knows.
    fn known(&self, mut tracks: Vec<i64>) -> Vec<i64> {
        tracks.retain(|id| self.track_positions.contains_key(id));
        tracks
    }

    /// The ids of the tracks of `listing`, as it is shown now. One that
    /// is behind is sorted first: a press reads it whether its tab shows
    /// or not.
    fn listed_tracks(&mut self, listing: Listing) -> Vec<i64> {
        self.sync_listing(listing);
        self.rows(listing)
            .iter()
            .map(|&position| self.tracks[position].id)
            .collect()
    }

    /// The track of `track_id` plays, with `listed` as the queue.
    fn play_listed(&mut self, mut listed: Vec<i64>, track_id: i64) -> Vec<Effect> {
        if self.playable(track_id).is_none() {
            return Vec::new();
        }
        let start = listed
            .iter()
            .position(|&id| id == track_id)
            .unwrap_or_else(|| {
                // Pressed as the list changed under it.
                listed.insert(0, track_id);
                0
            });
        self.playback_failures = 0;
        self.queue.replace(listed, start);
        self.play_current()
    }

    /// Where the queue's current track is in `tracks`, when its file is
    /// there.
    fn current_position(&self) -> Option<usize> {
        self.queue
            .current()
            .and_then(|entry| self.playable(entry.track_id))
    }

    pub(crate) fn current_track(&self) -> Option<&Track> {
        self.current_position()
            .map(|position| &self.tracks[position])
    }

    /// Where in `tracks` the rows of `listing` are: none while it is
    /// behind and does not show.
    fn rows(&self, listing: Listing) -> &[usize] {
        &self.listed[listing.index()]
    }

    /// How many rows the list of `listing` has over those of its tracks:
    /// the folders in the one the Folders tab shows.
    fn rows_above(&self, listing: Listing) -> usize {
        match listing {
            Listing::Folder => self.folder_tab.shown(),
            _ => 0,
        }
    }

    /// The track shown in row `row` of `listing`; none in a folder's row.
    fn listed_track(&self, listing: Listing, row: usize) -> Option<&Track> {
        self.rows(listing)
            .get(row.checked_sub(self.rows_above(listing))?)
            .map(|&position| &self.tracks[position])
    }

    /// The order `listing` is in: the library's is the user's choice; a
    /// playlist is in its own (none).
    fn sort_of(&self, listing: Listing) -> Option<(SortColumn, SortDirection)> {
        match listing {
            Listing::Library | Listing::Request => Some((self.sort_column, self.sort_direction)),
            Listing::RecentlyAdded => Some((SortColumn::Added, SortDirection::Descending)),
            Listing::MostPlayed => Some((SortColumn::Plays, SortDirection::Descending)),
            Listing::Folder => None,
            Listing::Playlist
            | Listing::Album
            | Listing::Artist
            | Listing::Mix
            | Listing::Genre => None,
        }
    }

    /// The entry at place `index` of the queue and its track, when the
    /// library knows it; `true` for the current entry.
    fn queued_track(&self, index: usize) -> Option<(queue::Entry, Option<&Track>, bool)> {
        let entry = *self.queue.entries().get(index)?;
        let track = self
            .track_positions
            .get(&entry.track_id)
            .map(|&position| &self.tracks[position]);
        Some((entry, track, self.queue.current_index() == Some(index)))
    }

    /// The tracks differ from what every listing and the catalog were
    /// made of.
    fn tracks_changed(&mut self) {
        self.mark_all_stale();
        self.catalog = Catalog::default();
        self.stale_catalog = true;
        self.albums.tracks_changed();
        self.artists.tracks_changed();
        self.folder_tab.library_changed();
        self.genres.tracks_changed();
        self.playlists.tracks_changed();
        self.retagged = false;
    }

    fn mark_all_stale(&mut self) {
        for listing in Listing::ALL {
            self.mark_stale(listing);
        }
    }

    /// Has every list be of what `query` finds, from its top.
    fn search(&mut self, query: String) -> Vec<Effect> {
        if self.search_query == query {
            return Vec::new();
        }
        self.search_query = query;
        self.mark_searched_stale();
        Listing::ALL
            .map(Effect::ScrollToTop)
            .into_iter()
            .chain([
                Effect::ScrollAlbumsToTop,
                Effect::ScrollArtistsToTop,
                Effect::ScrollGenresToTop,
            ])
            .collect()
    }

    /// What the list of `listing` is searched for: nothing in the mini
    /// player, whose list is the whole library, as the search is out of its
    /// user's sight.
    fn searched(&self, listing: Listing) -> &str {
        if listing == Listing::Library && self.mini.shows() { "" } else { &self.search_query }
    }

    /// Everything the search goes through is behind.
    fn mark_searched_stale(&mut self) {
        self.mark_all_stale();
        self.albums.mark_stale();
        self.artists.mark_stale();
        self.genres.mark_stale();
    }

    /// Tracks were listened to: what is listed by that is behind, and all
    /// that is searched when the search asks for it.
    fn plays_changed(&mut self) {
        self.mark_stale(Listing::MostPlayed);
        self.fields_changed(&[Field::Plays, Field::LastPlayed]);
    }

    /// Something of `fields` changed: all that is searched is behind when
    /// the search asks for it, and the playlists that fill themselves by
    /// it.
    fn fields_changed(&mut self, fields: &[Field]) {
        if crate::library::Search::of(&self.search_query).follows(fields) {
            self.mark_searched_stale();
        }
        self.playlists.fields_changed(fields);
    }

    /// Whether a search finds others as the days go by.
    fn search_follows_the_day(&self) -> bool {
        [self.search_query.as_str(), self.room.pick_query()]
            .into_iter()
            .any(|typed| crate::library::Search::of(typed).follows_the_day())
    }

    /// The rows of `listing` are behind. They go, so that none of them
    /// can name a place `tracks` no longer has.
    fn mark_stale(&mut self, listing: Listing) {
        self.stale[listing.index()] = true;
        self.listed[listing.index()] = Vec::new();
    }

    /// Has the open page of `listing` in front of the others over the
    /// window. A mix and a genre are opened from their tabs alone, under
    /// any other, and need no raising.
    fn raise(&mut self, listing: Listing) {
        self.mini.gives_way();
        if let Some(front) = selection::over_the_window(self).filter(|&front| front != listing) {
            self.layers[listing.index()] = self.layers[front.index()] + 1;
        }
    }

    /// Whether the user sees the tab of `kind`: what works on the network for
    /// it alone rests behind the mini player.
    fn on_screen(&self, kind: tabs::Kind) -> bool {
        !self.mini.shows() && self.tabs.shows(kind)
    }

    /// Whether the list of `listing` is there to be read: the library's
    /// stays while its tab is hidden, on the desktop and on a phone; the
    /// others are made when their tab shows.
    fn lists(&self, listing: Listing) -> bool {
        match listing {
            Listing::Library => true,
            Listing::RecentlyAdded => self.tabs.shows(tabs::Kind::RecentlyAdded),
            Listing::MostPlayed => self.tabs.shows(tabs::Kind::MostPlayed),
            Listing::Playlist => self.tabs.shows(tabs::Kind::Playlists),
            Listing::Album => self.albums.opened().is_some(),
            Listing::Artist => self.artists.opened().is_some(),
            Listing::Mix => self.mixes.opened().is_some(),
            Listing::Folder => self.tabs.shows(tabs::Kind::Folders),
            Listing::Genre => self.genres.opened().is_some(),
            Listing::Request => self.room.picking() == Some(room::Picking::Song),
        }
    }

    /// Sorts the listings that are behind and whose list is there. The
    /// rest wait for their tab, or for a press ([`Self::listed_tracks`]).
    fn sync_listings(&mut self) {
        for listing in Listing::ALL {
            if self.lists(listing) {
                self.sync_listing(listing);
            }
        }
    }

    /// Sorts `listing` if it is behind.
    fn sync_listing(&mut self, listing: Listing) {
        if self.stale[listing.index()] {
            self.rebuild_listing(listing);
        }
    }

    /// Works the catalog out when it is behind and read: by Settings,
    /// while it shows what the library holds, and by the albums.
    fn sync_catalog(&mut self) {
        let counted = self.settings_category == settings_tab::Category::Library
            && self.tabs.shows(tabs::Kind::Settings);
        if self.stale_catalog && (counted || self.reads_albums()) {
            self.catalog = Catalog::of(&self.tracks);
            self.stale_catalog = false;
        }
    }

    /// Whether the catalog's albums are read: the Albums tab shows them,
    /// or one of them is open.
    fn reads_albums(&self) -> bool {
        self.tabs.shows(tabs::Kind::Albums) || self.albums.opened().is_some()
    }

    /// Makes the Albums tab's tiles when they are behind and it shows, and
    /// works out again what the open album tells of itself when that is
    /// behind; an album the library no longer has closes. After
    /// [`Self::sync_catalog`], which they are made of.
    fn sync_albums(&mut self) {
        let (tracks, positions) = (&self.tracks, &self.track_positions);
        let track = |id: i64| positions.get(&id).map(|&position| &tracks[position]);
        let closed = self.albums.needs_summary() && self.albums.summarize(&self.catalog, track);
        if self.albums.is_stale() && self.tabs.shows(tabs::Kind::Albums) {
            self.albums.list(&self.catalog, track, &self.search_query);
        }
        if closed {
            self.mark_stale(Listing::Album);
        }
    }

    /// Makes the Artists tab's tiles when they are behind and it shows,
    /// and works out again what the open artist tells of themselves when
    /// that is behind; an artist the library no longer credits closes.
    fn sync_artists(&mut self) {
        let closed = self.artists.needs_summary() && self.artists.summarize(&self.tracks);
        if self.artists.is_stale() && self.tabs.shows(tabs::Kind::Artists) {
            self.artists.list(&self.tracks, &self.search_query);
        }
        if closed {
            self.mark_stale(Listing::Artist);
        }
    }

    /// The ids of the songs the artist `key` names is on that are there,
    /// in the order the open artist lists them.
    fn artist_tracks(&self, key: &str) -> Vec<i64> {
        self.artists
            .songs(&self.tracks, key)
            .into_iter()
            .map(|position| self.tracks[position].id)
            .collect()
    }

    /// The ids of the tracks of the album `identity` names that are there,
    /// in disc and track order.
    fn album_tracks(&self, identity: &str) -> Vec<i64> {
        crate::library::album_track_indices(&self.tracks, identity)
            .into_iter()
            .map(|position| self.tracks[position].id)
            .collect()
    }

    /// The folder the album `identity` names is in: the one its tracks
    /// share, which holds its disc folders when it has them. None when
    /// the library has none of its tracks, or they share no folder.
    fn album_folder(&self, identity: &str) -> Option<PathBuf> {
        let mut folders = crate::library::album_track_indices(&self.tracks, identity)
            .into_iter()
            .filter_map(|position| self.tracks[position].path.parent());
        let mut shared = folders.next()?.to_path_buf();
        for folder in folders {
            while !folder.starts_with(&shared) {
                if !shared.pop() {
                    return None;
                }
            }
        }
        Some(shared)
    }

    fn rebuild_listing(&mut self, listing: Listing) {
        if listing == Listing::Folder {
            folders::refresh(self);
        }
        self.listed[listing.index()] = self.listing_rows(listing);
        self.selection.listed(listing);
        self.stale[listing.index()] = false;
    }

    /// Where in `tracks` the rows of `listing` are, as it is to be shown.
    fn listing_rows(&self, listing: Listing) -> Vec<usize> {
        if listing == Listing::Album {
            // The whole of the open album, in its own order: the search
            // is of the lists behind it.
            return self.albums.opened().map_or_else(Vec::new, |identity| {
                crate::library::album_track_indices(&self.tracks, identity)
            });
        }
        if listing == Listing::Artist {
            // Every song of the open artist: the search is of the lists
            // behind them, too.
            return self.artists.rows(&self.tracks);
        }
        if listing == Listing::Mix {
            return mixes_tab::rows(self);
        }
        if listing == Listing::Folder {
            return folders::rows(self);
        }
        if listing == Listing::Genre {
            return genres::rows(self);
        }
        if listing == Listing::Request {
            // The library as it is sorted, searched for what the guest
            // typed over it, not for what the lists behind it are.
            return crate::library::matching_track_indices(
                &self.tracks,
                self.room.pick_query(),
                self.sort_column,
                self.sort_direction,
            );
        }
        let Some((column, direction)) = self.sort_of(listing) else {
            return self.playlist_rows();
        };
        let mut rows = crate::library::matching_track_indices(
            &self.tracks,
            self.searched(listing),
            column,
            direction,
        );
        if listing == Listing::MostPlayed {
            // Only what was listened to.
            rows.retain(|&position| self.tracks[position].play_count > 0);
        }
        rows
    }

    /// Where in `tracks` the shown playlist's tracks that are there and
    /// match the search are, in its order.
    fn playlist_rows(&self) -> Vec<usize> {
        let Some(playlist) = self.playlists.chosen() else {
            return Vec::new();
        };
        crate::library::matching_in_order(
            &self.tracks,
            playlist
                .tracks
                .iter()
                .filter_map(|id| self.track_positions.get(id).copied()),
            &self.search_query,
        )
    }
}

/// A moment goes by in which nobody's row in the room moves.
#[cfg(test)]
fn settle_rows(app: &mut Model) {
    for turn in 0..100 {
        let _ = update(app, Message::Room(room::Message::Settled(turn)));
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use crate::library::test_track;

    use super::*;

    /// Lets in who asks on this connection, once their row was there for a
    /// moment.
    fn accept(app: &mut Model, peer: u64) -> Vec<Effect> {
        use crate::platform::room::{Event, Heard};

        settle_rows(app);
        let mut effects = update(app, Message::Room(room::Message::AcceptPressed(peer)));
        let let_in = Event {
            session: app.room.session(),
            heard: Heard::LetIn { peer, member: peer },
        };
        effects.extend(update(app, Message::Room(room::Message::Linked(let_in))));
        effects
    }

    /// Three tracks of one album, listed by title: 1, 2, 3.
    fn app_with_three_tracks() -> Model {
        app_with_tracks(3)
    }

    /// Tracks 1 to `count` of one album at "/music/album/{id}.flac",
    /// listed in that order. The first three are also "a", "b" and "c".
    fn app_with_tracks(count: i64) -> Model {
        let mut app = Model::default();
        let _ = app.set_tracks((1..=count).map(album_track).collect());
        app.sync_listings();
        app
    }

    fn album_track(id: i64) -> Track {
        test_track(id, track_path(id), Some("album"))
    }

    fn track_path(id: i64) -> PathBuf {
        let name = match id {
            1 => "a".to_owned(),
            2 => "b".to_owned(),
            3 => "c".to_owned(),
            _ => id.to_string(),
        };
        PathBuf::from(format!("/music/album/{name}.flac"))
    }

    /// The ticket and the path of the load among `effects`.
    fn loaded(effects: &[Effect]) -> (u64, PathBuf) {
        effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Player(audio::Command::Load { ticket, path, .. }) => {
                    Some((*ticket, path.clone()))
                }
                _ => None,
            })
            .expect("a track was loaded")
    }

    /// What `effects` ask of the player.
    fn commands(effects: &[Effect]) -> Vec<&audio::Command> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Player(command) => Some(command),
                _ => None,
            })
            .collect()
    }

    fn show_playing(app: &mut Model) -> Vec<Effect> {
        let (action, area) = (keybinds::Action::ShowPlaying, Size::default());
        update(app, Message::KeyPressed { action, area })
    }

    fn current_id(app: &Model) -> Option<i64> {
        app.current_track().map(|track| track.id)
    }

    fn queued_ids(app: &Model) -> Vec<i64> {
        app.queue
            .entries()
            .iter()
            .map(|entry| entry.track_id)
            .collect()
    }

    fn key_of(app: &Model, track_id: i64) -> u64 {
        app.queue
            .entries()
            .iter()
            .find(|entry| entry.track_id == track_id)
            .map(|entry| entry.key)
            .expect("the track is queued")
    }

    /// Presses the queue's row of `track_id`.
    fn press_entry(app: &mut Model, track_id: i64) -> Vec<Effect> {
        let key = key_of(app, track_id);
        update(app, Message::QueueEntryPressed(key))
    }

    /// Takes `track_id` out of the queue.
    fn remove_entry(app: &mut Model, track_id: i64) -> Vec<Effect> {
        let key = key_of(app, track_id);
        update(app, Message::QueueRemovePressed(key))
    }

    /// Shows the tab of `kind` as opening it does, but for giving the
    /// workspace out to be saved.
    fn show(app: &mut Model, kind: tabs::Kind) {
        let _ = app.tabs.update(tabs::Message::Open(kind));
        let _ = update(app, Message::PromptCancelled);
    }

    fn absent(app: &Model, track_id: i64) -> Message {
        let mut track = app.tracks[app.track_positions[&track_id]].clone();
        track.present = false;
        Message::LibraryEvent(LibraryEvent::Changed(vec![track]))
    }

    #[test]
    fn unknown_track_press_preserves_current_track() {
        let mut app = app_with_tracks(1);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        assert_eq!(current_id(&app), Some(1));

        assert!(update(&mut app, Message::TrackPressed(Listing::Library, 999)).is_empty());

        assert_eq!(current_id(&app), Some(1));
    }

    // Was `library_replacement_without_selected_id_clears_current_track`:
    // the library no longer replaces its list, it tells of a file that
    // is gone as an absent track, and the queue moves on from it.
    #[test]
    fn a_playing_track_that_goes_absent_is_left_for_the_next_or_stops() {
        let mut app = app_with_three_tracks();
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 2));

        let gone = absent(&app, 2);
        let effects = update(&mut app, gone);
        assert_eq!(loaded(&effects).1, track_path(3));
        assert_eq!(current_id(&app), Some(3));
        // It keeps its place: back on disk, it is in the queue as before.
        assert_eq!(queued_ids(&app), [1, 2, 3]);

        // With nothing left to play, playback stops.
        let gone = absent(&app, 3);
        let effects = update(&mut app, gone);
        assert_eq!(commands(&effects), [&audio::Command::Stop]);
        assert!(app.current_track().is_none());
        assert_eq!(app.playback.transport(), playback::Transport::Stopped);
    }

    #[test]
    fn library_changes_are_merged_and_absent_tracks_leave_the_list() {
        let mut app = app_with_three_tracks();
        let mut gone = app.tracks[0].clone();
        gone.present = false;
        let added = album_track(4);

        let effects = update(
            &mut app,
            Message::LibraryEvent(LibraryEvent::Changed(vec![gone, added])),
        );

        assert!(effects.is_empty());
        let listed: Vec<i64> = (0..app.rows(Listing::Library).len())
            .filter_map(|row| {
                app.listed_track(Listing::Library, row)
                    .map(|track| track.id)
            })
            .collect();
        assert_eq!(listed, [2, 3, 4]);
        // The absent track is kept for what names it, and cannot be played.
        assert_eq!(app.tracks.len(), 4);
        assert!(update(&mut app, Message::TrackPressed(Listing::Library, 1)).is_empty());
        // Nor is it among what the library holds, which is counted once
        // Settings tells it.
        assert_eq!(app.catalog.track_count(), 0);
        show(&mut app, tabs::Kind::Settings);
        assert_eq!(app.catalog.track_count(), 3);
    }

    #[test]
    fn recently_added_lists_the_last_added_first_and_queues_that_list() {
        let mut app = app_with_three_tracks();
        for (track, modified_ns) in app.tracks.iter_mut().zip([20, 10, 30]) {
            track.modified_ns = modified_ns;
        }
        app.tracks_changed();
        show(&mut app, tabs::Kind::RecentlyAdded);

        let recent = Listing::RecentlyAdded;
        let listed: Vec<i64> = (0..app.rows(recent).len())
            .filter_map(|row| app.listed_track(recent, row).map(|track| track.id))
            .collect();
        assert_eq!(listed, [3, 1, 2]);

        let _ = update(&mut app, Message::TrackPressed(recent, 1));
        assert_eq!(queued_ids(&app), [3, 1, 2]);
        assert_eq!(current_id(&app), Some(1));
    }

    #[test]
    fn most_played_lists_what_was_listened_to_the_most_often_first() {
        let mut app = app_with_three_tracks();
        for (track, plays) in app.tracks.iter_mut().zip([2, 0, 5]) {
            track.play_count = plays;
        }
        app.tracks_changed();
        show(&mut app, tabs::Kind::MostPlayed);

        let most = Listing::MostPlayed;
        let listed = |app: &Model| -> Vec<i64> {
            (0..app.rows(most).len())
                .filter_map(|row| app.listed_track(most, row).map(|track| track.id))
                .collect()
        };
        assert_eq!(listed(&app), [3, 1]);

        // A stale change from the library keeps the count.
        let mut stale = app.tracks[app.track_positions[&1]].clone();
        stale.play_count = 0;
        let changed = Message::LibraryEvent(LibraryEvent::Changed(vec![stale]));
        let _ = update(&mut app, changed);
        assert_eq!(listed(&app), [3, 1]);

        // A track listened to for the first time joins the list at once.
        let (ticket, _) = loaded(&update(
            &mut app,
            Message::TrackPressed(Listing::Library, 2),
        ));
        let started = audio::Event::Started {
            ticket,
            duration: Some(Duration::from_secs(10)),
        };
        let _ = update(&mut app, Message::Player(started));
        let position = audio::Event::Position {
            ticket,
            position: Duration::from_secs(1),
        };
        let _ = update(&mut app, Message::Player(position));
        assert_eq!(listed(&app), [3, 1, 2]);

        // Played from the list, the list is the queue.
        let _ = update(&mut app, Message::TrackPressed(most, 1));
        assert_eq!(queued_ids(&app), [3, 1, 2]);
        assert_eq!(current_id(&app), Some(1));
    }

    #[test]
    fn a_listing_is_sorted_when_its_tab_shows_or_a_row_of_it_is_pressed() {
        let tracks: Vec<Track> = (1..=3).map(album_track).collect();
        let loaded =
            |tracks: &[Track]| Message::LibraryEvent(LibraryEvent::Loaded(tracks.to_vec()));
        let recent = Listing::RecentlyAdded;
        let mut app = Model::default();

        // The library's list is always there; the others wait for their tab.
        let _ = update(&mut app, loaded(&tracks));
        assert_eq!(app.rows(Listing::Library).len(), 3);
        assert!(app.rows(recent).is_empty());
        // In the library's group, so that showing the library hides it.
        let _ = app.tabs.update(tabs::Message::OpenBeside {
            kind: tabs::Kind::RecentlyAdded,
            beside: tabs::Kind::Library,
        });
        show(&mut app, tabs::Kind::RecentlyAdded);
        assert_eq!(app.rows(recent).len(), 3);

        // Hidden, it keeps its rows until they are behind: then it has
        // none, so none is of a track the library no longer has.
        show(&mut app, tabs::Kind::Library);
        assert_eq!(app.rows(recent).len(), 3);
        let _ = update(&mut app, loaded(&tracks[..1]));
        assert_eq!(app.rows(Listing::Library).len(), 1);
        assert!(app.rows(recent).is_empty());

        // A press reads it all the same.
        let _ = update(&mut app, Message::TrackPressed(recent, 1));
        assert_eq!(queued_ids(&app), [1]);
        assert_eq!(app.rows(recent).len(), 1);
    }

    #[test]
    fn the_library_starts_with_what_was_added_last_on_top() {
        let mut tracks: Vec<Track> = (1..=3).map(album_track).collect();
        for (track, added) in tracks.iter_mut().zip([10, 30, 20]) {
            track.modified_ns = added;
        }
        let mut app = Model::default();
        let _ = update(&mut app, Message::LibraryEvent(LibraryEvent::Loaded(tracks)));
        let listed: Vec<i64> = app
            .rows(Listing::Library)
            .iter()
            .map(|&position| app.tracks[position].id)
            .collect();
        assert_eq!(listed, [2, 3, 1]);
    }

    #[test]
    fn the_end_of_a_scan_sorts_again_only_for_tags_that_came_in() {
        let mut app = app_with_three_tracks();
        // By title, which the tags that come in change.
        let _ = update(&mut app, Message::SortChanged(SortColumn::Title));
        let listed = |app: &Model| -> Vec<i64> {
            app.rows(Listing::Library)
                .iter()
                .map(|&position| app.tracks[position].id)
                .collect()
        };
        let complete = || Message::LibraryEvent(LibraryEvent::Complete);

        // Tags come in without moving a row, until the scan ends.
        let mut read = app.tracks[0].clone();
        read.apply(crate::library::test_update(1, "Zebra"));
        let batch = Message::LibraryEvent(LibraryEvent::MetadataBatch(vec![read]));
        let _ = update(&mut app, batch);
        assert_eq!(listed(&app), [1, 2, 3]);
        let _ = update(&mut app, complete());
        assert_eq!(listed(&app), [2, 3, 1]);

        // With none read since, the end of a scan leaves the rows as they
        // are: turned around here, to tell.
        app.listed[Listing::Library.index()].reverse();
        let _ = update(&mut app, complete());
        assert_eq!(listed(&app), [1, 3, 2]);
    }

    #[test]
    fn folders_are_asked_for_picked_and_removed_through_the_library() {
        let mut app = Model::default();
        let folder = PathBuf::from("/music/more");

        assert_eq!(
            update(&mut app, Message::AddFolderPressed),
            [Effect::PickFolder]
        );
        assert_eq!(
            update(&mut app, Message::FolderPicked(folder.clone())),
            [Effect::Library(LibraryCommand::AddFolder(folder.clone()))]
        );
        assert_eq!(
            update(&mut app, Message::RemoveFolderPressed(3)),
            [Effect::Library(LibraryCommand::RemoveFolder(3))]
        );

        let folders = vec![Folder {
            id: 3,
            path: folder,
            available: false,
        }];
        let told = Message::LibraryEvent(LibraryEvent::Folders(folders.clone()));
        assert!(update(&mut app, told).is_empty());
        assert_eq!(app.folders, folders);
    }

    #[test]
    fn mornye_is_asked_outside_the_update_and_watched_while_its_tab_shows() {
        use crate::platform::mornye::{Download, Found, Paired, Stage};
        use std::time::Duration;

        let mut app = Model::default();
        let pressed = Message::MornyePairPressed {
            address: "192.168.1.20".to_owned(),
            pin: "428113".to_owned(),
        };
        assert_eq!(
            update(&mut app, pressed),
            [Effect::PairWithMornye {
                address: "192.168.1.20".to_owned(),
                pin: "428113".to_owned(),
            }]
        );
        let studio = Paired {
            name: "Studio".to_owned(),
            address: "192.168.1.20:47710".to_owned(),
            code: "f7a3 1a56".to_owned(),
        };
        // Its tab does not show: nothing asks how far its downloads are.
        assert!(update(&mut app, Message::MornyePaired(Ok(studio.clone()))).is_empty());
        assert_eq!(app.mornye.paired(), Some(&studio));

        let link = "https://music.example/album/1".to_owned();
        assert_eq!(
            update(&mut app, Message::MornyeEntered(link.clone())),
            [Effect::QueueInMornye(link)]
        );
        assert!(update(&mut app, Message::MornyeQueued(Ok(3))).is_empty());

        let found = Found {
            id: "3135556".to_owned(),
            title: "Aerodynamic".to_owned(),
            artist: "Daft Punk".to_owned(),
            album: "Discovery".to_owned(),
            seconds: 212,
            cover: None,
            thumb: None,
        };
        let words = "aerodynamic".to_owned();
        assert_eq!(
            update(&mut app, Message::MornyeEntered(words.clone())),
            [Effect::SearchForMornye(words.clone())]
        );
        let searched = Message::MornyeSearched(words, Ok(vec![found.clone()]));
        assert!(update(&mut app, searched).is_empty());
        assert_eq!(
            update(&mut app, Message::MornyeFetchPressed(found.id.clone())),
            [Effect::FetchInMornye(found)]
        );
        assert!(update(&mut app, Message::MornyeQueued(Ok(1))).is_empty());

        // The tab shows: Mornye is asked at once, and again once it told.
        let shown = update(
            &mut app,
            Message::Tabs(tabs::Message::Open(tabs::Kind::Mornye)),
        );
        assert!(shown.contains(&Effect::WatchMornye(Duration::ZERO)));
        let download = |stage| Download {
            id: "a".to_owned(),
            title: "Aerodynamic".to_owned(),
            artist: "Daft Punk".to_owned(),
            stage,
            percent: 50,
        };
        let told = Message::MornyeWatched(Ok(vec![download(Stage::Downloading)]));
        assert!(matches!(
            update(&mut app, told)[..],
            [Effect::WatchMornye(delay)] if delay > Duration::ZERO
        ));

        // It ended, and the library has it: it plays from the tab.
        let mut track = crate::library::test_track(7, PathBuf::from("/music/a.flac"), None);
        track.title = "Aerodynamic".to_owned();
        track.artist = Some("Daft Punk".to_owned());
        let _ = update(
            &mut app,
            Message::LibraryEvent(LibraryEvent::Loaded(vec![track])),
        );
        let _ = update(
            &mut app,
            Message::MornyeWatched(Ok(vec![download(Stage::Completed)])),
        );
        assert_eq!(app.mornye.fetched(), [7]);
        let played = update(&mut app, Message::MornyeTrackPressed(7));
        assert!(
            played
                .iter()
                .any(|effect| matches!(effect, Effect::Player(_)))
        );
        assert_eq!(app.current_track().map(|track| track.id), Some(7));

        let _ = update(&mut app, Message::MornyeWatched(Ok(Vec::new())));
        assert!(update(&mut app, Message::MornyeForgetPressed).contains(&Effect::ForgetMornye));
        assert_eq!(app.mornye.paired(), None);
    }

    /// How long the model takes over a library of 50,000 tracks:
    /// `cargo test --lib scale -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn scale_of_the_model_at_50_000_tracks() {
        use std::time::Instant;

        let tracks = crate::library::test_library(50_000);
        let mut app = Model::default();
        let timed = |what: &str, app: &mut Model, message: Message| {
            let started = Instant::now();
            let _ = update(app, message);
            println!("model: {what}: {:?}", started.elapsed());
        };

        let loaded = Message::LibraryEvent(LibraryEvent::Loaded(tracks.clone()));
        timed(
            "the cached library arrives (the library's list)",
            &mut app,
            loaded,
        );
        assert_eq!(app.rows(Listing::Library).len(), 50_000);
        timed(
            "the rescan ends with nothing changed",
            &mut app,
            Message::LibraryEvent(LibraryEvent::Complete),
        );
        for (what, query) in [
            ("a letter", "a"),
            ("a word", "album 31"),
            ("no match", "zzzz"),
        ] {
            timed(
                &format!("search for {what}"),
                &mut app,
                Message::SearchChanged(query.to_owned()),
            );
        }
        timed(
            "search cleared",
            &mut app,
            Message::SearchChanged(String::new()),
        );
        for column in [
            SortColumn::Album,
            SortColumn::Artist,
            SortColumn::Year,
            SortColumn::Duration,
            SortColumn::Title,
        ] {
            timed(
                &format!("sort by {column:?}"),
                &mut app,
                Message::SortChanged(column),
            );
        }
        let changed = Message::LibraryEvent(LibraryEvent::Changed(tracks[..1_000].to_vec()));
        timed("1,000 tracks change at once", &mut app, changed);
        timed(
            "a row is pressed (a queue of 50,000, and its session)",
            &mut app,
            Message::TrackPressed(Listing::Library, tracks[25_000].id),
        );
        timed("next", &mut app, Message::NextPressed);
        timed("shuffle on", &mut app, Message::ShufflePressed);
        timed(
            "play next",
            &mut app,
            Message::PlayNextPressed(vec![tracks[7].id]),
        );
        let key = app.queue.entries()[40_000].key;
        timed("remove", &mut app, Message::QueueRemovePressed(key));
        timed("shuffle off", &mut app, Message::ShufflePressed);
        let tick = audio::Event::Position {
            ticket: 0,
            position: Duration::from_secs(1),
        };
        timed("a position report", &mut app, Message::Player(tick));
    }

    #[test]
    fn a_pressed_track_plays_and_reads_its_artwork() {
        let mut app = app_with_three_tracks();

        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 2));

        assert!(matches!(effects[0], Effect::LoadArtwork(_)));
        assert_eq!(loaded(&effects).1, PathBuf::from("/music/album/b.flac"));
        assert_eq!(app.playback.transport(), playback::Transport::Playing);
        assert_eq!(current_id(&app), Some(2));
    }

    #[test]
    fn play_pause_starts_the_list_then_pauses_and_resumes() {
        let mut app = app_with_three_tracks();

        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(loaded(&effects).1, PathBuf::from("/music/album/a.flac"));

        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(effects, [Effect::Player(audio::Command::Pause)]);
        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(effects, [Effect::Player(audio::Command::Play)]);
    }

    #[test]
    fn next_and_previous_walk_the_queue_as_it_was_listed() {
        let mut app = app_with_three_tracks();
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 2));
        // A search after the press does not change what comes next.
        let _ = update(&mut app, Message::SearchChanged("a".to_owned()));

        let effects = update(&mut app, Message::NextPressed);
        assert_eq!(loaded(&effects).1, PathBuf::from("/music/album/c.flac"));
        assert!(update(&mut app, Message::NextPressed).is_empty());
        assert_eq!(current_id(&app), Some(3));

        let effects = update(&mut app, Message::PreviousPressed);
        assert_eq!(loaded(&effects).1, PathBuf::from("/music/album/b.flac"));
    }

    #[test]
    fn previous_restarts_a_track_that_is_under_way_or_first() {
        let mut app = app_with_three_tracks();
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 2));
        let (ticket, _) = loaded(&effects);
        let position = audio::Event::Position {
            ticket,
            position: Duration::from_secs(10),
        };
        let _ = update(&mut app, Message::Player(position));

        let effects = update(&mut app, Message::PreviousPressed);
        assert!(matches!(
            effects[..],
            [Effect::Player(audio::Command::Seek { position, .. })] if position.is_zero()
        ));
        assert_eq!(current_id(&app), Some(2));

        let _ = update(&mut app, Message::PreviousPressed);
        assert_eq!(current_id(&app), Some(1));
        let effects = update(&mut app, Message::PreviousPressed);
        assert!(matches!(
            effects[..],
            [Effect::Player(audio::Command::Seek { .. })]
        ));
        assert_eq!(current_id(&app), Some(1));
    }

    #[test]
    fn a_finished_track_goes_on_to_the_next_and_the_last_one_stops() {
        let mut app = app_with_three_tracks();
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 2));
        let (ticket, _) = loaded(&effects);

        let effects = update(&mut app, Message::Player(audio::Event::Finished { ticket }));
        let (ticket, path) = loaded(&effects);
        assert_eq!(path, PathBuf::from("/music/album/c.flac"));

        let effects = update(&mut app, Message::Player(audio::Event::Finished { ticket }));
        assert_eq!(effects, [Effect::Player(audio::Command::Stop)]);
        assert_eq!(app.playback.transport(), playback::Transport::Stopped);
        assert_eq!(current_id(&app), Some(3));

        // Play starts the track it stopped on again.
        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(loaded(&effects).1, PathBuf::from("/music/album/c.flac"));
    }

    /// The ticket and the path of the file queued among `effects`.
    fn queued(effects: &[Effect]) -> Option<(u64, PathBuf)> {
        effects.iter().find_map(|effect| match effect {
            Effect::Player(audio::Command::Queue { ticket, path, .. }) => Some((*ticket, path.clone())),
            _ => None,
        })
    }

    #[test]
    fn a_started_track_has_the_next_queued_and_follows_the_player_to_it() {
        let mut app = app_with_three_tracks();
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let (ticket, path) = queued(&effects).expect("the next track is queued");
        assert_eq!(path, PathBuf::from("/music/album/b.flac"));

        // The player went on by itself: nothing is loaded again.
        let started = audio::Event::Started {
            ticket,
            duration: Some(Duration::from_secs(3)),
        };
        let effects = update(&mut app, Message::Player(started));
        assert_eq!(current_id(&app), Some(2));
        assert_eq!(app.playback.position_ms(), 0);
        assert_eq!(app.playback.duration_ms(), Some(3_000));
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::Player(audio::Command::Load { .. })))
        );
        let (ticket, path) = queued(&effects).expect("the track after it is queued");
        assert_eq!(path, PathBuf::from("/music/album/c.flac"));

        // Behind the last track nothing is queued, and its end stops.
        let started = audio::Event::Started {
            ticket,
            duration: None,
        };
        let effects = update(&mut app, Message::Player(started));
        assert_eq!(current_id(&app), Some(3));
        assert!(queued(&effects).is_none());
        let effects = update(&mut app, Message::Player(audio::Event::Finished { ticket }));
        assert_eq!(effects, [Effect::Player(audio::Command::Stop)]);
    }

    #[test]
    fn an_unplayable_track_is_skipped() {
        let mut app = app_with_three_tracks();
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let (ticket, _) = loaded(&effects);
        let failed = audio::Event::Failed {
            ticket,
            error: "unsupported file".to_owned(),
        };

        let effects = update(&mut app, Message::Player(failed));

        assert_eq!(loaded(&effects).1, PathBuf::from("/music/album/b.flac"));
    }

    #[test]
    fn five_tracks_failing_in_a_row_give_up_even_when_all_repeat() {
        let mut app = app_with_three_tracks();
        let _ = update(&mut app, Message::RepeatPressed);
        let mut effects = update(&mut app, Message::TrackPressed(Listing::Library, 1));

        for attempt in 1..=MAX_PLAYBACK_FAILURES {
            let failed = audio::Event::Failed {
                ticket: loaded(&effects).0,
                error: "unsupported file".to_owned(),
            };
            effects = update(&mut app, Message::Player(failed));
            if attempt < MAX_PLAYBACK_FAILURES {
                // Round the end of the queue to its start, as all repeat.
                let next = [2, 3, 1, 2][usize::from(attempt) - 1];
                assert_eq!(loaded(&effects).1, track_path(next));
            }
        }

        assert_eq!(commands(&effects), [&audio::Command::Stop]);
        assert_eq!(app.playback.transport(), playback::Transport::Stopped);
    }

    // Changed: the volume is part of the session now, so its change is
    // also given out to be saved.
    #[test]
    fn volume_and_position_reach_the_player() {
        let mut app = app_with_three_tracks();
        assert!(update(&mut app, Message::PositionChanged(1_000)).is_empty());

        let effects = update(&mut app, Message::VolumeChanged(40));
        assert_eq!(commands(&effects), [&audio::Command::Volume(40)]);
        assert!(matches!(
            effects[..],
            [_, Effect::SaveSession(session::Session { volume: 40, .. })]
        ));

        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let effects = update(&mut app, Message::PositionChanged(1_000));
        assert!(matches!(
            effects[..],
            [Effect::Player(audio::Command::Seek { position, .. })]
                if position == Duration::from_secs(1)
        ));
        assert_eq!(app.playback.position_ms(), 1_000);
    }

    #[test]
    fn the_equalizer_reaches_the_player_and_is_kept_once_a_move_ends() {
        let saves = |effects: &[Effect]| {
            effects
                .iter()
                .filter(|effect| matches!(effect, Effect::SaveEqualizer(_)))
                .count()
        };
        let mut app = app_with_three_tracks();

        // Off, a band moves nothing the player hears; the drag is kept
        // when it ends, once.
        let effects = update(&mut app, Message::EqualizerBandChanged(0, 60));
        assert!(effects.is_empty());
        let effects = update(&mut app, Message::EqualizerSettled);
        assert_eq!(saves(&effects), 1);
        assert!(update(&mut app, Message::EqualizerSettled).is_empty());

        // On, the player has the curve, with room for what it lifts.
        let effects = update(&mut app, Message::EqualizerChosen(true));
        let [audio::Command::Equalizer(curve)] = commands(&effects)[..] else {
            panic!("the curve was not sent: {effects:?}");
        };
        assert_eq!(curve.bands[0], 60);
        assert!(curve.gain <= -60);
        assert_eq!(saves(&effects), 1);
        assert!(update(&mut app, Message::EqualizerChosen(true)).is_empty());

        // A preset is another curve, kept at once; chosen again, nothing.
        let name = SharedString::from("Rock");
        let effects = update(&mut app, Message::EqualizerPresetChosen(name.clone()));
        assert_eq!(commands(&effects).len(), 1);
        assert_eq!(saves(&effects), 1);
        assert_eq!(app.equalizer.preset(), Some(name.clone()));
        assert!(update(&mut app, Message::EqualizerPresetChosen(name)).is_empty());

        // Keeping the sound under a name changes nothing that plays.
        let effects = update(&mut app, Message::EqualizerPresetKept("Mine".to_owned()));
        assert!(commands(&effects).is_empty());
        assert_eq!(saves(&effects), 1);

        // A move the window closes on is kept as it goes.
        let effects = update(&mut app, Message::EqualizerPreampChanged(-30));
        assert_eq!(commands(&effects).len(), 1);
        assert_eq!(saves(&effects), 0);
        let effects = update(&mut app, Message::Closing);
        assert_eq!(saves(&effects), 1);

        // The bass, the balance and the limiter are part of the curve.
        let effects = update(&mut app, Message::EqualizerBassChanged(40));
        let [audio::Command::Equalizer(curve)] = commands(&effects)[..] else {
            panic!("the curve was not sent: {effects:?}");
        };
        assert!(curve.limiter);
        assert!(curve.bands[0] > app.equalizer.band(0));
        let effects = update(&mut app, Message::EqualizerBalanceChanged(-40));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Equalizer(equalizer::Curve { balance: -40, .. })]
        ));
        assert_eq!(saves(&effects), 0);
        let effects = update(&mut app, Message::EqualizerLimiterChosen(false));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Equalizer(equalizer::Curve { limiter: false, .. })]
        ));
        assert_eq!(saves(&effects), 1);

        // Another layout is another curve: the preset's, on its bands.
        let _ = update(&mut app, Message::EqualizerPresetChosen("Rock".into()));
        let effects = update(
            &mut app,
            Message::EqualizerLayoutChosen(equalizer::Layout::ThirtyOne),
        );
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Equalizer(equalizer::Curve {
                layout: equalizer::Layout::ThirtyOne,
                ..
            })]
        ));
        assert_eq!(saves(&effects), 1);
        assert_eq!(app.equalizer.preset().as_deref(), Some("Rock"));

        // So is the compressor, while it is on.
        let compression = equalizer::Compression {
            ratio: 80,
            ..equalizer::Compression::default()
        };
        let effects = update(&mut app, Message::EqualizerCompressionChanged(compression));
        assert!(commands(&effects).is_empty());
        let effects = update(&mut app, Message::EqualizerCompressorChosen(true));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Equalizer(equalizer::Curve { compression: Some(sent), .. })]
                if *sent == compression
        ));
        assert_eq!(saves(&effects), 1);

        // Off again, the player plays the samples as they are.
        let effects = update(&mut app, Message::EqualizerChosen(false));
        assert_eq!(
            commands(&effects),
            [&audio::Command::Equalizer(equalizer::Curve::FLAT)]
        );
    }

    #[test]
    fn the_filters_reach_the_player_and_a_filter_list_is_read_outside_the_update() {
        let saves = |effects: &[Effect]| {
            effects
                .iter()
                .filter(|effect| matches!(effect, Effect::SaveEqualizer(_)))
                .count()
        };
        let mut app = app_with_three_tracks();
        let _ = update(&mut app, Message::EqualizerChosen(true));

        // Added while the bands play, a filter is kept and not heard.
        let effects = update(&mut app, Message::EqualizerFilterAdded);
        assert!(commands(&effects).is_empty());
        assert_eq!(saves(&effects), 1);
        let lifted = equalizer::Filter {
            gain: 60,
            ..equalizer::Filter::default()
        };
        let effects = update(&mut app, Message::EqualizerFilterChanged(0, lifted));
        assert!(effects.is_empty());

        // The filters play: the player has them, with room for what they
        // lift, and the bands at rest.
        let effects = update(&mut app, Message::EqualizerModeChosen(true));
        let [audio::Command::Equalizer(curve)] = commands(&effects)[..] else {
            panic!("the curve was not sent: {effects:?}");
        };
        assert_eq!(curve.filters[0], Some(lifted));
        assert_eq!(curve.gain, -60);
        assert_eq!(saves(&effects), 1);

        // A move of a filter's slider is heard at once and kept when it
        // ends.
        let moved = equalizer::Filter { hz: 1_250, ..lifted };
        let effects = update(&mut app, Message::EqualizerFilterChanged(0, moved));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Equalizer(equalizer::Curve { filters, .. })]
                if filters[0] == Some(moved)
        ));
        assert_eq!(saves(&effects), 0);
        assert_eq!(saves(&update(&mut app, Message::EqualizerSettled)), 1);

        // A list is asked of the store, which shows the dialog and reads
        // the file: the update touches no file.
        let effects = update(&mut app, Message::EqualizerImportPressed);
        assert_eq!(effects, [Effect::PickFilters]);
        assert_eq!(app.equalizer.filters(), [moved]);

        // Its text comes back: its filters play, kept at once, and the tab
        // tells what it brought.
        let text = "Preamp: -13.1267 dB\r\n\
                    Filter 1: ON PK Fc 22 Hz Gain 1.7 dB Q 0.7\r\n\
                    Filter 2: ON HSC Fc 10000 Hz Gain 5.6 dB Q 4.3\r\n\
                    Filter 3: ON LP Fc 18000 Hz\r\n";
        let read = |text: Result<&str, &str>| Message::EqualizerFiltersRead {
            name: "Duo.txt".to_owned(),
            text: text.map(str::to_owned).map_err(str::to_owned),
        };
        let effects = update(&mut app, read(Ok(text)));
        let [audio::Command::Equalizer(curve)] = commands(&effects)[..] else {
            panic!("the curve was not sent: {effects:?}");
        };
        assert_eq!(curve.gain, -131);
        assert_eq!(curve.filters.iter().flatten().count(), 2);
        assert_eq!(saves(&effects), 1);
        assert_eq!(app.equalizer.filters().len(), 2);
        let notice = app.equalizer_notice.clone().unwrap();
        assert!(notice.warning);
        assert!(notice.said.starts_with("2 filters were read from Duo.txt."), "{}", notice.said);
        assert!(notice.said.contains("1 filter was left out"), "{}", notice.said);
        // The headroom is on and stays on: it makes the room the list's
        // preamp is for, and the level is the one the list names.
        assert!(app.equalizer.headroom());
        assert!(notice.said.contains("headroom makes"), "{}", notice.said);

        // A file that is no list, or that could not be read, changes
        // nothing and says so.
        for text in [Ok("Just some notes.\n"), Err("access denied")] {
            let effects = update(&mut app, read(text));
            assert!(effects.is_empty(), "{effects:?}");
            assert_eq!(app.equalizer.filters().len(), 2);
            assert!(app.equalizer_notice.as_ref().unwrap().warning);
        }
        assert_eq!(
            app.equalizer_notice.as_ref().unwrap().said.as_ref(),
            "Duo.txt could not be read: access denied"
        );

        // A filter taken out leaves what was told, so that the rows stay
        // where they are; at rest, the filters go and it with them.
        let effects = update(&mut app, Message::EqualizerFilterRemoved(0));
        assert_eq!(commands(&effects).len(), 1);
        assert_eq!(saves(&effects), 1);
        assert!(app.equalizer_notice.is_some());
        let effects = update(&mut app, Message::EqualizerReset);
        assert_eq!(app.equalizer_notice, None);
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Equalizer(equalizer::Curve { gain: 0, filters, .. })]
                if filters.iter().all(Option::is_none)
        ));
        assert!(app.equalizer.parametric());
    }

    #[test]
    fn a_track_heard_for_its_share_is_counted_here_and_in_the_library() {
        let mut app = app_with_three_tracks();
        let effects = update(&mut app, Message::ListenPercentChosen(50));
        assert_eq!(effects, [Effect::SaveListenPercent(50)]);
        assert!(update(&mut app, Message::ListenPercentChosen(50)).is_empty());

        app.clock = || Moment {
            utc_ms: 1_000_000,
            offset_min: 60,
        };
        let (ticket, _) = loaded(&update(
            &mut app,
            Message::TrackPressed(Listing::Library, 1),
        ));
        let started = audio::Event::Started {
            ticket,
            duration: Some(Duration::from_secs(10)),
        };
        let _ = update(&mut app, Message::Player(started));
        let mut recorded = Vec::new();
        for second in 1..=8 {
            let position = audio::Event::Position {
                ticket,
                position: Duration::from_secs(second),
            };
            recorded.extend(
                update(&mut app, Message::Player(position))
                    .into_iter()
                    .filter(|effect| matches!(effect, Effect::Library(_))),
            );
        }
        // Told once it counts, with when it started.
        let listen = |heard_ms, end| Listen {
            track_id: 1,
            started: Moment {
                utc_ms: 995_000,
                offset_min: 60,
            },
            heard_ms,
            counted: true,
            end,
        };
        assert_eq!(
            recorded,
            [Effect::Library(LibraryCommand::RecordListen(listen(
                5_000, None
            )))]
        );
        assert_eq!(app.tracks[app.track_positions[&1]].play_count, 1);
        assert_eq!(app.tracks[app.track_positions[&1]].last_played_ms, Some(995_000));
        assert_eq!(app.tracks[app.track_positions[&2]].play_count, 0);

        // Closing tells what was heard since, and waits for the library;
        // going on to the next track tells it was skipped, once.
        let effects = update(&mut app, Message::Closing);
        assert!(
            effects.contains(&Effect::Library(LibraryCommand::RecordListen(listen(
                8_000, None
            ))))
        );
        assert!(effects.contains(&Effect::SyncLibrary));
        let effects = update(&mut app, Message::NextPressed);
        let told: Vec<_> = effects
            .into_iter()
            .filter(|effect| matches!(effect, Effect::Library(_)))
            .collect();
        assert_eq!(
            told,
            [Effect::Library(LibraryCommand::RecordListen(listen(
                8_000,
                Some(crate::library::ListenEnd::Skipped)
            )))]
        );
        assert_eq!(app.tracks[app.track_positions[&1]].play_count, 1);
    }

    #[test]
    fn a_changed_workspace_is_given_out_to_be_saved_and_never_written_here() {
        let mut app = app_with_three_tracks();
        let effects = update(
            &mut app,
            Message::Tabs(tabs::Message::Open(tabs::Kind::Queue)),
        );
        let [Effect::SaveWorkspace(workspace)] = &effects[..] else {
            panic!("the workspace was not given out: {effects:?}");
        };
        assert!(workspace.contains("queue*"), "{workspace}");
        // Shown again, nothing changed: nothing to save.
        let effects = update(
            &mut app,
            Message::Tabs(tabs::Message::Open(tabs::Kind::Queue)),
        );
        assert!(effects.is_empty(), "{effects:?}");
    }

    #[test]
    fn the_stats_tab_asks_the_library_while_it_shows() {
        let mut app = app_with_three_tracks();
        let stats = |effects: Vec<Effect>| -> Vec<Period> {
            effects
                .into_iter()
                .filter_map(|effect| match effect {
                    Effect::Library(LibraryCommand::Stats(period)) => Some(period),
                    _ => None,
                })
                .collect()
        };
        assert!(stats(update(&mut app, Message::StatsPeriodChosen(Period::Month))).is_empty());
        let shown = update(
            &mut app,
            Message::Tabs(tabs::Message::Open(tabs::Kind::Stats)),
        );
        assert_eq!(stats(shown), [Period::Month]);
        let report = crate::library::Report {
            period: Period::Month,
            ..Default::default()
        };
        let answered = update(
            &mut app,
            Message::LibraryEvent(LibraryEvent::Stats(Box::new(report))),
        );
        assert!(stats(answered).is_empty());
        assert!(app.stats.report().is_some());
        assert_eq!(
            stats(update(&mut app, Message::StatsPeriodChosen(Period::Year))),
            [Period::Year]
        );
    }

    #[test]
    fn a_room_is_opened_outside_the_update_and_told_what_plays_and_who_is_in() {
        use crate::platform::room::{test_invite, Command, Event, Heard, Programme};

        /// What `effects` have the room's link tell its guests: the name of
        /// what plays, and who is in.
        fn told(effects: &[Effect]) -> Option<(Option<&str>, Vec<&str>)> {
            let told = effects.iter().find_map(|effect| match effect {
                Effect::Room(Command::Tell(programme)) => Some(programme),
                _ => None,
            });
            told.map(|Programme { playing, people, .. }| {
                let playing = playing.as_ref().map(|song| song.title.as_str());
                (playing, people.iter().map(|member| member.name.as_str()).collect())
            })
        }
        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        let nobody: Vec<&str> = Vec::new();

        let mut app = app_with_tracks(4);
        // Nobody hosts: playing tells nobody.
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        assert_eq!(told(&effects), None);

        let opened = Command::Open {
            session: 1,
            name: "Someone".to_owned(),
            keeping: false,
            folder: room::files_folder(1),
            own: true,
        };
        assert_eq!(
            update(&mut app, Message::Room(room::Message::CreatePressed)),
            [Effect::Room(opened)]
        );
        // Open, the room is told what plays, and again only when it changed;
        // the cover of what plays is read for its guests.
        let read = |track| Effect::LoadRoomCover {
            track,
            path: track_path(track),
        };
        let effects = update(&mut app, linked(Heard::Opened(Ok(test_invite()))));
        assert_eq!(told(&effects), Some((Some("Track 001"), nobody.clone())));
        assert!(effects.contains(&read(1)));
        let effects = update(&mut app, Message::VolumeChanged(40));
        assert_eq!(told(&effects), None);
        assert!(!effects.contains(&read(1)));
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 2));
        assert_eq!(told(&effects), Some((Some("Track 002"), nobody.clone())));
        // The cover of the track before is taken down at once; read late,
        // it is shown to nobody, and this track's to the guests.
        assert!(effects.contains(&Effect::Room(Command::Show(None))));
        assert!(effects.contains(&read(2)));
        let cover = |track| {
            let cover = Some(vec![0xff, 0xd8]);
            Message::Room(room::Message::CoverRead { track, cover })
        };
        assert!(update(&mut app, cover(1)).is_empty());
        let shown = Command::Show(Some(vec![0xff, 0xd8]));
        assert_eq!(update(&mut app, cover(2)), [Effect::Room(shown)]);

        // Who asks is told of to nobody; let in, they are among who is in.
        let asked = Heard::Asked {
            peer: 1,
            name: "Ada".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: crate::platform::room::friends::Standing::default(),
        };
        let effects = update(&mut app, linked(asked));
        assert!(matches!(
            effects[..],
            [Effect::Chime(audio::Chime::JoinRequest), Effect::SettleRoom { turn: 1, .. }]
        ));
        let effects = accept(&mut app, 1);
        let accepted = Command::Answer {
            peer: 1,
            accepted: true,
        };
        assert_eq!(effects.first(), Some(&Effect::Room(accepted)));
        assert_eq!(told(&effects), Some((Some("Track 002"), vec!["Ada"])));
        let effects = update(&mut app, linked(Heard::Left(1)));
        assert_eq!(told(&effects), Some((Some("Track 002"), nobody)));

        // Closing leaves the room: its link is told first of all and
        // waited for last, and an app in no room waits for none.
        let effects = update(&mut app, Message::Closing);
        assert_eq!(effects.first(), Some(&Effect::Room(Command::Leave)));
        assert_eq!(effects.last(), Some(&Effect::AwaitRoomLeft));
        assert_eq!(app.room.stage(), room::Stage::Outside);
        let effects = update(&mut app, Message::Closing);
        assert!(!effects.contains(&Effect::Room(Command::Leave)));
        assert!(!effects.contains(&Effect::AwaitRoomLeft));
    }

    #[test]
    fn each_time_a_track_plays_in_a_room_has_a_number_of_its_own() {
        use crate::platform::room::{test_invite, Command, Event, Heard, Member};

        /// The track the room was last told plays, the number of that, and
        /// the numbers of who is in; when it was told anything.
        fn told(effects: &[Effect]) -> Option<(String, Option<u64>, Vec<Option<u64>>)> {
            room_commands(effects).into_iter().rev().find_map(|command| match command {
                Command::Tell(told) => Some((
                    told.playing?.title,
                    told.play,
                    told.people.iter().map(|Member { id, .. }| *id).collect(),
                )),
                _ => None,
            })
        }
        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        let one = |play| Some(("Track 001".to_owned(), Some(play), vec![Some(7)]));

        let mut app = app_with_tracks(2);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
        let _ = update(&mut app, linked(Heard::Opened(Ok(test_invite()))));
        let ada = Heard::Asked {
            peer: 7,
            name: "Ada".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: crate::platform::room::friends::Standing::default(),
        };
        let _ = update(&mut app, linked(ada));
        let effects = accept(&mut app, 7);
        assert_eq!(told(&effects), one(1));

        // Sought through and paused, it is the same time it plays.
        for message in [
            Message::PositionChanged(9_000),
            Message::PlayPausePressed,
            Message::PlayPausePressed,
            Message::PositionChanged(0),
        ] {
            assert_eq!(told(&update(&mut app, message)), None);
        }
        // Repeated by itself, and pressed again, it is another.
        let _ = update(&mut app, Message::RepeatPressed);
        let effects = update(&mut app, Message::RepeatPressed);
        assert_eq!(app.queue.repeat(), queue::Repeat::One);
        let started = audio::Event::Started {
            ticket: queued(&effects).unwrap().0,
            duration: None,
        };
        let effects = update(&mut app, Message::Player(started));
        assert_eq!(told(&effects), one(2));
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        assert_eq!(told(&effects), one(3));

        // The queue at its end, the last track still shows and plays no
        // more: it has no number, and none is spent on it.
        let _ = update(&mut app, Message::RepeatPressed);
        let effects = update(&mut app, Message::NextPressed);
        let two = |play| Some(("Track 002".to_owned(), play, vec![Some(7)]));
        assert_eq!(told(&effects), two(Some(4)));
        let finished = audio::Event::Finished {
            ticket: loaded(&effects).0,
        };
        let effects = update(&mut app, Message::Player(finished));
        assert_eq!(told(&effects), two(None));
        assert_eq!(told(&update(&mut app, Message::VolumeChanged(40))), None);
        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(told(&effects), two(Some(5)));

        // Paused and taken out of the queue, the one behind it shows and
        // waits: it has its number once it plays, and not the last one's.
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        assert_eq!(told(&effects), one(6));
        let _ = update(&mut app, Message::PlayPausePressed);
        let effects = remove_entry(&mut app, 1);
        assert_eq!(told(&effects), two(None));
        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(told(&effects), two(Some(7)));
    }

    #[test]
    fn what_a_rooms_guests_vote_away_is_skipped_once_and_nothing_else_is() {
        use crate::platform::room::{test_invite, Command, Event, Heard, Tally};

        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        let vote = |peer, play| linked(Heard::Voted { peer, play, skip: true });
        // The votes the room was last told there are.
        fn votes(effects: &[Effect]) -> Option<(u32, u32)> {
            room_commands(effects).into_iter().rev().find_map(|command| match command {
                Command::Tell(told) => told.votes.map(|Tally { has, needs }| (has, needs)),
                _ => None,
            })
        }
        let plays = |app: &Model| app.current_track().map(|track| track.id);
        let mut app = app_with_tracks(4);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
        let _ = update(&mut app, linked(Heard::Opened(Ok(test_invite()))));
        // Three who can vote, and one of an older player, who does not
        // count.
        for peer in 1..=4 {
            let asked = Heard::Asked {
                peer,
                name: format!("P{peer}"),
                sound: true,
                votes: peer != 4,
                hands: true,
                standing: crate::platform::room::friends::Standing::default(),
            };
            let _ = update(&mut app, linked(asked));
            let effects = accept(&mut app, peer);
            let needs = [1, 1, 2, 2][usize::try_from(peer).unwrap() - 1];
            if peer != 4 {
                assert_eq!(votes(&effects), Some((0, needs)));
            }
        }

        // Once each, of who can, on what plays; and taken back.
        assert_eq!(votes(&update(&mut app, vote(1, 1))), Some((1, 2)));
        assert_eq!(update(&mut app, vote(1, 1)), []);
        assert_eq!(update(&mut app, vote(4, 1)), []);
        assert_eq!(update(&mut app, vote(9, 1)), []);
        assert_eq!(update(&mut app, vote(2, 2)), []);
        let back = Heard::Voted {
            peer: 1,
            play: 1,
            skip: false,
        };
        assert_eq!(votes(&update(&mut app, linked(back))), Some((0, 2)));
        assert_eq!(plays(&app), Some(1));

        // Enough: the next track plays, with votes of its own. A vote that
        // was on its way is on the one that is over.
        let _ = update(&mut app, vote(1, 1));
        let effects = update(&mut app, vote(2, 1));
        assert_eq!((plays(&app), votes(&effects)), (Some(2), Some((0, 2))));
        let (second, _) = loaded(&effects);
        assert_eq!(update(&mut app, vote(3, 1)), []);
        assert_eq!(plays(&app), Some(2));

        // While the host pauses, votes are counted, and what they were on
        // is skipped once it plays on: it starts nothing.
        let _ = update(&mut app, Message::PlayPausePressed);
        let _ = update(&mut app, vote(1, 2));
        let effects = update(&mut app, vote(2, 2));
        assert_eq!((plays(&app), votes(&effects)), (Some(2), Some((2, 2))));
        assert!(!effects.iter().any(|effect| matches!(effect, Effect::Player(_))));
        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!((plays(&app), votes(&effects)), (Some(3), Some((0, 2))));
        // The one before was told to have ended meanwhile: that is nothing.
        let over = audio::Event::Finished { ticket: second };
        let _ = update(&mut app, Message::Player(over));
        assert_eq!(plays(&app), Some(3));

        // Paused with enough votes and another pressed, they are gone with
        // what they were on.
        let _ = update(&mut app, Message::PlayPausePressed);
        let _ = update(&mut app, vote(1, 3));
        let _ = update(&mut app, vote(2, 3));
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        assert_eq!((plays(&app), votes(&effects)), (Some(1), Some((0, 2))));

        // Others leaving is enough; and it goes on past a track that
        // repeats.
        let _ = update(&mut app, Message::RepeatChosen(queue::Repeat::One));
        let _ = update(&mut app, vote(3, 4));
        assert_eq!(plays(&app), Some(1));
        let _ = update(&mut app, linked(Heard::Left(2)));
        assert_eq!(plays(&app), Some(2));

        // A vote goes with who gave it.
        let _ = update(&mut app, Message::Room(room::Message::VotesChosen(room::Threshold::ThreeQuarters)));
        assert_eq!(votes(&update(&mut app, vote(3, 5))), Some((1, 2)));
        let effects = update(&mut app, linked(Heard::Left(3)));
        assert_eq!((plays(&app), votes(&effects)), (Some(2), Some((0, 1))));

        // With nothing after it, what plays plays on, as after Next, until
        // there is.
        let _ = update(&mut app, Message::RepeatChosen(queue::Repeat::Off));
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 4));
        let effects = update(&mut app, vote(1, 6));
        assert_eq!((plays(&app), votes(&effects)), (Some(4), Some((1, 1))));
        assert!(room::sounding(&app));
        assert!(!effects.iter().any(|effect| matches!(effect, Effect::Player(_))));
        // By the votes there are then: not one that was taken back.
        let back = Heard::Voted {
            peer: 1,
            play: 6,
            skip: false,
        };
        let _ = update(&mut app, linked(back));
        let _ = update(&mut app, Message::AddToQueuePressed(vec![2]));
        assert_eq!(plays(&app), Some(4));
        let _ = update(&mut app, Message::QueueClearPressed);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 4));
        let _ = update(&mut app, vote(1, 7));
        assert_eq!(plays(&app), Some(4));
        let effects = update(&mut app, Message::AddToQueuePressed(vec![2]));
        assert_eq!((plays(&app), votes(&effects)), (Some(2), Some((0, 1))));

        // Where guests do not vote, none counts, nor any from before.
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let _ = update(&mut app, Message::PlayPausePressed);
        let _ = update(&mut app, vote(1, 9));
        let chosen = |threshold| Message::Room(room::Message::VotesChosen(threshold));
        let effects = update(&mut app, chosen(room::Threshold::Off));
        assert!(effects.contains(&Effect::SaveRoomVotes(room::Threshold::Off)));
        assert_eq!(votes(&effects), None);
        assert_eq!(update(&mut app, vote(1, 9)), []);
        let effects = update(&mut app, chosen(room::Threshold::One));
        assert_eq!(votes(&effects), Some((0, 1)));
        let _ = update(&mut app, Message::PlayPausePressed);
        assert_eq!(plays(&app), Some(1));
    }

    /// The gain of a track, in hundredths of a dB, of a song that has room
    /// for more.
    fn gained(gain: i32) -> crate::library::Gains {
        crate::library::Gains {
            track: Some(crate::library::Gain {
                gain,
                peak: Some(-2_000),
            }),
            album: None,
        }
    }

    /// What tags say, or was measured, of a song this many dB too loud.
    fn loud(db: f64) -> crate::library::ReplayGain {
        crate::library::ReplayGain {
            track_gain_db: Some(-db),
            track_peak: Some(0.1),
            ..Default::default()
        }
    }

    #[test]
    fn a_host_tells_how_loud_its_songs_are_whatever_it_chose_for_itself() {
        use crate::library::Leveling;
        use crate::platform::room::{test_invite, Command, Event, Heard};

        let told = |effects: &[Effect]| {
            let gains = |command| match command {
                Command::Gains(gains) => {
                    let song = |(path, gains): (PathBuf, crate::library::Gains)| (path, gains.track.unwrap().gain);
                    Some(gains.into_iter().map(song).collect::<Vec<_>>())
                }
                _ => None,
            };
            room_commands(effects).into_iter().find_map(gains)
        };
        let chosen = |leveling| Message::Leveling(leveling::Message::Chosen(leveling));
        let measured = |gains| Message::LibraryEvent(LibraryEvent::Loudness { whole: false, gains });

        let mut app = app_with_tracks(3);
        app.tracks[1].replay_gain = loud(3.0);
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let first = |tracks: Vec<i64>| Effect::Library(LibraryCommand::MeasureFirst(tracks));
        assert!(!effects.contains(&first(vec![1, 2])));
        let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
        let opened = Message::Room(room::Message::Linked(Event {
            session: 1,
            heard: Heard::Opened(Ok(test_invite())),
        }));
        // Evened out or not here: what plays and what follows are measured
        // for the guests, and what is known already is told with them,
        // before their files are.
        let effects = update(&mut app, opened);
        assert!(effects.contains(&first(vec![1, 2])));
        assert_eq!(told(&effects), Some(vec![(track_path(2), -300)]));
        let commands = room_commands(&effects);
        let place = |is: fn(&Command) -> bool| commands.iter().position(is).unwrap();
        let gains = place(|command| matches!(command, Command::Gains(_)));
        assert!(gains < place(|command| matches!(command, Command::Carry { .. })));

        // Measured, it is told, once.
        let both = vec![(track_path(1), -700), (track_path(2), -300)];
        assert_eq!(told(&update(&mut app, measured(vec![(1, loud(7.0))]))), Some(both));
        assert_eq!(told(&update(&mut app, measured(vec![(1, loud(7.0))]))), None);
        // The host's choice, made and undone, takes nothing of it back.
        for leveling in [Leveling::Album, Leveling::Off] {
            assert_eq!(told(&update(&mut app, chosen(leveling))), None);
        }
        let effects = update(&mut app, Message::NextPressed);
        assert_eq!(told(&effects), Some(vec![(track_path(2), -300)]));
    }

    #[test]
    fn a_guest_has_a_rooms_songs_evened_out_by_its_own_choice() {
        use crate::audio::{Arriving, Timeline};
        use crate::library::{Leveling, TrackIdentity};
        use crate::platform::room::{test_invite, Entered, Event, Heard, Programme, Song, Timing};

        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        let chosen = |leveling| Message::Leveling(leveling::Message::Chosen(leveling));
        let folder = tempfile::tempdir().unwrap();
        let file = |name: &str| Arriving::create(folder.path().join(name), 1_000).unwrap();
        let offered = |track: u32, next| Heard::Offered {
            track,
            source: file(&track.to_string()),
            next,
        };
        let gains = |track, gain| Heard::Gains {
            track,
            gains: gained(gain),
        };
        let timed = |track| {
            Heard::Timed(Some(Timing {
                track,
                timeline: Timeline {
                    position: Duration::from_secs(30),
                    at: std::time::Instant::now(),
                    playing: true,
                },
            }))
        };
        // What the engine was given of the room, in order, and at which
        // levels.
        let heard = |effects: &[Effect]| {
            let heard = commands(effects).into_iter().filter_map(|command| match command {
                audio::Command::Stream { ticket, .. } => Some(("stream", *ticket, 0)),
                audio::Command::QueueStream { ticket, .. } => Some(("queue", *ticket, 0)),
                audio::Command::Level { ticket, level } => Some(("level", *ticket, *level)),
                _ => None,
            });
            heard.collect::<Vec<_>>()
        };
        let mut app = app_with_tracks(2);
        app.tracks[0].replay_gain = loud(9.0);
        let _ = update(&mut app, chosen(Leveling::Track));
        // The library told what it knows: the choice was heard.
        let known = || {
            Message::LibraryEvent(LibraryEvent::Loudness {
                whole: true,
                gains: Vec::new(),
            })
        };
        let _ = update(&mut app, known());
        let pasted = room::Message::JoinPressed(test_invite().to_string());
        let _ = update(&mut app, Message::Room(pasted));
        let _ = update(&mut app, linked(Heard::Joined(Ok(Entered::test("Studio")))));

        // Told before the file is, it starts at its level.
        let _ = update(&mut app, linked(gains(1, -700)));
        let _ = update(&mut app, linked(offered(1, false)));
        let effects = update(&mut app, linked(timed(1)));
        let [("stream", first, _), ("level", leveled, -700)] = heard(&effects)[..] else {
            panic!("not at its level: {effects:?}");
        };
        assert_eq!(leveled, first);
        // Known otherwise before anything of it was heard, it starts at
        // that; and as it plays, it plays on as it is.
        assert_eq!(heard(&update(&mut app, linked(gains(1, -650)))), [("level", first, -650)]);
        let started = audio::Event::Started {
            ticket: first,
            duration: None,
        };
        let _ = update(&mut app, Message::Player(started));
        assert_eq!(heard(&update(&mut app, linked(gains(1, -700)))), [("level", first, -700)]);
        let at = |ticket, seconds| {
            Message::Player(audio::Event::Position {
                ticket,
                position: Duration::from_secs(seconds),
            })
        };
        let _ = update(&mut app, at(first, 31));
        assert_eq!(heard(&update(&mut app, linked(gains(1, -100)))), []);
        assert_eq!(app.room.level(), -700);

        // One that waits behind is given its level when that is known, as
        // long as what plays is not about to end: which it may be, while
        // it does not say how long it is.
        let effects = update(&mut app, linked(offered(2, true)));
        let [("queue", second, _)] = heard(&effects)[..] else {
            panic!("not queued: {effects:?}");
        };
        assert_eq!(heard(&update(&mut app, linked(gains(2, -200)))), []);
        let long = audio::Event::Started {
            ticket: first,
            duration: Some(Duration::from_secs(200)),
        };
        assert_eq!(heard(&update(&mut app, Message::Player(long))), [("level", second, -200)]);
        assert_eq!(heard(&update(&mut app, linked(gains(2, -300)))), [("level", second, -300)]);
        assert_eq!(heard(&update(&mut app, Message::VolumeChanged(40))), []);
        let _ = update(&mut app, at(first, 198));
        assert_eq!(heard(&update(&mut app, linked(gains(2, -400)))), []);
        let _ = update(&mut app, at(first, 32));

        // Whatever a host says, no louder and no quieter than the user's
        // own songs may be.
        let effects = update(&mut app, linked(gains(2, i32::MIN)));
        let [("level", _, quietest)] = heard(&effects)[..] else {
            panic!("no level: {effects:?}");
        };
        assert_eq!(quietest, gained(i32::MIN).level(Leveling::Track));
        assert!((-6_000..0).contains(&quietest) || quietest == -6_000);

        // The user's choice is heard at once, in both.
        let off = heard(&update(&mut app, chosen(Leveling::Off)));
        assert_eq!(off, [("level", first, 0), ("level", second, 0)]);
        assert_eq!(app.room.level(), 0);
        assert_eq!(heard(&update(&mut app, linked(gains(2, -300)))), []);

        // However much its host says of others, what it says of what plays
        // and follows is not forgotten.
        for other in 10..40 {
            let _ = update(&mut app, linked(gains(other, -900)));
        }
        let effects = update(&mut app, chosen(Leveling::Album));
        assert_eq!(heard(&effects), [("level", first, -100), ("level", second, -300)]);
        let _ = update(&mut app, known());

        // Played once more from its start, it is at what is known by then:
        // not from the middle of it, as a leap in it is no other play.
        let from = |seconds| {
            Heard::Timed(Some(Timing {
                track: 1,
                timeline: Timeline {
                    position: Duration::from_secs(seconds),
                    at: std::time::Instant::now(),
                    playing: true,
                },
            }))
        };
        let play = |play| {
            Heard::Told(Programme {
                playing: Some(Song {
                    title: "One".to_owned(),
                    artist: "Someone".to_owned(),
                    album: String::new(),
                    year: None,
                }),
                play: Some(play),
                ..Programme::default()
            })
        };
        let _ = update(&mut app, linked(play(1)));
        let _ = update(&mut app, linked(from(40)));
        let _ = update(&mut app, at(first, 40));
        assert_eq!(heard(&update(&mut app, linked(gains(1, -700)))), []);
        assert_eq!(heard(&update(&mut app, linked(from(0)))), []);
        let _ = update(&mut app, linked(play(2)));
        assert_eq!(heard(&update(&mut app, linked(from(0)))), [("level", first, -700)]);
        let _ = update(&mut app, at(first, 1));
        assert_eq!(heard(&update(&mut app, linked(gains(1, -100)))), []);

        // Its own copy of a song plays as its own library has it.
        app.tracks[0].metadata_state = crate::library::MetadataState::Ready;
        app.tracks[0].duration_ms = Some(200_000);
        app.tracks[0].artist = Some("Someone".to_owned());
        app.tracks[0].album = Some("Songs".to_owned());
        let song = TrackIdentity::of(&app.tracks[0]);
        let _ = update(&mut app, linked(gains(3, -300)));
        let _ = update(&mut app, linked(Heard::Named { track: 3, song }));
        let _ = update(&mut app, linked(offered(3, false)));
        let source = Some(file("own"));
        let _ = update(&mut app, linked(Heard::Owned { track: 3, source }));
        let effects = update(&mut app, linked(timed(3)));
        assert!(
            matches!(
                heard(&effects)[..],
                [("stream", own, _), ("queue", ..), ("level", of, -900), ("level", ..)] if own == of
            ),
            "{effects:?}"
        );
    }

    #[test]
    fn a_song_a_room_voted_away_is_not_one_its_host_skipped() {
        use crate::library::ListenEnd;
        use crate::platform::room::{test_invite, Event, Heard};

        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        // How what was heard of the last track ended, once `message` came.
        let ended = |message| {
            let mut app = app_with_tracks(2);
            let effects = update(&mut app, Message::TrackPressed(Listing::Library, 1));
            let (ticket, _) = loaded(&effects);
            let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
            let _ = update(&mut app, linked(Heard::Opened(Ok(test_invite()))));
            let ada = Heard::Asked {
                peer: 1,
                name: "Ada".to_owned(),
                sound: true,
                votes: true,
                hands: true,
                standing: crate::platform::room::friends::Standing::default(),
            };
            let _ = update(&mut app, linked(ada));
            let _ = accept(&mut app, 1);
            for second in 1..=2 {
                let position = Duration::from_secs(second);
                let _ = update(&mut app, Message::Player(audio::Event::Position { ticket, position }));
            }
            let effects = update(&mut app, message);
            assert_eq!(app.current_track().map(|track| track.id), Some(2));
            let ends = effects.into_iter().filter_map(|effect| match effect {
                Effect::Library(LibraryCommand::RecordListen(listen)) => Some((listen.track_id, listen.end)),
                _ => None,
            });
            ends.collect::<Vec<_>>()
        };
        let vote = Heard::Voted {
            peer: 1,
            play: 1,
            skip: true,
        };
        assert_eq!(ended(linked(vote)), [(1, Some(ListenEnd::Stopped))]);
        assert_eq!(ended(Message::NextPressed), [(1, Some(ListenEnd::Skipped))]);
    }

    /// What `effects` ask of a room's link, but for what its next host would
    /// take over: that is told with anything it is of ([`estate`]).
    fn room_commands(effects: &[Effect]) -> Vec<crate::platform::room::Command> {
        use crate::platform::room::Command;

        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Room(Command::Estate(_)) => None,
                Effect::Room(command) => Some(command.clone()),
                _ => None,
            })
            .collect()
    }

    /// What the link is told that the next host of the room takes over.
    fn estate(effects: &[Effect]) -> Option<crate::platform::room::Estate> {
        effects.iter().find_map(|effect| match effect {
            Effect::Room(crate::platform::room::Command::Estate(estate)) => Some(estate.clone()),
            _ => None,
        })
    }

    /// Tells `app`, which hosts a room, what a guest asks to have queued,
    /// and then what its library answers it holds of that: `held`, its
    /// own track of each track asked for. What comes of the answer.
    fn answered(app: &mut Model, request: Message, held: Vec<Option<i64>>) -> Vec<Effect> {
        let effects = update(app, request);
        let [LibraryCommand::FindHeld { ticket, songs }] = library_commands(&effects)[..] else {
            panic!("the library is not asked: {effects:?}");
        };
        assert_eq!(songs.len(), held.len());
        assert!(room_commands(&effects).is_empty(), "{effects:?}");
        let answer = LibraryEvent::Held {
            ticket: *ticket,
            tracks: held,
        };
        update(app, Message::LibraryEvent(answer))
    }

    #[test]
    fn what_a_guest_asked_for_is_queued_once_its_file_is_a_track_of_the_library() {
        use crate::platform::room::{test_invite, Command, Event, Heard, Reply, Requested, Song};

        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        let asked = |title: &str| Requested {
            song: Song {
                title: title.to_owned(),
                artist: "Someone".to_owned(),
                album: String::new(),
                year: None,
            },
            size: 9,
            recording: crate::platform::room::Recording::default(),
        };
        let reply = |request, reply| Command::Reply {
            peer: 1,
            request,
            reply,
        };

        // A room with Ada in it, hosted by a player whose library has a
        // folder.
        let mut app = app_with_tracks(2);
        let folders = vec![Folder {
            id: 1,
            path: PathBuf::from("/music"),
            available: true,
        }];
        let _ = update(&mut app, Message::LibraryEvent(LibraryEvent::Folders(folders)));
        let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
        let _ = update(&mut app, linked(Heard::Opened(Ok(test_invite()))));
        let ada = Heard::Asked {
            peer: 1,
            name: "Ada".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: crate::platform::room::friends::Standing::default(),
        };
        let _ = update(&mut app, linked(ada));
        let _ = accept(&mut app, 1);
        let chosen = room::Message::QueueingChosen(1, room::Queueing::Asks);
        let lets = Command::Let {
            peer: 1,
            requests: true,
        };
        assert_eq!(room_commands(&update(&mut app, Message::Room(chosen))), [lets]);

        // What Ada asks for is the host's to take: taken, its file is
        // fetched, and put in the library beside what the host kept.
        let requested = Heard::Requested {
            peer: 1,
            request: 4,
            list: None,
            tracks: vec![asked("One")],
        };
        assert!(room_commands(&answered(&mut app, linked(requested), vec![None])).is_empty());
        let key = app.room.requests()[0].key;
        let effects = update(&mut app, Message::Room(room::Message::RequestAccepted(key)));
        let [accepted, Command::Fetch { peer: 1, request: 4, index: 0, to }] =
            &room_commands(&effects)[..]
        else {
            panic!("not fetched: {effects:?}");
        };
        assert_eq!(*accepted, reply(4, Reply::Accepted));
        let fetched = Heard::Fetched {
            peer: 1,
            request: 4,
            index: 0,
            fetched: Ok(()),
        };
        let effects = update(&mut app, linked(fetched));
        let filing = Effect::FileRoomRequest {
            session: 1,
            key,
            index: 0,
            from: to.clone(),
            folder: PathBuf::from("/music/Listen Together"),
            title: "One".to_owned(),
        };
        assert!(effects.contains(&filing), "{effects:?}");

        // In the library's folder, it waits for the library to know it:
        // then it is queued behind everything, its guest told, its row
        // gone.
        let path = PathBuf::from("/music/Listen Together/Someone - One.flac");
        let filed = room::Message::RequestFiled {
            session: 1,
            key,
            index: 0,
            filed: Ok(path.clone()),
        };
        let effects = update(&mut app, Message::Room(filed));
        assert!(effects.contains(&Effect::RoomTrackKept));
        assert!(queued_ids(&app).is_empty());
        assert!(app.room.has_requests());
        let known = LibraryEvent::Changed(vec![test_track(9, path, None)]);
        let effects = update(&mut app, Message::LibraryEvent(known));
        assert_eq!(queued_ids(&app), [9]);
        assert_eq!(room_commands(&effects), [reply(4, Reply::Queued)]);
        assert!(!app.room.has_requests());

        // A file the library has already is queued as soon as it is
        // filed, up next; and a playlist is made the host's own.
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let all = room::Message::QueueingChosen(1, room::Queueing::All);
        let _ = update(&mut app, Message::Room(all));
        let requested = Heard::Requested {
            peer: 1,
            request: 5,
            list: Some("Mix".to_owned()),
            tracks: vec![asked("Two")],
        };
        let effects = answered(&mut app, linked(requested), vec![None]);
        assert_eq!(room_commands(&effects).first(), Some(&reply(5, Reply::Accepted)));
        let key = app.room.requests()[0].key;
        let fetched = Heard::Fetched {
            peer: 1,
            request: 5,
            index: 0,
            fetched: Ok(()),
        };
        let _ = update(&mut app, linked(fetched));
        let filed = room::Message::RequestFiled {
            session: 1,
            key,
            index: 0,
            filed: Ok(track_path(2)),
        };
        let effects = update(&mut app, Message::Room(filed));
        let listed = queued_ids(&app);
        assert_eq!(listed.len(), 4);
        assert_eq!(listed[..2], [1, 2]);
        assert_eq!(current_id(&app), Some(1));
        assert_eq!(room_commands(&effects), [reply(5, Reply::Queued)]);
        let made = LibraryCommand::CreatePlaylist {
            name: "Mix".to_owned(),
            tracks: vec![2],
        };
        assert_eq!(library_commands(&effects), [&made]);
        assert!(!app.room.has_requests());

        // What is asked for next plays behind it, not before it: in the
        // order the guests asked.
        let requested = Heard::Requested {
            peer: 1,
            request: 6,
            list: None,
            tracks: vec![asked("Three")],
        };
        let _ = answered(&mut app, linked(requested), vec![None]);
        let key = app.room.requests()[0].key;
        let fetched = Heard::Fetched {
            peer: 1,
            request: 6,
            index: 0,
            fetched: Ok(()),
        };
        let _ = update(&mut app, linked(fetched));
        let filed = room::Message::RequestFiled {
            session: 1,
            key,
            index: 0,
            filed: Ok(PathBuf::from("/music/Listen Together/Someone - One.flac")),
        };
        let _ = update(&mut app, Message::Room(filed));
        let mut expected = listed.clone();
        expected.insert(2, 9);
        assert_eq!(queued_ids(&app), expected);
        // Once those played, the next one asked for is up next again.
        let _ = update(&mut app, Message::NextPressed);
        let _ = update(&mut app, Message::NextPressed);
        assert_eq!(current_id(&app), Some(9));
        let requested = Heard::Requested {
            peer: 1,
            request: 7,
            list: None,
            tracks: vec![asked("Four")],
        };
        let _ = answered(&mut app, linked(requested), vec![None]);
        let key = app.room.requests()[0].key;
        let fetched = Heard::Fetched {
            peer: 1,
            request: 7,
            index: 0,
            fetched: Ok(()),
        };
        let _ = update(&mut app, linked(fetched));
        let filed = room::Message::RequestFiled {
            session: 1,
            key,
            index: 0,
            filed: Ok(track_path(1)),
        };
        let _ = update(&mut app, Message::Room(filed));
        expected.insert(3, 1);
        assert_eq!(queued_ids(&app), expected);
    }

    #[test]
    fn a_guest_its_host_lets_picks_a_track_or_a_playlist_for_the_host_to_queue() {
        use crate::platform::room::{
            test_invite, Command, Entered, Event, Heard, Reply, Requested, Song, MOST_TRACK,
        };

        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        let pick = |picking| Message::Room(room::Message::PickPressed(picking));
        let track = |id: i64| {
            let requested = Requested {
                song: Song {
                    title: format!("Track {id:03}"),
                    artist: String::new(),
                    album: "album".to_owned(),
                    year: None,
                },
                size: 1,
                recording: crate::platform::room::Recording::default(),
            };
            (requested, track_path(id))
        };
        let says = |app: &Model| -> Vec<String> {
            app.room.asked_for().iter().map(room::Own::says).collect()
        };

        let mut app = app_with_tracks(4);
        let pasted = room::Message::JoinPressed(test_invite().to_string());
        let _ = update(&mut app, Message::Room(pasted));
        let _ = update(&mut app, linked(Heard::Joined(Ok(Entered::test("Studio")))));

        // Nothing to pick from until the host lets it ask.
        let _ = update(&mut app, pick(room::Picking::Song));
        assert_eq!(app.room.picking(), None);
        let _ = update(&mut app, linked(Heard::Lets(true)));

        // The library, under a search of its own: the lists behind it are
        // searched for something else, or nothing.
        let _ = update(&mut app, pick(room::Picking::Song));
        assert_eq!(app.rows(Listing::Request).len(), 4);
        let typed = room::Message::PickSearched("Track 003".to_owned());
        let _ = update(&mut app, Message::Room(typed));
        assert_eq!(app.rows(Listing::Request).len(), 1);
        assert_eq!(app.rows(Listing::Library).len(), 4);

        // A press asks the host for the track and closes what it was
        // picked from: nothing plays here.
        let effects = update(&mut app, Message::TrackPressed(Listing::Request, 3));
        let asked = Command::Request {
            request: 1,
            list: None,
            tracks: vec![track(3)],
        };
        assert_eq!(room_commands(&effects), [asked]);
        assert_eq!(app.room.picking(), None);
        assert!(app.rows(Listing::Request).is_empty());
        assert!(queued_ids(&app).is_empty());
        assert_eq!(says(&app), ["Asked"]);
        let accepted = Heard::Replied {
            request: 1,
            reply: Reply::Accepted,
        };
        let _ = update(&mut app, linked(accepted));
        assert_eq!(says(&app), ["Sending"]);

        // A playlist is asked for as the tracks of it that are there, in
        // its order.
        let lists = vec![playlist(7, "Mix", &[2, 99, 1])];
        let _ = update(&mut app, Message::LibraryEvent(LibraryEvent::Playlists(lists)));
        let _ = update(&mut app, pick(room::Picking::Playlist));
        assert_eq!(app.room.picking(), Some(room::Picking::Playlist));
        let effects = update(&mut app, Message::Room(room::Message::PlaylistPicked(7)));
        let asked = Command::Request {
            request: 2,
            list: Some("Mix".to_owned()),
            tracks: vec![track(2), track(1)],
        };
        assert_eq!(room_commands(&effects), [asked]);
        assert_eq!(app.room.picking(), None);
        let shown = &app.room.asked_for()[1];
        assert_eq!((shown.title.as_str(), shown.byline.as_str()), ("Mix", "Playlist \u{b7} 2 tracks"));

        // A file longer than a room sends is not asked for, and says why.
        app.tracks[3].size = MOST_TRACK + 1;
        let _ = update(&mut app, pick(room::Picking::Song));
        let effects = update(&mut app, Message::TrackPressed(Listing::Request, 4));
        assert!(room_commands(&effects).is_empty());
        assert_eq!(app.room.picking(), None);
        assert_eq!(says(&app), ["Sending", "Asked", "Failed"]);
    }

    /// What the room's link tells in the first room.
    fn in_room(heard: crate::platform::room::Heard) -> Message {
        Message::Room(room::Message::Linked(crate::platform::room::Event { session: 1, heard }))
    }

    /// A guest that hears a room, whose host plays the track 3 of its own
    /// library half a minute in: play 7 of the room. What the file is of that
    /// its player has.
    fn hears_a_room(folder: &Path) -> Model {
        use crate::audio::{Arriving, Timeline};
        use crate::platform::room::{test_invite, Entered, Heard, Member, Programme, Song, Timing};

        let mut app = app_with_tracks(6);
        let pasted = room::Message::JoinPressed(test_invite().to_string());
        let _ = update(&mut app, Message::Room(pasted));
        let _ = update(&mut app, in_room(Heard::Joined(Ok(Entered::test("Alex")))));
        let member = |id, name: &str| Member { id: Some(id), name: name.to_owned() };
        let _ = update(&mut app, in_room(Heard::Told(Programme {
            playing: Some(Song {
                title: "Track 003".to_owned(),
                artist: "Someone".to_owned(),
                album: String::new(),
                year: None,
            }),
            play: Some(7),
            people: vec![member(1, "Me"), member(2, "Sam")],
            ..Programme::default()
        })));
        for track in [1, 2] {
            let source = Arriving::create(folder.join(track.to_string()), 1_000).unwrap();
            let _ = update(&mut app, in_room(Heard::Offered { track, source, next: track == 2 }));
        }
        let effects = update(&mut app, in_room(Heard::Timed(Some(Timing {
            track: 1,
            timeline: Timeline {
                position: Duration::from_secs(30),
                at: std::time::Instant::now(),
                playing: true,
            },
        }))));
        assert!(commands(&effects).iter().any(|command| matches!(command, audio::Command::Stream { .. })));
        app
    }

    #[test]
    fn a_song_of_the_lyric_finder_plays_in_a_room_as_one_of_the_library_does() {
        use crate::platform::room::{test_invite, Command, Heard};

        let from_its_line = |effects: &[Effect]| {
            matches!(commands(effects)[..2], [
                audio::Command::Cue { path, position, .. },
                audio::Command::Play,
            ] if *path == track_path(2) && *position == Duration::from_secs(55))
        };
        let found = |app: &mut Model| {
            let tracks = app.tracks.clone();
            let _ = update(app, Message::LibraryEvent(LibraryEvent::Loaded(tracks)));
            lyric_finder::tests::finds(app, &[(2, Some(60_000))]);
        };

        // A guest goes on to music of its own.
        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        found(&mut app);
        assert!(app.room.tuned());
        let effects = lyric_finder::tests::press(&mut app, 2);
        assert!(from_its_line(&effects), "{effects:?}");
        assert!(!app.room.tuned() && app.room.can_listen());
        assert_eq!(app.playback.transport(), playback::Transport::Playing);

        // A host has its room hear it.
        let mut app = app_with_tracks(3);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
        let _ = update(&mut app, in_room(Heard::Opened(Ok(test_invite()))));
        found(&mut app);
        let effects = lyric_finder::tests::press(&mut app, 2);
        assert!(from_its_line(&effects), "{effects:?}");
        let room = room_commands(&effects);
        let tells = |command: &Command| {
            matches!(command, Command::Tell(told)
                if told.playing.as_ref().is_some_and(|song| song.title == "Track 002"))
        };
        assert!(room.iter().any(tells), "{room:?}");
        let carries = |command: &Command| {
            matches!(command, Command::Carry { playing: Some(path), .. } if *path == track_path(2))
        };
        assert!(room.iter().any(carries), "{room:?}");
    }

    /// The ticket the room's track is played under, and the one of what is
    /// queued behind it.
    fn streamed(effects: &[Effect]) -> Vec<u64> {
        let ticket = |command: &&audio::Command| match command {
            audio::Command::Stream { ticket, .. } | audio::Command::QueueStream { ticket, .. } => Some(*ticket),
            _ => None,
        };
        commands(effects).iter().filter_map(ticket).collect()
    }

    #[test]
    fn a_guest_that_hosts_from_here_on_has_the_rooms_queue_as_far_as_its_library_does() {
        use crate::library::TrackIdentity;
        use crate::platform::room::{test_invite, Command, Due, Estate, Hands, Heard, Member, Reaction, Reactions};

        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        let _ = update(&mut app, Message::Room(room::Message::ReactPressed {
            play: 7,
            reaction: Reaction::Fire,
        }));
        let sam = Member { id: Some(2), name: "Sam".to_owned() };
        let due = |title: &str, by: Option<Member>| Due {
            song: TrackIdentity { title: title.to_owned(), ..TrackIdentity::default() },
            by,
        };
        let songs = vec![
            due("Track 003", None),
            due("Not here", None),
            due("Track 005", Some(sam.clone())),
        ];
        let _ = update(&mut app, in_room(Heard::Estate(Estate {
            songs: songs.clone(),
            playing: true,
            play: 7,
            rights: vec![(2, 3)],
            threshold: 1,
            keeping: true,
            ..Estate::default()
        })));

        // Asked, the user hears of it; and the room is heard on until the
        // library said what it has.
        let effects = update(&mut app, in_room(Heard::Hands(Hands::AskMe)));
        assert!(effects.contains(&Effect::Chime(audio::Chime::JoinRequest)));
        assert!(room::handing::asked_to_host(&app).unwrap().starts_with("Alex is gone."));
        // Not before the question was there for a moment.
        let yes = || Message::Room(room::Message::HostAnswered(true));
        assert_eq!(update(&mut app, yes()), []);
        settle_rows(&mut app);
        assert!(update(&mut app, yes()).contains(&Effect::Room(Command::Host(true))));
        assert_eq!(room::handing::asked_to_host(&app), None);
        let effects = update(&mut app, in_room(Heard::Hosts(test_invite())));
        assert_eq!(app.room.stage(), room::Stage::Hosting);
        assert_eq!(commands(&effects), Vec::<&audio::Command>::new());
        // Its guests hear nothing of what it had loaded itself.
        assert!(!room_commands(&effects).iter().any(|command| matches!(command, Command::Tell(_))));
        let [LibraryCommand::FindHeld { ticket, songs: sought }] = library_commands(&effects)[..] else {
            panic!("the library is not asked: {effects:?}");
        };
        assert_eq!(*sought, songs.into_iter().map(|due| due.song).collect::<Vec<_>>());

        let held = LibraryEvent::Held { ticket: *ticket, tracks: vec![Some(3), None, Some(5)] };
        let effects = update(&mut app, Message::LibraryEvent(held));
        assert_eq!(queued_ids(&app), [3, 5]);
        assert_eq!(current_id(&app), Some(3));
        assert_eq!(app.playback.transport(), playback::Transport::Playing);
        assert!((30_000..32_000).contains(&app.playback.position_ms()), "{}", app.playback.position_ms());
        // The play it was, with what was made of it; and who asked for what.
        let told = room_commands(&effects).into_iter().find_map(|command| match command {
            Command::Tell(told) => Some(told),
            _ => None,
        });
        assert_eq!(told.unwrap().play, Some(7));
        let row = room::hosted(&app).unwrap();
        assert!(row.badges.len() == 1 && row.badges[0].mine);
        assert_eq!(app.room.added(app.queue.entries()[1].key).as_deref(), Some("Sam"));
        assert_eq!(app.room.threshold(), room::Threshold::One);
        // Its files are kept by nobody unless it says so itself.
        assert!(!app.room.keeping());

        // Sam is there, unasked, and may do what he could; his word on the
        // play counts as before.
        let effects = update(&mut app, in_room(Heard::Returned {
            peer: 1,
            member: 2,
            was: 2,
            name: "Sam".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: Default::default(),
        }));
        assert!(room_commands(&effects).contains(&Command::Let { peer: 1, requests: true }));
        assert_eq!(app.room.guests()[0].queueing, room::Queueing::All);
        let love = Reactions::default().toggled(Reaction::Love);
        let _ = update(&mut app, in_room(Heard::Reacted { peer: 1, play: 7, reactions: love }));
        assert_eq!(room::hosted(&app).unwrap().badges.len(), 2);

        // The next song is the next play.
        let effects = update(&mut app, Message::NextPressed);
        let told = room_commands(&effects).into_iter().find_map(|command| match command {
            Command::Tell(told) => Some((told.play, told.by)),
            _ => None,
        });
        assert_eq!(told, Some((Some(8), Some(sam))));
    }

    #[test]
    fn a_host_whose_room_is_anothers_hears_its_own_song_to_the_end_and_then_the_room() {
        use crate::audio::{Arriving, Timeline};
        use crate::platform::room::{test_invite, Entered, Hands, Heard, Timing};

        let folder = tempfile::tempdir().unwrap();
        for playing in [true, false] {
            let mut app = app_with_tracks(3);
            let (ticket, _) = loaded(&update(&mut app, Message::TrackPressed(Listing::Library, 1)));
            if !playing {
                let _ = update(&mut app, Message::PlayPausePressed);
            }
            let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
            let _ = update(&mut app, in_room(Heard::Opened(Ok(test_invite()))));
            let _ = update(&mut app, in_room(Heard::Hands(Hands::Gave(1))));
            let entered = Entered { member: 1, me: Some(0), ..Entered::test("Sam") };
            let effects = update(&mut app, in_room(Heard::Followed(entered)));
            assert_eq!(app.room.stage(), room::Stage::Guest);
            // Its own song goes on, and what was behind it does not.
            assert!(
                !commands(&effects).iter().any(|command| !matches!(command, audio::Command::Unqueue)),
                "{effects:?}"
            );
            let is = if playing { playback::Transport::Playing } else { playback::Transport::Paused };
            assert_eq!(app.playback.transport(), is);
            // Paused, there is nothing to wait for.
            assert_eq!((app.room.can_listen(), app.room.tunes_in()), (playing, playing));

            let source = Arriving::create(folder.path().join(playing.to_string()), 1_000).unwrap();
            let _ = update(&mut app, in_room(Heard::Offered { track: 1, source, next: false }));
            let timeline = Timeline {
                position: Duration::from_secs(30),
                at: std::time::Instant::now(),
                playing: true,
            };
            let effects = update(&mut app, in_room(Heard::Timed(Some(Timing { track: 1, timeline }))));
            assert_eq!(streamed(&effects).len(), usize::from(!playing));
            if !playing {
                assert!(app.room.listening());
                continue;
            }

            let ended = Message::Player(audio::Event::Finished { ticket });
            let effects = update(&mut app, ended);
            assert!(app.room.listening() && !loads_own(&effects));
            assert_eq!(streamed(&effects).len(), 1);
        }
    }

    #[test]
    fn a_paused_host_hears_the_room_of_another_only_if_it_gave_it_away_itself() {
        use crate::audio::{Arriving, Timeline};
        use crate::platform::room::{test_invite, Entered, Hands, Heard, Timing};

        let pressed = || Message::PlayPausePressed;
        let taken = || Message::Interruption(interruption::Message::StayPaused);
        let call = || Message::Interruption(interruption::Message::Interrupted);
        let folder = tempfile::tempdir().unwrap();
        for (index, (gives, before, listens)) in [
            (true, vec![pressed()], true),
            // It lost the room.
            (false, vec![pressed()], false),
            // Its headphones went, or a sleep timer ran out, also after it had
            // paused itself; or there is a call.
            (true, vec![taken()], false),
            (true, vec![pressed(), taken()], false),
            (true, vec![pressed(), call()], false),
            // It played since.
            (true, vec![taken(), pressed(), pressed()], true),
        ]
        .into_iter()
        .enumerate()
        {
            let mut app = app_with_tracks(3);
            let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
            let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
            let _ = update(&mut app, in_room(Heard::Opened(Ok(test_invite()))));
            for message in before {
                let _ = update(&mut app, message);
            }
            assert_eq!(app.playback.transport(), playback::Transport::Paused);
            if gives {
                let _ = update(&mut app, in_room(Heard::Hands(Hands::Gave(1))));
            }
            let entered = Entered { member: 1, me: Some(0), ..Entered::test("Sam") };
            let _ = update(&mut app, in_room(Heard::Followed(entered)));
            let source = Arriving::create(folder.path().join(index.to_string()), 1_000).unwrap();
            let _ = update(&mut app, in_room(Heard::Offered { track: 1, source, next: false }));
            let timeline = Timeline {
                position: Duration::from_secs(30),
                at: std::time::Instant::now(),
                playing: true,
            };
            let effects = update(&mut app, in_room(Heard::Timed(Some(Timing { track: 1, timeline }))));
            assert_eq!(streamed(&effects).len(), usize::from(listens), "{index}");
            assert_eq!((app.room.listening(), app.room.can_listen()), (listens, !listens), "{index}");
        }
    }

    /// Has `app`, a guest, host the room, whose queue is the tracks 3 and 5 of
    /// its own library, and one it has not; asked for by nobody.
    fn comes_to_host(app: &mut Model, estate: crate::platform::room::Estate) -> Vec<Effect> {
        comes_to_host_with(app, estate, &[Some(3), None, Some(5)])
    }

    /// Of the room's songs, its library has those that `holds` says.
    fn comes_to_host_with(
        app: &mut Model,
        estate: crate::platform::room::Estate,
        holds: &[Option<i64>],
    ) -> Vec<Effect> {
        use crate::library::TrackIdentity;
        use crate::platform::room::{test_invite, Due, Estate, Heard};

        let due = |title: &str| Due {
            song: TrackIdentity { title: title.to_owned(), ..TrackIdentity::default() },
            by: None,
        };
        let title = |held: &Option<i64>| held.map_or("Not here".to_owned(), |id| format!("Track {id:03}"));
        let songs = holds.iter().map(|held| due(&title(held))).collect();
        let _ = update(app, in_room(Heard::Estate(Estate { songs, play: 7, ..estate })));
        let mut effects = update(app, in_room(Heard::Hosts(test_invite())));
        let [LibraryCommand::FindHeld { ticket, .. }] = library_commands(&effects)[..] else {
            panic!("the library is not asked: {effects:?}");
        };
        let held = LibraryEvent::Held { ticket: *ticket, tracks: holds.to_vec() };
        effects.extend(update(app, Message::LibraryEvent(held)));
        effects
    }

    fn plays_the_room() -> crate::platform::room::Estate {
        crate::platform::room::Estate { playing: true, ..Default::default() }
    }

    #[test]
    fn a_guest_that_hosts_goes_on_with_its_own_music_and_the_rooms_comes_behind_it() {
        use crate::platform::room::{Command, Hands, Heard};

        let folder = tempfile::tempdir().unwrap();
        for paused in [false, true] {
            let folder = folder.path().join(paused.to_string());
            std::fs::create_dir(&folder).unwrap();
            let mut app = hears_a_room(&folder);
            let _ = update(&mut app, Message::TrackPressed(Listing::Library, 2));
            if paused {
                let _ = update(&mut app, Message::PlayPausePressed);
            }
            let is = app.playback.transport();
            let _ = update(&mut app, in_room(Heard::Hands(Hands::OfferedMe)));
            let asked = room::handing::asked_to_host(&app).unwrap();
            assert!(asked.contains("Your music plays from then on, then the room's queue."), "{asked}");
            let effects = comes_to_host(&mut app, plays_the_room());
            // Nothing is started, stopped or paused; only what is behind it is
            // another.
            let touches = |command: &&&audio::Command| !matches!(command, audio::Command::Queue { .. });
            assert_eq!(commands(&effects).iter().filter(touches).count(), 0, "{effects:?}");
            assert_eq!(app.playback.transport(), is);
            // What the room was in is behind it; the rest of her own is behind
            // the room's.
            assert_eq!((current_id(&app), queued_ids(&app)), (Some(2), vec![1, 2, 5, 3, 4, 5, 6]));
            let told = room_commands(&effects).into_iter().find_map(|command| match command {
                Command::Tell(told) => Some((told.playing?.title, told.play)),
                _ => None,
            });
            assert_eq!(told, Some(("Track 002".to_owned(), Some(8))));
        }
    }

    #[test]
    fn a_guest_that_hears_the_room_and_hosts_it_has_its_own_queue_behind_the_rooms() {
        let folder = tempfile::tempdir().unwrap();
        for shuffled in [false, true] {
            let folder = folder.path().join(shuffled.to_string());
            std::fs::create_dir(&folder).unwrap();
            let mut app = hears_a_room(&folder);
            // It went on to its own music, and back to the room.
            let _ = update(&mut app, Message::TrackPressed(Listing::Library, 2));
            if shuffled {
                let _ = update(&mut app, Message::ShufflePressed);
            }
            let own = queued_ids(&app);
            let at = app.queue.current_index().unwrap();
            let _ = update(&mut app, Message::Room(room::Message::ListenPressed));
            assert!(app.room.listening());
            let _ = comes_to_host(&mut app, plays_the_room());
            assert_eq!(current_id(&app), Some(3));
            assert!((30_000..32_000).contains(&app.playback.position_ms()));
            assert_eq!(app.playback.transport(), playback::Transport::Playing);
            let mut expected = own.clone();
            expected.splice(at..at, [3, 5]);
            assert_eq!(queued_ids(&app), expected);
            // The order it was queued in is there to go back to.
            assert_eq!(app.queue.shuffled(), shuffled);
            if shuffled {
                let _ = update(&mut app, Message::ShufflePressed);
                assert_eq!(queued_ids(&app), [1, 3, 5, 2, 3, 4, 5, 6]);
                assert_eq!(app.queue.current_index(), Some(1));
            }
        }
    }

    #[test]
    fn a_guest_asked_to_host_is_told_of_the_songs_it_has_not_kept_while_there_are_any() {
        use crate::platform::room::{Hands, Heard};

        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        let _ = update(&mut app, in_room(Heard::Hands(Hands::OfferedMe)));
        let warns = |app: &Model| {
            let asked = room::handing::asked_to_host(app).unwrap();
            asked.ends_with(" Songs from this room you have not kept yet are lost when you host.")
        };
        // One that is still arriving, or that only follows, cannot be kept.
        assert!(!warns(&app));
        let _ = update(&mut app, in_room(Heard::Received { track: 1, whole: true }));
        assert!(warns(&app));
        // Nor can any where the host lets none be.
        let _ = update(&mut app, in_room(Heard::Keeping(false)));
        assert!(!warns(&app));
        let _ = update(&mut app, in_room(Heard::Keeping(true)));
        assert!(warns(&app));
        let kept = room::Message::TrackKept {
            session: 1,
            track: 1,
            kept: Ok(room::kept::Kept { path: folder.path().join("kept.flac"), already: false }),
        };
        let _ = update(&mut app, Message::Room(kept));
        assert!(!warns(&app));
    }

    #[test]
    fn a_song_plays_to_its_end_when_the_next_host_has_nothing_to_play_and_then_nothing_does() {
        use crate::platform::room::{Entered, Heard, Member, Programme, Timing};

        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        // It has a song of its own on too, which waits.
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 5));
        let effects = update(&mut app, Message::Room(room::Message::ListenPressed));
        let ticket = streamed(&effects)[0];
        let seconds = Duration::from_secs;
        for event in [
            audio::Event::Started { ticket, duration: Some(seconds(200)) },
            audio::Event::Position { ticket, position: seconds(40) },
        ] {
            let _ = update(&mut app, Message::Player(event));
        }
        let title = |app: &Model| view::current_details(app).map(|details| details.title.to_string());
        let entered = Entered { member: 2, ..Entered::test("Sam") };
        let effects = update(&mut app, in_room(Heard::Followed(entered)));
        assert_eq!(commands(&effects), [&audio::Command::Unqueue]);
        let paused = |track| Heard::Timed(Some(Timing {
            track,
            timeline: audio::Timeline { position: seconds(0), at: std::time::Instant::now(), playing: false },
        }));
        let people = vec![Member { id: Some(1), name: "Me".to_owned() }];
        let told = Programme { people, ..Programme::default() };
        for said in [paused(8), Heard::Told(told), Heard::Timed(None), Heard::Withdrawn(9)] {
            let effects = update(&mut app, in_room(said));
            assert_eq!(commands(&effects), Vec::<&audio::Command>::new());
            assert_eq!(title(&app).as_deref(), Some("Track 003"));
            assert_eq!((app.room.position_ms(), app.room.duration_ms()), (40_000, Some(200_000)));
            assert_eq!(app.room.note(), None);
            assert!(interruption::pausable(&app));
        }

        let _ = update(&mut app, Message::Player(audio::Event::Finished { ticket }));
        assert_eq!(title(&app), None);
        assert!(!room::shows_own(&app) && !interruption::pausable(&app));
        assert_eq!((app.room.position_ms(), app.room.duration_ms()), (0, None));
        assert_eq!(app.room.note().as_deref(), Some("Nothing is playing."));
        // There is nothing to stop, and what comes next is heard.
        let _ = update(&mut app, Message::PlayPausePressed);
        assert!(app.room.listening());
        let effects = update(&mut app, in_room(Heard::Timed(Some(Timing {
            track: 2,
            timeline: audio::Timeline { position: seconds(0), at: std::time::Instant::now(), playing: true },
        }))));
        assert_eq!(streamed(&effects).len(), 1);
        assert_eq!(app.room.note(), None);
    }

    #[test]
    fn a_guests_bar_has_the_time_of_the_song_it_names_or_none() {
        use crate::library::received::Received;
        use crate::platform::room::{Hands, Heard, Programme, Timing};

        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        let _ = update(&mut app, in_room(Heard::Hands(Hands::Waiting)));
        let queued = (1 << 62) + 2;
        for event in [
            audio::Event::Started { ticket: queued, duration: Some(Duration::from_secs(25)) },
            audio::Event::Position { ticket: queued, position: Duration::from_secs(9) },
        ] {
            let _ = update(&mut app, Message::Player(event));
        }
        // The engine went on to a song nobody named yet.
        assert_eq!(app.room.playing().unwrap().title, "Track 003");
        assert_eq!((app.room.position_ms(), app.room.duration_ms()), (0, None));
        let read = Received { title: Some("Next".to_owned()), ..Received::default() };
        let read = room::Message::TrackRead { session: 1, track: 2, read: Some(Box::new(read)) };
        let _ = update(&mut app, Message::Room(read));
        assert_eq!(app.room.playing().unwrap().title, "Next");
        assert_eq!((app.room.position_ms(), app.room.duration_ms()), (9_000, Some(25_000)));
        // It is what played last, and one row also once a host says so.
        let rows = |app: &Model| {
            let row = |row: room::Row| (row.song.title, row.plays);
            room::rows(app).into_iter().map(row).collect::<Vec<_>>()
        };
        let both = [("Next".to_owned(), true), ("Track 003".to_owned(), false)];
        assert_eq!(rows(&app), both);
        let next = app.room.playing().cloned();
        let _ = update(&mut app, in_room(Heard::Hands(Hands::Back)));
        let told = Programme { playing: next, play: Some(8), ..Programme::default() };
        let _ = update(&mut app, in_room(Heard::Told(told)));
        let timeline = |playing| audio::Timeline {
            position: Duration::from_secs(9),
            at: std::time::Instant::now(),
            playing,
        };
        let timed = |playing| Heard::Timed(Some(Timing { track: 2, timeline: timeline(playing) }));
        let _ = update(&mut app, in_room(timed(true)));
        assert_eq!(rows(&app), both);
        let _ = update(&mut app, in_room(timed(false)));
        assert!(!rows(&app)[0].1);
        let _ = update(&mut app, in_room(Heard::Hands(Hands::Waiting)));
        // It ended, and nobody says what is next.
        let _ = update(&mut app, Message::Player(audio::Event::Finished { ticket: queued }));
        assert!(app.room.silent());
    }

    #[test]
    fn a_song_plays_on_until_the_next_hosts_is_known_to_be_here_or_not() {
        use crate::audio::Arriving;
        use crate::platform::room::{Entered, Hands, Heard, Programme, Song, Timing};

        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        // It went on to the next by itself as it changed hosts.
        let started = audio::Event::Started { ticket: (1 << 62) + 2, duration: Some(Duration::from_secs(100)) };
        let _ = update(&mut app, in_room(Heard::Hands(Hands::Waiting)));
        let _ = update(&mut app, Message::Player(started));
        let _ = update(&mut app, in_room(Heard::Followed(Entered { member: 2, ..Entered::test("Sam") })));
        let else_ = Song { title: "Else".to_owned(), artist: String::new(), album: String::new(), year: None };
        let told = Programme { playing: Some(else_), play: Some(9), ..Programme::default() };
        let _ = update(&mut app, in_room(Heard::Told(told)));
        let song = crate::library::TrackIdentity { title: "Else".to_owned(), ..Default::default() };
        let _ = update(&mut app, in_room(Heard::Named { track: 7, song }));
        let source = Arriving::create(folder.path().join("7"), 1_000).unwrap();
        let _ = update(&mut app, in_room(Heard::Offered { track: 7, source, next: false }));
        let timeline = audio::Timeline {
            position: Duration::from_secs(12),
            at: std::time::Instant::now(),
            playing: true,
        };
        let effects = update(&mut app, in_room(Heard::Timed(Some(Timing { track: 7, timeline }))));
        assert_eq!(commands(&effects), Vec::<&audio::Command>::new());
        let effects = update(&mut app, in_room(Heard::Owned { track: 7, source: None }));
        assert_eq!(streamed(&effects).len(), 1);
    }

    #[test]
    fn a_host_is_told_whether_the_guest_it_asked_said_no_or_is_gone() {
        use crate::platform::room::{test_invite, Hands, Heard};

        let mut app = app_with_tracks(3);
        let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
        let _ = update(&mut app, in_room(Heard::Opened(Ok(test_invite()))));
        let _ = update(&mut app, in_room(Heard::Asked {
            peer: 1,
            name: "Ada".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: Default::default(),
        }));
        settle_rows(&mut app);
        let _ = update(&mut app, Message::Room(room::Message::AcceptPressed(1)));
        for (news, says) in [
            (Hands::NotTaken(1), "Ada does not take the room. You are still the host."),
            (Hands::Vanished(1), "Ada is not there any more. You are still the host."),
        ] {
            let _ = update(&mut app, in_room(Heard::Hands(news)));
            assert_eq!(app.room.standing_note().as_deref(), Some(says));
        }
    }

    #[test]
    fn whether_one_hosts_is_asked_in_front_until_it_is_answered_or_put_away() {
        use crate::platform::room::{Hands, Heard, HOST_PEER};

        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        let shown = |app: &Model| room::handing::asks_in_front(app).map(|(question, _)| question);
        assert_eq!((shown(&app), room_shade::questions(&app)), (None, Vec::new()));
        for (asks, says, no_more) in [
            (Hands::OfferedMe, "Alex asks you to host this room.", Hands::OfferedNoMore),
            (Hands::AskMe, "Alex is gone. Do you want to host this room?", Hands::AskedNoMore),
        ] {
            let _ = update(&mut app, in_room(Heard::Hands(asks)));
            assert_eq!(shown(&app).as_deref(), Some(says));
            // Not by a press that was on its way as it came, or as the app did.
            assert!(!app.room.is_settled(HOST_PEER));
            settle_rows(&mut app);
            assert!(app.room.is_settled(HOST_PEER));
            let _ = update(&mut app, Message::Links(links::Message::Focused));
            assert!(!app.room.is_settled(HOST_PEER));
            settle_rows(&mut app);
            // Put away, it still waits.
            let _ = update(&mut app, Message::Room(room::Message::HostPutAway));
            assert_eq!(shown(&app), None);
            assert_eq!(room_shade::questions(&app)[0].title, says);
            let _ = update(&mut app, in_room(Heard::Hands(no_more)));
            assert_eq!(room_shade::questions(&app), []);
        }
    }

    #[test]
    fn a_new_host_is_told_how_many_of_the_queued_songs_it_does_not_have() {
        let folder = tempfile::tempdir().unwrap();
        for (index, holds, said) in [
            (0, [None, None, None, None], "None of the queued songs are in your library. Play something for the room."),
            (1, [Some(3), None, None, Some(5)], "2 of 4 queued songs are not in your library and are left out."),
            (2, [Some(3), None, Some(4), Some(5)], "1 of 4 queued songs is not in your library and is left out."),
        ] {
            let folder = folder.path().join(index.to_string());
            std::fs::create_dir(&folder).unwrap();
            let mut app = hears_a_room(&folder);
            let _ = comes_to_host_with(&mut app, plays_the_room(), &holds);
            let note = app.room.standing_note().unwrap();
            assert!(note.ends_with(said), "{note}");
        }

        // Its own song, which is only paused, makes that no old news.
        let folder = folder.path().join("own");
        std::fs::create_dir(&folder).unwrap();
        let mut app = hears_a_room(&folder);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 2));
        let _ = update(&mut app, Message::PlayPausePressed);
        let _ = comes_to_host_with(&mut app, plays_the_room(), &[None, None]);
        let _ = update(&mut app, Message::VolumeChanged(40));
        let note = app.room.standing_note().unwrap();
        assert!(note.starts_with("You host this room now.") && note.ends_with("Play something for the room."), "{note}");
        let _ = update(&mut app, Message::PlayPausePressed);
        assert_eq!(app.room.standing_note(), None);
    }

    #[test]
    fn a_guest_that_hosts_a_room_with_nothing_for_it_goes_on_with_its_own_music() {
        use crate::platform::room::{test_invite, Heard};

        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 2));
        let effects = update(&mut app, in_room(Heard::Hosts(test_invite())));
        let [LibraryCommand::FindHeld { ticket, .. }] = library_commands(&effects)[..] else {
            panic!("the library is not asked: {effects:?}");
        };
        let held = LibraryEvent::Held { ticket: *ticket, tracks: Vec::new() };
        let effects = update(&mut app, Message::LibraryEvent(held));
        assert_eq!(commands(&effects), Vec::<&audio::Command>::new());
        assert_eq!(app.playback.transport(), playback::Transport::Playing);
    }

    #[test]
    fn a_guest_that_paused_the_room_and_hosts_it_goes_on_where_the_room_is() {
        use crate::audio::Timeline;
        use crate::platform::room::{Heard, Timing};

        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        let _ = update(&mut app, Message::PlayPausePressed);
        assert!(!app.room.listening());
        let timeline = Timeline {
            position: Duration::from_secs(90),
            at: std::time::Instant::now(),
            playing: true,
        };
        let _ = update(&mut app, in_room(Heard::Timed(Some(Timing { track: 1, timeline }))));
        let _ = comes_to_host(&mut app, plays_the_room());
        assert_eq!(current_id(&app), Some(3));
        assert!((90_000..92_000).contains(&app.playback.position_ms()), "{}", app.playback.position_ms());
    }

    #[test]
    fn what_is_kept_of_a_room_is_for_the_one_who_was_its_host_and_for_the_next_to_say() {
        let folder = tempfile::tempdir().unwrap();
        for (theirs, own) in [(true, true), (true, false), (false, true)] {
            let folder = folder.path().join(format!("{theirs}{own}"));
            std::fs::create_dir(&folder).unwrap();
            let mut app = hears_a_room(&folder);
            let _ = update(&mut app, Message::Room(room::Message::KeepingChosen(own)));
            let effects = comes_to_host(&mut app, crate::platform::room::Estate {
                keeping: theirs,
                ..plays_the_room()
            });
            assert_eq!(app.room.keeping(), theirs && own);
            let said = crate::platform::room::Command::Keeping(theirs && own);
            assert!(room_commands(&effects).contains(&said));
        }
    }

    /// A host that plays the first of its three tracks to Ada and Bo.
    fn hosts_two() -> Model {
        use crate::platform::room::{test_invite, Heard};

        let mut app = app_with_tracks(3);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
        let _ = update(&mut app, in_room(Heard::Opened(Ok(test_invite()))));
        for (peer, name) in [(1, "Ada"), (2, "Bo")] {
            let _ = update(&mut app, in_room(Heard::Asked {
                peer,
                name: name.to_owned(),
                sound: true,
                votes: true,
                hands: true,
                standing: Default::default(),
            }));
            let _ = accept(&mut app, peer);
        }
        app
    }

    #[test]
    fn a_room_offered_to_a_guest_that_goes_can_be_offered_to_another() {
        use crate::platform::room::{Hands, Heard};

        for goes in [0, 1, 2] {
            let mut app = hosts_two();
            let _ = update(&mut app, Message::Room(room::Message::OfferPressed(Some(1))));
            assert!(!app.room.may_host(&app.room.guests()[1]));
            let _ = match goes {
                0 => update(&mut app, in_room(Heard::Left(1))),
                1 => update(&mut app, Message::Room(room::Message::RemovePressed(1))),
                _ => {
                    let _ = update(&mut app, in_room(Heard::Hands(Hands::Paused)));
                    // Nor does the offer hide that the room stands still.
                    assert!(app.room.standing_note().unwrap().contains("out of reach"));
                    update(&mut app, in_room(Heard::Hands(Hands::GoesOn)))
                }
            };
            let bo = app.room.guests().last().unwrap();
            assert!(app.room.may_host(bo), "{goes}");
            assert_eq!(app.room.standing_note(), None);
        }
    }

    #[test]
    fn a_room_that_goes_on_while_another_is_opened_can_be_gone_on_without_the_others_again() {
        use crate::platform::room::{Command, Hands, Heard};

        let mut app = hosts_two();
        let press = || Message::Room(room::Message::GoOnPressed);
        for _ in 0..2 {
            let _ = update(&mut app, in_room(Heard::Hands(Hands::Paused)));
            app.room.stood_long();
            assert_eq!(update(&mut app, press()), [Effect::Room(Command::Reopen)]);
            assert!(app.room.standing_note().unwrap().starts_with("Opening"));
            let _ = update(&mut app, in_room(Heard::Hands(Hands::GoesOn)));
            assert_eq!(app.room.standing_note(), None);
        }
        // One that could not be opened says why, and can be tried again.
        let _ = update(&mut app, in_room(Heard::Hands(Hands::Paused)));
        app.room.stood_long();
        let _ = update(&mut app, press());
        let _ = update(&mut app, in_room(Heard::Reopened(Err("No network.".to_owned()))));
        assert_eq!(app.room.standing_note().as_deref(), Some("No network."));
        assert!(app.room.may_go_on());
        let _ = update(&mut app, in_room(Heard::Hands(Hands::GoesOn)));
        assert_eq!(app.room.standing_note(), None);
    }

    #[test]
    fn a_guest_that_said_yes_waits_for_the_room_until_that_comes_to_nothing() {
        use crate::platform::room::{Hands, Heard};

        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        let hands = |app: &mut Model, news| drop(update(app, in_room(Heard::Hands(news))));
        let yes = |app: &mut Model| {
            settle_rows(app);
            let _ = update(app, Message::Room(room::Message::HostAnswered(true)));
        };
        let coming = Some("The room is coming over to you\u{2026}".to_owned());
        hands(&mut app, Hands::OfferedMe);
        yes(&mut app);
        assert_eq!(app.room.host_away(), coming);
        hands(&mut app, Hands::OfferedNoMore);
        assert_eq!(app.room.host_away(), None);

        // The host is gone: it is asked no more as it said yes.
        hands(&mut app, Hands::Waiting);
        hands(&mut app, Hands::AskMe);
        yes(&mut app);
        hands(&mut app, Hands::AskedNoMore);
        assert_eq!(app.room.host_away(), coming);
        // Without that yes, another is.
        hands(&mut app, Hands::AskMe);
        hands(&mut app, Hands::AskedNoMore);
        assert_eq!(app.room.host_away().as_deref(), Some("Waiting for Alex\u{2026}"));
    }

    #[test]
    fn a_guest_votes_again_with_the_next_host_and_votes_are_nothing_that_goes_along() {
        use crate::platform::room::{Command, Entered, Heard, Programme, Tally};

        let mut app = hosts_two();
        // Of two it takes both.
        let _ = update(&mut app, Message::Room(room::Message::VotesChosen(room::Threshold::ThreeQuarters)));
        let voted = Heard::Voted { peer: 1, play: 1, skip: true };
        let effects = update(&mut app, in_room(voted));
        assert!(room_commands(&effects).iter().any(|command| matches!(command, Command::Tell(_))));
        assert_eq!(estate(&effects), None);

        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        let told = |votes| Heard::Told(Programme {
            playing: Some(crate::platform::room::Song {
                title: "Track 003".to_owned(),
                artist: "Someone".to_owned(),
                album: String::new(),
                year: None,
            }),
            play: Some(7),
            votes,
            ..Programme::default()
        });
        let tally = Some(Tally { has: 0, needs: 1 });
        let vote = Command::Vote { play: 7, skip: true };
        let _ = update(&mut app, in_room(told(tally)));
        let press = Message::Room(room::Message::VotePressed { play: 7, skip: true });
        assert_eq!(room_commands(&update(&mut app, press)), std::slice::from_ref(&vote));
        let _ = update(&mut app, in_room(Heard::Followed(Entered { member: 2, ..Entered::test("Sam") })));
        // Not before the new host takes votes, and once.
        assert_eq!(room_commands(&update(&mut app, in_room(told(None)))), []);
        assert_eq!(room_commands(&update(&mut app, in_room(told(tally)))), [vote]);
        assert_eq!(room_commands(&update(&mut app, in_room(told(tally)))), []);
    }

    #[test]
    fn who_was_put_out_is_let_in_unasked_by_no_host_of_the_room() {
        use crate::platform::room::friends::{test_friend, PutOut};

        let [ada, bo] = [(1, "Ada"), (2, "Bo")].map(|(n, name)| test_friend(n, name).id);
        let mut out = PutOut::default();
        out.add(ada);
        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        let _ = comes_to_host(&mut app, crate::platform::room::Estate { out: out.clone(), ..plays_the_room() });
        assert!(app.room.turned_out(ada) && !app.room.turned_out(bo));
        // And it tells the next one.
        let sam = crate::platform::room::Heard::Returned {
            peer: 1,
            member: 2,
            was: 2,
            name: "Sam".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: Default::default(),
        };
        assert_eq!(estate(&update(&mut app, in_room(sam))).unwrap().out, out);
    }

    /// Whether a track of the library is started.
    fn loads_own(effects: &[Effect]) -> bool {
        commands(effects).iter().any(|command| matches!(command, audio::Command::Load { .. }))
    }

    #[test]
    fn the_songs_that_are_here_play_on_while_a_room_has_no_host() {
        use crate::platform::room::{Entered, Hands, Heard};

        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        let _ = update(&mut app, in_room(Heard::Hands(Hands::Waiting)));
        assert_eq!(app.room.host_away().as_deref(), Some("Waiting for Alex\u{2026}"));
        assert_eq!(app.room.sync(), None);
        let _ = update(&mut app, in_room(Heard::Hands(Hands::Asking(2))));
        assert_eq!(app.room.host_away().as_deref(), Some("Asking Sam to host\u{2026}"));

        // The engine goes on to the next by itself, which the host, being
        // gone, says nothing of: it is not taken back to the one before.
        let queued = (1 << 62) + 2;
        let started = audio::Event::Started { ticket: queued, duration: Some(Duration::from_secs(100)) };
        let _ = update(&mut app, Message::Player(started));
        // However long ago that was, and also of one that is there and stands
        // still.
        app.room.went_on_long_ago();
        for news in [Hands::Asking(2), Hands::StandsStill] {
            let _ = update(&mut app, in_room(Heard::Hands(news)));
            let effects = update(&mut app, in_room(Heard::Withdrawn(9)));
            assert_eq!(commands(&effects), Vec::<&audio::Command>::new());
        }

        // With a host again, what it says counts.
        let entered = Entered { member: 2, ..Entered::test("Sam") };
        let _ = update(&mut app, in_room(Heard::Followed(entered)));
        assert_eq!(app.room.host_away(), None);
        assert_eq!(app.room.host(), Some("Sam"));
        assert!(app.room.listening());
    }

    #[test]
    fn a_host_goes_on_without_those_who_are_out_of_reach_once_it_waited_long_enough() {
        use crate::platform::room::{test_invite, Command, Hands, Heard};

        let mut app = app_with_tracks(3);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
        let _ = update(&mut app, in_room(Heard::Opened(Ok(test_invite()))));
        for (peer, name) in [(1, "Ada"), (2, "Bo")] {
            let _ = update(&mut app, in_room(Heard::Asked {
                peer,
                name: name.to_owned(),
                sound: true,
                votes: true,
                hands: true,
                standing: Default::default(),
            }));
            let _ = accept(&mut app, peer);
        }
        let chosen = room::Message::QueueingChosen(1, room::Queueing::Singles);
        let _ = update(&mut app, Message::Room(chosen));

        let effects = update(&mut app, in_room(Heard::Hands(Hands::Paused)));
        assert!(matches!(&effects[..], [Effect::WatchRoomStill { session: 1, .. }]), "{effects:?}");
        assert_eq!(app.playback.transport(), playback::Transport::Playing);
        // Not before: what is said early changes nothing.
        let press = || Message::Room(room::Message::GoOnPressed);
        let _ = update(&mut app, Message::Room(room::Message::StoodStill(1)));
        assert!(!app.room.may_go_on());
        assert_eq!(update(&mut app, press()), []);
        app.room.stood_long();
        assert!(app.room.may_go_on());
        assert_eq!(update(&mut app, press()), [Effect::Room(Command::Reopen)]);
        assert_eq!(update(&mut app, press()), []);

        let effects = update(&mut app, in_room(Heard::Reopened(Ok(test_invite()))));
        assert_eq!(commands(&effects), Vec::<&audio::Command>::new());
        assert!(app.room.guests().is_empty() && !app.room.may_go_on());
        assert_eq!(
            app.room.standing_note().as_deref(),
            Some("The others may go on without you. They need your new link.")
        );
        // The new link knows of nothing, and is told what plays.
        assert!(room_commands(&effects).iter().any(|command| matches!(command, Command::Tell(_))));
        assert!(room_commands(&effects).iter().any(|command| matches!(command, Command::Carry { .. })));
        // Who was there still comes along, with what she may do.
        let effects = update(&mut app, in_room(Heard::Returned {
            peer: 1,
            member: 3,
            was: 1,
            name: "Ada".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: Default::default(),
        }));
        assert!(room_commands(&effects).contains(&Command::Let { peer: 1, requests: true }));
        assert_eq!(app.room.guests()[0].queueing, room::Queueing::Singles);
    }

    #[test]
    fn a_guest_of_a_room_without_sound_has_the_bar_show_what_plays_while_it_plays_nothing() {
        use crate::platform::room::{test_invite, Entered, Event, Heard, Programme, Song};

        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        let song = Song {
            title: "One".to_owned(),
            artist: "Someone".to_owned(),
            album: String::new(),
            year: None,
        };
        let told = Heard::Told(Programme {
            playing: Some(song.clone()),
            ..Programme::default()
        });

        // A host from before rooms had sound: it tells what plays.
        let mut app = app_with_tracks(2);
        let pasted = room::Message::JoinPressed(test_invite().to_string());
        let _ = update(&mut app, Message::Room(pasted));
        let entered = Entered {
            sound: false,
            ..Entered::test("Studio")
        };
        let _ = update(&mut app, linked(Heard::Joined(Ok(entered))));
        assert_eq!(room::showing(&app), None);
        let _ = update(&mut app, linked(told));
        assert_eq!(room::showing(&app), Some(&song));

        // A track of its own that plays is what the bar shows; paused, the
        // room's again, until the room is left.
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        assert_eq!(room::showing(&app), None);
        let _ = update(&mut app, Message::PlayPausePressed);
        assert_eq!(room::showing(&app), Some(&song));
        let _ = update(&mut app, Message::Room(room::Message::LeavePressed));
        assert_eq!(room::showing(&app), None);
    }

    #[test]
    fn a_room_takes_a_guests_player_over_and_gives_it_back_where_it_was() {
        use crate::audio::{Arriving, Timeline};
        use crate::platform::room::{test_invite, Entered, Event, Heard, Programme, Song, Timing};

        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        let song = Song {
            title: "One".to_owned(),
            artist: "Someone".to_owned(),
            album: String::new(),
            year: None,
        };
        let told = Heard::Told(Programme {
            playing: Some(song.clone()),
            ..Programme::default()
        });
        let folder = tempfile::tempdir().unwrap();
        let source = Arriving::create(folder.path().join("1"), 1_000).unwrap();
        let offered = Heard::Offered {
            track: 1,
            source,
            next: false,
        };
        let timed = || {
            Heard::Timed(Some(Timing {
                track: 1,
                timeline: Timeline {
                    position: std::time::Duration::from_secs(30),
                    at: std::time::Instant::now(),
                    playing: true,
                },
            }))
        };

        // A track of its own plays, forty seconds in, as it is let in.
        let mut app = app_with_tracks(2);
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let (ticket, own) = loaded(&effects);
        let position = audio::Event::Position {
            ticket,
            position: std::time::Duration::from_secs(40),
        };
        let _ = update(&mut app, Message::Player(position));
        let pasted = room::Message::JoinPressed(test_invite().to_string());
        let _ = update(&mut app, Message::Room(pasted));
        // Let in, the room takes the player over: its own track is paused
        // where it is, before anything of the room is heard.
        let effects = update(&mut app, linked(Heard::Joined(Ok(Entered::test("Studio")))));
        assert_eq!(commands(&effects), [&audio::Command::Pause]);
        assert_eq!(app.playback.transport(), playback::Transport::Paused);
        let _ = update(&mut app, linked(told));
        assert!(update(&mut app, linked(offered)).is_empty());

        // The host says where the track is: the room's track is loaded.
        let effects = update(&mut app, linked(timed()));
        let [audio::Command::Stream { ticket: rooms, .. }] = commands(&effects)[..] else {
            panic!("the room's track is not loaded: {effects:?}");
        };
        let rooms = *rooms;
        assert_eq!(app.playback.transport(), playback::Transport::Paused);
        assert_eq!(app.playback.position_ms(), 40_000);
        assert_eq!(room::showing(&app), Some(&song));
        assert!(app.room.listening());

        // The bar is the room's: where the track is and what comes next
        // are its host's, and play and pause listen and stop listening.
        assert!(update(&mut app, Message::NextPressed).is_empty());
        assert!(update(&mut app, Message::PreviousPressed).is_empty());
        assert!(update(&mut app, Message::PositionChanged(5_000)).is_empty());
        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(commands(&effects), [&audio::Command::Pause]);
        assert!(!app.room.listening());
        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(commands(&effects), [&audio::Command::Play]);
        assert_eq!(app.playback.transport(), playback::Transport::Paused);
        // What the engine tells of the room's track is the room's.
        let position = audio::Event::Position {
            ticket: rooms,
            position: std::time::Duration::from_secs(31),
        };
        assert!(update(&mut app, Message::Player(position)).is_empty());
        assert_eq!(app.room.position_ms(), 31_000);
        assert_eq!(app.playback.position_ms(), 40_000);

        // A track of its own that is started takes the player back, and
        // the room is listened to again only when asked.
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 2));
        let (_, other) = loaded(&effects);
        assert_ne!(other, own);
        assert!(!app.room.tuned());
        assert_eq!(room::showing(&app), None);
        assert!(update(&mut app, linked(timed())).is_empty());
        let effects = update(&mut app, Message::Room(room::Message::ListenPressed));
        assert!(matches!(commands(&effects)[..], [audio::Command::Stream { .. }]));
        assert_eq!(app.playback.transport(), playback::Transport::Paused);
        assert_eq!(room::showing(&app), Some(&song));

        // The room is left: its files go, and the guest's own track is
        // loaded again, paused.
        let effects = update(&mut app, Message::Room(room::Message::LeavePressed));
        assert!(effects.contains(&Effect::Room(crate::platform::room::Command::Leave)));
        assert!(effects.iter().any(|effect| matches!(effect, Effect::ClearRoomFiles(_))));
        assert!(matches!(
            commands(&effects)[..],
            [audio::Command::Cue { path, .. }] if *path == other
        ));
        assert_eq!(app.playback.transport(), playback::Transport::Paused);
        assert_eq!(room::showing(&app), None);
    }

    #[test]
    fn a_host_names_the_songs_it_sends_and_a_guest_answers_from_its_library() {
        use crate::audio::{Arriving, Timeline};
        use crate::library::TrackIdentity;
        use crate::platform::room::{
            test_invite, Command, Entered, Event, Heard, Mine, Programme, Song, Timing,
        };

        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        // A library whose tracks say who they are by and how long they
        // are; the third has not been read since the update.
        let library = || {
            let mut tracks: Vec<Track> = (1..=3).map(album_track).collect();
            for track in &mut tracks {
                track.artist = Some("Someone".to_owned());
                track.duration_ms = Some(200_000 + 1_000 * u64::try_from(track.id).unwrap());
            }
            tracks[2].metadata_state = crate::library::MetadataState::Pending;
            tracks
        };
        let with_library = || {
            let mut app = Model::default();
            let _ = app.set_tracks(library());
            app.sync_listings();
            app
        };
        let names = |effects: &[Effect]| {
            room_commands(effects).into_iter().find_map(|command| match command {
                Command::Name(songs) => Some(songs),
                _ => None,
            })
        };

        // The host: what plays and what follows are named, before their
        // files are given to send, and again only when they changed.
        let mut host = with_library();
        let _ = update(&mut host, Message::TrackPressed(Listing::Library, 1));
        let _ = update(&mut host, Message::Room(room::Message::CreatePressed));
        let effects = update(&mut host, linked(Heard::Opened(Ok(test_invite()))));
        let named = names(&effects).expect("what plays is named");
        let song = |id: i64| TrackIdentity::of(&library()[usize::try_from(id).unwrap() - 1]);
        assert_eq!(named.first(), Some(&(track_path(1), song(1))));
        let commands_of = room_commands(&effects);
        let at = |wanted: fn(&Command) -> bool| commands_of.iter().position(wanted);
        let name = at(|command| matches!(command, Command::Name(_)));
        let carry = at(|command| matches!(command, Command::Carry { .. }));
        assert!(name < carry && name.is_some(), "{commands_of:?}");
        assert_eq!(names(&update(&mut host, Message::VolumeChanged(40))), None);
        // A track whose tags are still to be read is not named: its file
        // is sent to everyone.
        let effects = update(&mut host, Message::TrackPressed(Listing::Library, 3));
        let named = names(&effects).unwrap_or_default();
        assert!(named.iter().all(|(path, _)| *path != track_path(3)), "{named:?}");
        assert!(room_commands(&effects)
            .iter()
            .any(|command| matches!(command, Command::Carry { playing: Some(path), .. } if *path == track_path(3))));

        // The guest: told the song of a file it is offered, it looks its
        // library through, and says which file of its own it plays.
        let folder = tempfile::tempdir().unwrap();
        let files = std::cell::Cell::new(0);
        let offered = |track: u32| {
            files.set(files.get() + 1);
            let path = folder.path().join(format!("arriving-{}", files.get()));
            Heard::Offered {
                track,
                source: Arriving::create(path, 1_000).unwrap(),
                next: track > 1,
            }
        };
        let named = |track, song| Heard::Named { track, song };
        let owns = |effects: &[Effect]| {
            let owns = |command| match command {
                Command::Own { track, mine } => Some((track, mine)),
                _ => None,
            };
            room_commands(effects).into_iter().filter_map(owns).collect::<Vec<_>>()
        };
        let joined = |own: bool| {
            let mut app = with_library();
            if !own {
                let _ = update(&mut app, Message::Room(room::Message::OwnChosen(false)));
            }
            let pasted = room::Message::JoinPressed(test_invite().to_string());
            let _ = update(&mut app, Message::Room(pasted));
            let _ = update(&mut app, linked(Heard::Joined(Ok(Entered::test("Studio")))));
            app
        };
        let mut guest = joined(true);
        // Not before the file is offered: a song is the song of a file.
        assert_eq!(owns(&update(&mut guest, linked(named(1, song(2))))), []);
        let mine = Mine {
            path: track_path(2),
            size: 1,
            modified_ns: 1,
        };
        assert_eq!(owns(&update(&mut guest, linked(offered(1)))), [(1, Some(mine))]);
        // Answered once.
        assert_eq!(owns(&update(&mut guest, Message::VolumeChanged(40))), []);

        // A song it has not, one two seconds longer than its own, and one
        // whose own track is still to be read: it says it has none, and
        // the host's file comes.
        let mut other = song(2);
        other.title = "Another".to_owned();
        let mut longer = song(1);
        longer.duration_ms = Some(203_000);
        for (track, song) in [(2, other), (3, longer), (4, song(3))] {
            let _ = update(&mut guest, linked(named(track, song)));
            assert_eq!(owns(&update(&mut guest, linked(offered(track)))), [(track, None)]);
        }

        // One that chose to always play the host's file says so of all.
        let mut guest = joined(false);
        let _ = update(&mut guest, linked(named(1, song(2))));
        assert_eq!(owns(&update(&mut guest, linked(offered(1)))), [(1, None)]);

        // Played from its own library, a room's track is the room's: it
        // is counted as no play of the library's track, as none is.
        let mut guest = joined(true);
        let told = Heard::Told(Programme {
            playing: Some(Song {
                title: "Track 002".to_owned(),
                artist: "Someone".to_owned(),
                album: "album".to_owned(),
                year: None,
            }),
            ..Programme::default()
        });
        let _ = update(&mut guest, linked(told));
        let _ = update(&mut guest, linked(named(1, song(2))));
        let _ = update(&mut guest, linked(offered(1)));
        let own = folder.path().join("own.flac");
        std::fs::write(&own, [7; 64]).unwrap();
        let owned = Heard::Owned {
            track: 1,
            source: Some(Arriving::whole(own.clone()).unwrap()),
        };
        let _ = update(&mut guest, linked(owned));
        let timed = Heard::Timed(Some(Timing {
            track: 1,
            timeline: Timeline {
                position: std::time::Duration::ZERO,
                at: std::time::Instant::now(),
                playing: true,
            },
        }));
        let effects = update(&mut guest, linked(timed));
        let [audio::Command::Stream { ticket, source, .. }] = commands(&effects)[..] else {
            panic!("its own file is not loaded: {effects:?}");
        };
        assert_eq!(source.path(), own);
        let ticket = *ticket;
        let seconds = std::time::Duration::from_secs;
        let mut effects = Vec::new();
        for event in [
            audio::Event::Started { ticket, duration: Some(seconds(202)) },
            audio::Event::Position { ticket, position: seconds(150) },
            audio::Event::Position { ticket, position: seconds(202) },
            audio::Event::Finished { ticket },
        ] {
            effects.extend(update(&mut guest, Message::Player(event)));
        }
        let listens = |effect: &Effect| {
            matches!(effect, Effect::Library(LibraryCommand::RecordListen(_)))
        };
        assert!(!effects.iter().any(listens), "{effects:?}");
        assert!(guest.tracks.iter().all(|track| track.play_count == 0));
        // And it is shown as the room's, said to be from the library.
        let details = view::current_details(&guest).expect("something plays");
        assert_eq!(&*details.title, "Track 002");
        assert_eq!(details.field("ROOM", "File"), Some("From your library"));
        // Which can show it.
        assert_eq!(room::library_track(&guest), Some(2));
        assert_eq!(guest.listed_track(Listing::Library, 1).map(|track| track.id), Some(2));
        let shown = show_playing(&mut guest);
        assert!(shown.contains(&Effect::ScrollToRow(Listing::Library, 1)), "{shown:?}");
        // Not once its file is gone, though it is heard on.
        let gone = absent(&guest, 2);
        let _ = update(&mut guest, gone);
        assert!(room::showing(&guest).is_some());
        assert_eq!(room::library_track(&guest), None);
    }

    #[test]
    fn the_file_of_a_rooms_host_is_shown_in_no_list() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        let _ = update(&mut app, Message::SearchChanged("zzzz".to_owned()));
        assert_eq!(room::library_track(&app), None);
        assert!(show_playing(&mut app).is_empty());
        assert_eq!(app.search_query, "zzzz");
    }

    #[test]
    fn a_guest_that_picks_a_song_is_shown_what_plays_in_what_it_picks_from() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = hears_a_room(folder.path());
        let _ = update(&mut app, in_room(crate::platform::room::Heard::Lets(true)));
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 5));
        let pick = |app: &mut Model, message| drop(update(app, Message::Room(message)));
        pick(&mut app, room::Message::PickPressed(room::Picking::Song));
        pick(&mut app, room::Message::PickSearched("Track 003".to_owned()));
        let shown = show_playing(&mut app);
        assert!(shown.contains(&Effect::ScrollToRow(Listing::Request, 4)), "{shown:?}");
        assert_eq!(app.room.pick_query(), "");
        // The playlists it picks from cover the Library.
        pick(&mut app, room::Message::PickPressed(room::Picking::Playlist));
        let shown = show_playing(&mut app);
        assert!(shown.contains(&Effect::ScrollToRow(Listing::Library, 4)), "{shown:?}");
        assert_eq!(app.room.picking(), None);
    }

    #[test]
    fn what_a_guest_asks_for_and_the_host_has_is_queued_from_the_hosts_library() {
        use crate::platform::room::{
            test_invite, Command, Event, Heard, Recording, Reply, Requested, Song,
        };

        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        let asked = |title: &str, duration_ms| Requested {
            song: Song {
                title: title.to_owned(),
                artist: "Someone".to_owned(),
                album: "album".to_owned(),
                year: None,
            },
            size: 9,
            recording: Recording {
                duration_ms,
                ..Recording::default()
            },
        };
        let requested = |request, tracks| Heard::Requested {
            peer: 1,
            request,
            list: None,
            tracks,
        };
        let reply = |request, reply| Command::Reply {
            peer: 1,
            request,
            reply,
        };
        let fetches = |effects: &[Effect]| {
            let fetch = |command: &Command| matches!(command, Command::Fetch { .. });
            room_commands(effects).iter().filter(|command| fetch(command)).count()
        };

        // A host whose library has two songs by Someone, their files
        // there as it read them, and no folder to take a file in.
        let folder = tempfile::tempdir().unwrap();
        let tracks: Vec<Track> = (1..=2)
            .map(|id| {
                let path = folder.path().join(format!("{id}.flac"));
                std::fs::write(&path, [7; 64]).unwrap();
                let metadata = std::fs::metadata(&path).unwrap();
                let mut track = test_track(id, path, Some("album"));
                track.artist = Some("Someone".to_owned());
                track.duration_ms = Some(200_000);
                track.size = metadata.len();
                track.modified_ns = crate::library::modified_ns(&metadata);
                track
            })
            .collect();
        let gone = tracks[1].path.clone();
        let mut app = Model::default();
        let _ = app.set_tracks(tracks);
        app.sync_listings();
        let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
        let _ = update(&mut app, linked(Heard::Opened(Ok(test_invite()))));
        let ada = Heard::Asked {
            peer: 1,
            name: "Ada".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: crate::platform::room::friends::Standing::default(),
        };
        let _ = update(&mut app, linked(ada));
        let _ = accept(&mut app, 1);
        let all = room::Message::QueueingChosen(1, room::Queueing::All);
        let _ = update(&mut app, Message::Room(all));

        // What is asked for is the library's to look for, as the guest
        // named it; until it answers, nothing comes of the request.
        let effects = update(&mut app, linked(requested(4, vec![asked("Track 001", Some(201_000))])));
        let [LibraryCommand::FindHeld { ticket, songs }] = library_commands(&effects)[..] else {
            panic!("the library is not asked: {effects:?}");
        };
        let named = crate::library::TrackIdentity {
            isrc: None,
            recording_id: None,
            title: "Track 001".to_owned(),
            artist: Some("Someone".to_owned()),
            album: Some("album".to_owned()),
            duration_ms: Some(201_000),
        };
        assert_eq!(*songs, [named]);
        assert!(room_commands(&effects).is_empty());
        assert!(queued_ids(&app).is_empty() && !app.room.has_requests());

        // The song it has, about as long: queued from its own library as
        // soon as that says so, with nothing fetched from the guest, who
        // is told so.
        let held = LibraryEvent::Held {
            ticket: *ticket,
            tracks: vec![Some(1)],
        };
        let effects = update(&mut app, Message::LibraryEvent(held));
        assert_eq!(fetches(&effects), 0, "{effects:?}");
        assert_eq!(room_commands(&effects), [reply(4, Reply::Accepted), reply(4, Reply::Queued)]);
        assert_eq!(queued_ids(&app), [1]);
        // Whoever hosts next knows of it, of who asked, and what she may do.
        let taken = estate(&effects).unwrap();
        let by = taken.songs[0].by.as_ref().map(|by| (by.id, by.name.as_str()));
        assert_eq!((taken.songs.len(), by), (1, Some((Some(1), "Ada"))));
        assert_eq!((taken.playing, taken.rights), (false, vec![(1, 3)]));
        assert!(!app.room.has_requests());

        // Asked first, as a guest the host answers itself, and its file
        // gone by the time it is taken: there is none to queue, and the
        // guest's is fetched after all, into the library's folder.
        let folders = |folders| Message::LibraryEvent(LibraryEvent::Folders(folders));
        let music = vec![Folder {
            id: 1,
            path: folder.path().to_path_buf(),
            available: true,
        }];
        let _ = update(&mut app, folders(music));
        let asks = room::Message::QueueingChosen(1, room::Queueing::Asks);
        let _ = update(&mut app, Message::Room(asks));
        let asks = linked(requested(5, vec![asked("Track 002", Some(200_000))]));
        let effects = answered(&mut app, asks, vec![Some(2)]);
        assert!(room_commands(&effects).is_empty());
        let key = app.room.requests()[0].key;
        std::fs::remove_file(&gone).unwrap();
        let mut absent = app.tracks[app.track_positions[&2]].clone();
        absent.present = false;
        let _ = update(&mut app, Message::LibraryEvent(LibraryEvent::Changed(vec![absent])));
        let effects = update(&mut app, Message::Room(room::Message::RequestAccepted(key)));
        assert_eq!(room_commands(&effects).first(), Some(&reply(5, Reply::Accepted)));
        assert_eq!(fetches(&effects), 1, "{effects:?}");
        assert!(!room_commands(&effects).contains(&reply(5, Reply::Queued)));
        assert_eq!(queued_ids(&app), [1]);

        // A song it has not, or another take of one it has, which its
        // library holds none of: fetched, as ever.
        let _ = update(&mut app, Message::Room(all_again()));
        let gone = Heard::Left(1);
        for (request, track) in [(6, asked("Unknown", Some(200_000))), (7, asked("Track 001", Some(260_000)))] {
            let effects = answered(&mut app, linked(requested(request, vec![track])), vec![None]);
            assert!(room_commands(&effects).contains(&reply(request, Reply::Accepted)));
            assert!(!room_commands(&effects).contains(&reply(request, Reply::Queued)));
        }
        assert_eq!(queued_ids(&app), [1]);
        let _ = update(&mut app, linked(gone));

        fn all_again() -> room::Message {
            room::Message::QueueingChosen(1, room::Queueing::All)
        }
    }

    #[test]
    fn what_a_guest_added_says_so_until_its_room_is_left() {
        use crate::platform::room::{
            test_invite, Command, Event, Heard, Member, Programme, Recording, Requested, Song,
        };

        /// What the guests were last told of who asked for what plays.
        fn told(effects: &[Effect]) -> Option<Programme> {
            room_commands(effects).into_iter().rev().find_map(|command| match command {
                Command::Tell(told) => Some(told),
                _ => None,
            })
        }
        /// The queue's tracks, each with who is said to have added it.
        fn queue(app: &Model) -> Vec<(i64, Option<&str>)> {
            let entries = app.queue.entries().iter();
            let adder = |key| app.room.adder(key).map(|member| member.name.as_str());
            entries.map(|entry| (entry.track_id, adder(entry.key))).collect()
        }
        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        // A guest asks for the host's track 5, which its library holds.
        let asks = |app: &mut Model, peer, request| {
            let requested = Heard::Requested {
                peer,
                request,
                list: None,
                tracks: vec![Requested {
                    song: Song {
                        title: "Track 005".to_owned(),
                        artist: "Someone".to_owned(),
                        album: String::new(),
                        year: None,
                    },
                    size: 9,
                    recording: Recording::default(),
                }],
            };
            answered(app, linked(requested), vec![Some(5)])
        };

        let mut app = app_with_tracks(6);
        let _ = update(&mut app, Message::Room(room::Message::CreatePressed));
        let _ = update(&mut app, linked(Heard::Opened(Ok(test_invite()))));
        for (peer, name) in [(1, "Ada"), (2, "Bo")] {
            let asked = Heard::Asked {
                peer,
                name: name.to_owned(),
                sound: true,
                votes: true,
                hands: true,
                standing: crate::platform::room::friends::Standing::default(),
            };
            let _ = update(&mut app, linked(asked));
            let _ = accept(&mut app, peer);
            let all = room::Message::QueueingChosen(peer, room::Queueing::All);
            let _ = update(&mut app, Message::Room(all));
        }
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        assert_eq!(told(&effects).and_then(|told| told.by), None);
        assert!(!app.room.has_added());

        // The same track asked for by two is each one's own, and what the
        // host puts up next itself is nobody's.
        let _ = asks(&mut app, 1, 1);
        let _ = asks(&mut app, 2, 1);
        let _ = update(&mut app, Message::PlayNextPressed(vec![6]));
        assert!(app.room.has_added());
        let (ada, bo) = (Some("Ada"), Some("Bo"));
        let rest = [(2, None), (3, None), (4, None), (5, None), (6, None)];
        let mut expected = vec![(1, None), (6, None), (5, ada), (5, bo)];
        expected.extend(rest);
        assert_eq!(queue(&app), expected);
        assert_eq!(room::added_by(&app), None);

        // Shuffled and moved about, it is each one's still; and it stays
        // when who asked leaves the room.
        let key = app.queue.entries()[3].key;
        let _ = update(&mut app, Message::QueueMovePressed { key, to: 1 });
        let _ = update(&mut app, Message::ShufflePressed);
        let mut marked: Vec<_> = queue(&app).into_iter().filter(|(_, by)| by.is_some()).collect();
        marked.sort_unstable();
        assert_eq!(marked, [(5, ada), (5, bo)]);
        let _ = update(&mut app, Message::ShufflePressed);
        let _ = update(&mut app, linked(Heard::Left(1)));

        // As each plays the guests are told whose it is, though the track
        // is the same one.
        let play = |app: &mut Model, by: &str| {
            let mut entries = app.queue.entries().iter();
            let adder = |key| app.room.adder(key).map(|member| member.name.as_str());
            let key = entries.find(|entry| adder(entry.key) == Some(by)).unwrap().key;
            let effects = update(app, Message::QueueEntryPressed(key));
            assert_eq!(room::added_by(app).as_deref(), Some(by));
            let details = view::current_details(app).unwrap();
            assert_eq!(details.added.as_deref(), Some(format!("Added by {by}").as_str()));
            let row = room::hosted(app).unwrap();
            assert_eq!((row.song.title.as_str(), row.by.as_deref()), ("Track 005", Some(by)));
            told(&effects).unwrap()
        };
        let member = |id, name: &str| Some(Member { id: Some(id), name: name.to_owned() });
        let first = play(&mut app, "Ada");
        let second = play(&mut app, "Bo");
        assert_eq!((first.by, second.by), (member(1, "Ada"), member(2, "Bo")));
        assert_eq!(first.playing, second.playing);
        assert_ne!(first.play, second.play);

        // Removed, one is gone; with another queue, all of them.
        let key = app.queue.current().unwrap().key;
        let _ = update(&mut app, Message::QueueRemovePressed(key));
        assert_eq!(app.room.adder(key), None);
        assert!(app.room.has_added());
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 5));
        assert_eq!(told(&effects).unwrap().by, None);
        assert!(!app.room.has_added());

        // And it goes with the room, what is queued staying.
        let _ = asks(&mut app, 2, 2);
        assert!(app.room.has_added());
        let _ = update(&mut app, Message::Room(room::Message::LeavePressed));
        assert!(!app.room.has_added());
        assert!(queue(&app).iter().all(|(_, by)| by.is_none()));
    }

    #[test]
    fn a_guest_is_shown_what_the_rooms_track_says_of_itself_where_its_own_was() {
        use crate::audio::{Arriving, Timeline};
        use crate::library::received::{About, Received};
        use crate::platform::room::{test_invite, Entered, Event, Heard, Programme, Song, Timing};

        let linked = |heard| Message::Room(room::Message::Linked(Event { session: 1, heard }));
        let told = Heard::Told(Programme {
            playing: Some(Song {
                title: "One".to_owned(),
                artist: "Someone".to_owned(),
                album: "Songs".to_owned(),
                year: Some(1997),
            }),
            ..Programme::default()
        });
        let folder = tempfile::tempdir().unwrap();
        let source = Arriving::create(folder.path().join("1"), 1_000).unwrap();
        let offered = Heard::Offered {
            track: 1,
            source,
            next: false,
        };
        let timed = Heard::Timed(Some(Timing {
            track: 1,
            timeline: Timeline {
                position: std::time::Duration::from_secs(30),
                at: std::time::Instant::now(),
                playing: true,
            },
        }));
        let details = |app: &Model| view::current_details(app).expect("something plays");

        // Let in while a track of its own plays: that one is shown until
        // the host says what plays in the room.
        let mut app = app_with_tracks(2);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let own = details(&app);
        let pasted = room::Message::JoinPressed(test_invite().to_string());
        let _ = update(&mut app, Message::Room(pasted));
        let _ = update(&mut app, linked(Heard::Joined(Ok(Entered::test("Studio")))));
        assert_eq!(details(&app), own);

        // Told, the room's track is shown as its host tells it.
        let _ = update(&mut app, linked(told));
        let shown = details(&app);
        assert_eq!(&*shown.title, "One");
        assert_eq!(shown.album.as_deref(), Some("Songs \u{b7} 1997"));
        assert_eq!(shown.field("ROOM", "Host"), Some("Studio"));
        assert_eq!(shown.field("ROOM", "File"), None);
        assert!(shown.tags.is_empty());
        assert_eq!(lyrics::current_lyrics(&app), lyrics::Shown::Reading);

        // Its file arrives, and is here.
        let _ = update(&mut app, linked(offered));
        let effects = update(&mut app, linked(timed));
        let [audio::Command::Stream { ticket, .. }] = commands(&effects)[..] else {
            panic!("the room's track is not loaded: {effects:?}");
        };
        let ticket = *ticket;
        assert_eq!(details(&app).field("ROOM", "File"), Some("Arriving"));
        let received = Heard::Received {
            track: 1,
            whole: true,
        };
        let _ = update(&mut app, linked(received));
        assert_eq!(details(&app).field("ROOM", "File"), Some("Received"));
        // Not told of its own track's in its place.
        assert_eq!(quality::lines(&app), None);
        assert_eq!(lyrics::current_lyrics(&app), lyrics::Shown::Reading);

        // Read, it tells the rest of itself, as another player's word.
        let read = Received {
            title: Some("One".to_owned()),
            artist: Some("Someone".to_owned()),
            album: Some("Songs".to_owned()),
            year: Some(1997),
            about: About {
                genre: Some("Quiet\u{202e}".to_owned()),
                track_number: Some(3),
                track_total: Some(12),
                duration_ms: Some(185_000),
                sample_rate: Some(44_100),
                bit_depth: Some(16),
                channels: Some(2),
                codec: Some("FLAC"),
                bitrate_kbps: Some(900),
                size: 2_048,
                ..About::default()
            },
            lyrics: crate::library::parse_lyrics("[00:10.00]First\n[00:40.00]Second\u{202e}"),
            ..Received::default()
        };
        let read = room::Message::TrackRead {
            session: 1,
            track: 1,
            read: Some(Box::new(read)),
        };
        let _ = update(&mut app, Message::Room(read));
        let shown = details(&app);
        assert_eq!(
            &*shown.format,
            "FLAC \u{b7} 44.1 KHZ \u{b7} 16-BIT \u{b7} STEREO"
        );
        assert_eq!(shown.field("TRACK", "Genre"), Some("Quiet"));
        assert_eq!(shown.field("TRACK", "Track"), Some("3 of 12"));
        assert_eq!(shown.field("TRACK", "Length"), Some("3:05"));
        assert_eq!(shown.field("AUDIO", "Bitrate"), Some("900 kbps"));
        assert_eq!(quality::lines(&app).expect("its file was read"), ["FLAC", "16-BIT"]);
        let fine = quality::told(&app).expect("its file was read");
        assert!(fine.file.contains(&("Bitrate", "900 kbps".to_owned())));
        assert_eq!(shown.field("ROOM", "Size"), Some("2.0 KB"));
        assert_eq!(shown.field("FILE", "Name"), None);
        let lyrics::Shown::Ready(words) = lyrics::current_lyrics(&app) else {
            panic!("its lyrics are not shown");
        };
        assert!(words.synced);
        assert_eq!(words.lines[1].text, "Second");
        // They follow where the room's track is, not its own.
        let position = audio::Event::Position {
            ticket,
            position: std::time::Duration::from_secs(41),
        };
        let _ = update(&mut app, Message::Player(position));
        assert_eq!(lyrics::current_line(&app), Some(1));

        // A track of its own that is started is what is shown again.
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 2));
        let shown = details(&app);
        assert_ne!(&*shown.title, "One");
        assert_eq!(quality::told(&app).map(|told| told.changed), Some(Vec::new()));
        assert_eq!(shown.field("ROOM", "Host"), None);
        assert_eq!(lyrics::current_line(&app), None);
    }

    #[test]
    fn play_next_and_add_to_end_queue_behind_the_current_track_and_the_last() {
        let mut app = app_with_tracks(5);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 2));

        // Behind the current track: it is what the player has next now.
        let effects = update(&mut app, Message::PlayNextPressed(vec![5]));
        assert_eq!(queued(&effects).unwrap().1, track_path(5));
        let effects = update(&mut app, Message::AddToQueuePressed(vec![1]));
        assert!(queued(&effects).is_none());
        assert_eq!(queued_ids(&app), [1, 2, 5, 3, 4, 5, 1]);
        assert_eq!(current_id(&app), Some(2));

        // Unknown tracks are not queued.
        let _ = update(&mut app, Message::PlayNextPressed(vec![999]));
        let _ = update(&mut app, Message::AddToQueuePressed(vec![999]));
        assert_eq!(queued_ids(&app).len(), 7);

        // Into an empty queue: queued, and played from there.
        let mut app = app_with_tracks(5);
        assert!(commands(&update(&mut app, Message::AddToQueuePressed(vec![4]))).is_empty());
        let _ = update(&mut app, Message::PlayNextPressed(vec![3]));
        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(loaded(&effects).1, track_path(3));
        assert_eq!(queued(&effects).unwrap().1, track_path(4));
    }

    #[test]
    fn a_pressed_queue_entry_plays_and_the_queue_stays_as_it_is() {
        let mut app = app_with_tracks(4);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));

        let effects = press_entry(&mut app, 3);

        assert_eq!(loaded(&effects).1, track_path(3));
        assert_eq!(queued(&effects).unwrap().1, track_path(4));
        assert_eq!(queued_ids(&app), [1, 2, 3, 4]);
        assert!(update(&mut app, Message::QueueEntryPressed(999)).is_empty());
    }

    #[test]
    fn removing_and_moving_entries_keeps_what_plays_and_updates_what_is_next() {
        let mut app = app_with_tracks(4);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 2));

        // The one that was next: the one behind it is now.
        let effects = remove_entry(&mut app, 3);
        assert_eq!(commands(&effects).len(), 1);
        assert_eq!(queued(&effects).unwrap().1, track_path(4));
        assert_eq!(current_id(&app), Some(2));

        // Moved in front of the next one.
        let key = key_of(&app, 1);
        let effects = update(&mut app, Message::QueueMovePressed { key, to: 1 });
        assert_eq!(queued(&effects).unwrap().1, track_path(1));
        assert_eq!(queued_ids(&app), [2, 1, 4]);
        assert_eq!(current_id(&app), Some(2));

        // The playing one: the one behind it plays on.
        let effects = remove_entry(&mut app, 2);
        assert_eq!(loaded(&effects).1, track_path(1));
        assert_eq!(queued(&effects).unwrap().1, track_path(4));

        // The last one while it plays: nothing is left to play.
        let _ = update(&mut app, Message::NextPressed);
        let effects = remove_entry(&mut app, 4);
        assert_eq!(commands(&effects), [&audio::Command::Stop]);
        assert!(app.current_track().is_none());
        assert_eq!(queued_ids(&app), [1]);
        // Play starts what is left.
        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(loaded(&effects).1, track_path(1));
    }

    #[test]
    fn removing_the_paused_track_leaves_the_next_one_waiting() {
        let mut app = app_with_tracks(3);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let _ = update(&mut app, Message::PlayPausePressed);

        let effects = remove_entry(&mut app, 1);

        assert_eq!(commands(&effects), [&audio::Command::Stop]);
        assert_eq!(app.playback.transport(), playback::Transport::Stopped);
        assert_eq!(current_id(&app), Some(2));
        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(loaded(&effects).1, track_path(2));
    }

    #[test]
    fn clearing_keeps_the_loaded_track_and_empties_a_stopped_queue() {
        let mut app = app_with_tracks(3);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 2));

        let effects = update(&mut app, Message::QueueClearPressed);
        assert_eq!(commands(&effects), [&audio::Command::Unqueue]);
        assert_eq!(queued_ids(&app), [2]);
        assert_eq!(app.playback.transport(), playback::Transport::Playing);

        // At its end playback stops; cleared again, nothing is current.
        let ticket = loaded(&press_entry(&mut app, 2)).0;
        let _ = update(&mut app, Message::Player(audio::Event::Finished { ticket }));
        let effects = update(&mut app, Message::QueueClearPressed);
        assert_eq!(commands(&effects), [&audio::Command::Stop]);
        assert!(app.queue.is_empty());
        assert!(app.current_track().is_none());

        // Play then starts the list from its top, as on a first launch.
        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(loaded(&effects).1, track_path(1));
    }

    #[test]
    fn shuffle_keeps_the_playing_track_and_returns_to_the_order_at_it() {
        let mut app = app_with_tracks(40);
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 5));
        assert_eq!(queued(&effects).unwrap().1, track_path(6));

        // On: nothing is loaded again, and the next is another track.
        let effects = update(&mut app, Message::ShufflePressed);
        assert!(app.queue.shuffled());
        assert_eq!(current_id(&app), Some(5));
        let [audio::Command::Queue { path, .. }] = commands(&effects)[..] else {
            panic!("only the next track changes: {effects:?}");
        };
        let next = queued_ids(&app)[5];
        assert_eq!(*path, track_path(next));
        assert_ne!(queued_ids(&app), (1..=40).collect::<Vec<i64>>());

        // On through the shuffle, by the player and by the user.
        let started = audio::Event::Started {
            ticket: queued(&effects).unwrap().0,
            duration: None,
        };
        let _ = update(&mut app, Message::Player(started));
        assert_eq!(current_id(&app), Some(next));
        let effects = update(&mut app, Message::NextPressed);
        let heard = queued_ids(&app)[6];
        assert_eq!(loaded(&effects).1, track_path(heard));

        // Off: the original order, at the track that plays, which goes on.
        let effects = update(&mut app, Message::ShufflePressed);
        assert!(!app.queue.shuffled());
        assert_eq!(queued_ids(&app), (1..=40).collect::<Vec<i64>>());
        assert_eq!(current_id(&app), Some(heard));
        let after = if heard == 40 { None } else { Some(heard + 1) };
        assert_eq!(
            queued(&effects).map(|(_, path)| path),
            after.map(track_path)
        );
        assert!(
            commands(&effects)
                .iter()
                .all(|command| !matches!(command, audio::Command::Load { .. }))
        );
    }

    #[test]
    fn repeat_all_wraps_gaplessly_and_for_next_and_previous() {
        let mut app = app_with_three_tracks();
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 3));

        // All: the first track is queued behind the last.
        let effects = update(&mut app, Message::RepeatPressed);
        assert_eq!(app.queue.repeat(), queue::Repeat::All);
        let (ticket, path) = queued(&effects).expect("the first track is queued");
        assert_eq!(path, track_path(1));
        let started = audio::Event::Started {
            ticket,
            duration: None,
        };
        let effects = update(&mut app, Message::Player(started));
        assert_eq!(current_id(&app), Some(1));
        assert_eq!(queued(&effects).unwrap().1, track_path(2));

        let effects = update(&mut app, Message::PreviousPressed);
        assert_eq!(loaded(&effects).1, track_path(3));
        let effects = update(&mut app, Message::NextPressed);
        assert_eq!(loaded(&effects).1, track_path(1));
    }

    #[test]
    fn repeat_one_queues_the_track_behind_itself_until_the_user_moves_on() {
        let mut app = app_with_three_tracks();
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 2));
        let _ = update(&mut app, Message::RepeatPressed);

        let effects = update(&mut app, Message::RepeatPressed);
        assert_eq!(app.queue.repeat(), queue::Repeat::One);
        let (ticket, path) = queued(&effects).expect("the track is queued behind itself");
        assert_eq!(path, track_path(2));

        // Round it goes, gaplessly, and is queued behind itself again.
        let started = audio::Event::Started {
            ticket,
            duration: None,
        };
        let effects = update(&mut app, Message::Player(started));
        assert_eq!(current_id(&app), Some(2));
        assert_eq!(app.playback.position_ms(), 0);
        let (again, path) = queued(&effects).expect("and again");
        assert_eq!(path, track_path(2));
        assert_ne!(again, ticket);

        // Next moves on, and the track it moves to repeats.
        let effects = update(&mut app, Message::NextPressed);
        assert_eq!(loaded(&effects).1, track_path(3));
        assert_eq!(queued(&effects).unwrap().1, track_path(3));

        // Off: nothing is behind the last track.
        let effects = update(&mut app, Message::RepeatPressed);
        assert_eq!(app.queue.repeat(), queue::Repeat::Off);
        assert_eq!(commands(&effects), [&audio::Command::Unqueue]);
    }

    #[test]
    fn a_player_that_went_on_to_a_replaced_track_is_put_right() {
        let mut app = app_with_tracks(4);
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let stale = queued(&effects).unwrap().0;

        // Track 4 is put in front of 2, but the player had gone on to 2.
        let _ = update(&mut app, Message::PlayNextPressed(vec![4]));
        let started = audio::Event::Started {
            ticket: stale,
            duration: None,
        };
        let effects = update(&mut app, Message::Player(started));

        // Track 1 is over: what the queue says comes next is loaded.
        assert_eq!(loaded(&effects).1, track_path(4));
        assert_eq!(current_id(&app), Some(4));
        assert_eq!(queued(&effects).unwrap().1, track_path(2));
    }

    #[test]
    fn the_next_track_follows_the_library() {
        let mut app = app_with_tracks(4);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));

        // Gone: the one behind it is next.
        let gone = absent(&app, 2);
        let effects = update(&mut app, gone);
        assert_eq!(queued(&effects).unwrap().1, track_path(3));

        // Renamed: queued again where it is now.
        let mut renamed = app.tracks[app.track_positions[&3]].clone();
        renamed.path = PathBuf::from("/music/album/renamed.flac");
        let moved = Message::LibraryEvent(LibraryEvent::Changed(vec![renamed]));
        let effects = update(&mut app, moved);
        assert_eq!(
            queued(&effects).unwrap().1,
            Path::new("/music/album/renamed.flac")
        );

        // Back: next again, in its old place.
        let back = Message::LibraryEvent(LibraryEvent::Changed(vec![album_track(2)]));
        let effects = update(&mut app, back);
        assert_eq!(queued(&effects).unwrap().1, track_path(2));
        assert_eq!(queued_ids(&app), [1, 2, 3, 4]);
    }

    #[test]
    fn the_session_is_saved_on_changes_and_not_on_every_position() {
        let mut app = app_with_three_tracks();
        let saved = |effects: &[Effect]| {
            effects.iter().find_map(|effect| match effect {
                Effect::SaveSession(session) => Some(session.clone()),
                _ => None,
            })
        };
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 2));
        let (ticket, _) = loaded(&effects);
        let session = saved(&effects).expect("a new queue is saved");
        assert_eq!((session.order, session.current), (vec![1, 2, 3], Some(1)));
        let tick = |app: &mut Model, seconds: u64| {
            let position = audio::Event::Position {
                ticket,
                position: Duration::from_secs(seconds),
            };
            update(app, Message::Player(position))
        };

        // The position as it moves: not until it is a step on.
        for seconds in 1..15 {
            assert!(saved(&tick(&mut app, seconds)).is_none(), "at {seconds} s");
        }
        assert_eq!(saved(&tick(&mut app, 15)).unwrap().position_ms, 15_000);
        assert!(saved(&tick(&mut app, 20)).is_none());

        // Where it is paused, and not again when nothing moved.
        let effects = update(&mut app, Message::PlayPausePressed);
        assert_eq!(saved(&effects).unwrap().position_ms, 20_000);
        assert!(saved(&update(&mut app, Message::PlayPausePressed)).is_none());
        assert!(saved(&update(&mut app, Message::PlayPausePressed)).is_none());

        // Shuffle, repeat and the volume.
        assert!(saved(&update(&mut app, Message::ShufflePressed)).is_some());
        let session = saved(&update(&mut app, Message::RepeatPressed)).unwrap();
        assert_eq!(session.repeat, queue::Repeat::All);
        assert!(session.unshuffled.is_some());
        assert_eq!(
            saved(&update(&mut app, Message::VolumeChanged(30)))
                .unwrap()
                .volume,
            30
        );
        // What changes nothing of it saves nothing.
        assert!(saved(&update(&mut app, Message::SearchChanged("b".into()))).is_none());

        // Closing saves where it is, and waits for it.
        let _ = update(&mut app, Message::PlayPausePressed);
        let _ = tick(&mut app, 23);
        let effects = update(&mut app, Message::Closing);
        let flushed: Vec<_> = effects
            .iter()
            .filter(|effect| matches!(effect, Effect::FlushSession(_) | Effect::SaveSession(_)))
            .collect();
        assert!(matches!(
            flushed[..],
            [Effect::FlushSession(session::Session {
                position_ms: 23_000,
                ..
            })]
        ));
    }

    #[test]
    fn the_next_launch_is_paused_where_the_last_run_was() {
        let mut app = app_with_tracks(6);
        let effects = update(&mut app, Message::TrackPressed(Listing::Library, 3));
        let position = audio::Event::Position {
            ticket: loaded(&effects).0,
            position: Duration::from_secs(42),
        };
        let _ = update(&mut app, Message::Player(position));
        let _ = update(&mut app, Message::ShufflePressed);
        let _ = update(&mut app, Message::RepeatPressed);
        let _ = update(&mut app, Message::VolumeChanged(25));
        let order = queued_ids(&app);
        let effects = update(&mut app, Message::Closing);
        let Some(Effect::FlushSession(session)) = effects.last() else {
            panic!("closing saves the session: {effects:?}");
        };

        // The next launch: the session first, then the library.
        let mut next = Model::default();
        next.restore(session.clone(), 99);
        assert_eq!(next.playback.volume(), 25);
        assert_eq!(queued_ids(&next), order);
        // Before the library tells anything, nothing of it is lost.
        assert!(update(&mut next, Message::ShufflePressed).iter().all(
            |effect| !matches!(effect, Effect::SaveSession(session) if session.position_ms != 42_000)
        ));
        let _ = update(&mut next, Message::ShufflePressed);

        let library = (1..=6).map(album_track).collect();
        let effects = update(
            &mut next,
            Message::LibraryEvent(LibraryEvent::Loaded(library)),
        );

        // Loaded where it was, paused, with the next track behind it.
        let cued = commands(&effects)
            .into_iter()
            .find_map(|command| match command {
                audio::Command::Cue { path, position, .. } => Some((path.clone(), *position)),
                _ => None,
            })
            .expect("the current track is cued");
        assert_eq!(cued, (track_path(3), Duration::from_secs(42)));
        assert_eq!(next.playback.transport(), playback::Transport::Paused);
        assert_eq!(next.playback.position_ms(), 42_000);
        assert_eq!(current_id(&next), Some(3));
        assert!(next.queue.shuffled());
        assert_eq!(next.queue.repeat(), queue::Repeat::All);
        let behind = queued_ids(&next)[next.queue.current_index().unwrap() + 1];
        assert_eq!(queued(&effects).unwrap().1, track_path(behind));
        assert!(
            commands(&effects)
                .iter()
                .all(|command| !matches!(command, audio::Command::Load { .. }))
        );
        // Play goes on from there.
        let effects = update(&mut next, Message::PlayPausePressed);
        assert_eq!(effects, [Effect::Player(audio::Command::Play)]);
    }

    #[test]
    fn a_launch_whose_current_track_is_gone_or_fails_stays_quiet() {
        let session = session::Session {
            volume: 50,
            repeat: queue::Repeat::Off,
            order: vec![1, 2, 3],
            unshuffled: None,
            current: Some(1),
            position_ms: 5_000,
        };

        // Absent (its drive is unplugged): nothing is loaded, and the
        // queue is kept for when it is back.
        let mut app = Model::default();
        app.restore(session.clone(), 1);
        let mut library: Vec<Track> = (1..=3).map(album_track).collect();
        library[1].present = false;
        let effects = update(
            &mut app,
            Message::LibraryEvent(LibraryEvent::Loaded(library)),
        );
        assert!(commands(&effects).is_empty());
        assert_eq!(queued_ids(&app), [1, 2, 3]);
        assert_eq!(app.queue.current_index(), Some(1));

        // Unreadable: it fails to load, and nothing else starts.
        let mut app = Model::default();
        app.restore(session, 1);
        let library = (1..=3).map(album_track).collect();
        let effects = update(
            &mut app,
            Message::LibraryEvent(LibraryEvent::Loaded(library)),
        );
        let Some(audio::Command::Cue { ticket, .. }) = commands(&effects).first().copied() else {
            panic!("the current track is cued");
        };
        let failed = audio::Event::Failed {
            ticket: *ticket,
            error: "unreadable".to_owned(),
        };
        let effects = update(&mut app, Message::Player(failed));
        assert_eq!(commands(&effects), [&audio::Command::Stop]);
        assert_eq!(app.playback.transport(), playback::Transport::Stopped);
    }

    /// What the player has, going by what it was told: the test's stand-in
    /// for the engine.
    #[derive(Default)]
    struct Engine {
        /// The ticket and file of what is loaded.
        loaded: Option<(u64, PathBuf)>,
        /// The ticket and file queued behind it.
        queued: Option<(u64, PathBuf)>,
        /// Files that cannot be opened.
        broken: Vec<PathBuf>,
        /// What it has to report of what it was told.
        reports: Vec<audio::Event>,
        /// The next change of the queued file comes too late: it has
        /// gone on to the one queued before.
        racing: bool,
    }

    impl Engine {
        fn take(&mut self, effects: &[Effect]) {
            for effect in effects {
                let Effect::Player(command) = effect else {
                    continue;
                };
                match command {
                    audio::Command::Load { ticket, path, .. }
                    | audio::Command::Cue { ticket, path, .. } => {
                        self.queued = None;
                        if self.broken.contains(path) {
                            self.loaded = None;
                            self.reports.push(audio::Event::Failed {
                                ticket: *ticket,
                                error: "broken".to_owned(),
                            });
                        } else {
                            self.loaded = Some((*ticket, path.clone()));
                        }
                    }
                    audio::Command::Queue { ticket, path, .. } => {
                        self.go_on_if_racing();
                        if self.loaded.is_some() {
                            self.queued = Some((*ticket, path.clone()));
                        }
                    }
                    audio::Command::Unqueue => {
                        self.go_on_if_racing();
                        self.queued = None;
                    }
                    audio::Command::Seek { ticket, .. } => {
                        if let Some(loaded) = &mut self.loaded {
                            loaded.0 = *ticket;
                        }
                    }
                    audio::Command::Stop => {
                        self.loaded = None;
                        self.queued = None;
                    }
                    audio::Command::Play
                    | audio::Command::Pause
                    | audio::Command::Stream { .. }
                    | audio::Command::QueueStream { .. }
                    | audio::Command::Follow { .. }
                    | audio::Command::Level { .. }
                    | audio::Command::Volume(_)
                    | audio::Command::Hush(_)
                    | audio::Command::Equalizer(_)
                    | audio::Command::Output(_) => {}
                }
            }
        }

        fn go_on_if_racing(&mut self) {
            if std::mem::take(&mut self.racing)
                && let Some((ticket, path)) = self.queued.take()
            {
                self.loaded = Some((ticket, path));
                self.reports.push(audio::Event::Started {
                    ticket,
                    duration: None,
                });
            }
        }

        /// The loaded track plays to its end.
        fn end_track(&mut self) {
            match (self.queued.take(), &self.loaded) {
                (Some((ticket, path)), _) => {
                    self.loaded = Some((ticket, path));
                    self.reports.push(audio::Event::Started {
                        ticket,
                        duration: None,
                    });
                }
                (None, Some((ticket, _))) => {
                    self.reports
                        .push(audio::Event::Finished { ticket: *ticket });
                }
                (None, None) => {}
            }
        }

        /// The loaded track breaks off (its output is gone).
        fn fail(&mut self) {
            if let Some((ticket, _)) = self.loaded.take() {
                self.queued = None;
                self.reports.push(audio::Event::Failed {
                    ticket,
                    error: "broke off".to_owned(),
                });
            }
        }
    }

    /// A random number below `below` (xorshift64).
    fn random(seed: &mut u64, below: usize) -> usize {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed % below as u64) as usize
    }

    /// The invariant that keeps playback gapless: whatever happens, the
    /// file queued in the player is the track the queue says comes next,
    /// or nothing when there is none.
    #[test]
    fn the_player_always_has_queued_what_the_queue_says_comes_next() {
        const TRACKS: i64 = 12;

        for run in 1..=40_u64 {
            let mut seed = run.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            let mut app = Model {
                queue: queue::State::seeded(seed),
                ..Model::default()
            };
            let _ = app.set_tracks((1..=TRACKS).map(album_track).collect());
            let mut engine = Engine::default();
            let mut history = Vec::new();

            for step in 0..600 {
                let track = random(&mut seed, TRACKS as usize) as i64 + 1;
                let entry = (!app.queue.is_empty()).then(|| {
                    let entries = app.queue.entries();
                    entries[random(&mut seed, entries.len())].key
                });
                let message = match random(&mut seed, 24) {
                    0 => Message::TrackPressed(Listing::Library, track),
                    1 => Message::PlayNextPressed(vec![track]),
                    2 => Message::AddToQueuePressed(vec![track]),
                    3 => Message::QueueRemovePressed(entry.unwrap_or(0)),
                    4 => Message::QueueMovePressed {
                        key: entry.unwrap_or(0),
                        to: random(&mut seed, 14),
                    },
                    5 => Message::QueueEntryPressed(entry.unwrap_or(0)),
                    6 => Message::ShufflePressed,
                    7 => Message::RepeatPressed,
                    8 => Message::NextPressed,
                    9 => Message::PreviousPressed,
                    10 => Message::PlayPausePressed,
                    11 => Message::PositionChanged(random(&mut seed, 9_000) as u64),
                    12 => match random(&mut seed, 6) {
                        0 => Message::QueueClearPressed,
                        1 => Message::SearchChanged(
                            ["", "1", "track 00"][random(&mut seed, 3)].into(),
                        ),
                        2 => Message::SortChanged(SortColumn::Title),
                        _ => Message::VolumeChanged(random(&mut seed, 101) as u8),
                    },
                    // The library: a track goes, comes back, or is renamed.
                    13 | 14 => {
                        let mut changed = app.tracks[app.track_positions[&track]].clone();
                        if random(&mut seed, 3) == 0 {
                            changed.path = PathBuf::from(format!("/music/moved/{step}.flac"));
                        } else {
                            changed.present = !changed.present;
                        }
                        Message::LibraryEvent(LibraryEvent::Changed(vec![changed]))
                    }
                    // The player: a file breaks, the track breaks off, a
                    // change of the queued file comes too late.
                    15 => {
                        let path = app.tracks[app.track_positions[&track]].path.clone();
                        match engine.broken.iter().position(|broken| *broken == path) {
                            Some(at) => drop(engine.broken.remove(at)),
                            None => engine.broken.push(path),
                        }
                        continue;
                    }
                    // (A closing window asks nothing of the player: it only
                    // carries what the player reports into the model.)
                    16 => {
                        engine.fail();
                        Message::Closing
                    }
                    17 => {
                        engine.racing = true;
                        continue;
                    }
                    // Mostly, tracks play to their ends.
                    _ => {
                        engine.end_track();
                        Message::Closing
                    }
                };

                // The message, then whatever the player reports of it.
                history.push(format!("{message:?}"));
                let effects = update(&mut app, message);
                engine.take(&effects);
                while !engine.reports.is_empty() {
                    for event in std::mem::take(&mut engine.reports) {
                        history.push(format!("{event:?}"));
                        let effects = update(&mut app, Message::Player(event));
                        engine.take(&effects);
                    }
                }

                let stopped = app.playback.transport() == playback::Transport::Stopped;
                let upcoming = (!stopped)
                    .then(|| app.queue.upcoming(|id| app.can_play(id)))
                    .flatten()
                    .map(|index| {
                        let id = app.queue.entries()[index].track_id;
                        app.tracks[app.track_positions[&id]].path.clone()
                    });
                let told = || {
                    let from = history.len().saturating_sub(12);
                    format!(
                        "run {run}, step {step}, after:\n{}",
                        history[from..].join("\n")
                    )
                };
                assert_eq!(
                    engine.queued.as_ref().map(|(_, path)| path),
                    upcoming.as_ref(),
                    "{}",
                    told()
                );
                assert_eq!(engine.loaded.is_some(), !stopped, "{}", told());
                // What plays is the queue's current track, where it was
                // when it was loaded.
                if let Some((_, loaded)) = &engine.loaded {
                    let current = app.queue.current().expect("a loaded track is current");
                    let track = &app.tracks[app.track_positions[&current.track_id]];
                    let renamed = track.path.starts_with("/music/moved");
                    assert!(*loaded == track.path || renamed, "{}", told());
                }
            }
        }
    }

    #[test]
    fn the_settings_tab_chooses_shuffle_repeat_and_its_category() {
        let mut app = app_with_tracks(10);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 1));
        let _ = update(&mut app, Message::ShuffleChosen(true));
        assert!(app.queue.shuffled());
        // Chosen again it stays on: a choice, not a toggle.
        let _ = update(&mut app, Message::ShuffleChosen(true));
        assert!(app.queue.shuffled());
        let _ = update(&mut app, Message::ShuffleChosen(false));
        assert!(!app.queue.shuffled());

        let _ = update(&mut app, Message::RepeatChosen(queue::Repeat::One));
        assert_eq!(app.queue.repeat(), queue::Repeat::One);

        assert_eq!(app.settings_category, settings_tab::Category::Library);
        let _ = update(
            &mut app,
            Message::SettingsCategoryPressed(settings_tab::Category::Playback),
        );
        assert_eq!(app.settings_category, settings_tab::Category::Playback);
    }

    #[test]
    fn imported_settings_are_taken_up_and_only_the_folders_the_library_lacks_are_added() {
        let mut app = Model {
            folders: vec![Folder {
                id: 1,
                path: PathBuf::from("/music"),
                available: true,
            }],
            ..Model::default()
        };

        // Playlists filled by hand are this library's.
        let smart = |name: &str| backup::SmartPlaylist {
            name: name.to_owned(),
            smart: crate::library::smart::Kept::read("{}".to_owned()),
        };
        let here = crate::library::Playlist {
            smart: Some(smart("Here").smart),
            ..playlist(1, "Here", &[])
        };
        app.playlists.set(vec![here, playlist(2, "By hand", &[])]);

        let effects = update(&mut app, Message::BackUpPressed);
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::BackUp { folders, playlists, .. }
                if folders == &[PathBuf::from("/music")] && playlists == &[smart("Here")]
        )));

        let theme = crate::theme::Choice {
            id: crate::theme::Id::Nord,
            adaptive: true,
        };
        let mini = mini::Preferences {
            covers: true,
            ..mini::Preferences::default()
        };
        let shared = status::State {
            discord: crate::status::discord::Preferences {
                shown: false,
                ..app.status.discord.clone()
            },
            vrchat: crate::status::vrchat::Preferences {
                shown: true,
                ..app.status.vrchat.clone()
            },
            reached: None,
        };
        let restored = backup::Restored {
            theme,
            status: shared.clone(),
            list_preferences: lists::Preferences::default(),
            dates: dates::Format::default(),
            deletion: deletion::Mode::default(),
            volume_style: volume_style::Style::default(),
            mini,
            waveform: true,
            quality_box: false,
            equalizer: equalizer::State::default(),
            leveling: crate::library::Leveling::Album,
            crossfade: 6,
            listen_percent: app.playback.listen_percent(),
            albums: albums::Preferences::default(),
            artists: artists::Preferences::default(),
            keybinds: keybinds::Keybinds::default(),
            tabs: None,
            folders: vec![PathBuf::from("/music"), PathBuf::from("/more music")],
            playlists: vec![smart("Here"), smart("Other")],
        };
        let _ = update(&mut app, Message::Mini(mini::Message::Toggled));
        let effects = update(
            &mut app,
            Message::SettingsImported {
                kind: backup::Kind::Share,
                result: Ok(Box::new(restored)),
            },
        );
        assert_eq!(app.theme_choice(), theme);
        assert_eq!(app.mini.preferences, mini);
        assert!(!app.mini.shows());
        assert_eq!(app.status, shared);
        assert!(effects.contains(&Effect::ShareOnDiscord(shared.discord)));
        assert!(effects.contains(&Effect::ShareInVrchat(shared.vrchat)));
        let added: Vec<_> = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Library(LibraryCommand::AddFolder(path)) => Some(path.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(added, [PathBuf::from("/more music")]);
        let backup::SmartPlaylist { name, smart } = smart("Other");
        let made = |effect: &&Effect| {
            matches!(effect, Effect::Library(LibraryCommand::CreateSmartPlaylist { .. }))
        };
        assert_eq!(
            effects.iter().filter(made).collect::<Vec<_>>(),
            [&Effect::Library(LibraryCommand::CreateSmartPlaylist { name, smart })]
        );
        assert_eq!(app.playback.leveling.chosen(), crate::library::Leveling::Album);
        assert_eq!(app.crossfade, 6);
        assert!(effects.contains(&Effect::Library(LibraryCommand::ScanLoudness(true))));
        assert_eq!(
            app.backup.said,
            Some(backup::Said::Imported(backup::Kind::Share))
        );

        let _ = update(
            &mut app,
            Message::SettingsImported {
                kind: backup::Kind::Backup,
                result: Err("Not 618 Player settings".to_owned()),
            },
        );
        assert_eq!(app.theme_choice(), theme);
        assert_eq!(
            app.backup.said,
            Some(backup::Said::Failed(
                backup::Kind::Backup,
                "Not 618 Player settings".to_owned()
            ))
        );
    }

    #[test]
    fn choosing_a_theme_keeps_it_once() {
        use crate::theme::{Choice, Id};

        let saves = |effects: &[Effect]| {
            effects
                .iter()
                .filter(|effect| matches!(effect, Effect::SaveTheme(_)))
                .count()
        };
        let mut app = Model::default();
        assert_eq!(app.theme, Id::default());
        assert!(!app.adaptive_theme);
        let effects = update(&mut app, Message::ThemeChosen(Id::Dracula));
        assert!(effects.contains(&Effect::SaveTheme(Choice {
            id: Id::Dracula,
            adaptive: false,
        })));
        assert_eq!(app.theme, Id::Dracula);
        assert_eq!(saves(&update(&mut app, Message::ThemeChosen(Id::Dracula))), 0);
        // Following the album art keeps the chosen theme for tracks
        // without a cover.
        let effects = update(&mut app, Message::AdaptiveThemeChosen(true));
        assert!(effects.contains(&Effect::SaveTheme(Choice {
            id: Id::Dracula,
            adaptive: true,
        })));
        assert!(app.adaptive_theme);
        assert_eq!(saves(&update(&mut app, Message::AdaptiveThemeChosen(true))), 0);
        let effects = update(&mut app, Message::ThemeChosen(Id::Nord));
        assert!(effects.contains(&Effect::SaveTheme(Choice {
            id: Id::Nord,
            adaptive: true,
        })));
    }

    #[test]
    fn choosing_how_the_lists_are_drawn_keeps_it_once() {
        let mut app = Model::default();
        assert_eq!(app.list_preferences.density, lists::Density::Detailed);
        let mut compact = lists::Preferences::default();
        compact.density = lists::Density::Compact;
        let effects = update(&mut app, Message::ListDensityChosen(lists::Density::Compact));
        assert!(effects.contains(&Effect::SaveListPreferences(compact.clone())));
        assert_eq!(app.list_preferences, compact);
        let effects = update(&mut app, Message::ListDensityChosen(lists::Density::Compact));
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::SaveListPreferences(_)))
        );
    }

    #[test]
    fn a_lists_columns_are_chosen_and_kept_when_they_change() {
        use lists::{Column, List};
        let kept = |effects: &[Effect]| {
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::SaveListPreferences(_)))
        };
        let mut app = Model::default();
        let library = List::Library;

        assert!(kept(&update(
            &mut app,
            Message::ListColumnToggled(library, Column::Time)
        )));
        assert!(kept(&update(
            &mut app,
            Message::ListColumnToggled(library, Column::Year)
        )));
        let moved = Message::ListColumnMoved {
            list: library,
            column: Column::Year,
            earlier: true,
        };
        assert!(kept(&update(&mut app, moved)));
        assert_eq!(
            app.list_preferences.columns(library),
            [
                Column::Title,
                Column::Artist,
                Column::Album,
                Column::Added,
                Column::Year,
                Column::Time
            ]
        );
        // What changes nothing is not kept again.
        let first = Message::ListColumnMoved {
            list: library,
            column: Column::Title,
            earlier: true,
        };
        assert!(!kept(&update(&mut app, first)));

        assert!(kept(&update(&mut app, Message::ListColumnsReset(library))));
        assert!(!kept(&update(&mut app, Message::ListColumnsReset(library))));
        assert_eq!(app.list_preferences, lists::Preferences::default());

        assert!(!kept(&update(
            &mut app,
            Message::SettingsListPressed(List::Queue)
        )));
        assert_eq!(app.settings_list, List::Queue);
    }

    #[test]
    fn choosing_how_dates_are_written_keeps_it_once() {
        let mut app = Model::default();
        let chosen = dates::Format {
            style: dates::Style::Iso,
            time: true,
            hours: dates::Hours::TwentyFour,
        };
        let effects = update(&mut app, Message::DateFormatChosen(chosen));
        assert!(effects.contains(&Effect::SaveDates(chosen)));
        assert_eq!(app.dates, chosen);
        assert!(update(&mut app, Message::DateFormatChosen(chosen)).is_empty());
    }

    #[test]
    fn choosing_where_deleted_files_go_keeps_it_once() {
        let mut app = Model::default();
        assert_eq!(app.deletion, deletion::Mode::Trash);
        let permanent = deletion::Mode::Permanent;
        let effects = update(&mut app, Message::DeletionChosen(permanent));
        assert!(effects.contains(&Effect::SaveDeletion(permanent)));
        assert_eq!(app.deletion, permanent);
        assert!(update(&mut app, Message::DeletionChosen(permanent)).is_empty());
    }

    #[test]
    fn choosing_how_the_volume_shows_keeps_it_once() {
        let mut app = Model::default();
        assert_eq!(app.volume_style, volume_style::Style::Traditional);
        let radial = volume_style::Style::Radial;
        let effects = update(&mut app, Message::VolumeStyleChosen(radial));
        assert!(effects.contains(&Effect::SaveVolumeStyle(radial)));
        assert_eq!(app.volume_style, radial);
        assert!(update(&mut app, Message::VolumeStyleChosen(radial)).is_empty());
    }

    #[test]
    fn a_file_is_deleted_as_the_user_chose_and_only_while_it_is_there() {
        let deleted = |effects: Vec<Effect>| {
            effects.into_iter().find_map(|effect| match effect {
                Effect::DeleteFiles { mut files, mode } => {
                    assert_eq!(files.len(), 1);
                    files.pop().map(|file| (file.track, file.path, mode))
                }
                _ => None,
            })
        };
        let mut app = app_with_three_tracks();
        assert_eq!(
            deleted(update(&mut app, Message::DeleteFilesPressed(vec![2]))),
            Some((2, track_path(2), deletion::Mode::Trash))
        );
        let _ = update(
            &mut app,
            Message::DeletionChosen(deletion::Mode::Permanent),
        );
        assert_eq!(
            deleted(update(&mut app, Message::DeleteFilesPressed(vec![2]))),
            Some((2, track_path(2), deletion::Mode::Permanent))
        );

        assert_eq!(deleted(update(&mut app, Message::DeleteFilesPressed(vec![999]))), None);
        let gone = absent(&app, 3);
        let _ = update(&mut app, gone);
        assert_eq!(deleted(update(&mut app, Message::DeleteFilesPressed(vec![3]))), None);
    }

    #[test]
    fn a_long_deletion_moves_the_music_on_once_to_a_song_that_stays() {
        // Every song but the last two goes, the playing one early among them.
        let mut app = app_with_tracks(150);
        let order: Vec<i64> = app.listed_tracks(Listing::Library);
        let (goes, stays) = order.split_at(148);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, goes[10]));

        // The song that is ready behind it is one that stays from the start.
        let effects = update(&mut app, Message::DeletionStarted(goes.to_vec()));
        let behind = |effects: &[Effect]| {
            commands(effects).into_iter().find_map(|command| match command {
                audio::Command::Queue { path, .. } => Some(path.clone()),
                _ => None,
            })
        };
        assert_eq!(behind(&effects), Some(track_path(stays[0])));
        assert_eq!(current_id(&app), Some(goes[10]));

        // The deletion is told a few at a time; the music moves on with the
        // first, and is left alone by the rest.
        let mut started = Vec::new();
        for gone in goes.chunks(64) {
            let effects = update(&mut app, Message::FilesDeleted(gone.to_vec()));
            started.extend(commands(&effects).into_iter().filter_map(|command| match command {
                audio::Command::Load { path, .. } => Some(path.clone()),
                audio::Command::Stop => panic!("the music stopped"),
                _ => None,
            }));
        }
        let _ = update(&mut app, Message::DeletionEnded(goes.to_vec()));
        assert_eq!(started, [track_path(stays[0])]);
        assert_eq!(current_id(&app), Some(stays[0]));
        assert!(app.deleting.is_empty());
    }

    #[test]
    fn a_playing_song_whose_file_would_not_go_plays_on_and_can_be_played_after() {
        let mut app = app_with_tracks(5);
        let order: Vec<i64> = app.listed_tracks(Listing::Library);
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, order[0]));
        let goes = order[..3].to_vec();
        let _ = update(&mut app, Message::DeletionStarted(goes.clone()));
        let effects = update(&mut app, Message::FilesDeleted(vec![order[1]]));
        assert!(commands(&effects).is_empty());
        let _ = update(&mut app, Message::DeletionEnded(goes));
        assert_eq!(current_id(&app), Some(order[0]));
        // The other that was left is next again, as its file is there.
        let next = app.queue.upcoming(|id| app.can_play(id)).unwrap();
        assert_eq!(app.queue.entries()[next].track_id, order[2]);
    }

    #[test]
    fn a_deleted_file_leaves_the_lists_at_once_and_playback_moves_on() {
        let listed = |app: &Model| -> Vec<i64> {
            (0..app.rows(Listing::Library).len())
                .filter_map(|row| {
                    app.listed_track(Listing::Library, row)
                        .map(|track| track.id)
                })
                .collect()
        };
        let mut app = app_with_three_tracks();
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 2));

        let effects = update(&mut app, Message::FilesDeleted(vec![2]));
        assert_eq!(loaded(&effects).1, track_path(3));
        assert_eq!(current_id(&app), Some(3));
        assert_eq!(listed(&app), [1, 3]);

        // With nothing left to play, playback stops.
        let effects = update(&mut app, Message::FilesDeleted(vec![3]));
        assert_eq!(commands(&effects), [&audio::Command::Stop]);
        assert!(app.current_track().is_none());

        // A track that is not playing only leaves the lists.
        assert!(commands(&update(&mut app, Message::FilesDeleted(vec![1]))).is_empty());
        assert!(listed(&app).is_empty());
        assert!(update(&mut app, Message::FilesDeleted(vec![1])).is_empty());
    }

    fn playlist(id: i64, name: &str, tracks: &[i64]) -> crate::library::Playlist {
        crate::library::Playlist {
            id,
            name: name.to_owned(),
            tracks: tracks.to_vec(),
            smart: None,
        }
    }

    /// What `effects` ask of the library.
    fn library_commands(effects: &[Effect]) -> Vec<&LibraryCommand> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Library(command) => Some(command),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_prompt_makes_a_playlist_of_the_track_once_it_has_a_name() {
        let mut app = app_with_three_tracks();
        let _ = update(&mut app, Message::NewPlaylistPressed(vec![2]));
        let _ = update(&mut app, Message::PromptNameChanged("   ".into()));
        // A name of nothing but spaces makes nothing, and the prompt stays.
        assert!(library_commands(&update(&mut app, Message::PromptConfirmed)).is_empty());
        assert!(app.playlists.prompt.is_some());

        let _ = update(&mut app, Message::PromptNameChanged(" Road Trip ".into()));
        let effects = update(&mut app, Message::PromptConfirmed);
        assert_eq!(
            library_commands(&effects),
            [&LibraryCommand::CreatePlaylist {
                name: "Road Trip".into(),
                tracks: vec![2],
            }]
        );
        assert!(app.playlists.prompt.is_none());

        let _ = update(
            &mut app,
            Message::LibraryEvent(LibraryEvent::Playlists(vec![playlist(
                7,
                "Road Trip",
                &[2],
            )])),
        );
        let _ = update(&mut app, Message::RenamePlaylistPressed(7));
        assert_eq!(
            app.playlists
                .prompt
                .as_ref()
                .map(|prompt| prompt.name.as_str()),
            Some("Road Trip")
        );
        let _ = update(&mut app, Message::PromptCancelled);
        assert!(app.playlists.prompt.is_none());
    }

    #[test]
    fn a_track_goes_into_a_playlist_and_out_of_the_one_shown() {
        let mut app = app_with_three_tracks();
        let effects = update(
            &mut app,
            Message::AddToPlaylistPressed {
                playlist: 7,
                tracks: vec![3],
            },
        );
        assert_eq!(
            library_commands(&effects),
            [&LibraryCommand::AddToPlaylist {
                playlist: 7,
                tracks: vec![3],
            }]
        );
        // A track the library does not know goes nowhere.
        let effects = update(
            &mut app,
            Message::AddToPlaylistPressed {
                playlist: 7,
                tracks: vec![99],
            },
        );
        assert!(library_commands(&effects).is_empty());

        let _ = update(
            &mut app,
            Message::LibraryEvent(LibraryEvent::Playlists(vec![
                playlist(7, "A", &[3]),
                playlist(8, "B", &[1]),
            ])),
        );
        let _ = update(&mut app, Message::PlaylistChosen(8));
        let effects = update(&mut app, Message::RemoveFromPlaylistPressed(vec![1]));
        assert_eq!(
            library_commands(&effects),
            [&LibraryCommand::RemoveFromPlaylist {
                playlist: 8,
                tracks: vec![1],
            }]
        );
    }

    #[test]
    fn the_shown_playlist_lists_its_tracks_in_its_order_with_its_first_tracks_artwork() {
        let mut app = app_with_three_tracks();
        let effects = update(
            &mut app,
            Message::LibraryEvent(LibraryEvent::Playlists(vec![
                playlist(7, "A", &[3, 1, 99]),
                playlist(8, "B", &[]),
            ])),
        );
        // Its tab does not show: it is sorted for what reads it.
        let listed = |app: &mut Model| app.listed_tracks(Listing::Playlist);
        assert_eq!(listed(&mut app), [3, 1]);
        let request = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::LoadPlaylistArtwork(request) => Some(request.clone()),
                _ => None,
            })
            .expect("the first track's artwork is read");
        assert_eq!(request.path, track_path(3));
        let _ = update(
            &mut app,
            Message::PlaylistArtworkLoaded {
                request_id: request.request_id,
                result: Ok(Some("data:art".into())),
            },
        );
        assert_eq!(
            app.playlists.art().map(|art| art.to_string()),
            Some("data:art".to_owned())
        );

        let _ = update(&mut app, Message::SearchChanged("Track 001".into()));
        assert_eq!(listed(&mut app), [1]);
        let _ = update(&mut app, Message::SearchChanged(String::new()));

        // Pressed, its track plays with the playlist as the queue.
        let _ = update(&mut app, Message::TrackPressed(Listing::Playlist, 1));
        assert_eq!(queued_ids(&app), [3, 1]);
        assert_eq!(current_id(&app), Some(1));

        let effects = update(&mut app, Message::PlaylistChosen(8));
        assert!(effects.contains(&Effect::ScrollToTop(Listing::Playlist)));
        assert!(listed(&mut app).is_empty());
        assert!(app.playlists.art().is_none());
        let summary = app.playlist_summary().unwrap();
        assert_eq!((summary.tracks, summary.missing), (0, 0));
    }

    #[test]
    fn an_open_artist_lists_every_song_they_are_on_and_plays_them_as_the_queue() {
        let mut tracks: Vec<Track> = (1..=3).map(album_track).collect();
        for (track, artist) in tracks.iter_mut().zip(["Ann", "Bo feat. Ann", "Bo"]) {
            let mut retagged = crate::library::test_update(track.id, &track.title.clone());
            retagged.metadata.album = Some("album".to_owned());
            retagged.metadata.artist = Some(artist.to_owned());
            track.apply(retagged);
        }
        let mut app = Model::default();
        let _ = update(&mut app, Message::LibraryEvent(LibraryEvent::Loaded(tracks)));
        assert!(app.artists.tiles().is_empty());
        show(&mut app, tabs::Kind::Artists);
        let names: Vec<String> = app
            .artists
            .tiles()
            .iter()
            .map(|tile| tile.name.to_string())
            .collect();
        assert_eq!(names, ["Ann", "Bo"]);

        let _ = update(&mut app, Message::ArtistPressed("ann".into()));
        assert_eq!(app.rows(Listing::Artist).len(), 2);
        assert_eq!(app.artists.summary().map(|summary| summary.songs), Some(2));
        let _ = update(&mut app, Message::TrackPressed(Listing::Artist, 2));
        assert_eq!(queued_ids(&app), [1, 2]);
        assert_eq!(current_id(&app), Some(2));

        // Read as tagged, Bo's song is his alone.
        let _ = update(&mut app, Message::ArtistCreditsChosen(artists::Credits::Tagged));
        assert_eq!(app.rows(Listing::Artist).len(), 1);

        let _ = update(&mut app, Message::ArtistQueuePressed {
            artist: "bo".into(),
            next: false,
        });
        // "Bo feat. Ann" is someone else's.
        assert_eq!(queued_ids(&app), [1, 2, 3]);

        // Gone to from Ann's page, his starts at its top.
        let gone_to = update(&mut app, Message::ArtistPressed("bo".into()));
        assert!(gone_to.contains(&Effect::ScrollToTop(Listing::Artist)));
        let _ = update(&mut app, Message::ArtistClosed);
        assert!(app.artists.opened().is_none());
        assert!(app.rows(Listing::Artist).is_empty());
    }

    /// Tracks 1 to 3 of "album" and track 4 of "other", and the two
    /// albums' identities.
    fn app_with_two_albums() -> (Model, SharedString, SharedString) {
        let other = test_track(4, PathBuf::from("/music/other/4.flac"), Some("other"));
        let tracks: Vec<Track> = (1..=3).map(album_track).chain([other]).collect();
        let identity = |track: &Track| SharedString::from(track.album_identity().to_owned());
        let identities = (identity(&tracks[0]), identity(&tracks[3]));
        let mut app = Model::default();
        let _ = update(&mut app, Message::LibraryEvent(LibraryEvent::Loaded(tracks)));
        (app, identities.0, identities.1)
    }

    fn album_titles(app: &Model) -> Vec<String> {
        app.albums
            .tiles()
            .iter()
            .map(|tile| tile.title.to_string())
            .collect()
    }

    #[test]
    fn the_albums_tab_lists_the_albums_the_search_finds_while_it_shows() {
        let (mut app, album, _) = app_with_two_albums();
        // Its tab does not show: nothing is made of the tracks.
        assert!(app.albums.tiles().is_empty());
        assert!(app.catalog.albums().is_empty());

        show(&mut app, tabs::Kind::Albums);
        assert_eq!(album_titles(&app), ["album", "other"]);
        assert_eq!(app.albums.tiles()[0].identity, album);

        let effects = update(&mut app, Message::SearchChanged("Track 004".into()));
        assert!(effects.contains(&Effect::ScrollAlbumsToTop));
        assert_eq!(album_titles(&app), ["other"]);
        let _ = update(&mut app, Message::SearchChanged(String::new()));

        // The library changes under it.
        let gone = absent(&app, 4);
        let _ = update(&mut app, gone);
        assert_eq!(album_titles(&app), ["album"]);
    }

    #[test]
    fn an_album_opens_with_its_tracks_plays_as_the_queue_and_closes() {
        let (mut app, album, other) = app_with_two_albums();
        let rows = |app: &Model| -> Vec<i64> {
            app.rows(Listing::Album)
                .iter()
                .map(|&position| app.tracks[position].id)
                .collect()
        };

        // The Albums tab need not show for one to open.
        let _ = update(&mut app, Message::AlbumPressed(album.clone()));
        assert_eq!(app.albums.opened(), Some(&album));
        assert_eq!(rows(&app), [1, 2, 3]);
        let summary = app.albums.summary().expect("the album tells of itself");
        assert_eq!((summary.title.as_str(), summary.tracks), ("album", 3));

        // The search is of the lists behind it.
        let _ = update(&mut app, Message::SearchChanged("Track 001".into()));
        assert_eq!(rows(&app), [1, 2, 3]);
        let _ = update(&mut app, Message::SearchChanged(String::new()));

        // Pressed, its track plays with the album as the queue.
        let _ = update(&mut app, Message::TrackPressed(Listing::Album, 2));
        assert_eq!(queued_ids(&app), [1, 2, 3]);
        assert_eq!(current_id(&app), Some(2));

        let _ = update(&mut app, Message::AlbumClosed);
        assert_eq!(app.albums.opened(), None);
        assert!(rows(&app).is_empty());

        // An album whose files go closes.
        let _ = update(&mut app, Message::AlbumPressed(other.clone()));
        assert_eq!(rows(&app), [4]);
        let gone = absent(&app, 4);
        let _ = update(&mut app, gone);
        assert_eq!(app.albums.opened(), None);
        assert!(rows(&app).is_empty());
    }

    #[test]
    fn the_page_gone_to_is_in_front_and_closing_it_shows_the_one_it_was_opened_from() {
        let (mut app, album, other) = app_with_two_albums();
        for track in &mut app.tracks {
            let mut retagged = crate::library::test_update(track.id, &track.title.clone());
            retagged.metadata.album = track.album.clone();
            retagged.metadata.artist = Some("Ann".to_owned());
            track.apply(retagged);
        }
        let front = selection::over_the_window;
        let _ = update(&mut app, Message::AlbumPressed(album.clone()));
        let _ = update(&mut app, Message::ArtistPressed("ann".into()));
        assert_eq!(front(&app), Some(Listing::Artist));

        // Another album takes the place of the first, and goes over the
        // artist: its page is made anew, as it was under theirs.
        let under = app.layers[Listing::Album.index()];
        let _ = update(&mut app, Message::AlbumPressed(other.clone()));
        assert_eq!(front(&app), Some(Listing::Album));
        assert_ne!(app.layers[Listing::Album.index()], under);
        // So does the artist that is open under it.
        let _ = update(&mut app, Message::ArtistPressed("ann".into()));
        assert_eq!(front(&app), Some(Listing::Artist));

        let _ = update(&mut app, Message::ArtistClosed);
        assert_eq!((front(&app), app.albums.opened()), (Some(Listing::Album), Some(&other)));
        let _ = update(&mut app, Message::AlbumClosed);
        assert_eq!(front(&app), None);
    }

    #[test]
    fn an_album_is_queued_whole_and_in_its_order() {
        let (mut app, album, other) = app_with_two_albums();
        let _ = update(&mut app, Message::AlbumPlayPressed(other.clone()));
        assert_eq!(queued_ids(&app), [4]);
        assert_eq!(current_id(&app), Some(4));

        let next = Message::AlbumQueuePressed {
            album: album.clone(),
            next: true,
        };
        let _ = update(&mut app, next);
        let last = Message::AlbumQueuePressed {
            album: other,
            next: false,
        };
        let _ = update(&mut app, last);
        assert_eq!(queued_ids(&app), [4, 1, 2, 3, 4]);
        assert_eq!(current_id(&app), Some(4));

        // Put up next again, it is behind what was put there before.
        let _ = update(&mut app, Message::PlayNextPressed(vec![4]));
        let again = Message::AlbumQueuePressed {
            album: album.clone(),
            next: true,
        };
        let _ = update(&mut app, again);
        assert_eq!(queued_ids(&app), [4, 1, 2, 3, 4, 1, 2, 3, 4]);
        let _ = update(&mut app, Message::AlbumPlayPressed(album));
        assert_eq!(queued_ids(&app), [1, 2, 3]);

        // An album the library does not have queues nothing.
        let _ = update(&mut app, Message::AlbumPlayPressed("no such album".into()));
        assert_eq!(queued_ids(&app), [1, 2, 3]);
    }

    #[test]
    fn a_track_shows_its_file_and_an_album_the_folder_its_tracks_share() {
        let shown = |effects: Vec<Effect>| {
            effects.into_iter().find_map(|effect| match effect {
                Effect::ShowInFolder(path) => Some(path),
                _ => None,
            })
        };
        let (mut app, album, other) = app_with_two_albums();
        let effects = update(&mut app, Message::ShowTrackInFolderPressed(2));
        assert_eq!(shown(effects), Some(track_path(2)));
        let effects = update(&mut app, Message::ShowAlbumInFolderPressed(album));
        assert_eq!(shown(effects), Some(PathBuf::from("/music/album")));
        let effects = update(&mut app, Message::ShowAlbumInFolderPressed(other));
        assert_eq!(shown(effects), Some(PathBuf::from("/music/other")));

        // What the library does not have shows nothing.
        let effects = update(&mut app, Message::ShowTrackInFolderPressed(999));
        assert_eq!(shown(effects), None);
        let effects = update(&mut app, Message::ShowAlbumInFolderPressed("no such album".into()));
        assert_eq!(shown(effects), None);

        // An album of a folder a disc shows the folder that holds them.
        let discs = (1..=2).map(|disc| {
            let path = PathBuf::from(format!("/music/set/cd{disc}/1.flac"));
            test_track(disc, path, Some("set"))
        });
        let mut app = Model::default();
        let _ = update(&mut app, Message::LibraryEvent(LibraryEvent::Loaded(discs.collect())));
        let set = SharedString::from(app.tracks[0].album_identity().to_owned());
        let effects = update(&mut app, Message::ShowAlbumInFolderPressed(set));
        assert_eq!(shown(effects), Some(PathBuf::from("/music/set")));
    }

    #[test]
    fn choosing_how_the_albums_are_shown_keeps_it_once() {
        let (mut app, ..) = app_with_two_albums();
        show(&mut app, tabs::Kind::Albums);
        let kept = |effects: &[Effect]| {
            effects.iter().find_map(|effect| match effect {
                Effect::SaveAlbumPreferences(preferences) => Some(*preferences),
                _ => None,
            })
        };

        let small = Message::AlbumSizeChosen(albums::Size::Small);
        let saved = kept(&update(&mut app, small.clone())).expect("the size is kept");
        assert_eq!(saved.size, albums::Size::Small);
        assert_eq!(kept(&update(&mut app, small)), None);

        // Another order is other tiles, from the top.
        let by_year = Message::AlbumOrderChosen(albums::Order::Year);
        let effects = update(&mut app, by_year.clone());
        assert_eq!(kept(&effects).map(|kept| kept.order), Some(albums::Order::Year));
        assert!(effects.contains(&Effect::ScrollAlbumsToTop));
        assert_eq!(album_titles(&app), ["album", "other"]);
        assert!(update(&mut app, by_year).is_empty());

        let saved = kept(&update(&mut app, Message::AlbumCoverChosen(true)));
        assert_eq!(saved.map(|kept| kept.cover), Some(true));
        assert_eq!(app.albums.preferences, saved.unwrap());
    }
}
