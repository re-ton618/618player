use std::path::Path;

use nsh_base::theme;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use super::format::{file_size, length, sample_rate, timestamp};
use crate::app::store::store;
use crate::app::{dates, room, tag_editor, Message, Model};
use crate::library::{MetadataState, Track};
use crate::platform::room::Song;
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{caption, chrome_text_button, hint, scroll, strip, warning_strip};

/// The card on the left: the artwork as a square across its width, its
/// right line outside.
const ARTWORK_SIZE: f32 = 240.0;
/// The block under the artwork: inset 12 across, 10 down, its lines 4
/// apart (inside the one block).
const IDENTITY_PADDING_X: f32 = 12.0;
const IDENTITY_PADDING_Y: f32 = 10.0;
const IDENTITY_GAP: f32 = 4.0;
/// The name that leads: semibold 13pt.
const TITLE_TEXT_SIZE: f32 = 13.0;
const BYLINE_TEXT_SIZE: f32 = 12.0;
/// The format line under it: a 9pt tag, semibold and spaced.
const TAG_TEXT_SIZE: f32 = 9.0;
const TAG_LETTER_SPACING: f32 = 0.8;
const PLACEHOLDER_TEXT_SIZE: f32 = 10.0;
/// The cell under the card that opens the tag editor, over its line.
const EDIT_HEIGHT: f32 = 32.0;
/// A section title: 28 and its bottom line, as the library's column
/// titles are.
const HEADER_HEIGHT: f32 = 29.0;
const HEADER_TEXT_SIZE: f32 = 10.0;
const HEADER_LETTER_SPACING: f32 = 0.8;
/// A line of a section: 28 and its bottom line.
const FIELD_HEIGHT: f32 = 29.0;
const FIELD_TEXT_SIZE: f32 = 11.0;
/// The label column: "Album artist", the longest name, is 12 characters
/// at 11pt (79), and its inset.
const LABEL_WIDTH: f32 = 100.0;
const HORIZONTAL_PADDING: f32 = 10.0;

/// What the tab shows of the current track, worked out once per change.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) struct Details {
    pub(in crate::app) title: SharedString,
    pub(in crate::app) artist: Option<SharedString>,
    /// The album and its year.
    pub(in crate::app) album: Option<SharedString>,
    /// Codec, rate, depth and channels, as a tag.
    pub(in crate::app) format: SharedString,
    /// The album and its year, apart.
    pub(in crate::app) album_parts: Vec<SharedString>,
    /// The codec, as a tag.
    pub(in crate::app) codec: Option<SharedString>,
    /// The rate and depth, as tags.
    pub(in crate::app) quality: Vec<SharedString>,
    /// Codec, rate, depth and channels, as tags.
    pub(in crate::app) tags: Vec<SharedString>,
    /// That a guest of the room it plays in asked for it, and which.
    pub(in crate::app) added: Option<SharedString>,
    /// What is wrong with what is known of it.
    pub(in crate::app) notice: Option<SharedString>,
    pub(in crate::app) sections: Vec<Section>,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) struct Section {
    pub(in crate::app) title: &'static str,
    pub(in crate::app) fields: Vec<Field>,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) struct Field {
    pub(in crate::app) name: &'static str,
    pub(in crate::app) value: SharedString,
    /// It may run longer than its cell: a tooltip holds the whole of it.
    long: bool,
}

/// What leads the card: what a track is called, and what its stream is.
struct Lead {
    title: String,
    artist: Option<String>,
    album: Option<String>,
    year: Option<u32>,
    codec: Option<String>,
    sample_rate: Option<u32>,
    bit_depth: Option<u8>,
    channels: Option<u8>,
}

/// What the tab shows of what plays, with its dates as the user has them
/// written: the current track, or the room's while the playback bar is the
/// room's ([`room::showing`]).
pub(in crate::app) fn current_details(model: &Model) -> Option<Details> {
    let mut details = match room::showing(model) {
        Some(song) => Details::of_room(song, &model.room),
        None if model.room.silent() => return None,
        None => Details::of(model.current_track()?, model.dates),
    };
    details.added = room::added_by(model).map(|by| format!("Added by {by}").into());
    Some(details)
}

