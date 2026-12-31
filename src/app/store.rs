//! The app's store: the [`Model`] in one signal, the only writer of it, and
//! the effects its updates ask for.

use std::rc::Rc;
use std::time::{Duration, Instant};

use nsh_base::dock::DockAreaApi;
use nsh_base::DockArea;
use nsh_core::desktop::QuitMode;
use nsh_core::element::desktop;
use nsh_core::file_dialog::{FileDialog, FileFilter};
use nsh_core::prelude::*;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

use super::keybinds::Action;
use super::room::Message as RoomMessage;
use super::tabs::Kind;
use super::thumbnails::{self, Limits, Thumbnails};
use super::waveform::Waveforms;
use super::{
    Effect, Listing, Message, Model, access, albums, artists, backup, deletion, leaving, lyrics, playback,
    playlists, session, tag_editor, update,
};
use crate::audio;
use crate::audio::waveform::Shape;
use crate::library::{self, Library, m3u, tag_writer};
use crate::platform::mornye;
use crate::platform::room::friends::Friends;
use crate::platform::room::Link;
use crate::ui::{ask, tell, Question};

/// How many deleted files are told at a time.
const DELETED_AT_ONCE: usize = 64;

/// How long closing the app waits for the library to write what the user
/// did last, at most. It is done at once but behind a batch of tags that is
/// being read, which a slow drive takes its time for.
const CLOSING_PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);

/// The bytes of decoded pictures kept, the ones on screen (which always
/// are) among them; a picture costs its pixels and their copy on the GPU.
const MOST_PICTURES: usize = 64 << 20;
/// How long the line of the pane in use stays bright.
const PANE_LIT: Duration = Duration::from_secs(2);
/// How long after a key a pane that comes under the pointer was brought
/// there by the key.
const PANES_SETTLE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
pub(crate) struct Store {
    model: Signal<Model>,
    /// Each listing's list, which an update may scroll.
    lists: [ElementRef; Listing::COUNT],
    /// The mini player's list of the library.
    mini_list: ElementRef,
    /// The Albums tab's grid, which an update may scroll.
    album_grid: ElementRef,
    /// The Artists tab's grid, which an update may scroll.
    artist_grid: ElementRef,
    /// The Genres tab's grid, which an update may scroll.
    genre_grid: ElementRef,
    /// The workspace's dock area, each tab's body in it and how large it is
    /// laid out: what a key acts on.
    dock: ComponentRef<DockArea>,
    panes: Stored<[ElementRef; Kind::ALL.len()]>,
    area: Stored<Size<Points>>,
    /// The tab whose pane a key just worked, whose line is bright, and how
    /// many times one was made so: only the last goes out again.
    pane_lit: Signal<Option<Kind>>,
    pane_lights: Stored<u64>,
    /// When a key last worked the workspace.
    keyed: Stored<Option<Instant>>,
    /// The search field of the top bar.
    search: ElementRef,
    /// The search field of the Lyric Finder tab.
    lyric_search: ElementRef,
    /// The app has its window: the full one or, in its place, the mini
    /// player's.
    window_open: Signal<bool>,
    player: Stored<audio::Player>,
    library: Stored<Library>,
    session: Stored<session::Writer>,
    /// What carries the room this player hosts or is in.
    room: Stored<Link>,
    /// What shows the room to trusted friends, and looks for theirs.
    friends: Stored<Friends>,
    /// What carries a sync with another device, from when it is first asked
    /// for anything until the app closes, and what it tells comes by.
    sync: Stored<Option<crate::platform::sync::Link>>,
    sync_events: Stored<UnboundedSender<crate::platform::sync::Event>>,
    /// The lyrics the Lyric Finder searches, while its tab is open.
    lyric_index: Stored<Option<library::lyric_index::LyricIndex>>,
    /// The covers the lists show beside their tracks.
    thumbnails: Thumbnails,
    /// The covers of the Albums tab's tiles.
    album_covers: Thumbnails,
    /// What the reads of the shape the seek bar shows share.
    waveforms: Waveforms,
    /// The root's owner, which the store was made under: what its effects
    /// start lives as long as it does.
    owner: Owner,
}

