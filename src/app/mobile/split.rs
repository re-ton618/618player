//! How the phone's two regions share the room between the bars: the tab
//! group over the Now Playing sheet. One has the room and the other is
//! shut; never both part open, where the sheet's name would be cut short.

use crate::app::tabs::Half;

/// How far a finger goes up or down on a handle before the regions trade.
const SWIPE: f32 = 24.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Split {
    /// The tab group has the room; the sheet is its bar.
    Upper,
    /// The sheet has the room; the tab group is its header alone.
    Lower,
}

impl Split {
    /// The split once `half` was used: it has the room.
    pub(super) fn revealing(self, half: Half) -> Self {
        match half {
            Half::Upper => Self::Upper,
            Half::Lower => Self::Lower,
        }
    }

    /// The split once the system's back button was pressed: the open sheet
    /// shuts. None when there is nothing here to go back from.
    pub(super) fn back(self) -> Option<Self> {
        match self {
            Self::Upper => None,
            Self::Lower => Some(Self::Upper),
        }
    }

    /// The region that is shut.
    pub(super) fn collapsed(self) -> Half {
        match self {
            Self::Upper => Half::Lower,
            Self::Lower => Half::Upper,
        }
    }

    /// The split once a finger went `by` down a handle (up when negative):
    /// down far enough, the tab group takes the room and the sheet shuts;
    /// up far enough, the sheet takes it.
    pub(super) fn swiped(self, by: f32) -> Self {
        if by >= SWIPE {
            Self::Upper
        } else if by <= -SWIPE {
            Self::Lower
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Split, SWIPE};
    use crate::app::tabs::Half;

    #[test]
    fn a_shut_region_takes_the_room_when_it_is_used() {
        for split in [Split::Upper, Split::Lower] {
            assert_eq!(split.revealing(Half::Upper), Split::Upper);
            assert_eq!(split.revealing(Half::Lower), Split::Lower);
        }
        assert_eq!(Split::Upper.collapsed(), Half::Lower);
        assert_eq!(Split::Lower.collapsed(), Half::Upper);
    }

    #[test]
    fn back_shuts_the_open_sheet_and_goes_nowhere_from_the_tabs() {
        assert_eq!(Split::Lower.back(), Some(Split::Upper));
        assert_eq!(Split::Upper.back(), None);
    }

    #[test]
    fn a_swipe_opens_or_shuts_the_sheet_all_the_way_and_a_nudge_does_nothing() {
        for split in [Split::Upper, Split::Lower] {
            assert_eq!(split.swiped(-SWIPE), Split::Lower);
            assert_eq!(split.swiped(-400.0), Split::Lower);
            assert_eq!(split.swiped(SWIPE), Split::Upper);
            assert_eq!(split.swiped(400.0), Split::Upper);
            assert_eq!(split.swiped(SWIPE - 1.0), split);
            assert_eq!(split.swiped(1.0 - SWIPE), split);
            assert_eq!(split.swiped(0.0), split);
        }
    }
}