/// Its artwork, empty without one: the current track's, or the cover of
/// what plays in the room while the playback bar is the room's.
pub(in crate::app) fn current_artwork(model: &Model) -> SharedString {
    let artwork = match room::showing(model) {
        Some(_) => model.room.cover(),
        None if model.room.silent() => None,
        None => model.current_track().and(model.playback.artwork_image()),
    };
    artwork.cloned().unwrap_or_default()
}

impl Details {
    pub(in crate::app) fn of(track: &Track, dates: dates::Format) -> Self {
        let named = |value: &Option<String>| {
            value
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let album = named(&track.album);
        let lead = Lead {
            title: track.title.clone(),
            artist: named(&track.artist).or_else(|| named(&track.album_artist)),
            album: album.clone(),
            year: track.year,
            codec: track.codec.clone(),
            sample_rate: track.sample_rate,
            bit_depth: track.bit_depth,
            channels: track.channels,
        };
        let gain = |db: Option<f64>| db.map(|db| format!("{db:+.2} dB"));
        let peak = |peak: Option<f64>| peak.map(|peak| format!("{peak:.6}"));
        let gains = &track.replay_gain;

        let sections = [
            Section::of(
                "TRACK",
                [
                    ("Title", Some(track.title.clone()), true),
                    ("Artist", named(&track.artist), true),
                    ("Album", album, true),
                    ("Album artist", track.shown_album_artist().map(str::to_owned), true),
                    ("Composer", named(&track.composer), true),
                    ("Genre", named(&track.genre), true),
                    ("Year", track.year.map(|year| year.to_string()), false),
                    (
                        "Track",
                        of_total(track.track_number, track.track_total),
                        false,
                    ),
                    ("Disc", of_total(track.disc_number, track.disc_total), false),
                    ("Length", Some(track.formatted_duration()), false),
                    (
                        "Compilation",
                        track.compilation.then(|| "Yes".to_owned()),
                        false,
                    ),
                    ("Release ID", named(&track.release_id), true),
                ],
            ),
            Section::audio(&lead, track.bitrate_kbps),
            Section::of(
                "REPLAYGAIN",
                [
                    ("Track gain", gain(gains.track_gain_db), false),
                    ("Track peak", peak(gains.track_peak), false),
                    ("Album gain", gain(gains.album_gain_db), false),
                    ("Album peak", peak(gains.album_peak), false),
                ],
            ),
            Section::of(
                "FILE",
                [
                    ("Name", file_name(&track.path), true),
                    (
                        "Folder",
                        track
                            .path
                            .parent()
                            .map(|folder| folder.display().to_string()),
                        true,
                    ),
                    ("Size", Some(file_size(track.size)), false),
                    ("Modified", timestamp(track.modified_ns, dates), false),
                    ("Tags", Some(tags(track.metadata_state).to_owned()), false),
                ],
            ),
        ];
        Self::led(lead, notice(track), sections)
    }

    /// What is known of the track a room plays: `song` as the room tells
    /// it, and what its file says of itself once that is here and read.
    fn of_room(song: &Song, room: &room::State) -> Self {
        let named = |value: &str| {
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_owned())
        };
        let about = room.about().cloned().unwrap_or_default();
        let lead = Lead {
            title: song.title.clone(),
            artist: named(&song.artist).or_else(|| about.album_artist.clone()),
            album: named(&song.album),
            year: song.year,
            codec: about.codec.map(str::to_owned),
            sample_rate: about.sample_rate,
            bit_depth: about.bit_depth,
            channels: about.channels,
        };
        // As long as its file says, or as the engine found it.
        let long = about.duration_ms.or(room.duration_ms());
        let size = Some(about.size).filter(|&size| size > 0);
        let sections = [
            Section::of(
                "TRACK",
                [
                    ("Title", Some(song.title.clone()), true),
                    ("Artist", named(&song.artist), true),
                    ("Album", lead.album.clone(), true),
                    ("Album artist", about.album_artist.clone(), true),
                    ("Composer", about.composer.clone(), true),
                    ("Genre", about.genre.clone(), true),
                    ("Year", song.year.map(|year| year.to_string()), false),
                    (
                        "Track",
                        of_total(about.track_number, about.track_total),
                        false,
                    ),
                    ("Disc", of_total(about.disc_number, about.disc_total), false),
                    ("Length", long.map(length), false),
                ],
            ),
            Section::audio(&lead, about.bitrate_kbps),
            Section::of(
                "ROOM",
                [
                    ("Host", room.host().map(str::to_owned), true),
                    ("File", room.file().map(str::to_owned), false),
                    ("Size", size.map(file_size), false),
                ],
            ),
        ];
        Self::led(lead, None, sections)
    }

