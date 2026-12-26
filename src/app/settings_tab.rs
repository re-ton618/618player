//! The Settings tab's categories. Which one is shown belongs to the model,
//! so it stays chosen while other tabs are shown.

use super::Layout;

/// A category of settings: one entry of the list on the left of the tab,
/// and the page of sections it shows on the right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Category {
    /// The folders the library is made of, what it holds, and whether
    /// lyrics it lacks are looked up online.
    #[default]
    Library,
    /// What the queue does at its end, the volume, and (a computer's) the
    /// output device.
    Playback,
    /// What the rooms this player opens or joins are like, and its trusted
    /// friends.
    ListenTogether,
    /// How the lists of tracks are laid out, and how dates are written.
    Lists,
    /// How the Albums tab and the album it opens are shown.
    Albums,
    /// How the Artists tab, who it credits, and the artist it opens are
    /// shown.
    Artists,
    /// The theme the app is drawn in, and (a computer's) how the playback
    /// bar shows the volume.
    Appearance,
    /// How large the mini player's text is, and what its list shows (a
    /// computer's).
    MiniPlayer,
    /// The keys that tile the panes and work the playback (a computer's).
    Keybinds,
    /// The app's version, and its updates.
    About,
    /// Debug information, collected once the user turns it on, to copy
    /// into a bug report.
    Debug,
}

impl Category {
    /// Every category, in the order the list shows them.
    pub(super) const ALL: [Self; 11] = [
        Self::Library,
        Self::Playback,
        Self::ListenTogether,
        Self::Lists,
        Self::Albums,
        Self::Artists,
        Self::Appearance,
        Self::MiniPlayer,
        Self::Keybinds,
        Self::About,
        Self::Debug,
    ];

    /// The categories there are something to set in: a phone has no keys
    /// and no mini player.
    pub(super) fn offered(layout: Layout) -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(move |category| {
            layout == Layout::Desktop || !matches!(category, Self::MiniPlayer | Self::Keybinds)
        })
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Library => "Library",
            Self::Playback => "Playback",
            Self::ListenTogether => "Listen Together",
            Self::Lists => "Lists",
            Self::Albums => "Albums",
            Self::Artists => "Artists",
            Self::Appearance => "Appearance",
            Self::MiniPlayer => "Mini player",
            Self::Keybinds => "Keybinds",
            Self::About => "About",
            Self::Debug => "Debug",
        }
    }

    /// What its page holds, in a line under its name where there is room
    /// for one (a phone's index of the categories).
    pub(super) const fn summary(self) -> &'static str {
        match self {
            Self::Library => "The folders your music is in, missing lyrics, and syncing with your computer.",
            Self::Playback if cfg!(target_os = "android") => {
                "Shuffle, repeat, the volume, ReplayGain, and when a track counts as played."
            }
            Self::Playback => {
                "Shuffle, repeat, the output, ReplayGain, crossfade, and when a track counts as played."
            }
            Self::ListenTogether => {
                "What your guests keep, votes to skip, your own copies, and your trusted friends."
            }
            Self::Lists => "How rows and dates read, and the columns of each list.",
            Self::Albums => "Cover size and order of the albums, and the open album's cover.",
            Self::Artists => {
                "Cover size and order of the artists, how credits split, and the open artist."
            }
            Self::Appearance if cfg!(target_os = "android") => "The theme the app is drawn in.",
            Self::Appearance => "The theme, and how the playback bar shows the volume.",
            Self::MiniPlayer => "The mini player's text size, and what its list shows.",
            Self::Keybinds => "The keys that tile the panes and work the playback.",
            Self::About => "The version that runs, updates, and backing up your settings.",
            Self::Debug => "Debug information to copy into a bug report.",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_is_offered_neither_the_keys_nor_the_mini_player() {
        let computers = [Category::MiniPlayer, Category::Keybinds];
        assert!(Category::offered(Layout::Desktop).eq(Category::ALL));
        let phones = Category::ALL.into_iter().filter(|category| !computers.contains(category));
        assert!(Category::offered(Layout::Mobile).eq(phones));
    }
}
