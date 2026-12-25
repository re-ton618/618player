//! The phone's Song Information tab, in one column that scrolls: the
//! artwork beside the song's name, who it is by and what it is on; then
//! what its tags, its stream and its file say of it, a section each, every
//! value whole under what it is.

use nsh_base::theme;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use crate::app::store::store;
use crate::app::view::{current_artwork, current_details, Details, Field, Section};
use crate::theme as tokens;
use crate::ui::{caption, scroll, section_title, strip, warning_strip};

/// The header: the artwork square, its right line outside; the block
/// beside it inset 16 across and 14 down.
const ARTWORK_SIZE: f32 = 128.0;
const HEADER_PADDING_X: f32 = 16.0;
const HEADER_PADDING_Y: f32 = 14.0;
const HEADER_GAP: f32 = 4.0;
const TITLE_TEXT_SIZE: f32 = 18.0;
const BYLINE_TEXT_SIZE: f32 = 13.0;
const TAG_TEXT_SIZE: f32 = 10.0;
const TAG_LETTER_SPACING: f32 = 0.8;
const PLACEHOLDER_TEXT_SIZE: f32 = 12.0;
/// A value under its name, inset as the header is.
const FIELD_PADDING_Y: f32 = 8.0;
const FIELD_GAP: f32 = 2.0;
const NAME_TEXT_SIZE: f32 = 12.0;
const VALUE_TEXT_SIZE: f32 = 14.0;

/// The Song Information tab: the current track, or the room's for a guest
/// whose playback bar is its room's.
pub(super) fn song_information() -> impl IntoElement {
    let store = store();
    let details = store.select(current_details);
    let artwork = store.select(current_artwork);

    view()
        .flex_1()
        .min_h(px(0.0))
        .child(dynamic(move || match details.get() {
            Some(details) => scroll()
                .flex_1()
                .min_h(px(0.0))
                .child(page(&details, artwork))
                .into_element(),
            None => line(strip(
                "Nothing is playing. Press a song in the library to see its details here.",
            ))
            .into_element(),
        }))
}

/// `block` with the stack's line under it.
fn line(block: View) -> View {
    block.border_b_1().border_color(move || theme().border)
}

fn page(details: &Details, artwork: Memo<SharedString>) -> View {
    view()
        .w_full()
        .child(header(details, artwork))
        .when_some(details.notice.clone(), |page, said| {
            page.child(line(warning_strip(said)))
        })
        .children(details.sections.iter().map(section))
}

/// The artwork, and beside it the song's name, who made it, its album and
/// its format, each whole however large the text: the header is as tall as
/// they need.
fn header(details: &Details, artwork: Memo<SharedString>) -> View {
    let shown = computed(move || artwork.with(|uri| !uri.is_empty()));
    let art = view()
        .w(px(ARTWORK_SIZE + 1.0))
        .min_h(px(ARTWORK_SIZE))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .border_r_1()
        .border_color(move || theme().border)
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
        );
    let muted = |said: SharedString| {
        text(said)
            .text_size(px(BYLINE_TEXT_SIZE))
            .text_color(move || theme().muted_foreground)
    };
    let artist = details.artist.clone().unwrap_or_else(|| "Unknown artist".into());
    let format = Some(details.format.clone()).filter(|format| !format.is_empty());
    let identity = view()
        .flex_1()
        .min_w(px(0.0))
        .justify_center()
        .gap(px(HEADER_GAP))
        .px(px(HEADER_PADDING_X))
        .py(px(HEADER_PADDING_Y))
        .selectable(true)
        .child(
            text(details.title.clone())
                .text_size(px(TITLE_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .child(muted(artist))
        .children(details.album.clone().map(muted))
        .children(details.added.clone().map(muted))
        .when_some(format, |identity, format| {
            identity.child(
                text(format)
                    .text_size(px(TAG_TEXT_SIZE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .letter_spacing(AbsoluteLength::from(px(TAG_LETTER_SPACING)))
                    .text_color(move || theme().muted_foreground),
            )
        });
    line(view().w_full().flex_shrink_0().flex_row().child(art).child(identity))
}

fn section(section: &Section) -> View {
    view()
        .w_full()
        .flex_shrink_0()
        .child(section_title(section.title))
        .children(section.fields.iter().map(field))
}

/// What a value is, muted, over the whole of it.
fn field(field: &Field) -> View {
    line(view())
        .w_full()
        .px(px(HEADER_PADDING_X))
        .py(px(FIELD_PADDING_Y))
        .gap(px(FIELD_GAP))
        .role(AccessibilityRole::Text)
        .label(format!("{}: {}", field.name, field.value))
        .child(
            caption(field.name, NAME_TEXT_SIZE)
                .font_weight(FontWeight::NORMAL)
                .text_color(move || theme().muted_foreground),
        )
        .child(
            text(field.value.clone())
                .selectable(true)
                .text_size(px(VALUE_TEXT_SIZE))
                .tabular_nums()
                .text_color(move || theme().foreground),
        )
}