    /// The details `lead` leads, over those of `sections` that have a
    /// field.
    fn led<const N: usize>(lead: Lead, notice: Option<String>, sections: [Section; N]) -> Self {
        let album_line = match (&lead.album, lead.year) {
            (Some(album), Some(year)) => Some(format!("{album} \u{b7} {year}")),
            (Some(album), None) => Some(album.clone()),
            (None, Some(year)) => Some(year.to_string()),
            (None, None) => None,
        };
        let album_parts = [lead.album, lead.year.map(|year| year.to_string())]
            .into_iter()
            .flatten()
            .map(SharedString::from)
            .collect();
        let tag = |value: String| SharedString::from(value.to_uppercase());
        let codec = lead.codec.map(tag);
        let quality: Vec<SharedString> = [
            lead.sample_rate.map(sample_rate),
            lead.bit_depth.map(|bits| format!("{bits}-bit")),
        ]
        .into_iter()
        .flatten()
        .map(tag)
        .collect();
        let tags: Vec<SharedString> = codec
            .iter()
            .chain(&quality)
            .cloned()
            .chain(lead.channels.map(channel_layout).map(tag))
            .collect();
        let format = tags
            .iter()
            .map(SharedString::as_ref)
            .collect::<Vec<&str>>()
            .join(" \u{b7} ");

        Self {
            title: lead.title.into(),
            artist: lead.artist.map(SharedString::from),
            album: album_line.map(SharedString::from),
            format: format.into(),
            album_parts,
            codec,
            quality,
            tags,
            added: None,
            notice: notice.map(SharedString::from),
            sections: sections
                .into_iter()
                .filter(|section| !section.fields.is_empty())
                .collect(),
        }
    }

    /// What the field `name` of the section `title` says.
    #[cfg(test)]
    pub(in crate::app) fn field(&self, title: &str, name: &str) -> Option<&str> {
        let section = self
            .sections
            .iter()
            .find(|section| section.title == title)?;
        let field = section.fields.iter().find(|field| field.name == name)?;
        Some(field.value.as_ref())
    }
}

