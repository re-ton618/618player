//! How the views write figures and dates: shared by every tab.

use std::path::Path;

use chrono::{DateTime, Local};

use crate::app::dates;

/// The name the file at `path` is shown by: its own, else all of the
/// path.
pub(in crate::app) fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Bytes in the largest binary unit under 1024 of them, to a tenth.
pub(in crate::app) fn file_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1_024 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64 / 1_024.0;
    let mut unit = 0;
    while value >= 1_024.0 && unit + 1 < UNITS.len() {
        value /= 1_024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// How long a track is, as a clock counts it: "3:05".
pub(super) fn length(milliseconds: u64) -> String {
    let seconds = milliseconds / 1_000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// A number with its thousands apart: "2,041".
pub(in crate::app) fn count(number: usize) -> String {
    let digits = number.to_string();
    let mut shown = String::with_capacity(digits.len() + digits.len() / 3);
    for (place, digit) in digits.chars().enumerate() {
        if place > 0 && (digits.len() - place).is_multiple_of(3) {
            shown.push(',');
        }
        shown.push(digit);
    }
    shown
}

/// Hertz as kilohertz, with only the decimals it needs: "44.1 kHz".
pub(in crate::app) fn sample_rate(hertz: u32) -> String {
    let kilohertz = format!("{:.3}", f64::from(hertz) / 1_000.0);
    let kilohertz = kilohertz.trim_end_matches('0').trim_end_matches('.');
    format!("{kilohertz} kHz")
}

/// A length of time as people say it, to the minute past one: "2 hr 13
/// min", "48 min", "35 sec".
pub(in crate::app) fn total_duration(milliseconds: u64) -> String {
    spoken(milliseconds / 1_000, ["sec", "min", "hr"], false)
}

/// How long is left, in words, to the minute past one: "1 hour 5
/// minutes", "42 minutes", "59 seconds".
pub(in crate::app) fn time_left(seconds: u64) -> String {
    spoken(seconds, ["second", "minute", "hour"], true)
}

/// `seconds` in hours and minutes, or in seconds under a minute: each
/// count followed by its unit of `units` (second, minute, hour), with an
/// "s" where `plurals` asks and the count is not one.
fn spoken(seconds: u64, units: [&str; 3], plurals: bool) -> String {
    let [second, minute, hour] = units;
    let count = |many: u64, unit: &str| {
        let plural = if plurals && many != 1 { "s" } else { "" };
        format!("{many} {unit}{plural}")
    };
    match (seconds / 3_600, seconds / 60 % 60) {
        (0, 0) => count(seconds, second),
        (0, minutes) => count(minutes, minute),
        (hours, 0) => count(hours, hour),
        (hours, minutes) => format!("{} {}", count(hours, hour), count(minutes, minute)),
    }
}

/// A time in nanoseconds since 1970, on the clock on the wall here, as
/// the user has dates written ([`dates::Format`]): "Nov 14, 2023". None
/// for one at or before 1970, which no file was written at.
pub(super) fn timestamp(nanoseconds: i64, dates: dates::Format) -> Option<String> {
    if nanoseconds <= 0 {
        return None;
    }
    let here = DateTime::from_timestamp_nanos(nanoseconds).with_timezone(&Local);
    Some(dates.write(here.naive_local()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_dates_read_as_people_write_them() {
        assert_eq!(file_size(512), "512 bytes");
        assert_eq!(file_size(8_812_345), "8.4 MB");
        assert_eq!(timestamp(0, dates::Format::default()), None);
        // The middle of November is the same year on every clock.
        let written = timestamp(1_700_000_000 * 1_000_000_000, dates::Format::default());
        assert!(written.is_some_and(|date| date.ends_with(", 2023")));
        let counts = [0, 12, 999, 1_000, 2_041, 1_234_567].map(count);
        assert_eq!(counts, ["0", "12", "999", "1,000", "2,041", "1,234,567"]);
        assert_eq!(length(185_999), "3:05");
        assert_eq!(total_duration(35_999), "35 sec");
        assert_eq!(total_duration(48 * 60_000 + 59_000), "48 min");
        assert_eq!(total_duration(7_200_000), "2 hr");
        assert_eq!(total_duration(7_980_000), "2 hr 13 min");
    }
}