impl Store {
    /// Made once, by the root: restores the workspace and the session,
    /// and starts the player and the library.
    pub(crate) fn new() -> Self {
        // Pictures no view shows any more: nsh keeps up to 256 MB of them,
        // which the covers of what was played fill over a day.
        let pictures = nsh_core::image::budget();
        pictures.set_limit(pictures.limit().min(MOST_PICTURES));
        let (events, mut reports) = unbounded_channel();
        let (library_events, mut library_reports) = unbounded_channel();
        let (room_events, mut room_reports) = unbounded_channel();
        let (friend_events, mut friend_reports) = unbounded_channel();
        let (sync_events, mut sync_reports) = unbounded_channel();
        let model = Model::restored();
        // The theme the last run was in, before anything is drawn; a
        // cover's, if it follows the album art, once one is read.
        crate::theme::apply(model.theme);
        let drawn_theme = model.theme;
        let player = audio::Player::spawn(move |event| events.send(event).is_ok());
        // A room this player hosts tells its guests where what is heard is.
        let heard = player.clock();
        // The output device, the volume and the equalizer of the last run,
        // before anything sounds.
        player.send(audio::Command::Output(model.output_device.chosen_id()));
        player.send(audio::Command::Volume(model.playback.volume()));
        player.send(audio::Command::Equalizer(model.equalizer.curve()));
        let player_for_media = player.sender();
        let scans = model.playback.leveling.chosen() != library::Leveling::Off;
        let friends = Friends::spawn(move |event| friend_events.send(event).is_ok());
        let link = Link::spawn(heard, friends.book(), move |event| room_events.send(event).is_ok());
        let store = Self {
            model: signal_with(model, SignalEquals::Never),
            lists: Listing::ALL.map(|_| element_ref()),
            mini_list: element_ref(),
            album_grid: element_ref(),
            artist_grid: element_ref(),
            genre_grid: element_ref(),
            dock: component_ref(),
            panes: stored(Kind::ALL.map(|_| element_ref())),
            area: stored(Size::default()),
            pane_lit: signal(None),
            pane_lights: stored(0),
            keyed: stored(None),
            search: element_ref(),
            lyric_search: element_ref(),
            window_open: signal(true),
            player: stored(player),
            library: stored(Library::spawn(scans, move |event| {
                library_events.send(event).is_ok()
            })),
            session: stored(session::Writer::spawn()),
            room: stored(link),
            friends: stored(friends),
            sync: stored(None),
            sync_events: stored(sync_events),
            lyric_index: stored(None),
            thumbnails: Thumbnails::new(Limits::ROWS),
            album_covers: Thumbnails::new(Limits::TILES),
            waveforms: Waveforms::new(),
            owner: Owner::current(),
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
            store.dispatch(Message::Leaving(leaving::Message::LibraryEnded));
        });
        spawn(async move {
            while let Some(event) = room_reports.recv().await {
                store.dispatch(Message::Room(RoomMessage::Linked(event)));
            }
        });
        spawn(async move {
            while let Some(event) = friend_reports.recv().await {
                store.dispatch(Message::Friends(super::friends::Message::Told(event)));
            }
        });
        spawn(async move {
            while let Some(event) = sync_reports.recv().await {
                store.dispatch(Message::Sync(super::sync::Message::Linked(event)));
            }
        });
        // What a run that was killed left of its rooms' files.
        let _ = std::thread::Builder::new()
            .name("room-files".to_owned())
            .spawn(super::room::sweep_files);
        super::input::bind(store);
        super::selection::bind(store);
        #[cfg(not(target_os = "android"))]
        super::status::bind(store, player_for_media.clone());
        super::media_session::bind(store, player_for_media);
        super::sleep_timer::bind(store);
        super::friends::bind(store);
        super::smart::bind(store);
        super::tag_saves::bind(store);
        super::links::bind(store);
        #[cfg(target_os = "android")]
        super::sync::bind(store);
        #[cfg(target_os = "android")]
        super::room_shade::bind(store);
        store.request_audio_access();
        store.follow_artwork(drawn_theme);
        // A newer version, at launch and then as often as the user chose;
        // nothing shows unless one is found.
        crate::platform::updates::start();
        store
    }

    /// Asks for the device's music where the system wants that asked
    /// ([`crate::platform::request_audio_access`]), once the app is in
    /// front, and scans again when the user allows it. Who says no may
    /// change that in the system's settings: it is looked at whenever they
    /// come back to the app.
    fn request_audio_access(&self) {
        use crate::platform::{request_audio_access, AudioAccess};
        use nsh_core::platform::Lifecycle;

        let store = *self;
        let asking = signal(false);
        let refused = signal(false);
        let told = move |music| store.dispatch(Message::Access(access::Message::Music(music)));
        // The store's: the prompt pauses the app, and the effect, running
        // again then, would cancel a task of its own before the user
        // answers, leaving the library unscanned until the next launch.
        let owner = Owner::current();
        effect(move || {
            if lifecycle() != Lifecycle::Active || asking.get_untracked() {
                return;
            }
            #[cfg(target_os = "android")]
            if refused.get_untracked() {
                if crate::platform::holds_audio_access() {
                    refused.set(false);
                    // Nothing more is asked for in the middle of what the
                    // user does next.
                    asking.set(true);
                    told(readable());
                    store.library.with(|library| library.send(library::LibraryCommand::Rescan));
                }
                return;
            }
            asking.set(true);
            owner.run(|| {
                spawn(async move {
                    match request_audio_access().await {
                        AudioAccess::Granted => {
                            told(readable());
                            store
                                .library
                                .with(|library| library.send(library::LibraryCommand::Rescan));
                        }
                        AudioAccess::Unasked => asking.set(false),
                        AudioAccess::Held => told(readable()),
                        AudioAccess::Refused => {
                            told(access::Music::Refused);
                            refused.set(true);
                            asking.set(false);
                        }
                    }
                });
            });
        });
    }

    /// Draws the app in the theme the user chose or, while it follows the
    /// album art and what plays has a cover, in the theme that suits the
    /// cover's colors ([`crate::theme::for_cover`]), worked out off the UI
    /// thread. `drawn` is the theme the app is drawn in already.
    ///
    /// A cover's theme is the effect's task: the effect, running again for
    /// the next cover, lets go of one still being worked out.
    fn follow_artwork(&self, drawn: crate::theme::Id) {
        use std::cell::Cell;
        use std::rc::Rc;

        /// The side of the square of the cover its colors are read from.
        const SIDE: u32 = 32;

        /// What the theme follows of the current cover.
        #[derive(Clone, PartialEq)]
        enum Cover {
            /// None, or the theme follows no album art: the chosen theme.
            None,
            /// Being read: the theme drawn stays until it is here, so that
            /// going from one track to the next never shows the chosen
            /// theme in between.
            Reading,
            Shown(SharedString),
        }

        let wanted = self.select(|model| {
            let cover = if !model.adaptive_theme {
                Cover::None
            } else if super::room::shows_own(model)
                && model.current_track().is_some()
                && model.playback.artwork_reading()
            {
                Cover::Reading
            } else {
                let cover = super::view::current_artwork(model);
                if cover.is_empty() {
                    Cover::None
                } else {
                    Cover::Shown(cover)
                }
            };
            (model.theme, cover)
        });
        let drawn = Rc::new(Cell::new(drawn));
        // Drawing the app in the theme it is in already would draw it all
        // again for nothing.
        let draw = move |drawn: &Cell<crate::theme::Id>, id| {
            if drawn.replace(id) != id {
                crate::theme::apply(id);
            }
        };
        effect(move || {
            let (chosen, cover) = wanted.get();
            let cover = match cover {
                Cover::None => {
                    draw(&drawn, chosen);
                    return;
                }
                Cover::Reading => return,
                Cover::Shown(cover) => cover,
            };
            let drawn = drawn.clone();
            spawn(async move {
                let picked = blocking(move || {
                    library::data_uri_thumbnail(&cover, SIDE)
                        .map(|thumbnail| crate::theme::for_cover(&thumbnail.rgba, chosen))
                })
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
                match picked {
                    Ok(id) => draw(&drawn, id),
                    Err(error) => {
                        eprintln!("Album theme failed: {error}");
                        draw(&drawn, chosen);
                    }
                }
            });
        });
    }

    /// The handle of `listing`'s list, which an update may scroll.
    pub(super) fn list(&self, listing: Listing) -> ElementRef {
        self.lists[listing.index()]
    }

    /// The handle of the mini player's list, which an update may scroll.
    pub(super) fn mini_list(&self) -> ElementRef {
        self.mini_list
    }

    /// The handle of the Albums tab's grid, which an update may scroll.
    pub(super) fn album_grid(&self) -> ElementRef {
        self.album_grid
    }

    /// The handle of the Artists tab's grid, which an update may scroll.
    pub(super) fn artist_grid(&self) -> ElementRef {
        self.artist_grid
    }

    /// The handle of the Genres tab's grid, which an update may scroll.
    pub(super) fn genre_grid(&self) -> ElementRef {
        self.genre_grid
    }

    /// The handle of the workspace's dock area.
    pub(super) fn dock(&self) -> ComponentRef<DockArea> {
        self.dock
    }

    /// The handle of the body of the tab of `kind` in the workspace.
    pub(super) fn pane(&self, kind: Kind) -> ElementRef {
        self.panes.with(|panes| panes[kind as usize])
    }

    /// The handle of the search field of the top bar.
    pub(super) fn search(&self) -> ElementRef {
        self.search
    }

    /// The handle of the search field of the Lyric Finder tab.
    pub(super) fn lyric_search(&self) -> ElementRef {
        self.lyric_search
    }

    /// The workspace was laid out as large as `area`.
    pub(super) fn laid_out(&self, area: Size<Points>) {
        self.area.replace(area);
    }

    /// A key of `action` was pressed.
    pub(super) fn press(&self, action: Action) {
        self.keyed.replace(Some(Instant::now()));
        let area = self.area.get();
        self.dispatch(Message::KeyPressed { action, area });
    }

    /// The view of `kind` was picked from the list a key opened.
    pub(super) fn pick_view(&self, kind: Kind) {
        self.keyed.replace(Some(Instant::now()));
        let area = self.area.get();
        self.dispatch(Message::ViewPicked { kind, area });
    }

    /// The offer of the search at this place was taken.
    pub(super) fn take_offer(&self, at: usize) {
        self.keyed.replace(Some(Instant::now()));
        let area = self.area.get();
        self.dispatch(Message::Bar(super::bar::Message::Taken { at, area }));
    }

    /// The tab whose pane has a bright line.
    pub(super) fn pane_lit(&self) -> Option<Kind> {
        self.pane_lit.get()
    }

    /// Makes the line of the pane that shows the tab of `kind` bright, for
    /// a moment.
    fn light_pane(&self, kind: Kind) {
        let store = *self;
        let light = self.pane_lights.get() + 1;
        self.pane_lights.replace(light);
        self.pane_lit.set(Some(kind));
        self.owner.run(|| {
            set_timeout(PANE_LIT, move || {
                if store.pane_lights.get() == light {
                    store.pane_lit.set(None);
                }
            });
        });
    }

    /// The pointer came over the pane that shows the tab of `kind`: it gets
    /// the focus, so that the keys work the pane that is pointed at. Not a
    /// pane that a key put under a pointer at rest.
    pub(super) fn pane_hovered(&self, kind: Kind) {
        let keyed = self.keyed.get();
        if keyed.is_some_and(|at| at.elapsed() < PANES_SETTLE) {
            return;
        }
        if self.peek(|model| model.tabs.focus()) != Some(kind) {
            self.dispatch(Message::Tabs(super::tabs::Message::Focus(kind)));
        }
    }

    /// Gives the pane that shows the tab of `kind` the keyboard, on the
    /// next frame: the pane may be made in this one, and the list it was
    /// picked from gives the keyboard back as it closes. The Lyric Finder is
    /// there to be typed in: its search has the keyboard.
    fn focus_pane(&self, kind: Kind) {
        let store = *self;
        request_animation_frame(move |_| {
            // Where the workspace shows one pane at a time, that one.
            if let Some(dock) = store.dock.api::<DockAreaApi>()
                && store.peek(|model| model.tabs.shows(kind))
            {
                dock.select_panel(kind.panel());
            }
            match kind {
                Kind::LyricFinder => store.lyric_search.focus(),
                _ => store.pane(kind).focus(),
            }
        });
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

    /// Something of the model as it is now, read once: nothing is kept
    /// to follow it.
    pub(super) fn peek<T>(&self, read: impl FnOnce(&Model) -> T) -> T {
        self.model.with_untracked(read)
    }

    /// The shape of the sound of the track the seek bar shows, once it is
    /// read: none while it is not, for a track that has none, and while
    /// the bar is to be a line ([`super::waveform::source`]).
    pub(super) fn waveform(&self) -> Memo<Option<Rc<Shape>>> {
        self.waveforms.shape(self.select(super::waveform::source))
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

    /// Reads ahead the small covers `sources` names in the model: those of
    /// the rows a list comes near, read once the rows on screen have theirs.
    pub(super) fn prefetch_covers(&self, sources: impl FnOnce(&Model) -> Vec<thumbnails::Source>) {
        self.thumbnails.prefetch(self.model.with_untracked(sources));
    }

    /// Reads ahead the covers of the Albums tab's tiles `sources` names in
    /// the model, as [`Self::prefetch_covers`] does a list's.
    pub(super) fn prefetch_album_covers(
        &self,
        sources: impl FnOnce(&Model) -> Vec<thumbnails::Source>,
    ) {
        self.album_covers.prefetch(self.model.with_untracked(sources));
    }

    /// The window is about to close: the session is saved before it does.
    pub(crate) fn closing(&self) {
        self.dispatch(Message::Closing);
    }

    /// The window closes, or the user quits (`quits`): what closing saves is
    /// saved, once, and the app may go on without a window for tags that are
    /// being written ([`leaving`]).
    pub(crate) fn window_closing(&self, quits: bool) {
        let closed = self.peek(|model| model.leaving.is_closed());
        self.dispatch(Message::Leaving(leaving::Message::WindowClosed { quits }));
        if !closed {
            self.closing();
        }
    }

    pub(crate) fn window_open(&self) -> Signal<bool> {
        self.window_open
    }

    /// Whether the mini player's window is open.
    pub(crate) fn mini_open(&self) -> Memo<bool> {
        let open = self.window_open;
        let shows = self.select(|model| model.mini.shows());
        computed(move || open.get() && shows.get())
    }

    /// The window that shows closed: the app has none, as the full one that
    /// the mini player hides goes with it.
    pub(crate) fn window_closed(&self) {
        self.window_open.set(false);
        self.dispatch(Message::Mini(super::mini::Message::WindowClosed));
    }

    /// Hears the app be launched again, be quit and end, for as long as it
    /// runs, whether it has a window or not.
    pub(crate) fn bind_window(&self) {
        let store = *self;
        // The window that is open comes to the front by itself
        // ([`super::watch_window`]).
        desktop::on_reopen(move || {
            store.dispatch(Message::Leaving(leaving::Message::Launched));
            store.window_open.set(true);
        });
        // By its key or the Quit item, which end it without a word to the
        // window.
        desktop::on_quit_request(move || store.quit());
        // However else it ends, as when the user signs out or an update
        // starts it again: the system does not let it go on, only take its
        // time. A phone's music plays on without its UI.
        if cfg!(not(target_os = "android")) {
            desktop::on_app_quit(move || {
                store.ending();
                std::future::ready(())
            });
        }
    }

    /// The app ends now: what closing does is done, if it was not, and tags
    /// that are being written are waited for. In silence.
    fn ending(&self) {
        let (closed, waits) =
            self.peek(|model| (model.leaving.is_closed(), leaving::waits(model)));
        if !closed || waits {
            self.player.with(|player| player.send(audio::Command::Pause));
        }
        // Whatever closed it: VRChat would show the song for a while yet.
        crate::platform::media::show(None);
        if !closed {
            self.dispatch(Message::Leaving(leaving::Message::Ending));
            self.closing();
        }
        if waits {
            self.library.with(|library| library.finish_tags(leaving::PATIENCE));
        }
    }

    /// Closes the app as its window's close button does: what closing
    /// saves is saved first (the session, the queue, what was listened
    /// to), and a room is left. Where the app has no window of its own to
    /// close (a phone), nothing closes.
    fn quit(&self) {
        let store = *self;
        // Once the update that asked is carried out whole: what it saves is
        // then written before what closing does, which is the last word.
        spawn(async move {
            store.window_closing(true);
            if store.peek(|model| model.leaving.is_away()) {
                store.window_closed();
            } else {
                desktop::quit();
            }
        });
    }

    pub(super) fn dispatch(&self, message: Message) {
        let mut effects = Vec::new();
        self.model.update(|model| effects = update(model, message));
        // A task ends with the owner it was started under, and a press is
        // handled under its view's: what an effect starts is the store's,
        // so it outlives the view that asked (a cell drawn again, a tab
        // left) and its answer always comes back.
        let owner = self.owner;
        owner.run(|| self.carry_out(effects));
    }

    /// Carries out what an update asked for.
    fn carry_out(&self, effects: Vec<Effect>) {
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
                Effect::LyricsLookup(work) => super::lyrics_lookup::carry_out(*self, work),
                Effect::LyricFinder(work) => self.work_on_lyrics(work),
                Effect::MusicBrainz(work) => super::musicbrainz::carry_out(*self, work),
                Effect::ScrollToTop(listing) => {
                    self.list(listing).scroll_to_offset(px(0.0), false);
                }
                Effect::ScrollToRow(listing, row) => {
                    // The mini player has a list of its own.
                    let list = match listing {
                        Listing::Library if self.peek(|model| model.mini.shows()) => self.mini_list,
                        _ => self.list(listing),
                    };
                    let scroll = move || {
                        list.scroll_to_index(row as u32, percentage(0.5), px(0.0), false);
                    };
                    // The list of a tab that opens with this is there on
                    // the next frame.
                    if list.node().is_some() {
                        scroll();
                    } else {
                        request_animation_frame(move |_| scroll());
                    }
                }
                Effect::Player(command) => self.player.with(|player| player.send(command)),
                Effect::Chime(chime) => {
                    let (volume, output) = self.model.with_untracked(|model| {
                        (model.playback.volume(), model.output_device.chosen_id())
                    });
                    audio::play_chime(chime, volume, output);
                }
                Effect::PlaylistFile(playlists::FileRequest::Import) => self.import_playlist(),
                Effect::PlaylistFile(playlists::FileRequest::Export(playlist)) => {
                    self.export_playlist(playlist);
                }
                Effect::PickFolder => self.pick_folder(),
                Effect::ConfirmCopyDeletion(folder) => self.confirm_copy_deletion(folder),
                Effect::DeleteCopy(folder) => {
                    let store = *self;
                    spawn(async move {
                        let deleted = blocking(move || access::delete_copy(&folder)).await;
                        if let Err(why) = deleted.unwrap_or_else(|error| Err(error.to_string())) {
                            store.dispatch(Message::Access(access::Message::CopyNotDeleted(why)));
                        }
                    });
                }
                #[cfg(target_os = "android")]
                Effect::RoomClosedAlone => {
                    let (title, text) = super::room_shade::CLOSED;
                    crate::platform::room_shade::over(title, text);
                }
                // Only a phone closes one by itself.
                #[cfg(not(target_os = "android"))]
                Effect::RoomClosedAlone => {}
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
                Effect::SaveTheme(choice) => crate::theme::save(choice),
                Effect::SaveListenPercent(percent) => super::listening::save(percent),
                Effect::SaveEqualizer(equalizer) => super::equalizer::save(&equalizer),
                Effect::PickFilters => self.pick_filters(),
                Effect::InspectTags(reading) => self.inspect_tags(reading),
                Effect::PickCover(request) => self.pick_cover(request),
                Effect::ForgetCovers(written) => {
                    self.thumbnails.forget(&written);
                    self.album_covers.forget(&written);
                }
                Effect::ShareOnDiscord(chosen) => crate::platform::presence::choose(chosen),
                Effect::ShareInVrchat(chosen) => crate::platform::vrchat::choose(chosen),
                Effect::PairWithMornye { address, pin } => self.ask_mornye(
                    false,
                    move || mornye::pair(&address, &pin),
                    Message::MornyePaired,
                ),
                Effect::ForgetMornye => mornye::forget(),
                Effect::QueueInMornye(link) => {
                    self.ask_mornye(true, move || mornye::queue(&link), Message::MornyeQueued);
                }
                Effect::SearchForMornye(query) => {
                    let words = query.clone();
                    self.ask_mornye(
                        false,
                        move || mornye::search(&words),
                        move |found| Message::MornyeSearched(query, found),
                    );
                }
                Effect::FetchInMornye(found) => {
                    self.ask_mornye(true, move || mornye::fetch(&found), Message::MornyeQueued);
                }
                Effect::SearchForRoom { get, query } => self.ask_mornye(
                    false,
                    move || mornye::search(&query),
                    move |found| {
                        let searched = super::room::getting::Message::Searched { get, found };
                        Message::Room(super::room::Message::Get(searched))
                    },
                ),
                Effect::FetchForRoom { get, found } => self.ask_mornye(
                    true,
                    move || mornye::fetch(&found),
                    move |queued| {
                        let asked = super::room::getting::Message::Asked { get, queued };
                        Message::Room(super::room::Message::Get(asked))
                    },
                ),
                Effect::WatchMornye(after) => self.ask_mornye(
                    false,
                    move || {
                        std::thread::sleep(after);
                        mornye::downloads()
                    },
                    Message::MornyeWatched,
                ),
                Effect::OpenMornye => self.ask_mornye(false, mornye::open, Message::MornyeOpened),
                Effect::Room(command) => {
                    // What a room sends goes in this run's folder, made
                    // and held before the first file comes.
                    // So does what a host fetches from its guests; and one
                    // that opens a room may be a guest of it one day.
                    use crate::platform::room::Command;
                    let fills = matches!(
                        command,
                        Command::Open { .. } | Command::Join { .. } | Command::Fetch { .. }
                    );
                    if fills {
                        super::room::hold_files();
                    }
                    self.room.with(|room| room.send(command));
                }
                Effect::LoadRoomCover { track, path } => self.load_room_cover(track, path),
                Effect::AwaitRoomLeft => {
                    self.room.with(|room| room.wait_until_left());
                    self.friends.with(|friends| friends.wait_until_hidden());
                }
                Effect::Friends(command) => self.friends.with(|friends| friends.send(command)),
                Effect::ConfirmFriendRemoval { friend, called } => {
                    self.confirm_friend_removal(friend, called);
                }
                Effect::SaveFriendsChoices(choices) => super::friends::save(choices),
                Effect::SaveRoomName(name) => super::room::save_name(&name),
                Effect::SaveRoomPlayed(played) => super::room::save_played(&played),
                Effect::SaveRoomKeeping(keeping) => super::room::save_keeping(keeping),
                Effect::SaveRoomVotes(threshold) => super::room::save_votes(threshold),
                Effect::SaveRoomOwn(own) => super::room::save_own(own),
                Effect::SaveRoomDelay(delay) => super::room::save_delay(delay),
                Effect::ConfirmRoomLeave { session, unkept } => self.confirm_room_leave(session, unkept),
                Effect::ClearRoomFiles(folder) => {
                    // Off the UI thread: a file goes only once nothing
                    // has it open, which the player still may.
                    if let Err(error) = std::thread::Builder::new()
                        .name("room-files".to_owned())
                        .spawn(move || super::room::clear_files(&folder))
                    {
                        eprintln!("A room's files were not removed: {error}");
                    }
                }
                Effect::ReadRoomTrack {
                    session,
                    track,
                    path,
                } => self.read_room_track(session, track, path),
                Effect::KeepRoomTrack {
                    session,
                    track,
                    from,
                    folder,
                    name,
                    extension,
                } => {
                    let store = *self;
                    spawn(async move {
                        let kept = blocking(move || {
                            super::room::kept::keep(&from, &folder, &name, extension)
                        })
                        .await
                        .unwrap_or_else(|error| Err(error.to_string()));
                        if let Err(error) = &kept {
                            eprintln!("A room's track was not kept: {error}");
                        }
                        store.dispatch(Message::Room(RoomMessage::TrackKept {
                            session,
                            track,
                            kept,
                        }));
                    });
                }
                Effect::ReadyLink { turn, after } => {
                    let store = *self;
                    spawn(async move {
                        let _ = blocking(move || std::thread::sleep(after)).await;
                        store.dispatch(Message::Links(super::links::Message::Ready(turn)));
                    });
                }
                Effect::SettleRoom { turn, after } => {
                    let store = *self;
                    spawn(async move {
                        let _ = blocking(move || std::thread::sleep(after)).await;
                        store.dispatch(Message::Room(RoomMessage::Settled(turn)));
                    });
                }
                Effect::RestQuestions { turn, after } => {
                    let store = *self;
                    spawn(async move {
                        let _ = blocking(move || std::thread::sleep(after)).await;
                        store.dispatch(Message::RoomShade(super::room_shade::Message::Rested(turn)));
                    });
                }
                Effect::WatchRoomStill { session, after } => {
                    let store = *self;
                    spawn(async move {
                        let _ = blocking(move || std::thread::sleep(after)).await;
                        store.dispatch(Message::Room(RoomMessage::StoodStill(session)));
                    });
                }
                Effect::ForgetRoomAnswer {
                    session,
                    request,
                    after,
                } => {
                    let store = *self;
                    spawn(async move {
                        let _ = blocking(move || std::thread::sleep(after)).await;
                        store.dispatch(Message::Room(RoomMessage::AnswerSeen { session, request }));
                    });
                }
                Effect::FileRoomRequest {
                    session,
                    key,
                    index,
                    from,
                    folder,
                    title,
                } => {
                    let store = *self;
                    spawn(async move {
                        let filed = blocking(move || super::room::file(&from, &folder, &title))
                            .await
                            .unwrap_or_else(|error| Err(error.to_string()));
                        if let Err(error) = &filed {
                            eprintln!("A guest's track was not taken: {error}");
                        }
                        store.dispatch(Message::Room(RoomMessage::RequestFiled {
                            session,
                            key,
                            index,
                            filed,
                        }));
                    });
                }
                // A phone's folders are not watched as a computer's are.
                Effect::RoomTrackKept => {
                    if cfg!(target_os = "android") {
                        self.library
                            .with(|library| library.send(library::LibraryCommand::Rescan));
                    }
                }
                Effect::SaveListPreferences(preferences) => super::lists::save(&preferences),
                Effect::SaveDates(format) => super::dates::save(format),
                Effect::SaveDeletion(mode) => super::deletion::save(mode),
                Effect::SaveVolumeStyle(style) => super::volume_style::save(style),
                Effect::SaveMiniPreferences(preferences) => super::mini::save(&preferences),
                Effect::ListOutputDevices => self.list_output_devices(),
                Effect::SaveOutputDevice(device) => super::output_device::save(device.as_ref()),
                Effect::SaveLeveling(leveling) => super::leveling::save(leveling),
                Effect::SaveCrossfade(seconds) => super::crossfade::save(seconds),
                Effect::SaveWaveform(shown) => super::waveform::save(shown),
                Effect::SaveSyncFolder(folder) => super::sync::folder::save(&folder),
                Effect::SaveQualityBox(shown) => super::quality::save(shown),
                Effect::SaveKeybinds(keybinds) => super::keybinds::save(&keybinds),
                Effect::FocusPane(kind) => self.focus_pane(kind),
                Effect::LightPane(kind) => self.light_pane(kind),
                Effect::FocusSearch => {
                    self.search.focus();
                    // What is typed next takes the place of the last search.
                    self.peek(|model| crate::ui::select_text(self.search, super::bar::text(model)));
                }
                Effect::ZoomPane(pane) => {
                    if let Some(dock) = self.dock.api::<DockAreaApi>() {
                        dock.toggle_zoom(pane);
                    }
                }
                Effect::SaveAlbumPreferences(preferences) => albums::save(preferences),
                Effect::ScrollAlbumsToTop => {
                    self.album_grid.scroll_to_offset(px(0.0), false);
                }
                Effect::SaveArtistPreferences(preferences) => artists::save(preferences),
                Effect::ScrollArtistsToTop => {
                    self.artist_grid.scroll_to_offset(px(0.0), false);
                }
                Effect::ScrollGenresToTop => {
                    self.genre_grid.scroll_to_offset(px(0.0), false);
                }
                Effect::ShowInFolder(path) => {
                    let shown = reveal_path(path);
                    spawn(async move {
                        if let Err(error) = shown.await {
                            crate::platform::report_error(&format!(
                                "Showing the file in its folder failed: {error}"
                            ));
                        }
                    });
                }
                Effect::DeleteFiles { files, mode } => self.delete_files(files, mode),
                Effect::ConfirmDuplicates {
                    merges,
                    copies,
                    bytes,
                    mode,
                } => self.confirm_duplicates(merges, copies, bytes, mode),
                Effect::RemoveDuplicateFiles { removals, mode } => {
                    self.remove_duplicate_files(removals, mode);
                }
                Effect::Sync(work) => self.work_on_sync(work),
                Effect::BackUp {
                    folders,
                    playlists,
                    at,
                } => self.back_up(folders, playlists, at),
                Effect::PickBackup => self.pick_backup(),
                Effect::CopyPreferences(folders) => self.copy_preferences(folders),
                Effect::PastePreferences => self.paste_preferences(),
                Effect::Quit => self.quit(),
                Effect::StayForTags(turn) => {
                    // The system ends it with its last window otherwise.
                    desktop::set_quit_mode(QuitMode::Explicit);
                    self.library.with(|library| library.leave());
                    let store = *self;
                    spawn(async move {
                        timer(leaving::PATIENCE).await;
                        store.dispatch(Message::Leaving(leaving::Message::WaitedLong(turn)));
                    });
                }
                Effect::OpenAgain => {
                    desktop::set_quit_mode(QuitMode::Platform);
                    self.library.with(|library| library.stay());
                    self.window_open.set(true);
                }
                Effect::End => desktop::quit(),
                Effect::CheckForUpdates => {
                    use crate::platform::updates::{Feed, Origin};
                    Feed::App.check(Origin::User)
                }
                Effect::SyncLibrary => self
                    .library
                    .with(|library| library.sync(CLOSING_PATIENCE)),
            }
        }
    }

    /// Deletes `files` as `mode` says, one after another and off the UI
    /// thread: one goes to the trash at once; one that goes for good, and
    /// several wherever they go, once the user is sure, which is
    /// asked once for them all. The tracks of those that are gone go as
    /// they do; what kept the others is told the user at the end.
    fn delete_files(&self, files: Vec<deletion::File>, mode: deletion::Mode) {
        let store = *self;
        spawn(async move {
            if let Some((title, description)) = deletion::question(&files, mode) {
                let question = Question {
                    title,
                    says: description,
                    no: "Cancel".into(),
                    yes: Some(mode.verb().into()),
                };
                if !ask(question).await {
                    return;
                }
            }
            let asked = files.len();
            // None of them is played next from here on: the one that plays
            // may be told gone long before the last of them is.
            let all: Vec<i64> = files.iter().map(|file| file.track).collect();
            store.dispatch(Message::DeletionStarted(all.clone()));
            let mut gone = Vec::new();
            let mut left: Vec<(String, String)> = Vec::new();
            for deletion::File { track, path, title } in files {
                match remove_file(path, mode).await {
                    Ok(()) => gone.push(track),
                    Err(error) => {
                        eprintln!("Deleting {title} failed: {error}");
                        left.push((title, error));
                    }
                }
                // The lists are made again for each that is told: not for
                // every one of thousands.
                if gone.len() == DELETED_AT_ONCE {
                    store.dispatch(Message::FilesDeleted(std::mem::take(&mut gone)));
                }
            }
            if !gone.is_empty() {
                store.dispatch(Message::FilesDeleted(gone));
            }
            store.dispatch(Message::DeletionEnded(all));
            if let Some((title, error)) = left.first() {
                let title = if asked == 1 {
                    format!("\u{201c}{title}\u{201d} could not be deleted")
                } else {
                    format!("{} of {asked} files could not be deleted", left.len())
                };
                tell(title, error.clone()).await;
            }
        });
    }

    /// Asks `question`, and does `then` once the user is sure. Under the
    /// store's owner: a menu's row, which may ask, is gone as it is
    /// pressed, and what it started with it.
    pub(super) fn once_sure(&self, question: Question, then: impl FnOnce() + 'static) {
        self.owner.run(|| {
            spawn(async move {
                if ask(question).await {
                    then();
                }
            });
        });
    }

    /// Asks the user whether `copies` files of
    /// songs the library has more than once are to be removed, saying
    /// that it is files that go, where to, and how much room that makes.
    /// Asked whichever way files are deleted: these are many at once.
    fn confirm_duplicates(
        &self,
        merges: Vec<library::Merge>,
        copies: usize,
        bytes: u64,
        mode: deletion::Mode,
    ) {
        let store = *self;
        let files = if copies == 1 {
            "1 file".to_owned()
        } else {
            format!("{copies} files")
        };
        let size = super::view::file_size(bytes);
        let trash = if cfg!(windows) { "Recycle Bin" } else { "Trash" };
        let (title, description, action) = match mode {
            deletion::Mode::Trash => (
                format!("Move {files} to the {trash}?"),
                format!(
                    "{files} ({size}) are taken off the disk and put in the {trash}, where they \
                     can be taken back from. A copy of every song stays, and gets the playlists, \
                     play counts and listening history of those that go."
                ),
                "Move",
            ),
            deletion::Mode::Permanent => (
                format!("Delete {files} from disk?"),
                format!(
                    "{files} ({size}) are deleted from the disk for good; they cannot be taken \
                     back. A copy of every song stays, and gets the playlists, play counts and \
                     listening history of those that go."
                ),
                "Delete",
            ),
        };
        let question = Question {
            title,
            says: description,
            no: "Cancel".into(),
            yes: Some(action.into()),
        };
        self.once_sure(question, move || {
            store.dispatch(Message::Duplicates(
                super::duplicates::Message::Confirmed(merges),
            ));
        });
    }

    /// Removes the files of `removals` as `mode` says, one after another:
    /// each once more only if it and the file of the copy that stays are
    /// as they were scanned, read right before it goes.
    fn remove_duplicate_files(&self, removals: Vec<library::Removal>, mode: deletion::Mode) {
        let store = *self;
        spawn(async move {
            let (mut gone, mut left) = (Vec::new(), Vec::new());
            for removal in removals {
                let track = removal.track;
                let path = removal.file.0.clone();
                let stale = blocking(move || removal.stale()).await;
                let removed = match stale {
                    Err(error) => Err(error.to_string()),
                    Ok(Some(why)) => Err(why.said().to_owned()),
                    Ok(None) => remove_file(path, mode).await,
                };
                match removed {
                    Ok(()) => gone.push(track),
                    Err(error) => {
                        crate::platform::report_error(&format!(
                            "Removing a duplicate failed: {error}"
                        ));
                        left.push((track, error));
                    }
                }
            }
            store.dispatch(Message::Duplicates(
                super::duplicates::Message::FilesRemoved { gone, left },
            ));
        });
    }

    /// Does what a sync asks for: the link's part at once, and what takes
    /// its time with a large library off the UI thread.
    fn work_on_sync(&self, work: super::sync::Work) {
        use super::sync::{work as done, Message as SyncMessage, Work};

        let store = *self;
        match work {
            Work::Link(command) => {
                let events = self.sync_events.with(|events| events.clone());
                let link = || super::sync::spawn_link(move |event| events.send(event).is_ok());
                self.sync.with(|there| there.get_or_insert_with(link).send(command));
            }
            Work::Wait { turn, after } => {
                set_timeout(after, move || store.dispatch(Message::Sync(SyncMessage::Waited(turn))));
            }
            Work::Finish => {
                if let Some(link) = self.sync.replace(None) {
                    link.finish();
                }
            }
            work => {
                spawn(async move {
                    match blocking(move || done(work)).await {
                        Ok(Some(message)) => store.dispatch(Message::Sync(message)),
                        Ok(None) => {}
                        Err(error) => crate::platform::report_error(&format!("Sync failed: {error}")),
                    }
                });
            }
        }
    }

    /// Hands `work` to the Lyric Finder's index, which the first word to it
    /// starts. What it tells comes back until it ends.
    fn work_on_lyrics(&self, work: super::lyric_finder::Work) {
        use super::lyric_finder::{Message as FinderMessage, Work};

        let store = *self;
        let start = || {
            let (events, mut reports) = unbounded_channel();
            spawn(async move {
                while let Some(told) = reports.recv().await {
                    store.dispatch(Message::LyricFinder(FinderMessage::Index(told)));
                }
            });
            library::lyric_index::LyricIndex::spawn(move |told| events.send(told).is_ok())
        };
        self.lyric_index.with(|index| match work {
            Work::Tell(command) => index.get_or_insert_with(start).send(command),
            Work::Close => *index = None,
        });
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

    /// Asks the user whether to leave a room with `unkept` tracks of it
    /// not kept: they go with the room. The answer is
    /// about that one, the room of `session`, and no other they may be in by
    /// then.
    fn confirm_room_leave(&self, session: u64, unkept: usize) {
        let store = *self;
        let tracks = if unkept == 1 { "track" } else { "tracks" };
        let question = Question {
            title: "Leave the room?".to_owned(),
            says: format!("{unkept} {tracks} you did not keep will be removed from this device."),
            no: "Stay".into(),
            yes: Some("Leave".into()),
        };
        self.once_sure(question, move || {
            store.dispatch(Message::Room(RoomMessage::LeaveConfirmed(session)));
        });
    }

    /// Asks the user whether the files of a copied
    /// folder the library is without now go too, and says how much space
    /// they take. Any other answer keeps them.
    fn confirm_copy_deletion(&self, folder: std::path::PathBuf) {
        let store = *self;
        spawn(async move {
            let measured = folder.clone();
            let Ok(Some(size)) = blocking(move || access::size_of(&measured)).await else {
                // Android clears a cache when it runs short: nothing is left.
                return;
            };
            let delete = format!("Delete the files ({})", super::view::file_size(size));
            let question = Question {
                title: "Delete the copy\u{2019}s files too?".to_owned(),
                says: "This folder is a copy the app made. Songs you kept from rooms or synced may \
                       be only here."
                    .to_owned(),
                no: "Keep the files".into(),
                yes: Some(delete.into()),
            };
            if ask(question).await {
                store.dispatch(Message::Access(access::Message::CopyDeletionConfirmed(folder)));
            }
        });
    }

    /// Asks the user whether to trust the friend no
    /// more: that ends it on both sides, and takes both to begin again.
    fn confirm_friend_removal(&self, friend: crate::platform::room::friends::FriendId, called: String) {
        let store = *self;
        let question = Question {
            title: format!("Stop trusting {called}?"),
            says: "You are asked again before they come into your room, and they no longer see when \
                   you have one open. To trust each other again, both of you have to say so in a \
                   room."
                .to_owned(),
            no: "Cancel".into(),
            yes: Some("Stop trusting".into()),
        };
        self.once_sure(question, move || {
            store.dispatch(Message::Friends(super::friends::Message::RemoveConfirmed(friend)));
        });
    }

    /// Reads what the file of a room's track says of itself off the UI
    /// thread: its tags, its kind and its cover. One that cannot be read
    /// tells nothing.
    fn read_room_track(&self, session: u64, track: u32, path: std::path::PathBuf) {
        use super::room::{COVER_SIDE, MOST_COVER};

        let store = *self;
        spawn(async move {
            let read = blocking(move || library::received::read(&path, COVER_SIDE, MOST_COVER))
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            let read = read
                .inspect_err(|error| eprintln!("A room's track was not read: {error}"))
                .ok()
                .map(Box::new);
            store.dispatch(Message::Room(RoomMessage::TrackRead {
                session,
                track,
                read,
            }));
        });
    }

    /// Reads the cover of the track `track` at `path` off the UI thread, as
    /// a room shows one to its guests; one that cannot be read is none.
    fn load_room_cover(&self, track: i64, path: std::path::PathBuf) {
        use crate::platform::room::{COVER_SIDE, MOST_COVER};

        let store = *self;
        spawn(async move {
            let read = blocking(move || library::load_embedded_jpeg(&path, COVER_SIDE, MOST_COVER))
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            let cover = read.unwrap_or_else(|error| {
                eprintln!("Room cover failed: {error}");
                None
            });
            store.dispatch(Message::Room(RoomMessage::CoverRead { track, cover }));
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

    /// Asks Mornye (or, for it, the catalog) off the UI thread: it answers
    /// over the network, and takes its time with a long playlist. What
    /// came of it is told in the message `done` makes. With `wake`, a
    /// Mornye on this computer that is not running is opened first.
    fn ask_mornye<T: Send + 'static>(
        &self,
        wake: bool,
        ask: impl FnOnce() -> Result<T, String> + Send + 'static,
        done: impl FnOnce(Result<T, String>) -> Message + 'static,
    ) {
        let store = *self;
        spawn(async move {
            if wake && blocking(mornye::asleep).await.unwrap_or(false) {
                store.dispatch(Message::MornyeOpening);
                // What comes of it shows in what is asked next.
                let _ = blocking(mornye::open).await;
            }
            let result = blocking(ask)
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            store.dispatch(done(result));
        });
    }

    /// Asks the user for a playlist file, in the system's dialog, and finds
    /// its songs in the library off the UI thread. Nothing when the user
    /// chose none.
    fn import_playlist(&self) {
        let store = *self;
        let dialog = file_dialog()
            .filter(FileFilter::new("Playlist", m3u::EXTENSIONS))
            .title("Import playlist file")
            .button_label("Import");
        spawn(async move {
            let Some(path) = pick(dialog, "Playlist file").await else {
                return;
            };
            let file = super::view::file_name(&path);
            // The tracks as they are now: a scan may have gone on while the
            // dialog was open.
            let tracks = store.model.with_untracked(|model| model.tracks.clone());
            let result = blocking(move || m3u::import(&path, &m3u::Origin::of(&path), &tracks))
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            store.dispatch(Message::Playlists(playlists::Message::Imported {
                file,
                result,
            }));
        });
    }

    /// Writes the playlist of `id` to a file off the UI thread: where the
    /// user says, in the system's dialog, or on a phone, which has none,
    /// in the shared Download folder.
    fn export_playlist(&self, id: i64) {
        let store = *self;
        let playlist = self
            .model
            .with_untracked(|model| playlists::exported(model, id));
        let Some((name, tracks)) = playlist else {
            return;
        };
        let file = format!(
            "{}.{}",
            super::room::kept::file_name("", &name),
            m3u::EXTENSIONS[0]
        );
        let told = |result| Message::Playlists(playlists::Message::Exported(result));
        spawn(async move {
            let phone = cfg!(target_os = "android");
            let picked = if phone {
                crate::platform::export_dir()
                    .map(|folder| Some(folder.join(file)))
                    .ok_or_else(|| "there is no folder to export to".to_owned())
            } else {
                file_dialog()
                    .file_name(file)
                    .filter(FileFilter::new("Playlist", m3u::EXTENSIONS))
                    .title("Export playlist")
                    .button_label("Export")
                    .save_file()
                    .await
            };
            let path = match picked {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(error) => {
                    store.dispatch(told(Err(error)));
                    return;
                }
            };
            let chosen = (!phone).then(|| path.clone());
            let done = blocking(move || m3u::export(&name, &tracks, path, phone))
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            store.dispatch(told(
                done.map(|path| Some(path).filter(|path| chosen.as_ref() != Some(path))),
            ));
        });
    }

    /// Asks the user for folders to add to the library, in the system's
    /// dialog.
    #[cfg(target_os = "android")]
    fn pick_folder(&self) {
        let store = *self;
        spawn(async move {
            match crate::platform::pick_folder().await {
                Ok(Some(path)) => store.dispatch(Message::FolderPicked(path)),
                Ok(None) => {}
                Err(why) => store.dispatch(Message::Access(access::Message::FolderUnread(why))),
            }
        });
    }

    /// Asks the user for folders to add to the library, in the system's
    /// dialog.
    #[cfg(not(target_os = "android"))]
    fn pick_folder(&self) {
        let store = *self;
        let dialog = file_dialog()
            .title("Add folder to library")
            .button_label("Add folder");
        spawn(async move {
            match dialog.open_folders().await {
                Ok(picked) => {
                    for path in picked {
                        store.dispatch(Message::FolderPicked(path));
                    }
                }
                Err(error) => eprintln!("Folder dialog failed: {error}"),
            }
        });
    }

    /// Asks the user where to back the settings up to, in the system's
    /// dialog, and writes the backup there off the UI thread: on a phone,
    /// which has none, to a new file in the shared Download folder. Nothing
    /// when the user chose nowhere.
    fn back_up(
        &self,
        folders: Vec<std::path::PathBuf>,
        playlists: Vec<backup::SmartPlaylist>,
        at: crate::library::Moment,
    ) {
        let store = *self;
        let day = at.local().format("%Y-%m-%d");
        let file = format!("618player-settings-{day}.txt");
        let phone = cfg!(target_os = "android");
        spawn(async move {
            let picked = if phone {
                crate::platform::export_dir()
                    .map(|folder| Some(folder.join(file)))
                    .ok_or_else(|| "there is no folder to back up to".to_owned())
            } else {
                file_dialog()
                    .file_name(file)
                    .filter(FileFilter::new("618 Player settings", ["txt"]))
                    .title("Back up settings")
                    .button_label("Back up")
                    .save_file()
                    .await
            };
            let path = match picked {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(error) => {
                    store.dispatch(Message::BackedUp(Err(error)));
                    return;
                }
            };
            let done = blocking(move || backup::back_up(path, &folders, &playlists, at, phone))
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            store.dispatch(Message::BackedUp(done.map(|path| (at, phone.then_some(path)))));
        });
    }

    /// Asks the system for its output devices, off the UI thread.
    fn list_output_devices(&self) {
        let store = *self;
        spawn(async move {
            let devices = blocking(audio::output_devices).await.ok().flatten();
            store.dispatch(Message::OutputDevice(
                super::output_device::Message::Listed(devices),
            ));
        });
    }

    /// Asks the user for a backup, in the system's dialog, and takes it up
    /// off the UI thread. Nothing when the user chose none.
    fn pick_backup(&self) {
        let store = *self;
        let dialog = file_dialog()
            .filter(FileFilter::new("618 Player settings", ["txt"]))
            .title("Import settings")
            .button_label("Import");
        spawn(async move {
            let path = match dialog.open_file().await {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(error) => {
                    store.imported(backup::Kind::Backup, Err(error));
                    return;
                }
            };
            let result = blocking(move || {
                let bundle = backup::read(&backup::read_file(&path)?)?;
                backup::take_up(&bundle).map(Box::new)
            })
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
            store.imported(backup::Kind::Backup, result);
        });
    }

    /// Puts the preferences a friend may take up on the clipboard.
    fn copy_preferences(&self, folders: Vec<std::path::PathBuf>) {
        let store = *self;
        spawn(async move {
            let copied = match blocking(move || backup::share_code(&folders)).await {
                Ok(code) => !matches!(set_clipboard_text(code).await, ClipboardWrite::Failed),
                Err(_) => false,
            };
            store.dispatch(Message::PreferencesCopied(copied));
        });
    }

    /// Takes up the preferences on the clipboard, only what a friend may
    /// take up of them, off the UI thread.
    fn paste_preferences(&self) {
        let store = *self;
        spawn(async move {
            let text = clipboard_text().await;
            let result = blocking(move || {
                let bundle = backup::read(&text)?.only_shared();
                backup::take_up(&bundle).map(Box::new)
            })
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
            store.imported(backup::Kind::Share, result);
        });
    }

    /// Tells the update what came of taking up settings; how often updates
    /// are checked for is the updater's own.
    fn imported(&self, kind: backup::Kind, result: Result<Box<backup::Restored>, String>) {
        let taken_up = result.is_ok();
        self.dispatch(Message::SettingsImported { kind, result });
        if taken_up {
            crate::platform::updates::reload();
        }
    }

    /// Asks the user for a filter list, in the system's dialog, and reads
    /// the file off the UI thread; what it holds is the update's to make
    /// sense of. Nothing when the user chose none.
    fn pick_filters(&self) {
        let store = *self;
        let dialog = file_dialog()
            .filter(FileFilter::new("Filter list", ["txt"]))
            .title("Import filters")
            .button_label("Import");
        spawn(async move {
            if let Some((name, text)) = pick_and_read(dialog, "Filter list", read_filter_list).await
            {
                store.dispatch(Message::EqualizerFiltersRead { name, text });
            }
        });
    }
}

impl Store {
    /// Reads the tags of the files the tag editor opens on, off the UI
    /// thread and as the files have them: what of each can be edited, and
    /// whether it can be written at all.
    fn inspect_tags(&self, reading: tag_editor::Reading) {
        let store = *self;
        let tag_editor::Reading { request, paths } = reading;
        spawn(async move {
            let asked = paths.len();
            let files = blocking(move || tag_writer::inspect_all(&paths))
                .await
                .unwrap_or_else(|error| vec![Err(error.to_string()); asked]);
            store.dispatch(Message::TagEditor(tag_editor::Message::Inspected {
                request,
                files,
            }));
        });
    }

    /// Asks the user for a picture, in the system's dialog, and reads it
    /// off the UI thread for the tag editor: a cover, or why it is none.
    fn pick_cover(&self, request: u64) {
        let store = *self;
        let dialog = file_dialog()
            .filter(FileFilter::new("Picture", ["png", "jpg", "jpeg"]))
            .title("Choose a cover")
            .button_label("Choose");
        spawn(async move {
            let picked = pick_and_read(dialog, "Cover", tag_writer::Cover::read)
                .await
                .map(|(name, cover)| cover.map(|cover| tag_editor::Picked { name, cover }));
            store.dispatch(Message::TagEditor(tag_editor::Message::CoverPicked {
                request,
                picked,
            }));
        });
    }
}

/// Whether the music the user lets the app read can be read: not where the
/// system keeps the files of it to itself.
fn readable() -> access::Music {
    #[cfg(target_os = "android")]
    if !crate::platform::reads_files() {
        return access::Music::Closed;
    }
    access::Music::Readable
}

/// Asks the user for one file, in the system's `dialog`. None when the
/// user chose none, or the dialog failed (`what` names it then).
async fn pick(dialog: FileDialog, what: &'static str) -> Option<std::path::PathBuf> {
    match dialog.open_file().await {
        Ok(picked) => picked,
        Err(error) => {
            crate::platform::report_error(&format!("{what} dialog failed: {error}"));
            None
        }
    }
}

/// Asks the user for one file ([`pick`]) and reads it off the UI thread:
/// the name it is shown by, and what `read` made of it.
async fn pick_and_read<T: Send + 'static>(
    dialog: FileDialog,
    what: &'static str,
    read: impl FnOnce(&std::path::Path) -> Result<T, String> + Send + 'static,
) -> Option<(String, Result<T, String>)> {
    let path = pick(dialog, what).await?;
    let name = super::view::file_name(&path);
    let read = blocking(move || read(&path))
        .await
        .unwrap_or_else(|error| Err(error.to_string()));
    Some((name, read))
}

/// Takes the file at `path` off the disk as `mode` says: to the trash, or
/// for good, off the UI thread. Every file the app removes goes this way.
async fn remove_file(path: std::path::PathBuf, mode: deletion::Mode) -> Result<(), String> {
    match mode {
        deletion::Mode::Trash => move_to_trash(path).await.map(|_| ()),
        deletion::Mode::Permanent => {
            blocking(move || std::fs::remove_file(&path).map_err(|error| error.to_string()))
                .await
                .unwrap_or_else(|error| Err(error.to_string()))
        }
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
