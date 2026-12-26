use nsh_base::{slider, theme, SliderValue};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use super::quality::{quality_box, QUALITY_WIDTH};
use super::track_menu::song_menu;
use super::waveform::wave;
use super::{volume_control, BAR_CELL_WIDTH, BAR_ICON_SIZE, PLAYBACK_BAR_HEIGHT};
use crate::app::playback::Transport;
use crate::app::quality;
use crate::app::queue::Repeat;
use crate::app::room;
use crate::app::store::{store, Store};
use crate::app::tabs;
use crate::app::{Message, Model};
use crate::library::Track;
use crate::platform::room::Song;
use crate::theme::CHROME_BORDER_WIDTH;
use crate::ui::{caption, chrome_button, hint, Icon, Tone};

/// The artwork fills the bar's height inside its border.
const ARTWORK_SIZE: f32 = PLAYBACK_BAR_HEIGHT - 2.0 * CHROME_BORDER_WIDTH;
/// The track's name and artist beside the artwork: as wide as the three
/// transport cells.
pub(super) const TRACK_INFO_WIDTH: f32 = 3.0 * BAR_CELL_WIDTH;
const TRACK_INFO_PADDING: f32 = 10.0;
pub(super) const TRACK_TITLE_TEXT_SIZE: f32 = 12.0;
pub(super) const TRACK_ARTIST_TEXT_SIZE: f32 = 11.0;
/// What is over the name of the guest who asked for the track: it fits the
/// room beside the queue's modes.
const ADDED_BY_TEXT_SIZE: f32 = 10.0;
/// Room for a name, and in a narrow bar at least for "Added by".
const ADDED_BY_WIDTH: f32 = 84.0;
const ADDED_BY_MIN_WIDTH: f32 = 56.0;
const ADDED_BY_PADDING: f32 = 6.0;
/// The leading group, which the trailing one is sized to match so the
/// progress stays centered ([`sides`]): artwork, its edge, the track's name and
/// artist, three transport cells.
const SIDE_REGION_WIDTH: f32 =
    ARTWORK_SIZE + CHROME_BORDER_WIDTH + TRACK_INFO_WIDTH + 3.0 * BAR_CELL_WIDTH;
const PROGRESS_PADDING: f32 = 10.0;
/// The room kept on each side of the progress's cell, so it never meets
/// the transport or the queue's modes: one bar cell.
/// Where the bar is short of room it is narrower, before the progress is.
const PROGRESS_INSET: f32 = BAR_CELL_WIDTH;
const PROGRESS_MIN_INSET: f32 = 8.0;
const PROGRESS_MIN_WIDTH: f32 = 140.0;
const PROGRESS_GAP: f32 = 10.0;
const PROGRESS_TRACK_HEIGHT: f32 = 3.0;
/// The progress takes presses and drags this far around its line.
pub(super) const PROGRESS_HIT_HEIGHT: f32 = 16.0;
const PROGRESS_THUMB_WIDTH: f32 = 2.0;
const PROGRESS_THUMB_HEIGHT: f32 = 11.0;
/// What a drag or an arrow key moves the position by: a second.
const PROGRESS_STEP_MS: f64 = 1_000.0;
/// The least the line's waveform is tall, and so the least of it that
/// takes presses, when the user has it drawn as one.
const WAVEFORM_MIN_HEIGHT: f32 = 24.0;
pub(super) const TIME_TEXT_SIZE: f32 = 10.0;
/// A cell that does nothing for now.
const UNREADY_OPACITY: f32 = 0.35;

/// A cell of a playback bar that goes to another track; the caller gives it
/// its width and its lines. What plays in a room is its host's word: for a
/// guest that listens it is dim and does nothing.
pub(in crate::app) fn skip_cell(
    store: Store,
    icon: Icon,
    icon_size: f32,
    label: &'static str,
    message: Message,
) -> View {
    let hosted = store.select(|model| model.room.tuned());
    let cell = chrome_button(icon, icon_size, label, Tone::Quiet, move || {
        store.dispatch(message.clone())
    });
    // The lines around it are the bar's: they are not dimmed with it.
    view().h_full().child(
        cell.w_full()
            .disabled(hosted)
            .style_when(hosted, |s| s.opacity(UNREADY_OPACITY)),
    )
}

