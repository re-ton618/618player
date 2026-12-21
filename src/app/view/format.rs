//! How the views write figures and dates: shared by every tab.

use chrono::{DateTime, Local};

use crate::app::dates;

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

/// Hertz as kilohertz, with only the decimals it needs: "44.1 kHz".
pub(super) fn sample_rate(hertz: u32) -> String {
    let kilohertz = format!("{:.3}", f64::from(hertz) / 1_000.0);
    let kilohertz = kilohertz.trim_end_matches('0').trim_end_matches('.');
    format!("{kilohertz} kHz")
}

/// A length of time as people say it, to the minute past one: "2 hr 13
/// min", "48 min", "35 sec".
pub(in crate::app) fn total_duration(milliseconds: u64) -> String {
    let seconds = milliseconds / 1_000;
    let (hours, minutes) = (seconds / 3_600, seconds / 60 % 60);
    match (hours, minutes) {
        (0, 0) => format!("{seconds} sec"),
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} hr"),
        (hours, minutes) => format!("{hours} hr {minutes} min"),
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
        assert_eq!(length(185_999), "3:05");
        assert_eq!(total_duration(35_999), "35 sec");
        assert_eq!(total_duration(48 * 60_000 + 59_000), "48 min");
        assert_eq!(total_duration(7_200_000), "2 hr");
        assert_eq!(total_duration(7_980_000), "2 hr 13 min");
    }
}
