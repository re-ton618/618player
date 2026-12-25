//! How many of its guests a room asks before it skips what plays: the
//! host's choice, in Settings and where a room is opened, kept beside the
//! workspace as a few lines of text; and the votes there are.
//!
//! The host counts them, and nobody else: those of the guests that are in
//! the room and whose players can vote, on the play that is on now.

use std::fs;
use std::path::{Path, PathBuf};

use crate::platform::room::Tally;

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-room-votes-v1";

/// How many guests it takes to skip what plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app) enum Threshold {
    /// Guests do not vote.
    Off,
    One,
    Quarter,
    #[default]
    Half,
    ThreeQuarters,
}

impl Threshold {
    /// Every choice, in the order they are offered.
    pub(in crate::app) const ALL: [Self; 5] =
        [Self::Off, Self::One, Self::Quarter, Self::Half, Self::ThreeQuarters];

    pub(in crate::app) const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::One => "1 person",
            Self::Quarter => "25%",
            Self::Half => "50%",
            Self::ThreeQuarters => "75%",
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::One => "one",
            Self::Quarter => "25",
            Self::Half => "50",
            Self::ThreeQuarters => "75",
        }
    }

    /// How many votes it takes of `guests` that can vote, a share rounded
    /// up. None where nobody votes.
    fn needs(self, guests: usize) -> Option<usize> {
        let share = |percent: usize| (guests * percent).div_ceil(100);
        let needs = match self {
            Self::Off => return None,
            Self::One => 1,
            Self::Quarter => share(25),
            Self::Half => share(50),
            Self::ThreeQuarters => share(75),
        };
        (guests > 0).then_some(needs)
    }
}

/// The votes to skip the play that is on in the room this player hosts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Votes {
    /// The guests who want it skipped, each once.
    by: Vec<u64>,
    /// There were enough, and it was skipped, as far as there was anything
    /// to skip to: not again, before there were too few.
    passed: bool,
}

impl Votes {
    /// The vote of `guest` is given, or taken back.
    pub(super) fn cast(&mut self, guest: u64, skip: bool) {
        self.by.retain(|&voter| voter != guest);
        if skip {
            self.by.push(guest);
        }
    }

    /// What the room is told of them, `guests` of it being able to vote:
    /// never more than it takes.
    pub(super) fn tally(&self, threshold: Threshold, guests: usize) -> Option<Tally> {
        let needs = threshold.needs(guests)?;
        let small = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
        Some(Tally {
            has: small(self.by.len().min(needs)),
            needs: small(needs),
        })
    }

    /// Whether the play is to be skipped now: once, when there are enough.
    pub(super) fn pass(&mut self, threshold: Threshold, guests: usize) -> bool {
        let enough = self.tally(threshold, guests).is_some_and(|tally| tally.has == tally.needs);
        let passed = std::mem::replace(&mut self.passed, enough);
        enough && !passed
    }
}

/// What the user chose last, or the default.
pub(super) fn saved() -> Threshold {
    match load_from(&choice_path()) {
        Ok(threshold) => threshold.unwrap_or_default(),
        Err(error) => {
            eprintln!("Room votes restore failed: {error}");
            Threshold::default()
        }
    }
}

/// Keeps the choice for the next launch.
pub(super) fn save(threshold: Threshold) {
    if let Err(error) = save_to(&choice_path(), threshold) {
        eprintln!("Room votes save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/room-votes-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<Threshold>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<Threshold> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown room votes header".into());
    }
    let mut threshold = Threshold::default();
    for line in lines {
        if let Some(("skip", slug)) = line.split_once('=') {
            threshold = Threshold::ALL
                .into_iter()
                .find(|threshold| threshold.slug() == slug)
                .ok_or("unknown share of votes")?;
        }
    }
    Ok(threshold)
}

fn save_to(path: &Path, threshold: Threshold) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{HEADER}\nskip={}\n", threshold.slug()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_of_the_guests_is_rounded_up_and_never_nobody() {
        let needs = |threshold: Threshold| [0, 1, 2, 3, 4, 5, 16].map(|guests| threshold.needs(guests));
        assert_eq!(needs(Threshold::Off), [None; 7]);
        let some = |needs: [usize; 6]| {
            let [a, b, c, d, e, f] = needs.map(Some);
            [None, a, b, c, d, e, f]
        };
        assert_eq!(needs(Threshold::One), some([1; 6]));
        assert_eq!(needs(Threshold::Quarter), some([1, 1, 1, 1, 2, 4]));
        assert_eq!(needs(Threshold::Half), some([1, 1, 2, 2, 3, 8]));
        assert_eq!(needs(Threshold::ThreeQuarters), some([1, 2, 3, 3, 4, 12]));
    }

    #[test]
    fn enough_votes_pass_once_and_again_only_after_there_were_too_few() {
        let mut votes = Votes::default();
        let half = Threshold::Half;
        votes.cast(1, true);
        votes.cast(1, true);
        assert!(!votes.pass(half, 4));
        votes.cast(2, true);
        votes.cast(3, true);
        assert_eq!(votes.tally(half, 4), Some(Tally { has: 2, needs: 2 }));
        assert!(votes.pass(half, 4));
        assert!(!votes.pass(half, 4));
        votes.cast(1, false);
        votes.cast(2, false);
        assert!(!votes.pass(half, 4));
        votes.cast(1, true);
        assert!(votes.pass(half, 4));
        // Others leaving is enough; nobody left to vote is not.
        let mut votes = Votes::default();
        votes.cast(1, true);
        assert!(!votes.pass(half, 3));
        assert!(votes.pass(half, 2));
        assert!(!Votes::default().pass(half, 0));
        assert!(!Votes::default().pass(half, 1));
    }

    #[test]
    fn the_choice_is_kept_and_half_of_the_guests_until_there_is_one() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nested/votes.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        assert_eq!(Threshold::default(), Threshold::Half);
        for threshold in Threshold::ALL {
            save_to(&path, threshold).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(threshold));
        }
        assert_eq!(parse(&format!("{HEADER}\nlater=1\nskip=one\n")).unwrap(), Threshold::One);
        assert!(parse(&format!("{HEADER}\nskip=60\n")).is_err());
        assert!(parse("618player-room-votes-v9\nskip=one\n").is_err());
    }
}