/// Previous, play or pause, and next, each `cell` wide with its right edge.
pub(super) fn transport(store: Store, cell: f32, icon_size: f32) -> View {
    let border = move || theme().border;
    let skip = move |icon, label, message| {
        skip_cell(store, icon, icon_size, label, message)
            .w(px(cell))
            .border_r_1()
            .border_color(border)
    };
    let play_pause = move |icon, label| {
        chrome_button(icon, icon_size, label, Tone::Accent, move || {
            store.dispatch(Message::PlayPausePressed)
        })
        .w(px(cell))
        .border_r_1()
        .border_color(border)
    };
    // A guest that listens to its room has the room's track here: the cell
    // stops and starts listening.
    let playing = store.select(|model| room::sounding(model) && !model.room.silent());
    view()
        .h_full()
        .flex_shrink_0()
        .flex_row()
        .child(skip(Icon::Previous, "Previous", Message::PreviousPressed))
        .child(
            when(playing, move || play_pause(Icon::Pause, "Pause"))
                .otherwise(move || play_pause(Icon::Play, "Play")),
        )
        .child(skip(Icon::Next, "Next", Message::NextPressed))
}

/// The bar under the workspace: artwork, the track's name and artist and
/// the transport on the left, the
/// progress in the middle, how fine what plays is at its end, and shuffle,
/// repeat and the volume on the right, after the guest who asked for what
/// plays in a room. Leading cells own their right edge, trailing ones their
/// left, and the progress, set apart from both, its two.
pub(super) fn playback_bar() -> impl IntoElement {
    let store = store();
    let border = move || theme().border;
    // The modes of the queue: accent while on, as the transport's cell is.
    let mode = move |icon, label, tone, message: Message| {
        chrome_button(icon, BAR_ICON_SIZE, label, tone, move || {
            store.dispatch(message.clone())
        })
        .w(px(BAR_CELL_WIDTH))
        .border_l_1()
        .border_color(border)
    };
    let shuffled = store.select(|model| model.queue.shuffled());
    let repeat = store.select(|model| model.queue.repeat());

    // As wide as long as a room is open, whoever asked for what plays.
    let sides = store.select(|model| {
        let told = quality::lines(model).is_some();
        sides(
            volume_control::width(model.volume_style),
            model.room.in_a_room(),
            if told { QUALITY_WIDTH } else { 0.0 },
        )
    });
    let left = view()
        .w(move || px(sides.get().0.wide))
        .min_w(move || px(sides.get().0.narrow))
        .h_full()
        .flex_shrink_1()
        .flex_row()
        .child(song(store))
        .child(transport(store, BAR_CELL_WIDTH, BAR_ICON_SIZE));

    let right = view()
        .w(move || px(sides.get().1.wide))
        .min_w(move || px(sides.get().1.narrow))
        .h_full()
        .flex_shrink_1()
        .flex_row()
        .justify_end()
        .child(added_by())
        .child(
            when(shuffled, move || {
                mode(
                    Icon::Shuffle,
                    "Shuffle, on",
                    Tone::Accent,
                    Message::ShufflePressed,
                )
            })
            .otherwise(move || {
                mode(
                    Icon::Shuffle,
                    "Shuffle, off",
                    Tone::Quiet,
                    Message::ShufflePressed,
                )
            }),
        )
        .child(dynamic(move || {
            let (icon, label, tone) = match repeat.get() {
                Repeat::Off => (Icon::Repeat, "Repeat, off", Tone::Quiet),
                Repeat::All => (Icon::Repeat, "Repeat, all", Tone::Accent),
                Repeat::One => (Icon::RepeatOne, "Repeat, one", Tone::Accent),
            };
            mode(icon, label, tone, Message::RepeatPressed).into_element()
        }))
        .child(volume_control::volume_control());

    view()
        .h(px(PLAYBACK_BAR_HEIGHT))
        .flex_shrink_0()
        .flex_row()
        .bg(move || theme().card)
        .border_1()
        .border_color(border)
        .child(left)
        .child(
            view()
                .flex_1()
                .min_w(px(PROGRESS_MIN_WIDTH + QUALITY_WIDTH + 2.0 * PROGRESS_MIN_INSET))
                .h_full()
                .flex_row()
                .child(inset())
                .child(
                    view()
                        .flex_1()
                        .min_w(px(PROGRESS_MIN_WIDTH))
                        .h_full()
                        .flex_row()
                        .border_l_1()
                        .border_r_1()
                        .border_color(border)
                        .child(progress(store, PROGRESS_HIT_HEIGHT, TIME_TEXT_SIZE)),
                )
                .child(quality_box())
                .child(inset()),
        )
        .child(right)
}

