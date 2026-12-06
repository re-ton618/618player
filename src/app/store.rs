//! The app's store: the [`Model`] in one signal, the only writer of it, and
//! the effects its updates ask for.

use nsh_core::file_dialog::{FileFilter, OpenDialog};
use nsh_core::prelude::*;
use tokio::sync::mpsc::unbounded_channel;

use super::thumbnails::{self, Limits, Thumbnails};
use super::{
    Effect, Listing, Message, Model, albums, artists, lyrics, playback, playlists, session, update,
};
use crate::audio;
use crate::library::{self, Library};

/// When the library looks again once the user lets the app read the
/// device's music: at once, then twice more while Android lets it in.
const RESCAN_AFTER_GRANT: [std::time::Duration; 3] = [
    std::time::Duration::ZERO,
    std::time::Duration::from_secs(2),
    std::time::Duration::from_secs(6),
];

#[derive(Clone, Copy)]
pub(crate) struct Store {
    model: Signal<Model>,
    /// Each listing's list, which an update may scroll.
    lists: [ElementRef; Listing::COUNT],
    /// The Albums tab's grid, which an update may scroll.
    album_grid: ElementRef,
    /// The Artists tab's grid, which an update may scroll.
    artist_grid: ElementRef,
    player: Stored<audio::Player>,
    library: Stored<Library>,
    session: Stored<session::Writer>,
    /// The covers the lists show beside their tracks.
    thumbnails: Thumbnails,
    /// The covers of the Albums tab's tiles.
    album_covers: Thumbnails,
}

impl Store {
    /// Made once, by the root: restores the workspace and the session,
    /// and starts the player and the library.
    pub(crate) fn new() -> Self {
        let (events, mut reports) = unbounded_channel();
        let (library_events, mut library_reports) = unbounded_channel();
        let model = Model::restored();
        // The theme the last run was in, before anything is drawn.
        crate::theme::apply(model.theme);
        let player = audio::Player::spawn(move |event| events.send(event).is_ok());
        // The volume and the equalizer of the last run, before anything
        // sounds.
        player.send(audio::Command::Volume(model.playback.volume()));
        player.send(audio::Command::Equalizer(model.equalizer.curve()));
        let player_for_media = player.sender();
        let store = Self {
            model: signal_with(model, SignalEquals::Never),
            lists: Listing::ALL.map(|_| element_ref()),
            album_grid: element_ref(),
            artist_grid: element_ref(),
            player: stored(player),
            library: stored(Library::spawn(move |event| {
                library_events.send(event).is_ok()
            })),
            session: stored(session::Writer::spawn()),
            thumbnails: Thumbnails::new(Limits::ROWS),
            album_covers: Thumbnails::new(Limits::TILES),
        };
        spawn(async move {
            while let Some(event) = reports.recv().await {
                store.dispatch(Message::Player(event));
            }
        });
        spawn(async move {
            while let Some(event) = library_reports.recv().await {
                store.dispatch(Message::LibraryEvent(event));
            }
        });
        super::input::bind(move |message| store.dispatch(Message::Tabs(message)));
        super::media_session::bind(store, player_for_media);
        store.request_audio_access();
        // A newer version, if there is one; nothing shows otherwise.
        crate::platform::updates::check(true);
        store
    }

    /// Asks for the device's music where the system wants that asked
    /// ([`crate::platform::request_audio_access`]), once the app is in
    /// front, and scans again when the user allows it.
    fn request_audio_access(&self) {
        use crate::platform::{request_audio_access, AudioAccess};
        use nsh_core::platform::Lifecycle;

        let store = *self;
        let asking = signal(false);
        effect(move || {
            if lifecycle() != Lifecycle::Active || asking.get_untracked() {
                return;
            }
            asking.set(true);
            spawn(async move {
                match request_audio_access().await {
                    AudioAccess::Granted => {
                        // Android's media storage lets the files in a
                        // while after the grant, the first look listing
                        // none: the library looks again until they are.
                        for wait in RESCAN_AFTER_GRANT {
                            nsh_core::element::timer(wait).await;
                            store
                                .library
                                .with(|library| library.send(library::LibraryCommand::Rescan));
                        }
                    }
                    AudioAccess::Unasked => asking.set(false),
                    AudioAccess::Held | AudioAccess::Refused => {}
                }
            });
        });
    }

    /// The handle of `listing`'s list, which an update may scroll.
    pub(super) fn list(&self, listing: Listing) -> ElementRef {
        self.lists[listing.index()]
    }

    /// The handle of the Albums tab's grid, which an update may scroll.
    pub(super) fn album_grid(&self) -> ElementRef {
        self.album_grid
    }

    /// The handle of the Artists tab's grid, which an update may scroll.
    pub(super) fn artist_grid(&self) -> ElementRef {
        self.artist_grid
    }

