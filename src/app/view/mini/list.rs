use nsh_core::prelude::*;

use super::top::head_width;
use crate::app::dates;
use crate::app::listing::Listing;
use crate::app::mini::Preferences;
use crate::app::view::track_list::track_list;

/// The least the mini player is wide with what the user has its rows tell.
pub(super) fn least_width(preferences: &Preferences, _dates: dates::Format) -> f32 {
    head_width(preferences.text)
}

/// The library, in the order its tab has.
pub(super) fn list() -> impl IntoElement {
    track_list(Listing::Library)
}