/// How wide a group at the bar's end is, and at least is in a narrow bar.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Side {
    wide: f32,
    narrow: f32,
}

/// The leading and the trailing group, beside a volume that is `volume`
/// wide. The trailing one is narrower by what is at the end of the
/// progress, which so stays in the middle itself; in a room it has space
/// for the guest who asked for what plays.
fn sides(volume: f32, in_a_room: bool, at_the_end: f32) -> (Side, Side) {
    let guest = |width: f32| if in_a_room { width } else { 0.0 };
    let trailing = |guest: f32| {
        (guest + 2.0 * BAR_CELL_WIDTH + volume).max(SIDE_REGION_WIDTH - at_the_end)
    };
    let trailing = Side {
        wide: trailing(guest(ADDED_BY_WIDTH)),
        narrow: trailing(guest(ADDED_BY_MIN_WIDTH)),
    };
    let leading = Side {
        wide: trailing.wide + at_the_end,
        narrow: SIDE_REGION_WIDTH,
    };
    (leading, trailing)
}

/// What plays, at the bar's start: its artwork and its name over its
/// artist. A press shows Now Playing, in its tab or in a new one, and the
/// secondary button opens the menu every list has for a song, unless it is
/// a room's host's, which is not in the user's library.
fn song(store: Store) -> impl IntoElement {
    let track = store.select(room::library_track);
    let open = move |_: &PressEvent| {
        store.dispatch(Message::Tabs(tabs::Message::Open(tabs::Kind::NowPlaying)));
    };
    let shown = view()
        .group()
        .role(AccessibilityRole::Button)
        .label("Show Now Playing")
        .h_full()
        .flex_row()
        .on_press(open)
        .child(artwork_cell(ARTWORK_SIZE))
        .child(track_info());
    view()
        .flex_1()
        .min_w(px(ARTWORK_SIZE + CHROME_BORDER_WIDTH + TRACK_INFO_WIDTH))
        .h_full()
        .child(song_menu(shown, store, move || track.get()))
}

/// The room beside the progress's cell.
fn inset() -> View {
    view()
        .w(px(PROGRESS_INSET))
        .min_w(px(PROGRESS_MIN_INSET))
        .flex_shrink_1()
}

