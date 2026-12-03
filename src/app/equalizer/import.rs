//! A filter list as measurement and tuning tools write one (squig.link,
//! AutoEq, Room EQ Wizard), in the lines Equalizer APO reads: an optional
//! preamp, then a filter a line.
//!
//! ```text
//! Preamp: -13.1267 dB
//! Filter 1: ON PK Fc 22 Hz Gain 1.7 dB Q 0.7
//! Filter 2: ON LSC Fc 105 Hz Gain 4 dB Q 0.71
//! ```
//!
//! squig.link ends its lines with a carriage return and a line feed, and
//! with a bank of filters a channel it writes one list after the other,
//! each under a `Channel:` line. The equalizer plays the same filters on
//! both sides: the first channel's list is the one read. UI-free.

use super::{Filter, FilterKind, MOST_FILTERS, PREAMPS};

/// The most of a file that is read: a list of filters is a few hundred
/// bytes, and anything much longer is not one.
pub(in crate::app) const MOST_BYTES: u64 = 64 * 1024;

/// What a filter list holds that the equalizer can play, and what of it
/// was left out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::app) struct List {
    /// The list's own level before its filters, in tenths of a dB, held
    /// to the preamp's range; none when it names none.
    pub(in crate::app) preamp: Option<i16>,
    /// Its peaks and shelves, in its order, each held to its range.
    pub(in crate::app) filters: Vec<Filter>,
    /// The filters the equalizer has no type for (a pass, a notch, an
    /// all-pass), or that miss their frequency or their gain.
    pub(in crate::app) unplayable: usize,
    /// The filters past the [`MOST_FILTERS`] the equalizer holds.
    pub(in crate::app) over: usize,
    /// The filters of the channels after the first.
    pub(in crate::app) other_channels: usize,
}

/// Reads the filter list in `text`. Lines that are not a preamp, a
/// channel or a filter are passed over, as are a list's empty slots
/// (`None`, or a filter at 0 Hz).
pub(in crate::app) fn parse(text: &str) -> List {
    let mut list = List::default();
    // The channel's list that is read: the one the first filter is in.
    // A `Channel:` line after it starts another channel's.
    let mut first_channel = true;
    let mut filters_seen = false;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        if name == "channel" {
            first_channel &= !filters_seen;
        } else if name == "preamp" {
            if first_channel && list.preamp.is_none() {
                list.preamp = number_after(rest, None).map(|db| {
                    let tenths = (db * 10.0).round();
                    tenths.clamp(f64::from(PREAMPS.0), f64::from(PREAMPS.1)) as i16
                });
            }
        } else if is_filter(&name) {
            filters_seen = true;
            match read(rest) {
                Read::Filter(_) | Read::Unplayable if !first_channel => list.other_channels += 1,
                Read::Filter(_) if list.filters.len() >= MOST_FILTERS => list.over += 1,
                Read::Filter(filter) => list.filters.push(filter),
                Read::Unplayable => list.unplayable += 1,
                Read::Nothing => {}
            }
        }
    }
    list
}

/// Whether `name`, what a line has before its colon, is a filter's:
/// `filter`, or `filter` and its number.
fn is_filter(name: &str) -> bool {
    name.strip_prefix("filter")
        .is_some_and(|number| number.trim().chars().all(|digit| digit.is_ascii_digit()))
}

/// What a filter's line holds.
enum Read {
    Filter(Filter),
    /// A filter the equalizer cannot play.
    Unplayable,
    /// An empty slot, or not a filter's line after all.
    Nothing,
}

