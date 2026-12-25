//! What the Library and its settings say while the phone does not let the
//! app read its music, over whatever else they show: a library that is empty
//! for that says why.

use nsh_base::theme;
use nsh_core::prelude::*;

use super::track_list::track_list;
use crate::app::access::Music;
use crate::app::listing::Listing;
use crate::app::store::{Store, store};
use crate::ui;

/// The Library tab, or that of what was added to it last: its tracks, under
/// why there may be none.
pub(super) fn tracks(listing: Listing) -> impl IntoElement {
    view()
        .flex_1()
        .min_h(px(0.0))
        .child(notice(store()))
        .child(track_list(listing))
}

/// Why the music cannot be read, when it cannot, and the way to change it.
pub(super) fn notice(store: Store) -> impl IntoElement {
    let music = store.select(|model| model.access.music());
    dynamic(move || {
        let said: SharedString = match music.get() {
            Music::Readable => return view().into_element(),
            Music::Refused => format!(
                "Android does not let 618 Player read the music on this phone, so the library stays empty. \
                 Allow \u{201c}{}\u{201d} under Permissions.",
                crate::platform::music_access_name()
            )
            .into(),
            Music::Closed => {
                "Android 10 does not let this version of 618 Player read the music on the phone, so the \
                 library stays empty. Older and newer Android versions do."
                    .into()
            }
        };
        let settings = (music.get() == Music::Refused).then(|| {
            ui::accent_button("Open Android\u{2019}s settings", || {
                drop(nsh_core::mobile::open_app_settings());
            })
            .justify_center()
            .w_full()
            // As tall as a row, in none.
            .h(Length::Auto)
            .min_h(px(ui::ROW_HEIGHT))
            .flex_shrink_0()
            .border_t_1()
            .border_color(move || theme().border)
        });
        view()
            .w_full()
            .flex_shrink_0()
            .border_b_1()
            .border_color(move || theme().border)
            .child(ui::warning_strip(said))
            .children(settings)
            .into_element()
    })
}
