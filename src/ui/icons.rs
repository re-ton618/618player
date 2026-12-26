//! The app's icons: line glyphs on a 24 × 24 grid, drawn in the text color.

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Icon {
    Settings,
    /// The window buttons the app draws (none on macOS).
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Minimize,
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Maximize,
    Close,
    /// Two corners drawn apart: from the mini player to the full window.
    Expand,
    Add,
    /// A minus: less of something.
    Less,
    Previous,
    Play,
    Pause,
    Next,
    Shuffle,
    Repeat,
    RepeatOne,
    SortAscending,
    SortDescending,
    Search,
    /// A page's way back to the index it was opened from (a phone's), and
    /// a folder's to the one it is in.
    Back,
    /// An index's row that opens a page (a phone's), and a folder's row.
    Open,
    /// The menu of what a page shows.
    More,
    /// A speaker, loud: the volume's (a computer's playback bar).
    Volume,
    /// A speaker, quiet.
    VolumeLow,
    /// A speaker, silent.
    VolumeMuted,
    /// A tick: the cell that takes what a row offers.
    Check,
    /// A crescent: the sign that the sleep timer is armed.
    Moon,
    /// A heart, filled: the mark of a favourite.
    Favourite,
    /// A short line: some of several are, and some are not.
    Mixed,
    /// A star the user gave.
    Star,
    /// A star of the five that was not given.
    StarEmpty,
    /// A folder of the library.
    Folder,
    /// A funnel: the mark of a playlist that fills itself.
    Smart,
}

impl Icon {
    fn paths(self) -> &'static str {
        match self {
            Self::Settings => {
                r#"<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>"#
            }
            Self::Minimize => r#"<path d="M5 12h14"/>"#,
            Self::Maximize => r#"<rect x="5" y="5" width="14" height="14"/>"#,
            Self::Close => r#"<path d="M18 6 6 18M6 6l12 12"/>"#,
            Self::Expand => r#"<path d="M14 4h6v6M20 4l-7 7M10 20H4v-6M4 20l7-7"/>"#,
            Self::Add => r#"<path d="M12 5v14M5 12h14"/>"#,
            Self::Previous => r#"<path d="M19 20 9 12l10-8z"/><path d="M5 19V5"/>"#,
            Self::Play => r#"<path d="M6 3l14 9-14 9z"/>"#,
            Self::Pause => r#"<path d="M8 4v16M16 4v16"/>"#,
            Self::Next => r#"<path d="M5 4l10 8-10 8z"/><path d="M19 5v14"/>"#,
            Self::Shuffle => {
                r#"<path d="m18 14 4 4-4 4"/><path d="m18 2 4 4-4 4"/><path d="M2 18h2l3-2 6-8 3-2h6"/><path d="M2 6h2l3 2 1 1.3"/><path d="M22 18h-6l-3-2-1-1.3"/>"#
            }
            Self::Repeat => {
                r#"<path d="m17 2 4 4-4 4"/><path d="M3 11V6h18"/><path d="m7 22-4-4 4-4"/><path d="M21 13v5H3"/>"#
            }
            Self::RepeatOne => {
                r#"<path d="m17 2 4 4-4 4"/><path d="M3 11V6h18"/><path d="m7 22-4-4 4-4"/><path d="M21 13v5H3"/><path d="M11 10h1v4"/>"#
            }
            Self::SortAscending => r#"<path d="m18 15-6-6-6 6"/>"#,
            Self::SortDescending => r#"<path d="m6 9 6 6 6-6"/>"#,
            Self::Search => r#"<circle cx="11" cy="11" r="7"/><path d="m21 21-4.35-4.35"/>"#,
            Self::Smart => r#"<path d="M3 4h18l-7 9v7l-4-2v-5z"/>"#,
            Self::Back => r#"<path d="m15 18-6-6 6-6"/>"#,
            Self::Open => r#"<path d="m9 18 6-6-6-6"/>"#,
            Self::More => {
                r#"<rect x="4" y="11" width="2" height="2"/><rect x="11" y="11" width="2" height="2"/><rect x="18" y="11" width="2" height="2"/>"#
            }
            Self::Volume => {
                r#"<path d="M11 5 6 9H3v6h3l5 4z"/><path d="M15 9a4 4 0 0 1 0 6"/><path d="M18 6a8 8 0 0 1 0 12"/>"#
            }
            Self::VolumeLow => r#"<path d="M11 5 6 9H3v6h3l5 4z"/><path d="M15 9a4 4 0 0 1 0 6"/>"#,
            Self::VolumeMuted => {
                r#"<path d="M11 5 6 9H3v6h3l5 4z"/><path d="m16 10 5 5M21 10l-5 5"/>"#
            }
            Self::Check => r#"<path d="M20 6 9 17l-5-5"/>"#,
            Self::Moon => r#"<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9z"/>"#,
            Self::Favourite => {
                r#"<path fill="currentColor" d="M12 20 4 12a5 5 0 0 1 8-6 5 5 0 0 1 8 6z"/>"#
            }
            Self::Less => r#"<path d="M5 12h14"/>"#,
            Self::Mixed => r#"<path d="M6 12h12"/>"#,
            Self::Star => {
                r#"<path fill="currentColor" d="m12 3 2.8 5.7 6.2.9-4.5 4.4 1.1 6.2-5.6-2.9-5.6 2.9 1.1-6.2L3 9.6l6.2-.9z"/>"#
            }
            Self::StarEmpty => {
                r#"<path d="m12 3 2.8 5.7 6.2.9-4.5 4.4 1.1 6.2-5.6-2.9-5.6 2.9 1.1-6.2L3 9.6l6.2-.9z"/>"#
            }
            Self::Folder => r#"<path d="M3 5h6l2 3h10v11H3z"/>"#,
        }
    }

    fn markup(self) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="square" stroke-linejoin="miter">{}</svg>"#,
            self.paths()
        )
    }

    /// The glyph, `size` points square, in its text color.
    pub(crate) fn view(self, size: f32) -> Svg {
        svg(ImageSrc::svg_markup(&self.markup()))
            .w(px(size))
            .h(px(size))
            .flex_shrink_0()
    }
}
