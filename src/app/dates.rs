//! How dates are written: the user's choice, kept beside the workspace as
//! a few lines of text, a choice a line. A line this version does not know
//! is passed over, and one that is missing is the default.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-dates-v1";
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// How the day is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Style {
    /// "Dec 1, 2026".
    #[default]
    Short,
    /// "2026-12-01".
    Iso,
    /// "12/01/26".
    Numeric,
}

impl Style {
    const ALL: [Self; 3] = [Self::Short, Self::Iso, Self::Numeric];

    const fn slug(self) -> &'static str {
        match self {
            Self::Short => "short",
            Self::Iso => "iso",
            Self::Numeric => "numeric",
        }
    }
}

/// How the time of day is written, where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Hours {
    /// "10:13 PM".
    #[default]
    Twelve,
    /// "22:13".
    TwentyFour,
}

impl Hours {
    const ALL: [Self; 2] = [Self::Twelve, Self::TwentyFour];

    const fn slug(self) -> &'static str {
        match self {
            Self::Twelve => "12",
            Self::TwentyFour => "24",
        }
    }

    /// `time`, a time on the clock on the wall here: "10:13 PM", "22:13".
    pub(super) fn write(self, time: impl Timelike) -> String {
        let minute = time.minute();
        match self {
            Self::Twelve => {
                let (afternoon, hour) = time.hour12();
                let half = if afternoon { "PM" } else { "AM" };
                format!("{hour}:{minute:02} {half}")
            }
            Self::TwentyFour => format!("{:02}:{minute:02}", time.hour()),
        }
    }
}

/// How a date is written: the day, and after it the time of day when the
/// user wants it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Format {
    pub(super) style: Style,
    /// The time of day follows the day.
    pub(super) time: bool,
    pub(super) hours: Hours,
}

impl Format {
    /// `moment`, a day and a time on the clock on the wall here: "Dec 1,
    /// 2026", "2026-12-01 22:13", "12/01/26 10:13 PM".
    pub(super) fn write(self, moment: NaiveDateTime) -> String {
        let (year, month, day) = (moment.year(), moment.month(), moment.day());
        let date = match self.style {
            Style::Short => format!("{} {day}, {year}", MONTHS[moment.month0() as usize]),
            Style::Iso => format!("{year:04}-{month:02}-{day:02}"),
            Style::Numeric => format!("{month:02}/{day:02}/{:02}", year.rem_euclid(100)),
        };
        if !self.time {
            return date;
        }
        format!("{date} {}", self.hours.write(moment))
    }

    /// The most characters it writes a date in: what a column of dates is
    /// as wide as.
    pub(super) fn longest(self) -> usize {
        NaiveDate::from_ymd_opt(2028, 12, 28)
            .and_then(|day| day.and_hms_opt(22, 28, 0))
            .map_or(0, |moment| self.write(moment).chars().count())
    }
}

/// How the user had dates written last, or the default.
pub(super) fn saved() -> Format {
    match load_from(&choice_path()) {
        Ok(format) => format.unwrap_or_default(),
        Err(error) => {
            eprintln!("Date format restore failed: {error}");
            Format::default()
        }
    }
}

/// Keeps `format` for the next launch.
pub(super) fn save(format: Format) {
    if let Err(error) = save_to(&choice_path(), format) {
        eprintln!("Date format save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/dates-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<Format>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<Format> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown dates header".into());
    }
    let mut format = Format::default();
    for line in lines {
        match line.split_once('=') {
            Some(("style", slug)) => {
                format.style = Style::ALL
                    .into_iter()
                    .find(|style| style.slug() == slug)
                    .ok_or("unknown date style")?;
            }
            Some(("time", shown)) => {
                format.time = match shown {
                    "0" => false,
                    "1" => true,
                    _ => return Err("time is neither 0 nor 1".into()),
                };
            }
            Some(("hours", slug)) => {
                format.hours = Hours::ALL
                    .into_iter()
                    .find(|hours| hours.slug() == slug)
                    .ok_or("hours are neither 12 nor 24")?;
            }
            _ => {}
        }
    }
    Ok(format)
}

fn text(format: Format) -> String {
    format!(
        "{HEADER}\nstyle={}\ntime={}\nhours={}\n",
        format.style.slug(),
        u8::from(format.time),
        format.hours.slug()
    )
}

fn save_to(path: &Path, format: Format) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text(format))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    fn moment(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(year, month, day)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap()
    }

    fn format(style: Style, time: bool, hours: Hours) -> Format {
        Format { style, time, hours }
    }

    #[test]
    fn a_day_is_written_in_each_style() {
        let evening = moment(2026, 12, 1, 22, 13);
        let plain = |style| format(style, false, Hours::Twelve).write(evening);
        assert_eq!(Format::default().write(evening), "Dec 1, 2026");
        assert_eq!(plain(Style::Short), "Dec 1, 2026");
        assert_eq!(plain(Style::Iso), "2026-12-01");
        assert_eq!(plain(Style::Numeric), "12/01/26");
        assert_eq!(
            format(Style::Numeric, false, Hours::Twelve).write(moment(2009, 3, 7, 0, 0)),
            "03/07/09"
        );
    }

    #[test]
    fn the_time_follows_the_day_on_either_clock() {
        let twelve = |hour, minute| {
            format(Style::Short, true, Hours::Twelve).write(moment(2026, 12, 1, hour, minute))
        };
        assert_eq!(twelve(22, 13), "Dec 1, 2026 10:13 PM");
        assert_eq!(twelve(0, 5), "Dec 1, 2026 12:05 AM");
        assert_eq!(twelve(12, 0), "Dec 1, 2026 12:00 PM");
        assert_eq!(twelve(9, 30), "Dec 1, 2026 9:30 AM");

        let evening = moment(2026, 12, 1, 22, 13);
        assert_eq!(
            format(Style::Iso, true, Hours::TwentyFour).write(evening),
            "2026-12-01 22:13"
        );
        assert_eq!(
            format(Style::Numeric, true, Hours::TwentyFour).write(moment(2026, 12, 1, 7, 4)),
            "12/01/26 07:04"
        );
    }

    #[test]
    fn the_longest_date_tells_how_wide_a_column_of_them_is() {
        assert_eq!(Format::default().longest(), "Dec 28, 2028".len());
        assert_eq!(
            format(Style::Short, true, Hours::Twelve).longest(),
            "Dec 28, 2028 10:28 PM".len()
        );
        assert_eq!(
            format(Style::Iso, true, Hours::TwentyFour).longest(),
            "2028-12-28 22:28".len()
        );
    }

    #[test]
    fn the_choice_round_trips_and_a_new_file_is_the_default() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/dates.txt");
        assert_eq!(load_from(&path).unwrap(), None);

        for style in Style::ALL {
            for hours in Hours::ALL {
                for time in [false, true] {
                    let chosen = format(style, time, hours);
                    save_to(&path, chosen).unwrap();
                    assert_eq!(load_from(&path).unwrap(), Some(chosen));
                }
            }
        }
    }

    #[test]
    fn unknown_lines_are_passed_over_and_unknown_choices_are_not() {
        assert_eq!(parse(&format!("{HEADER}\n")).unwrap(), Format::default());
        assert_eq!(
            parse(&format!("{HEADER}\nlater=thing\nhours=24\n")).unwrap(),
            format(Style::Short, false, Hours::TwentyFour)
        );
        assert!(parse(&format!("{HEADER}\nstyle=long\n")).is_err());
        assert!(parse(&format!("{HEADER}\ntime=yes\n")).is_err());
        assert!(parse("618player-dates-v9\nstyle=iso\n").is_err());
    }
}
