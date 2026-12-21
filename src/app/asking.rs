//! What a tab waits for of the library: asked for once at a time, again
//! when it is behind, and not over and over when the library fails at it.

/// How a tab stands with what it asks the library for; `What` tells one
/// thing asked for from another (the day, the period).
#[derive(Debug, Clone, Default)]
pub(super) struct Asking<What> {
    /// Asked for and not back yet.
    asked: Option<What>,
    /// What was asked for when the library failed: it is asked for again
    /// once it is behind anew or the tab is shown again, and not before.
    failed: Option<What>,
    /// What the tab shows is behind.
    stale: bool,
}

impl<What: PartialEq> Asking<What> {
    pub(super) fn stale(&mut self) {
        self.stale = true;
    }

    /// Whether to ask for `what` now, and then it is waited for: nothing
    /// is on its way, and it is behind, or neither `shown` nor what the
    /// library just failed at.
    pub(super) fn ask(&mut self, what: What, shown: bool) -> bool {
        let settled = shown || self.failed.as_ref() == Some(&what);
        if self.asked.is_some() || (settled && !self.stale) {
            return false;
        }
        self.wait(what);
        true
    }

    /// `what` is on its way.
    pub(super) fn wait(&mut self, what: What) {
        self.asked = Some(what);
        self.stale = false;
    }

    /// The library failed at something, for all the tab knows at what it
    /// was asked for: that is waited for no more.
    pub(super) fn failed(&mut self) {
        if let Some(what) = self.asked.take() {
            self.failed = Some(what);
        }
    }

    /// What the library failed at is asked for again when next the tab
    /// asks: it was hidden, or the user chose it once more.
    pub(super) fn again(&mut self) {
        if self.failed.take().is_some() {
            self.stale = true;
        }
    }

    /// It came back; what was waited for, or what the library had not
    /// failed at after all.
    pub(super) fn answered(&mut self) -> Option<What> {
        let (asked, failed) = (self.asked.take(), self.failed.take());
        asked.or(failed)
    }
}