/// The current track's position, a line the user drags to move it, and
/// its length. The line takes presses `hit_height` around it; the times
/// are `text_size`. While the bar shows what plays in a room
/// ([`room::showing`]), the line shows where that is and takes nothing:
/// where a room's track is is its host's word.
pub(in crate::app) fn progress(store: Store, hit_height: f32, text_size: f32) -> impl IntoElement {
    let own = |model: &crate::app::Model| room::shows_own(model);
    let position = store.select(move |model| {
        if own(model) {
            model.playback.position_ms()
        } else {
            model.room.position_ms()
        }
    });
    let duration = store.select(move |model| {
        if own(model) {
            model.playback.duration_ms()
        } else {
            model.room.duration_ms()
        }
    });
    let loaded = store.select(move |model| {
        own(model)
            && model.playback.transport() != Transport::Stopped
            && model.playback.duration_ms().is_some()
    });
    // Where a drag is, until it is let go: the player moves once, then.
    let dragged = signal(None::<u64>);
    let shown = move || dragged.get().unwrap_or_else(|| position.get());
    let milliseconds = |value: &SliderValue| match value {
        SliderValue::Single(value) => Some(value.max(0.0).round() as u64),
        SliderValue::Range(..) => None,
    };

    let muted = move || theme().muted_foreground;
    // The line as the shape of the track's sound, for the user who asked
    // for it, once that is read: until then, and of a room's track, a line.
    let waveform = store.select(|model| model.waveform);
    let shape = store.waveform();
    let drawn = computed(move || shape.with(Option::is_some));
    let rail = move |color: fn() -> AdaptiveColor| {
        move || {
            if drawn.get() {
                AdaptiveColor::TRANSPARENT
            } else {
                color()
            }
        }
    };
    let line = move |hit_height: f32| {
        slider()
        .min(0.0)
        .max(move || duration.get().map_or(1.0, |end| end.max(1) as f64))
        .step(PROGRESS_STEP_MS)
        // Of a track whose length is not known the line shows nothing.
        .value(move || {
            let shown = duration.get().map_or(0, |_| shown());
            Some(SliderValue::Single(shown as f64))
        })
        .disabled(move || !loaded.get())
        .on_change(move |value: &SliderValue| dragged.set(milliseconds(value)))
        .on_change_end(move |value: &SliderValue| {
            if let Some(position) = milliseconds(value) {
                store.dispatch(Message::PositionChanged(position));
            }
            dragged.set(None);
        })
        .accessibility_label("Position")
        .flex_1()
        .min_w(px(0.0))
        .track_style(move |s| s.h(px(hit_height)).justify_center())
        .indicator_style(move |s| {
            s.h(px(PROGRESS_TRACK_HEIGHT))
                .bg(rail(|| theme().border))
        })
        .range_style(move |s| s.bg(rail(|| theme().primary)))
        .thumb_class("bg-primary hover:bg-foreground active:bg-foreground disabled:opacity-0")
        .thumb_style(|s| s.w(px(PROGRESS_THUMB_WIDTH)).h(px(PROGRESS_THUMB_HEIGHT)))
    };
    let played = move || {
        let end = duration.get().map_or(0, |end| end.max(1));
        if end == 0 {
            0.0
        } else {
            (shown() as f64 / end as f64) as f32
        }
    };
    // The waveform takes presses over all its height, which is the
    // line's own where that is taller (a phone's).
    let wave_height = hit_height.max(WAVEFORM_MIN_HEIGHT);
    let line = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .child(
            when(waveform, move || {
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(wave_height))
                    .flex_row()
                    .items_center()
                    .child(wave(shape, played))
                    .child(line(wave_height))
            })
            .otherwise(move || line(hit_height)),
        );

    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .gap(px(PROGRESS_GAP))
        .px(px(PROGRESS_PADDING))
        .child(
            caption(move || SharedString::from(clock(shown())), text_size)
                .text_color(muted)
                .tabular_nums(),
        )
        .child(line)
        .child(
            caption(
                move || {
                    duration
                        .get()
                        .map_or_else(|| SharedString::from("--:--"), |end| clock(end).into())
                },
                text_size,
            )
            .text_color(muted)
            .tabular_nums(),
        )
}

