//! Pairing two devices over a code: the six digits one shows and the other
//! is typed. Neither is told the digits by the other: each proves that it
//! has them ([`crate::platform::pake`]), bound to the keys of both and to
//! the very line between them, so that a device in the middle is none of
//! the two.
//!
//! A code is good for one pairing, a few minutes and a few wrong tries: who
//! guesses has three in a million.

use std::io;
use std::time::{Duration, Instant, SystemTime};

use super::DeviceId;
use crate::hex;
use crate::platform::pake::{self, Confirmations, Exchange, Parties};

/// The name and the version of the exchange.
const PROTOCOL: &str = "618player-sync-pair-v1";
/// What the secret of a line that both sides know is asked for by.
pub(super) const LINE: &[u8] = b"618player/sync/pair/1";
const DIGITS: usize = 6;
/// How long a code is good for, and how many wrong ones it takes.
const LASTS: Duration = Duration::from_secs(3 * 60);
const TRIES: u32 = 3;

/// The code this device shows.
pub(super) struct Shown {
    digits: String,
    since: Moment,
    tries: u32,
}

/// Now, by both of a device's clocks: the one that is never set stands
/// still while many a device sleeps, and the other may be set.
#[derive(Debug, Clone, Copy)]
pub(super) struct Moment {
    steady: Instant,
    clock: SystemTime,
}

impl Moment {
    pub(super) fn now() -> Self {
        Self {
            steady: Instant::now(),
            clock: SystemTime::now(),
        }
    }

    /// How long it is since `earlier`, by whichever says longer.
    fn since(self, earlier: Self) -> Duration {
        let steady = self.steady.saturating_duration_since(earlier.steady);
        steady.max(self.clock.duration_since(earlier.clock).unwrap_or_default())
    }
}

impl Shown {
    /// A new one, shown from `now` on.
    pub(super) fn new(now: Moment) -> io::Result<Self> {
        const CODES: u32 = 10u32.pow(DIGITS as u32);
        // Below this every code comes up as often as any other.
        const EVEN: u32 = u32::MAX - u32::MAX % CODES;
        let number = loop {
            let mut bytes = [0; 4];
            getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
            let number = u32::from_be_bytes(bytes);
            if number < EVEN {
                break number % CODES;
            }
        };
        Ok(Self {
            digits: format!("{number:0DIGITS$}"),
            since: now,
            tries: TRIES,
        })
    }

    pub(super) fn digits(&self) -> &str {
        &self.digits
    }

    /// How much longer it is good for, a device's sleep counted: not at all
    /// once that is over.
    pub(super) fn left(&self, now: Moment) -> Option<Duration> {
        LASTS.checked_sub(now.since(self.since)).filter(|left| !left.is_zero())
    }

    /// Takes a wrong try: how many are left.
    pub(super) fn wrong(&mut self) -> u32 {
        self.tries = self.tries.saturating_sub(1);
        self.tries
    }
}

/// The digits that were `typed`, however they were set apart; none when
/// they are not a code.
pub(super) fn code(typed: &str) -> Option<String> {
    let digits: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    (digits.len() == DIGITS && digits.bytes().all(|digit| digit.is_ascii_digit())).then_some(digits)
}

/// Whom a code is between, and the secret of their line ([`LINE`]), which
/// both of its ends know and nobody else.
pub(super) struct Between {
    types: String,
    shows: String,
    line: String,
}

impl Between {
    pub(super) fn new(types: DeviceId, shows: DeviceId, line: &[u8; 32]) -> Self {
        Self {
            types: types.to_string(),
            shows: shows.to_string(),
            line: hex(line),
        }
    }

    fn parties(&self) -> Parties<'_> {
        Parties {
            protocol: PROTOCOL,
            device: &self.types,
            computer: &self.shows,
            fingerprint: &self.line,
        }
    }

    /// The side `code` was typed into: what it waits with, and what it says.
    pub(super) fn typed(&self, code: &str) -> (Exchange, String) {
        Exchange::start(self.parties(), code)
    }

    /// The side that shows a code: what it checks the other's proof with,
    /// and what it answers `message` with.
    pub(super) fn shown(&self, shown: &Shown, message: &str) -> Option<(Confirmations, String)> {
        pake::answer(self.parties(), &shown.digits, message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_six_digits_and_is_over_after_its_time_or_its_tries() {
        let now = Moment::now();
        let later = |steady: Duration, clock: Duration| Moment {
            steady: now.steady + steady,
            clock: now.clock + clock,
        };
        let mut shown = Shown::new(now).unwrap();
        assert_eq!(shown.digits().len(), 6);
        assert_eq!(code(shown.digits()).as_deref(), Some(shown.digits()));
        assert_eq!(shown.left(now), Some(LASTS));
        assert_eq!(shown.left(later(LASTS, LASTS)), None);
        assert_eq!(shown.left(later(LASTS * 2, LASTS * 2)), None);
        // The device slept, or its clock was set back meanwhile.
        let second = Duration::from_secs(1);
        assert_eq!(shown.left(later(second, LASTS)), None);
        assert_eq!(shown.left(later(second, second * 2)), Some(LASTS - second * 2));
        let set_back = Moment { steady: now.steady + LASTS, clock: now.clock - LASTS };
        assert_eq!(shown.left(set_back), None);
        assert_eq!([shown.wrong(), shown.wrong(), shown.wrong(), shown.wrong()], [2, 1, 0, 0]);

        // No two are likely the same: forty that are would be a fault.
        let others: std::collections::HashSet<String> =
            (0..40).map(|_| Shown::new(now).unwrap().digits).collect();
        assert!(others.len() > 1);
    }

    #[test]
    fn what_was_typed_is_a_code_however_it_is_set_apart() {
        for typed in ["042813", " 042 813\n", "042-813", "0 4 2 8 1 3"] {
            assert_eq!(code(typed).as_deref(), Some("042813"), "{typed:?}");
        }
        for typed in ["", "42813", "0428133", "04281a", "\u{660}42813", "042.813"] {
            assert_eq!(code(typed), None, "{typed:?}");
        }
    }

    #[test]
    fn a_pairing_is_between_two_keys_over_one_line() {
        let [one, two, three] = [1, 2, 3].map(|n| DeviceId([n; 32]));
        let shown = Shown::new(Moment::now()).unwrap();
        let shows = Between::new(one, two, &[7; 32]);
        let proves = |types: Between| {
            let (exchange, message) = types.typed(shown.digits());
            let (here, answer) = shows.shown(&shown, &message).unwrap();
            here.proves_device(&exchange.finish(&answer).unwrap().device())
        };
        assert!(proves(Between::new(one, two, &[7; 32])));
        // Another device's proof passed on, one meant for another, the two
        // the other way round, and one from another line.
        assert!(!proves(Between::new(three, two, &[7; 32])));
        assert!(!proves(Between::new(one, three, &[7; 32])));
        assert!(!proves(Between::new(two, one, &[7; 32])));
        assert!(!proves(Between::new(one, two, &[8; 32])));
    }
}
