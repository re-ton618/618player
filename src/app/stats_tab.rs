//! What the Stats tab shows: the period chosen, the stats of it the
//! library worked out last, and what came of exporting the history.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::NaiveDate;

use super::asking::Asking;
use crate::library::{Period, Report};

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    period: Period,
    report: Option<Arc<Report>>,
    /// How it stands with the stats of a period asked for on a day: they
    /// are behind once something was heard or the library changed.
    pub(super) asking: Asking<(Period, NaiveDate)>,
    /// The day the stats shown were asked on: their period ends on it.
    day: Option<NaiveDate>,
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
        self.asking.again();
    }

    /// What was listened to, or what is known of it, changed.
    pub(super) fn stale(&mut self) {
        self.asking.stale();
    }

    /// The period to work the stats of out now, if they are not shown
    /// as they are `today`, none are on their way and the library did not
    /// just fail at them: a period ends on the day it was asked on, and is
    /// another the day after.
    pub(super) fn ask(&mut self, today: NaiveDate) -> Option<Period> {
        let shown = self.report().is_some() && self.day == Some(today);
        self.asking.ask((self.period, today), shown).then_some(self.period)
    }

    /// The library's stats came back: those waited for, or those it had
    /// not failed at after all.
    pub(super) fn answered(&mut self, report: Box<Report>) {
        self.day = self.asking.answered().map(|(_, day)| day);
        self.report = Some(Arc::from(report));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{tabs, update, Effect, Message, Model};
    use crate::library::{LibraryCommand, LibraryEvent};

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

    #[test]
    fn stats_the_library_failed_at_are_not_waited_for_nor_asked_for_again_until_it_changes() {
        let mut app = Model::default();
        let asked = |effects: Vec<Effect>| -> Vec<Period> {
            effects
                .into_iter()
                .filter_map(|effect| match effect {
                    Effect::Library(LibraryCommand::Stats(period)) => Some(period),
                    _ => None,
                })
                .collect()
        };
        let open = || Message::Tabs(tabs::Message::Open(tabs::Kind::Stats));
        let failed = || Message::LibraryEvent(LibraryEvent::Failed("disk I/O error".to_owned()));
        assert_eq!(asked(update(&mut app, open())), [Period::Week]);

        // Not asked again by itself, whatever is dispatched.
        assert!(asked(update(&mut app, failed())).is_empty());
        assert!(asked(update(&mut app, Message::PromptCancelled)).is_empty());
        assert!(asked(update(&mut app, failed())).is_empty());
        // The library changed: asked again, once.
        let complete = Message::LibraryEvent(LibraryEvent::Complete);
        assert_eq!(asked(update(&mut app, complete)), [Period::Week]);
        assert!(asked(update(&mut app, Message::PromptCancelled)).is_empty());

        // It fails again; the user chooses a period, and that is asked.
        let _ = update(&mut app, failed());
        let chosen = update(&mut app, Message::StatsPeriodChosen(Period::Month));
        assert_eq!(asked(chosen), [Period::Month]);
        // And again; hidden and shown again, the tab asks again.
        let _ = update(&mut app, failed());
        let close = Message::Tabs(tabs::Message::Close(tabs::Kind::Stats));
        assert!(asked(update(&mut app, close)).is_empty());
        assert_eq!(asked(update(&mut app, open())), [Period::Month]);

        // What failed was something else: the stats come, and are taken
        // as those of the day they were asked on.
        let _ = update(&mut app, failed());
        let answer = Message::LibraryEvent(LibraryEvent::Stats(of(Period::Month)));
        assert!(asked(update(&mut app, answer)).is_empty());
        assert!(app.stats.report().is_some());
        assert!(asked(update(&mut app, Message::PromptCancelled)).is_empty());
    }

    #[test]
    fn stats_the_library_failed_at_are_asked_for_again_the_day_after() {
        let today = NaiveDate::from_ymd_opt(2024, 6, 15).unwrap();
        let tomorrow = today.succ_opt().unwrap();
        let mut stats = State::default();
        assert_eq!(stats.ask(today), Some(Period::Week));
        stats.answered(of(Period::Week));
        stats.stale();
        assert_eq!(stats.ask(today), Some(Period::Week));
        stats.asking.failed();
        assert_eq!(stats.ask(today), None);
        // The week shown ends a day early now: asked for, once, and not
        // again that day if the library fails at it too.
        assert_eq!(stats.ask(tomorrow), Some(Period::Week));
        stats.asking.failed();
        assert_eq!(stats.ask(tomorrow), None);
        // An answer leaves nothing of the failure behind.
        stats.stale();
        assert_eq!(stats.ask(tomorrow), Some(Period::Week));
        stats.answered(of(Period::Week));
        assert_eq!(stats.ask(tomorrow), None);
        assert_eq!(stats.ask(tomorrow.succ_opt().unwrap()), Some(Period::Week));
    }
}