impl Section {
    /// The section of the fields that have a value.
    fn of<const N: usize>(
        title: &'static str,
        fields: [(&'static str, Option<String>, bool); N],
    ) -> Self {
        let fields = fields
            .into_iter()
            .filter_map(|(name, value, long)| {
                let value = value.filter(|value| !value.is_empty())?;
                Some(Field {
                    name,
                    value: value.into(),
                    long,
                })
            })
            .collect();
        Self { title, fields }
    }

    /// What the stream of the track `lead` leads is.
    fn audio(lead: &Lead, bitrate_kbps: Option<u32>) -> Self {
        Self::of(
            "AUDIO",
            [
                ("Codec", lead.codec.clone(), false),
                ("Sample rate", lead.sample_rate.map(sample_rate), false),
                (
                    "Bit depth",
                    lead.bit_depth.map(|bits| format!("{bits}-bit")),
                    false,
                ),
                ("Channels", lead.channels.map(channel_layout), false),
                (
                    "Bitrate",
                    bitrate_kbps.map(|kbps| format!("{kbps} kbps")),
                    false,
                ),
            ],
        )
    }
}

/// "3 of 12", or "3" when the total is not known.
fn of_total(number: Option<u32>, total: Option<u32>) -> Option<String> {
    let number = number?;
    Some(match total {
        Some(total) => format!("{number} of {total}"),
        None => number.to_string(),
    })
}

/// How many channels, as a listener names them.
pub(in crate::app) fn channel_layout(count: u8) -> String {
    match count {
        1 => "Mono".to_owned(),
        2 => "Stereo".to_owned(),
        count => format!("{count} channels"),
    }
}

fn file_name(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

fn tags(state: MetadataState) -> &'static str {
    match state {
        MetadataState::Pending => "Being read",
        MetadataState::Ready => "Read",
        MetadataState::Fallback => "None; titled after its file",
        MetadataState::Failed => "Unreadable",
    }
}

fn notice(track: &Track) -> Option<String> {
    match track.metadata_state {
        MetadataState::Pending => Some("Its tags are still being read.".to_owned()),
        MetadataState::Failed => Some(match &track.metadata_error {
            Some(error) => format!("Its tags could not be read: {error}"),
            None => "Its tags could not be read.".to_owned(),
        }),
        MetadataState::Ready | MetadataState::Fallback => None,
    }
}

/// The Song Information tab: a card of the current track's artwork over
/// its name on the left; beside it what its tags, its stream and its file
/// say of it, a section each. A guest whose playback bar is its room's is
/// shown the room's track: as its host tells it, then by its own file.
pub(super) fn song_information() -> impl IntoElement {
    let store = store();
    let details = store.select(current_details);
    let artwork = store.select(current_artwork);

    view()
        .flex_1()
        .min_h(px(0.0))
        .child(dynamic(move || match details.get() {
            Some(details) => body(details, artwork).into_element(),
            None => {
                strip("Nothing is playing. Press a track in the library to see its details here.")
                    .border_b_1()
                    .border_color(move || theme().border)
                    .into_element()
            }
        }))
}

/// The card on the left; on the right, what is wrong, then the sections.
fn body(details: Details, artwork: Memo<SharedString>) -> View {
    let border = move || theme().border;
    let sections = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .when_some(details.notice.clone(), |side, said| {
            side.child(warning_strip(said).border_b_1().border_color(border))
        })
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .w_full()
                    .selectable(true)
                    .children(details.sections.iter().map(section)),
            ),
        );
    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_row()
        .child(card(&details, artwork).child(edit_tags()))
        .child(sections)
}

/// The cell under the card that opens the tag editor on the track shown:
/// there for the user's own track, never for the track of a room this
/// player is a guest of, and not on a phone.
fn edit_tags() -> impl IntoElement {
    let store = store();
    let offered = store.select(tag_editor::offered_for_current);
    when(offered, move || {
        view()
            .w_full()
            .h(px(EDIT_HEIGHT + CHROME_BORDER_WIDTH))
            .flex_shrink_0()
            .flex_row()
            .border_b_1()
            .border_color(move || theme().border)
            .child(
                chrome_text_button("Edit Tags\u{2026}", move || {
                    store.dispatch(Message::TagEditor(tag_editor::Message::CurrentPressed));
                })
                .flex_1(),
            )
    })
}

/// The current track as the Now Playing tab shows it beside the lyrics: the
/// card's artwork and name, then what is wrong and the sections under them,
/// in a column with its right line. With nothing playing, the empty
/// artwork over a strip that says so.
pub(super) fn now_playing_panel() -> impl IntoElement {
    let store = store();
    let details = store.select(current_details);
    let artwork = store.select(current_artwork);
    let border = move || theme().border;

    view()
        .w(px(ARTWORK_SIZE + CHROME_BORDER_WIDTH))
        .h_full()
        .flex_shrink_0()
        .overflow_hidden()
        .border_r_1()
        .border_color(border)
        .child(dynamic(move || match details.get() {
            Some(details) => view()
                .flex_1()
                .min_h(px(0.0))
                .child(art(artwork))
                .child(identity(&details))
                .when_some(details.notice.clone(), |panel, said| {
                    panel.child(warning_strip(said).border_b_1().border_color(border))
                })
                .child(
                    scroll().flex_1().min_h(px(0.0)).child(
                        view()
                            .w_full()
                            .selectable(true)
                            .children(details.sections.iter().map(section)),
                    ),
                )
                .into_element(),
            None => view()
                .flex_1()
                .min_h(px(0.0))
                .child(art(artwork))
                .child(
                    strip("Nothing is playing.")
                        .border_b_1()
                        .border_color(border),
                )
                .into_element(),
        }))
}