    /// A derived value of the model; its readers run again only when it
    /// changes.
    pub(super) fn select<T: PartialEq + 'static>(
        &self,
        read: impl Fn(&Model) -> T + 'static,
    ) -> Memo<T> {
        let model = self.model;
        computed(move || model.with(&read))
    }

    /// The cover `source` names, small, once it is read: what a row of a
    /// list shows of its track.
    pub(super) fn cover(
        &self,
        source: Memo<Option<thumbnails::Source>>,
    ) -> Memo<Option<nsh_core::element::ImageSrc>> {
        self.thumbnails.cover(source)
    }

    /// The cover `source` names, as large as a tile of the Albums tab,
    /// once it is read.
    pub(super) fn album_cover(
        &self,
        source: Memo<Option<thumbnails::Source>>,
    ) -> Memo<Option<nsh_core::element::ImageSrc>> {
        self.album_covers.cover(source)
    }

    /// The window is about to close: the session is saved before it does.
    pub(crate) fn closing(&self) {
        self.dispatch(Message::Closing);
    }

    pub(super) fn dispatch(&self, message: Message) {
        let mut effects = Vec::new();
        self.model.update(|model| effects = update(model, message));
        for effect in effects {
            match effect {
                Effect::LoadArtwork(playback::ArtworkRequest { request_id, path }) => {
                    self.load_artwork(path, move |result| Message::ArtworkLoaded {
                        request_id,
                        result,
                    });
                }
                Effect::LoadPlaylistArtwork(playlists::ArtworkRequest { request_id, path }) => {
                    self.load_artwork(path, move |result| Message::PlaylistArtworkLoaded {
                        request_id,
                        result,
                    });
                }
                Effect::LoadLyrics(lyrics::Request { request_id, path }) => {
                    self.load_lyrics(path, request_id);
                }
                Effect::ScrollToTop(listing) => {
                    self.list(listing).scroll_to_offset(px(0.0), false);
                }
                Effect::Player(command) => self.player.with(|player| player.send(command)),
                Effect::PickFolder => self.pick_folder(),
                Effect::Library(command) => self.library.with(|library| library.send(command)),
                Effect::SaveWorkspace(workspace) => {
                    if let Err(error) = super::tab_store::save(&workspace) {
                        eprintln!("Workspace save failed: {error}");
                    }
                }
                Effect::SaveSession(session) => self.session.with(|writer| writer.save(session)),
                Effect::FlushSession(session) => {
                    self.session.with(|writer| writer.flush(session));
                }
                Effect::ApplyTheme(theme) => {
                    crate::theme::apply(theme);
                    crate::theme::save(theme);
                }
                Effect::SaveListenPercent(percent) => super::listening::save(percent),
                Effect::SaveEqualizer(equalizer) => super::equalizer::save(&equalizer),
                Effect::PickFilters => self.pick_filters(),
                Effect::ChooseDiscordPresence(shown) => crate::platform::presence::choose(shown),
                Effect::SaveListPreferences(preferences) => super::lists::save(&preferences),
                Effect::SaveDates(format) => super::dates::save(format),
                Effect::SaveAlbumPreferences(preferences) => albums::save(preferences),
                Effect::ScrollAlbumsToTop => {
                    self.album_grid.scroll_to_offset(px(0.0), false);
                }
                Effect::SaveArtistPreferences(preferences) => artists::save(preferences),
                Effect::ScrollArtistsToTop => {
                    self.artist_grid.scroll_to_offset(px(0.0), false);
                }
                Effect::CheckForUpdates => crate::platform::updates::check(false),
                Effect::SyncLibrary => self
                    .library
                    .with(|library| library.sync(std::time::Duration::from_secs(1))),
            }
        }
    }

    /// Reads the artwork embedded in the file at `path` off the UI thread,
    /// and tells what came of it in the message `done` makes.
    fn load_artwork(
        &self,
        path: std::path::PathBuf,
        done: impl FnOnce(Result<Option<SharedString>, String>) -> Message + 'static,
    ) {
        let store = *self;
        spawn(async move {
            let result = blocking(move || {
                library::load_embedded_data_uri(&path)
                    .map(|uri| uri.map(SharedString::from))
                    .map_err(|error| error.to_string())
            })
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
            store.dispatch(done(result));
        });
    }

    /// Reads the lyrics of the file at `path` off the UI thread.
    fn load_lyrics(&self, path: std::path::PathBuf, request_id: u64) {
        let store = *self;
        spawn(async move {
            let result = blocking(move || library::load_lyrics(&path))
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            store.dispatch(Message::LyricsLoaded { request_id, result });
        });
    }

    /// Asks the user for folders to add to the library, in the system's
    /// dialog.
    fn pick_folder(&self) {
        let store = *self;
        let dialog = OpenDialog::folders()
            .multiple(true)
            .title("Add folder to library")
            .button_label("Add folder");
        spawn(async move {
            match pick_paths(dialog).await {
                Ok(picked) => {
                    for path in picked.into_iter().flatten() {
                        store.dispatch(Message::FolderPicked(path));
                    }
                }
                Err(error) => eprintln!("Folder dialog failed: {error}"),
            }
        });
    }

    /// Asks the user for a filter list, in the system's dialog, and reads
    /// the file off the UI thread; what it holds is the update's to make
    /// sense of. Nothing when the user chose none.
    fn pick_filters(&self) {
        let store = *self;
        let dialog = OpenDialog::files()
            .filter(FileFilter::new("Filter list", ["txt"]))
            .title("Import filters")
            .button_label("Import");
        spawn(async move {
            let path = match pick_paths(dialog).await {
                Ok(picked) => picked.into_iter().flatten().next(),
                Err(error) => {
                    eprintln!("Filter list dialog failed: {error}");
                    None
                }
            };
            let Some(path) = path else {
                return;
            };
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            );
            let text = blocking(move || read_filter_list(&path))
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            store.dispatch(Message::EqualizerFiltersRead { name, text });
        });
    }
}

/// The text of the filter list at `path`: at most
/// [`MOST_BYTES`](super::equalizer::import::MOST_BYTES) of it, and what is
/// not UTF-8 in it replaced, as a list's lines are plain letters and
/// numbers.
fn read_filter_list(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;

    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(super::equalizer::import::MOST_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub(super) fn store() -> Store {
    use_context::<Store>().expect("the root provides the store")
}