/// Reads what follows a filter line's colon: `ON` or `OFF`, the type,
/// then `Fc`, `Gain` and `Q` (or `BW Oct`, a width in octaves), each
/// before its number.
fn read(rest: &str) -> Read {
    let mut words = rest.split_whitespace();
    let on = match words.next().map(str::to_ascii_uppercase).as_deref() {
        Some("ON") => true,
        Some("OFF") => false,
        _ => return Read::Nothing,
    };
    let Some(kind) = words.next().map(str::to_ascii_uppercase) else {
        return Read::Nothing;
    };
    let hz = number_after(rest, Some("fc"));
    if kind == "NONE" || hz == Some(0.0) {
        return Read::Nothing;
    }
    let kind = match kind.as_str() {
        "PK" | "PEQ" | "MODAL" => FilterKind::Peak,
        "LS" | "LSC" | "LSQ" => FilterKind::LowShelf,
        "HS" | "HSC" | "HSQ" => FilterKind::HighShelf,
        _ => return Read::Unplayable,
    };
    let (Some(hz), Some(gain)) = (hz, number_after(rest, Some("gain"))) else {
        return Read::Unplayable;
    };
    let unnamed = match kind {
        FilterKind::Peak => Filter::PEAK_Q,
        FilterKind::LowShelf | FilterKind::HighShelf => Filter::SHELF_Q,
    };
    let q = number_after(rest, Some("q"))
        .or_else(|| number_after(rest, Some("oct")).map(q_of_octaves))
        .filter(|q| *q > 0.0)
        .map_or(unnamed, |q| held(q * 1_000.0, Filter::Q.0, Filter::Q.1));
    Read::Filter(Filter {
        kind,
        hz: held(hz, Filter::HZ.0, Filter::HZ.1),
        gain: (gain * 10.0)
            .round()
            .clamp(-f64::from(Filter::MOST_GAIN), f64::from(Filter::MOST_GAIN))
            as i16,
        q,
        on,
    })
}

/// `value` to the nearest whole number from `least` to `most`.
fn held(value: f64, least: u16, most: u16) -> u16 {
    value.round().clamp(f64::from(least), f64::from(most)) as u16
}

/// The Q of a peak `octaves` wide.
fn q_of_octaves(octaves: f64) -> f64 {
    let ratio = 2f64.powf(octaves);
    ratio.sqrt() / (ratio - 1.0)
}

/// The number that follows the word `after` in `line` (in any case), or
/// that the line starts with when there is none to follow: `-6.2` of
/// `Gain -6.2 dB`. A comma is read as the decimal point some tools write,
/// and a unit that touches the number is left off.
fn number_after(line: &str, after: Option<&str>) -> Option<f64> {
    let mut words = line.split_whitespace();
    if let Some(after) = after {
        words.find(|word| word.eq_ignore_ascii_case(after))?;
    }
    let word = words.next()?.replace(',', ".");
    let digits = word
        .find(|character: char| !(character.is_ascii_digit() || "+-.".contains(character)))
        .map_or(word.as_str(), |end| &word[..end]);
    digits
        .parse()
        .ok()
        .filter(|number: &f64| number.is_finite())
}

/// A gain of `tenths` of a dB as a sentence has it: `−13.1 dB`.
fn decibels(tenths: i16) -> String {
    let sign = if tenths < 0 { "\u{2212}" } else { "" };
    let size = tenths.unsigned_abs();
    format!("{sign}{}.{} dB", size / 10, size % 10)
}

/// `count` filters, as a sentence has them.
fn filters(count: usize) -> String {
    if count == 1 {
        "1 filter".to_owned()
    } else {
        format!("{count} filters")
    }
}

impl List {
    /// How many filters were left out, for any reason.
    pub(in crate::app) fn left_out(&self) -> usize {
        self.unplayable + self.over + self.other_channels
    }

    /// What the filters' preamp is set to for the list to play at the
    /// level it names, beside the `room` the headroom makes for its
    /// filters (none while the headroom is off). The list's preamp is that
    /// room as its tool worked it out: with the headroom making it, the
    /// preamp is only what the list lowers past that, and never lifts back
    /// what the headroom took. A list that names no preamp has none.
    pub(in crate::app) fn preamp_beside(&self, room: Option<i16>) -> i16 {
        let own = self.preamp.unwrap_or(0);
        match room {
            Some(room) => (own + room).min(0),
            None => own,
        }
    }