/// Milliseconds as a clock reads them: `m:ss`, hours in front once there
/// are any.
fn clock(milliseconds: u64) -> String {
    let seconds = milliseconds / 1_000;
    let (hours, minutes, seconds) = (seconds / 3_600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// The name of what plays: the current track's, or the room's.
pub(super) fn playing_title(model: &Model) -> SharedString {
    let title = match room::showing(model) {
        Some(song) => &song.title,
        None if model.room.silent() => return SharedString::from(room::NOTHING_PLAYS),
        None => return model.current_track().map(|track| track.title.clone().into()).unwrap_or_default(),
    };
    SharedString::from(title.clone())
}

/// The artist of what plays, as [`playing_title`].
fn playing_artist(model: &Model) -> SharedString {
    playing_byline(model, |song| &song.artist, |track| track.artist.as_deref(), "Unknown artist")
}

/// The album of what plays, as [`playing_title`].
pub(super) fn playing_album(model: &Model) -> SharedString {
    playing_byline(model, |song| &song.album, |track| track.album.as_deref(), "No album")
}

/// What the room's song or the current track says of itself, or `unsaid`
/// when it does not; empty with nothing playing.
fn playing_byline(
    model: &Model,
    of_song: fn(&Song) -> &str,
    of_track: fn(&Track) -> Option<&str>,
    unsaid: &'static str,
) -> SharedString {
    let said = match room::showing(model) {
        Some(song) => Some(of_song(song)).filter(|said| !said.is_empty()),
        None if model.room.silent() => return SharedString::default(),
        None => match model.current_track() {
            Some(track) => of_track(track),
            None => return SharedString::default(),
        },
    };
    said.map_or_else(|| SharedString::from(unsaid), |said| SharedString::from(said.to_owned()))
}

/// The current track's name over its artist, as [`names`] has them; empty
/// with nothing playing. A guest of a room that plays nothing of its own is
/// shown what plays there.
fn track_info() -> impl IntoElement {
    names(playing_title, playing_artist, TRACK_TITLE_TEXT_SIZE, TRACK_ARTIST_TEXT_SIZE, false)
        .min_w(px(TRACK_INFO_WIDTH))
        .transition_colors()
        .group_hover(|s| s.bg(move || theme().background))
}

/// What plays in two lines, `title` over `byline`, each in its half of the
/// bar's height and cut to one line with the whole of it in a tooltip. Its
/// right edge is its own. With `drags` a press on it drags the window: a
/// line says so itself, as its tooltip would keep the press from what is
/// around it.
pub(super) fn names(
    title: fn(&Model) -> SharedString,
    byline: fn(&Model) -> SharedString,
    title_size: f32,
    byline_size: f32,
    drags: bool,
) -> View {
    let store = store();
    let line = move |value: Memo<SharedString>,
                     size: f32,
                     weight: FontWeight,
                     color: fn() -> AdaptiveColor| {
        view()
            .flex_1()
            .w_full()
            .min_w(px(0.0))
            .justify_center()
            .window_drag(drags)
            .tooltip(hint(move || value.get()))
            .child(
                text(move || value.get())
                    .text_size(px(size))
                    .font_weight(weight)
                    .number_of_lines(1)
                    .text_color(color),
            )
    };
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .overflow_hidden()
        .px(px(TRACK_INFO_PADDING))
        .border_r_1()
        .border_color(move || theme().border)
        .child(line(
            store.select(title),
            title_size,
            FontWeight::SEMIBOLD,
            || theme().foreground,
        ))
        .child(line(
            store.select(byline),
            byline_size,
            FontWeight::NORMAL,
            || theme().muted_foreground,
        ))
}

/// The guest of the room who asked for what the bar shows, in the room the
/// trailing cells leave, with its left edge; nothing for any other track.
fn added_by() -> impl IntoElement {
    let store = store();
    let by = store.select(room::added_by);
    when(
        computed(move || by.with(Option::is_some)),
        move || {
            let name = move || SharedString::from(by.get().unwrap_or_default());
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .overflow_hidden()
                .px(px(ADDED_BY_PADDING))
                .border_l_1()
                .border_color(move || theme().border)
                .tooltip(hint(name))
                .child(
                    view().flex_1().justify_center().child(
                        text("Added by")
                            .text_size(px(ADDED_BY_TEXT_SIZE))
                            .number_of_lines(1)
                            .text_color(move || theme().muted_foreground),
                    ),
                )
                .child(
                    view().flex_1().justify_center().child(
                        text(name)
                            .text_size(px(TRACK_TITLE_TEXT_SIZE))
                            .number_of_lines(1)
                            .text_color(move || theme().foreground),
                    ),
                )
        },
    )
}

/// The current track's artwork, or an empty square, `size` wide and high,
/// with its right edge: the cover a room's host shows, while the bar shows
/// what plays there.
pub(super) fn artwork_cell(size: f32) -> impl IntoElement {
    let store = store();
    let artwork = store.select(super::current_artwork);
    let shown = computed(move || artwork.with(|uri| !uri.is_empty()));
    view()
        .w(px(size + CHROME_BORDER_WIDTH))
        .h_full()
        .flex_shrink_0()
        .bg(move || theme().background)
        .border_r_1()
        .border_color(move || theme().border)
        .child(when(shown, move || {
            image(move || ImageSrc::from(artwork.get()))
                .w(px(size))
                .h(px(size))
                .object_fit(ResizeMode::Cover)
                .label("Album artwork")
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_progress_is_in_the_middle_and_nothing_beside_it_is_cut() {
        use crate::app::volume_style::Style;
        // The smallest window, less its padding and the bar's own edges.
        let smallest = 840.0 - 2.0 * 8.0 - 2.0 * CHROME_BORDER_WIDTH;
        for style in Style::ALL {
            let volume = volume_control::width(style);
            for (in_a_room, at_the_end) in
                [(false, 0.0), (false, QUALITY_WIDTH), (true, 0.0), (true, QUALITY_WIDTH)]
            {
                let (leading, trailing) = sides(volume, in_a_room, at_the_end);
                assert!((leading.wide - trailing.wide - at_the_end).abs() < 0.01);
                assert!(leading.narrow >= SIDE_REGION_WIDTH && leading.wide >= SIDE_REGION_WIDTH);

                let free = |side: f32| side - 2.0 * BAR_CELL_WIDTH - volume + 0.01;
                let guest = |width: f32| if in_a_room { width } else { 0.0 };
                assert!(free(trailing.wide) >= guest(ADDED_BY_WIDTH), "{style:?}");
                assert!(free(trailing.narrow) >= guest(ADDED_BY_MIN_WIDTH), "{style:?}");

                let left = smallest - leading.narrow - trailing.narrow;
                let needed = PROGRESS_MIN_WIDTH + at_the_end + 2.0 * PROGRESS_MIN_INSET;
                assert!(left >= needed, "{style:?}: {left}");
            }
        }
    }

    #[test]
    fn a_song_that_names_no_album_or_artist_says_so_and_nothing_playing_says_nothing() {
        use crate::app::{update, Listing};
        use crate::library::test_track;
        let mut app = Model::default();
        assert_eq!((playing_artist(&app), playing_album(&app)), Default::default());

        let track = |id, album| test_track(id, format!("/music/{id}.flac").into(), album);
        let _ = app.set_tracks(vec![track(1, Some("Blue")), track(2, None)]);
        app.sync_listings();
        for (id, album) in [(1, "Blue"), (2, "No album")] {
            let _ = update(&mut app, Message::TrackPressed(Listing::Library, id));
            assert_eq!(playing_album(&app), album);
            assert_eq!(playing_artist(&app), "Unknown artist");
        }
    }

    #[test]
    fn a_guest_reads_of_the_song_its_room_plays_and_nothing_while_the_room_is_silent() {
        use crate::app::update;
        use crate::platform::room::{test_invite, Entered, Event, Heard, Programme, Tally};
        let mut app = Model::default();
        let _ = app.set_tracks(vec![crate::library::test_track(1, "/music/1.flac".into(), Some("Blue"))]);
        app.sync_listings();
        let _ = update(&mut app, Message::TrackPressed(crate::app::Listing::Library, 1));
        let song = Song {
            title: "One".to_owned(),
            artist: "Someone".to_owned(),
            album: String::new(),
            year: None,
        };
        let plays = Programme { playing: Some(song), ..Programme::default() };
        let silent = Programme { votes: Some(Tally { has: 0, needs: 1 }), ..Programme::default() };
        let join = room::Message::JoinPressed(test_invite().to_string());
        let _ = update(&mut app, Message::Room(join));
        let entered = Heard::Joined(Ok(Entered::test("Studio")));
        for (heard, artist, album) in [
            (entered, "Unknown artist", "Blue"),
            (Heard::Told(plays), "Someone", "No album"),
            (Heard::Told(silent), "", ""),
        ] {
            let linked = room::Message::Linked(Event { session: 1, heard });
            let _ = update(&mut app, Message::Room(linked));
            assert_eq!(playing_artist(&app), artist);
            assert_eq!(playing_album(&app), album);
        }
    }

    #[test]
    fn clock_reads_minutes_and_hours() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(59_999), "0:59");
        assert_eq!(clock(61_000), "1:01");
        assert_eq!(clock(3_725_000), "1:02:05");
    }
}