/// The artwork, then under it the track's name, who made it, its album
/// and its format: a column with its right line, each block its bottom
/// line.
fn card(details: &Details, artwork: Memo<SharedString>) -> View {
    view()
        .w(px(ARTWORK_SIZE + CHROME_BORDER_WIDTH))
        .h_full()
        .flex_shrink_0()
        .overflow_hidden()
        .border_r_1()
        .border_color(move || theme().border)
        .child(art(artwork))
        .child(identity(details))
}

/// The artwork as a square across the card, its bottom line under it; a
/// placeholder when there is none.
fn art(artwork: Memo<SharedString>) -> View {
    let border = move || theme().border;
    let shown = computed(move || artwork.with(|uri| !uri.is_empty()));
    view()
        .w(px(ARTWORK_SIZE))
        .h(px(ARTWORK_SIZE + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .border_b_1()
        .border_color(border)
        .child(
            when(shown, move || {
                image(move || ImageSrc::from(artwork.get()))
                    .w(px(ARTWORK_SIZE))
                    .h(px(ARTWORK_SIZE))
                    .object_fit(ResizeMode::Cover)
                    .label("Album artwork")
                    .into_element()
            })
            .otherwise(move || {
                text("No artwork")
                    .text_size(px(PLACEHOLDER_TEXT_SIZE))
                    .text_color(tokens::text_faint)
                    .into_element()
            }),
        )
}

/// The track's name, who made it, its album and its format, over its
/// bottom line.
fn identity(details: &Details) -> View {
    let border = move || theme().border;
    let artist = details
        .artist
        .clone()
        .unwrap_or_else(|| SharedString::from("Unknown artist"));
    let format = details.format.clone();
    view()
        .w_full()
        .flex_shrink_0()
        .px(px(IDENTITY_PADDING_X))
        .py(px(IDENTITY_PADDING_Y))
        .gap(px(IDENTITY_GAP))
        .border_b_1()
        .border_color(border)
        .child(cut(
            details.title.clone(),
            TITLE_TEXT_SIZE,
            FontWeight::SEMIBOLD,
            || theme().foreground,
        ))
        .child(cut(artist, BYLINE_TEXT_SIZE, FontWeight::NORMAL, || {
            theme().muted_foreground
        }))
        .when_some(details.album.clone(), |lines, album| {
            lines.child(cut(album, BYLINE_TEXT_SIZE, FontWeight::NORMAL, || {
                theme().muted_foreground
            }))
        })
        .when_some(details.added.clone(), |lines, added| {
            lines.child(cut(added, BYLINE_TEXT_SIZE, FontWeight::NORMAL, || {
                theme().muted_foreground
            }))
        })
        .when_some((!format.is_empty()).then_some(format), |lines, format| {
            lines.child(
                caption(format, TAG_TEXT_SIZE)
                    .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
                    .text_color(move || theme().muted_foreground),
            )
        })
}

/// One line of text that truncates, with the whole of it in a tooltip.
fn cut(value: SharedString, size: f32, weight: FontWeight, color: fn() -> AdaptiveColor) -> View {
    view()
        .w_full()
        .min_w(px(0.0))
        .tooltip(hint(value.clone()))
        .child(
            text(value)
                .text_size(px(size))
                .font_weight(weight)
                .number_of_lines(1)
                .text_color(color),
        )
}

/// A section's title, then its fields as lines with bottom edges.
fn section(section: &Section) -> View {
    view()
        .w_full()
        .flex_shrink_0()
        .child(
            view()
                .h(px(HEADER_HEIGHT))
                .flex_row()
                .items_center()
                .px(px(HORIZONTAL_PADDING))
                .bg(move || theme().card)
                .border_b_1()
                .border_color(move || theme().border)
                .child(
                    caption(section.title, HEADER_TEXT_SIZE)
                        .letter_spacing(AbsoluteLength::from(px(HEADER_LETTER_SPACING)))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .children(section.fields.iter().map(field))
}

/// A line of a section: its name in the label column, its value in the
/// cell after it, which owns the seam between them.
fn field(field: &Field) -> View {
    let border = move || theme().border;
    let value = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .justify_center()
        .px(px(HORIZONTAL_PADDING))
        .border_l_1()
        .border_color(border)
        .child(
            text(field.value.clone())
                .text_size(px(FIELD_TEXT_SIZE))
                .number_of_lines(1)
                .tabular_nums()
                .text_color(move || theme().foreground),
        );
    let value = if field.long {
        value.tooltip(hint(field.value.clone()))
    } else {
        value
    };

    view()
        .h(px(FIELD_HEIGHT))
        .w_full()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .role(AccessibilityRole::Text)
        .label(format!("{}: {}", field.name, field.value))
        .child(
            view()
                .w(px(LABEL_WIDTH))
                .h_full()
                .flex_shrink_0()
                .justify_center()
                .px(px(HORIZONTAL_PADDING))
                .child(
                    text(field.name)
                        .text_size(px(FIELD_TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(value)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::library::test_track;

    fn values(details: &Details, title: &str) -> Vec<(&'static str, String)> {
        details
            .sections
            .iter()
            .find(|section| section.title == title)
            .map(|section| {
                section
                    .fields
                    .iter()
                    .map(|field| (field.name, field.value.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn shows_what_is_known_and_leaves_out_what_is_not() {
        let mut track = test_track(1, PathBuf::from("/music/album/01.flac"), Some("Album"));
        track.artist = Some("Artist".to_owned());
        track.year = Some(1999);
        track.track_number = Some(3);
        track.track_total = Some(12);
        track.disc_number = Some(1);
        track.codec = Some("FLAC".to_owned());
        track.sample_rate = Some(44_100);
        track.bit_depth = Some(16);
        track.channels = Some(2);
        track.replay_gain.track_gain_db = Some(-6.4268);

        let details = Details::of(&track, dates::Format::default());
        assert_eq!(details.artist.as_deref(), Some("Artist"));
        assert_eq!(details.album.as_deref(), Some("Album \u{b7} 1999"));
        assert_eq!(
            &*details.format,
            "FLAC \u{b7} 44.1 KHZ \u{b7} 16-BIT \u{b7} STEREO"
        );
        assert_eq!(details.album_parts, ["Album", "1999"]);
        assert_eq!(details.codec.as_deref(), Some("FLAC"));
        assert_eq!(details.quality, ["44.1 KHZ", "16-BIT"]);
        assert_eq!(details.tags, ["FLAC", "44.1 KHZ", "16-BIT", "STEREO"]);

        let track_fields = values(&details, "TRACK");
        assert!(track_fields.contains(&("Track", "3 of 12".to_owned())));
        assert!(track_fields.contains(&("Disc", "1".to_owned())));
        assert!(!track_fields.iter().any(|(name, _)| *name == "Composer"));
        assert_eq!(
            values(&details, "REPLAYGAIN"),
            vec![("Track gain", "-6.43 dB".to_owned())]
        );
        assert!(values(&details, "FILE").contains(&("Name", "01.flac".to_owned())));
    }

    #[test]
    fn a_section_with_nothing_in_it_is_left_out() {
        let track = test_track(1, PathBuf::from("/music/01.flac"), None);
        let details = Details::of(&track, dates::Format::default());
        assert!(details
            .sections
            .iter()
            .all(|section| section.title != "REPLAYGAIN"));
        assert!(details.album.is_none());
    }

    #[test]
    fn figures_read_as_people_write_them() {
        assert_eq!(sample_rate(44_100), "44.1 kHz");
        assert_eq!(sample_rate(48_000), "48 kHz");
        assert_eq!(sample_rate(22_050), "22.05 kHz");
        assert_eq!(channel_layout(6), "6 channels");
    }
}
