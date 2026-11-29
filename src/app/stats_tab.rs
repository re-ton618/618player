//! What the Stats tab shows: the period chosen, the stats of it the
//! library worked out last, and what came of exporting the history.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::NaiveDate;

use crate::library::{Period, Report};

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    period: Period,
    report: Option<Arc<Report>>,
    /// The period whose stats were asked for and are not back yet, and
    /// the day they were asked on.
    asked: Option<(Period, NaiveDate)>,
    /// The day the stats shown were asked on: their period ends on it.
    day: Option<NaiveDate>,
    /// Something was heard, or the library changed, since the stats shown
    /// were worked out.
    stale: bool,
    /// Where the history was last exported to, or why it was not.
    pub(super) exported: Option<Result<PathBuf, String>>,
}

impl State {
    pub(super) fn period(&self) -> Period {
        self.period
    }

    /// The stats of the period chosen; none until they are first back.
    pub(super) fn report(&self) -> Option<&Arc<Report>> {
        self.report
            .as_ref()
            .filter(|report| report.period == self.period)
    }

    pub(super) fn choose(&mut self, period: Period) {
        self.period = period;
    }

    /// What was listened to, or what is known of it, changed.
    pub(super) fn stale(&mut self) {
        self.stale = true;
    }

    /// The period to work the stats of out now, if they are not shown
    /// as they are `today` and none are on their way: a period ends on the
    /// day it was asked on, and is another the day after.
    pub(super) fn ask(&mut self, today: NaiveDate) -> Option<Period> {
        let shown = self.report().is_some() && !self.stale && self.day == Some(today);
        if self.asked.is_some() || shown {
            return None;
        }
        self.asked = Some((self.period, today));
        self.stale = false;
        Some(self.period)
    }

    /// The library's stats came back.
    pub(super) fn answered(&mut self, report: Box<Report>) {
        self.day = self.asked.take().map(|(_, day)| day);
        self.report = Some(Arc::from(report));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(period: Period) -> Box<Report> {
        Box::new(Report {
            period,
            ..Report::default()
        })
    }

    #[test]
    fn stats_are_asked_once_at_a_time_and_again_when_stale_or_chosen() {
        let today = NaiveDate::from_ymd_opt(2024, 6, 15).unwrap();
        let mut stats = State::default();
        assert_eq!(stats.ask(today), Some(Period::Week));
        assert_eq!(stats.ask(today), None);
        stats.answered(of(Period::Week));
        assert!(stats.report().is_some());
        assert_eq!(stats.ask(today), None);

        stats.stale();
        assert_eq!(stats.ask(today), Some(Period::Week));
        // Chosen while the week is on its way: the year is asked after it.
        stats.choose(Period::Year);
        assert_eq!(stats.ask(today), None);
        stats.answered(of(Period::Week));
        assert!(stats.report().is_none());
        assert_eq!(stats.ask(today), Some(Period::Year));
        stats.answered(of(Period::Year));
        assert_eq!(
            stats.report().map(|report| report.period),
            Some(Period::Year)
        );

        // The day after, the year ends a day later: asked again, once.
        let tomorrow = today.succ_opt().unwrap();
        assert_eq!(stats.ask(tomorrow), Some(Period::Year));
        stats.answered(of(Period::Year));
        assert_eq!(stats.ask(tomorrow), None);
    }
}
