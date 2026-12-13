//! Mornye, the app that fetches music, as the rest of the app sees it: who
//! is paired with, what a search found, and what Mornye is downloading. A
//! computer speaks to it ([`super::desktop::mornye`]); a phone pairs with
//! none, as what Mornye fetches is written on its computer, where the
//! phone's library is not.

#![cfg_attr(
    target_os = "android",
    allow(dead_code, reason = "a phone pairs with no Mornye")
)]

/// What the settings show of the Mornye the app is paired with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Paired {
    /// What Mornye calls its computer.
    pub(crate) name: String,
    /// Where it answers: `host:port`.
    pub(crate) address: String,
    /// The start of its certificate's fingerprint, as Mornye shows it while
    /// it pairs ("security code"): the two are to be the same.
    pub(crate) code: String,
}

/// A track a search found, which Mornye may be asked to fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    /// What the catalog that was searched calls it.
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) artist: String,
    pub(crate) album: String,
    pub(crate) seconds: u32,
    /// Where its cover is, for Mornye to tag it with.
    pub(crate) cover: Option<String>,
    /// Where a small one of it is, for a row to show.
    pub(crate) thumb: Option<String>,
}

/// How far one of Mornye's downloads is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    Queued,
    Downloading,
    /// Downloaded: it is being converted and tagged.
    Finalizing,
    Completed,
    Failed,
    /// Mornye had it already.
    Skipped,
}

impl Stage {
    /// Nothing more comes of it.
    pub(crate) const fn ended(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Skipped)
    }
}

/// One of Mornye's downloads, as it tells them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Download {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) artist: String,
    pub(crate) stage: Stage,
    /// How much of it is down, while it downloads.
    pub(crate) percent: u8,
}

#[cfg(not(target_os = "android"))]
pub(crate) use super::system::mornye::{
    asleep, downloads, fetch, forget, open, pair, queue, saved, search,
};

#[cfg(target_os = "android")]
pub(crate) use phone::{asleep, downloads, fetch, forget, open, pair, queue, saved, search};

#[cfg(target_os = "android")]
mod phone {
    use super::{Download, Found, Paired};

    const DESKTOP_ONLY: &str = "Mornye is paired with on a computer.";

    pub(crate) fn saved() -> Option<Paired> {
        None
    }

    pub(crate) fn pair(_address: &str, _pin: &str) -> Result<Paired, String> {
        Err(DESKTOP_ONLY.to_owned())
    }

    pub(crate) fn forget() {}

    pub(crate) fn queue(_link: &str) -> Result<usize, String> {
        Err(DESKTOP_ONLY.to_owned())
    }

    pub(crate) fn search(_query: &str) -> Result<Vec<Found>, String> {
        Err(DESKTOP_ONLY.to_owned())
    }

    pub(crate) fn fetch(_found: &Found) -> Result<usize, String> {
        Err(DESKTOP_ONLY.to_owned())
    }

    pub(crate) fn downloads() -> Result<Vec<Download>, String> {
        Err(DESKTOP_ONLY.to_owned())
    }

    pub(crate) fn asleep() -> bool {
        false
    }

    pub(crate) fn open() -> Result<(), String> {
        Err(DESKTOP_ONLY.to_owned())
    }
}