    /// What the user is told of the list, read from the file of `name`:
    /// how many filters it brought (or that it brought none), what was
    /// done with its preamp beside the `room` the headroom makes (see
    /// [`Self::preamp_beside`]), and how many were left out and why. It
    /// tells what was read, so it stays true while the user sets the
    /// filters after.
    pub(in crate::app) fn said(&self, name: &str, room: Option<i16>) -> String {
        if self.filters.is_empty() {
            return if self.unplayable > 0 {
                format!(
                    "{name} has no peak and no shelf, the filters the equalizer plays. \
                     Nothing changed."
                )
            } else {
                format!("{name} is not a list of filters. Nothing changed.")
            };
        }
        let mut said = format!("{} read from {name}.", were(self.filters.len()));
        if let Some(preamp) = self.preamp {
            let set = self.preamp_beside(room);
            said.push_str(&match room {
                None => format!(" Its preamp of {} was set.", decibels(preamp)),
                Some(room) if set == 0 => format!(
                    " Its preamp of {} was left to headroom, which makes {} of room.",
                    decibels(preamp),
                    decibels(room)
                ),
                Some(room) => format!(
                    " Of its preamp of {}, headroom makes {} of room and the preamp was set \
                     to {} for the rest.",
                    decibels(preamp),
                    decibels(room),
                    decibels(set)
                ),
            });
        }
        if self.unplayable > 0 {
            said.push_str(&format!(
                " {} left out: the equalizer has no filter of that type.",
                were(self.unplayable)
            ));
        }
        if self.over > 0 {
            said.push_str(&format!(
                " {} left out: the equalizer holds {MOST_FILTERS}.",
                were(self.over)
            ));
        }
        if self.other_channels > 0 {
            said.push_str(&format!(
                " {} of another channel left out: both sides play the first channel's.",
                were(self.other_channels)
            ));
        }
        said
    }
}

/// `1 filter was`, `3 filters were`.
fn were(count: usize) -> String {
    let verb = if count == 1 { "was" } else { "were" };
    format!("{} {verb}", capitalized(filters(count)))
}

/// `said` with its first letter a capital, as a sentence starts.
fn capitalized(said: String) -> String {
    let mut letters = said.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => said,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What squig.link's Export wrote for the 64 Audio Duo equalized to
    /// the Harman IE 2019 target with ten filters (2 December 2026), as it
    /// wrote it: a carriage return and a line feed end each line.
    const DUO: &str = "Preamp: -13.1267 dB\r\n\
        Filter 1: ON PK Fc 22 Hz Gain 1.7 dB Q 0.7\r\n\
        Filter 2: ON PK Fc 180 Hz Gain -5 dB Q 0.5\r\n\
        Filter 3: ON PK Fc 860 Hz Gain 0.9 dB Q 2\r\n\
        Filter 4: ON PK Fc 1400 Hz Gain -1.3 dB Q 2.9\r\n\
        Filter 5: ON PK Fc 3200 Hz Gain -1.5 dB Q 5.3\r\n\
        Filter 6: ON PK Fc 4200 Hz Gain 2.1 dB Q 5.7\r\n\
        Filter 7: ON PK Fc 4300 Hz Gain 11.9 dB Q 1.3\r\n\
        Filter 8: ON PK Fc 5200 Hz Gain -5 dB Q 5.2\r\n\
        Filter 9: ON PK Fc 6500 Hz Gain 2.2 dB Q 4.4\r\n\
        Filter 10: ON PK Fc 10000 Hz Gain 5.6 dB Q 4.3\r\n";

    /// The same filters with the first made a low shelf, the last a high
    /// shelf, and the third and the sixth switched off, in squig.link's
    /// editor, then exported: every type it writes, and its `OFF`.
    const SHELVES: &str = "Preamp: -13.7506 dB\r\n\
        Filter 1: ON LSC Fc 22 Hz Gain 1.7 dB Q 0.7\r\n\
        Filter 2: ON PK Fc 180 Hz Gain -5 dB Q 0.5\r\n\
        Filter 3: OFF PK Fc 860 Hz Gain 0.9 dB Q 2\r\n\
        Filter 4: ON PK Fc 1400 Hz Gain -1.3 dB Q 2.9\r\n\
        Filter 5: ON PK Fc 3200 Hz Gain -1.5 dB Q 5.3\r\n\
        Filter 6: OFF PK Fc 4200 Hz Gain 2.1 dB Q 5.7\r\n\
        Filter 7: ON PK Fc 4300 Hz Gain 11.9 dB Q 1.3\r\n\
        Filter 8: ON PK Fc 5200 Hz Gain -5 dB Q 5.2\r\n\
        Filter 9: ON PK Fc 6500 Hz Gain 2.2 dB Q 4.4\r\n\
        Filter 10: ON HSC Fc 10000 Hz Gain 5.6 dB Q 4.3\r\n";

    /// That list exported with squig.link's bank of filters a channel on:
    /// a list a channel, each under its `Channel:` line, the filters that
    /// are off left out and the rest numbered again.
    const TWO_CHANNELS: &str = "Channel: L\r\n\
        Preamp: -13.7506 dB\r\n\
        Filter 1: ON LSC Fc 22 Hz Gain 1.7 dB Q 0.7\r\n\
        Filter 2: ON PK Fc 180 Hz Gain -5 dB Q 0.5\r\n\
        Filter 3: ON PK Fc 1400 Hz Gain -1.3 dB Q 2.9\r\n\
        Filter 4: ON PK Fc 3200 Hz Gain -1.5 dB Q 5.3\r\n\
        Filter 5: ON PK Fc 4300 Hz Gain 11.9 dB Q 1.3\r\n\
        Filter 6: ON PK Fc 5200 Hz Gain -5 dB Q 5.2\r\n\
        Filter 7: ON PK Fc 6500 Hz Gain 2.2 dB Q 4.4\r\n\
        Filter 8: ON HSC Fc 10000 Hz Gain 5.6 dB Q 4.3\r\n\
        \r\n\
        Channel: R\r\n\
        Preamp: -13.7506 dB\r\n\
        Filter 1: ON LSC Fc 22 Hz Gain 1.7 dB Q 0.7\r\n\
        Filter 2: ON PK Fc 180 Hz Gain -5 dB Q 0.5\r\n\
        Filter 3: ON PK Fc 1400 Hz Gain -1.3 dB Q 2.9\r\n\
        Filter 4: ON PK Fc 3200 Hz Gain -1.5 dB Q 5.3\r\n\
        Filter 5: ON PK Fc 4300 Hz Gain 11.9 dB Q 1.3\r\n\
        Filter 6: ON PK Fc 5200 Hz Gain -5 dB Q 5.2\r\n\
        Filter 7: ON PK Fc 6500 Hz Gain 2.2 dB Q 4.4\r\n\
        Filter 8: ON HSC Fc 10000 Hz Gain 5.6 dB Q 4.3\r\n\
        \r\n";

    /// What squig.link wrote for the Moondrop Aria: a filter at the
    /// lowest frequency and one at the bands' lowest gain.
    const ARIA: &str = "Preamp: -9.48 dB\r\n\
        Filter 1: ON PK Fc 20 Hz Gain 1.3 dB Q 0.5\r\n\
        Filter 2: ON PK Fc 180 Hz Gain -2.9 dB Q 0.6\r\n\
        Filter 3: ON PK Fc 790 Hz Gain 0.9 dB Q 2.6\r\n\
        Filter 4: ON PK Fc 1700 Hz Gain -2.6 dB Q 1.8\r\n\
        Filter 5: ON PK Fc 6400 Hz Gain 2.1 dB Q 4.4\r\n\
        Filter 6: ON PK Fc 6700 Hz Gain 5 dB Q 0.6\r\n\
        Filter 7: ON PK Fc 8100 Hz Gain -5.5 dB Q 4.8\r\n\
        Filter 8: ON PK Fc 10000 Hz Gain 8.2 dB Q 3.2\r\n\
        Filter 9: ON PK Fc 14000 Hz Gain -12 dB Q 2.5\r\n";

    fn filter(kind: FilterKind, hz: u16, gain: i16, q: u16) -> Filter {
        Filter {
            kind,
            hz,
            gain,
            q,
            on: true,
        }
    }

    #[test]
    fn a_squig_link_export_is_read_whole() {
        let list = parse(DUO);
        // Below the bands' 12 dB, which a preamp went to before.
        assert_eq!(list.preamp, Some(-131));
        assert_eq!(list.filters.len(), 10);
        assert_eq!(list.filters[0], filter(FilterKind::Peak, 22, 17, 700));
        assert_eq!(list.filters[1], filter(FilterKind::Peak, 180, -50, 500));
        assert_eq!(list.filters[6], filter(FilterKind::Peak, 4_300, 119, 1_300));
        assert_eq!(list.filters[9], filter(FilterKind::Peak, 10_000, 56, 4_300));
        assert_eq!(list.left_out(), 0);

        let list = parse(ARIA);
        assert_eq!(list.preamp, Some(-95));
        assert_eq!(list.filters.len(), 9);
        assert_eq!(list.filters[0], filter(FilterKind::Peak, 20, 13, 500));
        assert_eq!(
            list.filters[8],
            filter(FilterKind::Peak, 14_000, -120, 2_500)
        );
    }

    #[test]
    fn its_shelves_are_read_and_a_filter_that_is_off_stays_off() {
        let list = parse(SHELVES);
        assert_eq!(list.preamp, Some(-138));
        assert_eq!(list.filters.len(), 10);
        assert_eq!(list.filters[0], filter(FilterKind::LowShelf, 22, 17, 700));
        assert_eq!(
            list.filters[9],
            filter(FilterKind::HighShelf, 10_000, 56, 4_300)
        );
        let off: Vec<usize> = (0..10).filter(|at| !list.filters[*at].on).collect();
        assert_eq!(off, [2, 5]);
        // Off, a filter keeps what it is set to.
        assert_eq!(
            list.filters[2],
            Filter {
                on: false,
                ..filter(FilterKind::Peak, 860, 9, 2_000)
            }
        );
        assert_eq!(list.left_out(), 0);
    }

    #[test]
    fn of_a_list_a_channel_the_first_channel_s_is_read() {
        let list = parse(TWO_CHANNELS);
        assert_eq!(list.preamp, Some(-138));
        assert_eq!(list.filters.len(), 8);
        assert_eq!(list.filters[0].kind, FilterKind::LowShelf);
        assert_eq!(list.filters[7].kind, FilterKind::HighShelf);
        assert_eq!((list.unplayable, list.over, list.other_channels), (0, 0, 8));
        assert!(list
            .said("Duo.txt", None)
            .contains("8 filters were of another channel"));

        // A preamp of the second channel is not the list's.
        let list = parse(
            "Channel: L\nFilter 1: ON PK Fc 100 Hz Gain 1 dB Q 1\nChannel: R\nPreamp: -3 dB\n",
        );
        assert_eq!(list.preamp, None);
    }

    #[test]
    fn a_list_without_a_preamp_names_none() {
        let filters: String = DUO
            .lines()
            .skip(1)
            .map(|line| format!("{line}\r\n"))
            .collect();
        let list = parse(&filters);
        assert_eq!(list.preamp, None);
        assert_eq!(list.filters, parse(DUO).filters);
        assert!(!list.said("Duo.txt", None).contains("preamp"));
    }

    #[test]
    fn filters_past_the_most_are_counted_and_left_out() {
        // squig.link writes 20 filters at most: its two exports after one
        // another are 21, as a list from another tool may be.
        let long = format!("{DUO}{SHELVES}Filter 21: ON PK Fc 50 Hz Gain 1 dB Q 1\r\n");
        let list = parse(&long);
        assert_eq!(list.filters.len(), MOST_FILTERS);
        assert_eq!(list.filters[..10], parse(DUO).filters[..]);
        assert_eq!(list.filters[10..], parse(SHELVES).filters[..]);
        assert_eq!((list.unplayable, list.over, list.other_channels), (0, 1, 0));
        // The first preamp is the list's.
        assert_eq!(list.preamp, Some(-131));
        let said = list.said("Long.txt", None);
        assert!(
            said.starts_with("20 filters were read from Long.txt."),
            "{said}"
        );
        assert!(
            said.contains("1 filter was left out: the equalizer holds 20."),
            "{said}"
        );
    }

    #[test]
    fn types_the_equalizer_has_none_of_are_counted_and_the_rest_is_passed_over() {
        // The lines around squig.link's are what Equalizer APO and Room
        // EQ Wizard write around theirs.
        let text = format!(
            "\u{feff}# Equalizer APO configuration\r\n\
             Filter Settings file\r\n\
             Room EQ V5.20\r\n\
             Device: speakers\r\n\
             \r\n\
             {DUO}\
             Filter 11: ON LP Fc 18000 Hz\r\n\
             Filter 12: ON HPQ Fc 30 Hz Q 0.7\r\n\
             Filter 13: ON NO Fc 60 Hz\r\n\
             Filter 14: ON AP Fc 900 Hz Q 2\r\n\
             Filter 15: ON None\r\n\
             Filter 16: ON PK Fc 0 Hz Gain 0 dB Q 0\r\n\
             Filter 17: ON PK Fc 500 Hz\r\n\
             GraphicEQ: 20 -1.5; 32 0.3\r\n\
             Include: other.txt\r\n\
             not a line of the list\r\n"
        );
        let list = parse(&text);
        assert_eq!(list.filters, parse(DUO).filters);
        assert_eq!(list.preamp, Some(-131));
        // The two passes, the notch and the all-pass, and the peak with
        // no gain; the empty slots are no filters.
        assert_eq!((list.unplayable, list.over, list.other_channels), (5, 0, 0));
        let said = list.said("Room.txt", None);
        assert!(
            said.contains("5 filters were left out: the equalizer has no filter of that type."),
            "{said}"
        );
    }

    #[test]
    fn the_spellings_other_tools_write_are_read_and_values_are_held() {
        let list = parse(
            "preamp: -30,5 dB\n\
             Filter: on ls Fc 105 Hz Gain 6.5 dB\n\
             Filter 2: ON LSQ Fc 80Hz Gain +4dB Q 0.71\n\
             filter 3: ON HS Fc 9000 Hz Gain -2 dB\n\
             Filter 4: ON HSQ Fc 30000 Hz Gain -40 dB Q 55\n\
             Filter 5: ON PEQ Fc 5 Hz Gain 30 dB Q 0.01\n\
             Filter 6: ON PK Fc 1000,4 Hz Gain 3,04 dB BW Oct 1\n\
             Filter 7: ON LSC 12 dB Fc 120 Hz Gain 2 dB\n\
             Filter 8: ON PK Fc 2000 Hz Gain 1 dB\n",
        );
        assert_eq!(list.preamp, Some(PREAMPS.0));
        assert_eq!(
            list.filters,
            [
                filter(FilterKind::LowShelf, 105, 65, Filter::SHELF_Q),
                filter(FilterKind::LowShelf, 80, 40, 710),
                filter(FilterKind::HighShelf, 9_000, -20, Filter::SHELF_Q),
                filter(
                    FilterKind::HighShelf,
                    Filter::HZ.1,
                    -Filter::MOST_GAIN,
                    Filter::Q.1
                ),
                filter(
                    FilterKind::Peak,
                    Filter::HZ.0,
                    Filter::MOST_GAIN,
                    Filter::Q.0
                ),
                // An octave wide is a Q of 1.414.
                filter(FilterKind::Peak, 1_000, 30, 1_414),
                filter(FilterKind::LowShelf, 120, 20, Filter::SHELF_Q),
                filter(FilterKind::Peak, 2_000, 10, Filter::PEAK_Q),
            ]
        );
        assert_eq!(list.left_out(), 0);
    }

    #[test]
    fn what_is_not_a_list_of_filters_brings_none() {
        for text in [
            "",
            "618player-equalizer-v1\nenabled=1\n",
            "Filter by genre: rock\n",
        ] {
            let list = parse(text);
            assert_eq!(list, List::default(), "{text:?}");
            assert_eq!(
                list.said("Notes.txt", None),
                "Notes.txt is not a list of filters. Nothing changed."
            );
        }
        let passes = parse("Preamp: -2 dB\nFilter 1: ON LP Fc 100 Hz\n");
        assert!(passes.filters.is_empty());
        assert_eq!(
            passes.said("Passes.txt", None),
            "Passes.txt has no peak and no shelf, the filters the equalizer plays. Nothing changed."
        );
    }

    #[test]
    fn the_user_is_told_what_a_list_brought() {
        assert_eq!(
            parse(DUO).said("64 Audio Duo Filters.txt", None),
            "10 filters were read from 64 Audio Duo Filters.txt. Its preamp of \u{2212}13.1 dB \
             was set."
        );
        // With the headroom on, the room is the headroom's to make.
        let aria = parse(ARIA);
        assert_eq!(aria.preamp_beside(None), -95);
        assert_eq!(aria.preamp_beside(Some(82)), -13);
        assert_eq!(
            aria.said("Aria.txt", Some(82)),
            "9 filters were read from Aria.txt. Of its preamp of \u{2212}9.5 dB, headroom makes \
             8.2 dB of room and the preamp was set to \u{2212}1.3 dB for the rest."
        );
        // A list that lowers by no more than that leaves it all to it, and
        // one that lowers by less does not lift what the headroom took.
        for room in [95, 120] {
            assert_eq!(aria.preamp_beside(Some(room)), 0);
        }
        assert_eq!(
            aria.said("Aria.txt", Some(95)),
            "9 filters were read from Aria.txt. Its preamp of \u{2212}9.5 dB was left to \
             headroom, which makes 9.5 dB of room."
        );
        // A list that names none has none, whatever the headroom does.
        let bare = parse("Filter 1: ON PK Fc 100 Hz Gain 6 dB Q 1\n");
        assert_eq!(
            (bare.preamp_beside(None), bare.preamp_beside(Some(60))),
            (0, 0)
        );
        assert_eq!(
            parse("Filter 1: ON PK Fc 100 Hz Gain 1 dB Q 1\n").said("One.txt", None),
            "1 filter was read from One.txt."
        );
    }
}
