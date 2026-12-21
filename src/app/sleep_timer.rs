//! The sleep timer: the user says when the music is to stop, in so many
//! minutes or at a time on the clock, and whether the app closes then. It
//! is the app's, not its tab's: it runs whether the Sleep Timer tab is open
//! or not, and closing the tab leaves it armed.
//!
//! The time it is due is a moment of the wall clock, and each tick asks
//! the clock how far that is ([`update`]): nothing is counted. A computer
//! that slept through it finds it due at the first tick after it wakes,
//! and it is done then, late, with no fade: what was asked for is silence
//! from then on, and a player that woke up playing would be the opposite.
//!
//! Over its last seconds what sounds fades out ([`FADE_MS`]): the engine is
//! given lower and lower volumes, the user's own volume stays what it is in
//! the model and in the session, and the engine has it back once it is
//! paused. Pausing is the playback bar's own pause, so in a room it does
//! what that does: a guest stops listening here, alone, and a host pauses
//! its room. Closing is the window's closing, after the pause.
//!
//! A timer is not kept from launch to launch. The user who closes the app
//! has already had the silence asked for, and a timer found armed at the
//! next launch, hours or days later, would stop music nobody remembers
//! having set it for.
//!
//! The ticks come from a thread of the timer's own ([`Ticker`]), as what
//! the engine tells does, so they come while the window is not drawn too.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use chrono::offset::LocalResult;
use chrono::{DateTime, Local, NaiveTime, TimeZone, Timelike};
use nsh_core::prelude::*;
use tokio::sync::mpsc::unbounded_channel;

use super::dates::Hours;
use super::store::Store;
use super::{Effect, Model, room};
use crate::audio;

/// How long what sounds takes to fade out before the timer is due, or the
/// whole of a timer shorter than that.
const FADE_MS: i64 = 8_000;
/// How often a waiting timer looks at the clock, and a fading one.
const WAITING_PERIOD: Duration = Duration::from_secs(1);
const FADING_PERIOD: Duration = Duration::from_millis(100);
/// The longest a timer of so many minutes is: a day.
pub(super) const MOST_MINUTES: u32 = 24 * 60;
/// The longest the clock skips at once (a zone moving its clocks forward),
/// in minutes: how far a time that does not exist that day is looked past.
const LONGEST_GAP_MINUTES: u32 = 180;

/// What a timer does when it is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Action {
    /// What sounds is paused.
    #[default]
    Pause,
    /// It is paused, and the app closes as its window's close button has it.
    Close,
}

/// When a timer is to be due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum When {
    /// This many minutes from now.
    In(u32),
    /// The next time the clock on the wall here says this hour and minute:
    /// today, or tomorrow when it already has today.
    At { hour: u32, minute: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Message {
    /// The user set a timer, which takes the place of one that is armed.
    Set(When),
    /// The user chose what a timer does: the armed one too.
    ActionChosen(Action),
    CancelPressed,
    /// The ticker's word that it is time to look at the clock.
    Tick,
}

/// How often the timer wants to look at the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pace {
    /// Not at all: none is armed.
    Idle,
    Waiting,
    /// It fades what sounds.
    Fading,
}

impl Pace {
    const fn period(self) -> Option<Duration> {
        match self {
            Self::Idle => None,
            Self::Waiting => Some(WAITING_PERIOD),
            Self::Fading => Some(FADING_PERIOD),
        }
    }
}

/// An armed timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Armed {
    /// When it is due, in milliseconds since 1970 (UTC).
    due_ms: i64,
    /// How long before that the fade starts: [`FADE_MS`], or all of a
    /// timer set for sooner.
    fade_ms: i64,
    /// The fade is under way or a tick away: the clock is looked at
    /// more often.
    fading: bool,
}

/// What the fade has the engine sound at in place of the user's volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Faded {
    /// The user's volume it was lowered from.
    from: u8,
    /// The volume the engine was last given.
    given: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct State {
    armed: Option<Armed>,
    action: Action,
    /// What the fade has lowered, while it has.
    faded: Option<Faded>,
}

impl State {
    pub(super) const fn is_armed(&self) -> bool {
        self.armed.is_some()
    }

    /// How often the timer wants to look at the clock.
    const fn pace(&self) -> Pace {
        match self.armed {
            None => Pace::Idle,
            Some(Armed { fading: false, .. }) => Pace::Waiting,
            Some(Armed { fading: true, .. }) => Pace::Fading,
        }
    }

    pub(super) const fn action(&self) -> Action {
        self.action
    }

    /// The engine gets the user's volume back, if the fade took it.
    fn restore(&mut self, volume: u8) -> Option<Effect> {
        self.faded
            .take()
            .map(|_| Effect::Player(audio::Command::Volume(volume)))
    }
}

/// The update of the timer's part of the model.
pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let now_ms = (model.clock)().utc_ms;
    let volume = model.playback.volume();
    match message {
        Message::Set(when) => {
            let due_ms = match when {
                When::In(minutes) => {
                    Some(now_ms + i64::from(minutes.clamp(1, MOST_MINUTES)) * 60_000)
                }
                When::At { hour, minute } => next_at(&Local, now_ms, hour, minute),
            };
            let Some(due_ms) = due_ms else {
                return Vec::new();
            };
            model.sleep_timer.armed = Some(Armed {
                due_ms,
                fade_ms: FADE_MS.min(due_ms - now_ms),
                fading: false,
            });
            // One that was fading starts over, at the user's volume.
            let mut effects: Vec<Effect> = model.sleep_timer.restore(volume).into_iter().collect();
            effects.extend(look(model, now_ms));
            effects
        }
        Message::ActionChosen(action) => {
            model.sleep_timer.action = action;
            Vec::new()
        }
        Message::CancelPressed => {
            model.sleep_timer.armed = None;
            model.sleep_timer.restore(volume).into_iter().collect()
        }
        Message::Tick => look(model, now_ms),
    }
}

/// Looks at the clock: the armed timer waits, fades what sounds, or is due.
fn look(model: &mut Model, now_ms: i64) -> Vec<Effect> {
    let Some(armed) = model.sleep_timer.armed else {
        return Vec::new();
    };
    let left_ms = armed.due_ms - now_ms;
    let volume = model.playback.volume();
    if left_ms <= 0 {
        model.sleep_timer.armed = None;
        // The bar's own pause, and only of what sounds: pressed on a
        // silent player it would start it.
        let mut effects = if room::sounding(model) {
            model.handle(super::Message::PlayPausePressed)
        } else {
            Vec::new()
        };
        effects.extend(model.sleep_timer.restore(volume));
        if model.sleep_timer.action == Action::Close {
            effects.push(Effect::Quit);
        }
        return effects;
    }
    // A tick early, so the first step of the fade is not a late one.
    let fading = left_ms <= armed.fade_ms + WAITING_PERIOD.as_millis() as i64;
    model.sleep_timer.armed = Some(Armed { fading, ..armed });
    if left_ms >= armed.fade_ms || !room::sounding(model) {
        return Vec::new();
    }
    // From the user's volume as it is now: one changed meanwhile was
    // given to the engine whole, and is lowered again.
    let faded = Faded {
        from: volume,
        given: faded_volume(volume, left_ms, armed.fade_ms),
    };
    if model.sleep_timer.faded == Some(faded) {
        return Vec::new();
    }
    model.sleep_timer.faded = Some(faded);
    vec![Effect::Player(audio::Command::Volume(faded.given))]
}

/// The volume `left_ms` before a timer is due, of a fade `fade_ms` long
/// from `volume` down to nothing.
fn faded_volume(volume: u8, left_ms: i64, fade_ms: i64) -> u8 {
    if fade_ms <= 0 {
        return 0;
    }
    let left = left_ms.clamp(0, fade_ms);
    // At most `volume`, which is a u8.
    ((i64::from(volume) * left + fade_ms / 2) / fade_ms) as u8
}

/// The next moment after `now_ms` at which the clock on the wall in `zone`
/// says `hour`:`minute`, in milliseconds since 1970: today's, or
/// tomorrow's when today's has passed. The day after is the next day of
/// the calendar, not 24 hours on, so it holds on a day the clocks change.
/// A time the clock says twice that day (clocks going back) is the first
/// of the two still to come; a time it skips (clocks going forward) is the
/// moment it skips to. None for a time no clock says.
fn next_at<Tz: TimeZone>(zone: &Tz, now_ms: i64, hour: u32, minute: u32) -> Option<i64> {
    let time = NaiveTime::from_hms_opt(hour, minute, 0)?;
    let now = zone.timestamp_millis_opt(now_ms).single()?;
    let today = now.date_naive();
    [Some(today), today.succ_opt()]
        .into_iter()
        .flatten()
        .find_map(|day| {
            let said = day.and_time(time);
            (0..=LONGEST_GAP_MINUTES).find_map(|skipped| {
                let wall = said + chrono::Duration::minutes(i64::from(skipped));
                let (first, second) = match zone.from_local_datetime(&wall) {
                    LocalResult::None => return None,
                    LocalResult::Single(only) => (only, None),
                    LocalResult::Ambiguous(first, second) => (first, Some(second)),
                };
                // The clock says it, whether or not it has passed: looking
                // further would find the minutes after it.
                Some(
                    [Some(first), second]
                        .into_iter()
                        .flatten()
                        .find(|at| *at > now),
                )
            })?
        })
        .map(|at: DateTime<Tz>| at.timestamp_millis())
}

/// The hour and minute `typed` names: "23:30", "7:05", "2330", and on the
/// 12-hour clock "11:30 pm", "11pm", "7 AM".
pub(super) fn parse_time(typed: &str) -> Option<(u32, u32)> {
    let typed = typed.trim().to_ascii_lowercase();
    let (clock, half) = match typed.strip_suffix('m') {
        Some(rest) if rest.ends_with('a') => (&rest[..rest.len() - 1], Some(false)),
        Some(rest) if rest.ends_with('p') => (&rest[..rest.len() - 1], Some(true)),
        Some(_) => return None,
        None => (typed.as_str(), None),
    };
    let clock = clock.trim();
    let digits = |part: &str| -> Option<u32> {
        let plain = !part.is_empty() && part.len() <= 2 && part.bytes().all(|b| b.is_ascii_digit());
        plain.then(|| part.parse().ok()).flatten()
    };
    let (hour, minute) = match clock.split_once([':', '.']) {
        Some((hour, minute)) if minute.len() == 2 => (digits(hour)?, digits(minute)?),
        Some(_) => return None,
        // "2330", "730"; or the hour alone, which only "7 pm" may be.
        None if clock.len() >= 3 && clock.len() <= 4 && clock.is_ascii() => {
            let (hour, minute) = clock.split_at(clock.len() - 2);
            (digits(hour)?, digits(minute)?)
        }
        None if half.is_some() => (digits(clock)?, 0),
        None => return None,
    };
    let hour = match half {
        None => hour,
        Some(_) if !(1..=12).contains(&hour) => return None,
        Some(afternoon) => hour % 12 + if afternoon { 12 } else { 0 },
    };
    (hour < 24 && minute < 60).then_some((hour, minute))
}

/// The minutes `typed` names, when a timer may be that long.
pub(super) fn parse_minutes(typed: &str) -> Option<u32> {
    let typed = typed.trim();
    let plain = !typed.is_empty() && typed.len() <= 4 && typed.bytes().all(|b| b.is_ascii_digit());
    let minutes: u32 = plain.then(|| typed.parse().ok()).flatten()?;
    (1..=MOST_MINUTES).contains(&minutes).then_some(minutes)
}

/// What the tab and the bar's sign say of the armed timer is made of: it
/// changes once a minute, once a second in the last, and the sentence is
/// written from it only then ([`Status::says`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Status {
    /// When it is due, in milliseconds since 1970 (UTC).
    due_ms: i64,
    action: Action,
    hours: Hours,
    /// How long is left as it is said ([`said_seconds`]).
    left_s: u64,
}

/// The armed timer's [`Status`] now; None when none is armed.
pub(super) fn status(model: &Model) -> Option<Status> {
    let armed = model.sleep_timer.armed?;
    Some(Status {
        due_ms: armed.due_ms,
        action: model.sleep_timer.action,
        hours: model.dates.hours,
        left_s: said_seconds(armed.due_ms - (model.clock)().utc_ms),
    })
}

impl Status {
    /// What the armed timer is going to do and when: "Pausing at 23:30 (in
    /// 42 minutes)". None for a due time no clock here says.
    pub(super) fn says(self) -> Option<String> {
        let due = Local.timestamp_millis_opt(self.due_ms).single()?;
        Some(says(self.action, due.time(), self.hours, self.left_s))
    }
}

/// How long `left_ms` is in whole seconds, as it is said: seconds under a
/// minute, else minutes, a started one counted whole.
fn said_seconds(left_ms: i64) -> u64 {
    let seconds = u64::try_from(left_ms).unwrap_or(0).div_ceil(1000);
    if seconds < 60 {
        seconds
    } else {
        seconds.div_ceil(60) * 60
    }
}

fn says(action: Action, due: NaiveTime, hours: Hours, left_s: u64) -> String {
    let doing = match action {
        Action::Pause => "Pausing",
        Action::Close => "Pausing and closing",
    };
    let minute = due.minute();
    let at = match hours {
        Hours::Twelve => {
            let (afternoon, hour) = due.hour12();
            let half = if afternoon { "PM" } else { "AM" };
            format!("{hour}:{minute:02} {half}")
        }
        Hours::TwentyFour => format!("{:02}:{minute:02}", due.hour()),
    };
    format!("{doing} at {at} (in {})", left(left_s))
}

/// How long `seconds` is, in words: seconds under a minute, else minutes
/// under their hours.
fn left(seconds: u64) -> String {
    let count = |many: u64, one: &str| {
        let plural = if many == 1 { "" } else { "s" };
        format!("{many} {one}{plural}")
    };
    if seconds < 60 {
        return count(seconds, "second");
    }
    let minutes = seconds / 60;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => count(minutes, "minute"),
        (hours, 0) => count(hours, "hour"),
        (hours, minutes) => format!("{} {}", count(hours, "hour"), count(minutes, "minute")),
    }
}

/// What tells the timer to look at the clock, from a thread of its own: at
/// the pace it is set, and not at all while that is [`Pace::Idle`], where
/// the thread waits to be told otherwise.
struct Ticker {
    pace: Arc<(Mutex<Pace>, Condvar)>,
}

impl Ticker {
    /// `emit` is called for each tick, until it tells there is nobody left
    /// to hear one.
    fn spawn(emit: impl Fn() -> bool + Send + 'static) -> Self {
        let pace = Arc::new((Mutex::new(Pace::Idle), Condvar::new()));
        let shared = pace.clone();
        let run = move || {
            let (pace, changed) = &*shared;
            let mut now = pace.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                let Some(period) = now.period() else {
                    now = changed.wait(now).unwrap_or_else(PoisonError::into_inner);
                    continue;
                };
                let (held, waited) = changed
                    .wait_timeout(now, period)
                    .unwrap_or_else(PoisonError::into_inner);
                now = held;
                // A pace that changed meanwhile starts its own wait.
                if waited.timed_out() && now.period() == Some(period) && !emit() {
                    return;
                }
            }
        };
        if let Err(error) = std::thread::Builder::new()
            .name("sleep-timer".to_owned())
            .spawn(run)
        {
            eprintln!("Sleep timer thread failed to start: {error}");
        }
        Self { pace }
    }

    fn set(&self, pace: Pace) {
        let (held, changed) = &*self.pace;
        *held.lock().unwrap_or_else(PoisonError::into_inner) = pace;
        changed.notify_all();
    }
}

/// Has the timer of `store`'s model told to look at the clock, at the pace
/// it asks for. The ticker's thread is started with the first timer set.
pub(super) fn bind(store: Store) {
    let pace = store.select(|model| model.sleep_timer.pace());
    let (ticks, mut ticked) = unbounded_channel();
    spawn(async move {
        while ticked.recv().await.is_some() {
            // Ticks a busy UI let pile up are one look at the clock.
            while ticked.try_recv().is_ok() {}
            store.dispatch(super::Message::SleepTimer(Message::Tick));
        }
    });
    let ticker: std::cell::OnceCell<Ticker> = std::cell::OnceCell::new();
    effect(move || {
        let pace = pace.get();
        if pace == Pace::Idle && ticker.get().is_none() {
            return;
        }
        let ticks = ticks.clone();
        ticker
            .get_or_init(|| Ticker::spawn(move || ticks.send(()).is_ok()))
            .set(pace);
    });
}

/// Closes the app as its window's close button does: what closing saves
/// is saved first (the session, the queue, what was listened to), and a
/// room is left. Where the app has no window of its own to close (a
/// phone), nothing closes; the tab does not offer it there.
pub(super) fn quit(store: Store) {
    // Once the update that asked is carried out whole: what it saves is
    // then written before what closing does, which is the last word.
    spawn(async move {
        store.closing();
        nsh_core::element::desktop::quit();
    });
}

#[cfg(test)]
mod tests {
    use chrono::{FixedOffset, NaiveDate, NaiveDateTime};

    use super::*;

    /// A zone whose clocks change once: `before` until `change` (UTC), and
    /// `after` from then on.
    #[derive(Debug, Clone, Copy)]
    struct Changing {
        change: NaiveDateTime,
        before: FixedOffset,
        after: FixedOffset,
    }

    impl TimeZone for Changing {
        type Offset = FixedOffset;

        fn from_offset(_: &FixedOffset) -> Self {
            unreachable!("no test makes a zone of an offset")
        }

        fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<FixedOffset> {
            self.offset_from_local_datetime(&local.and_time(NaiveTime::MIN))
        }

        fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<FixedOffset> {
            // The offsets under which the clock says `local`, the earlier
            // moment first.
            let holds = |offset: FixedOffset| {
                let utc = *local - offset;
                (self.offset_from_utc_datetime(&utc) == offset).then_some(offset)
            };
            match (holds(self.before), holds(self.after)) {
                (None, None) => LocalResult::None,
                (Some(only), None) | (None, Some(only)) => LocalResult::Single(only),
                (Some(first), Some(second)) => LocalResult::Ambiguous(first, second),
            }
        }

        fn offset_from_utc_date(&self, utc: &NaiveDate) -> FixedOffset {
            self.offset_from_utc_datetime(&utc.and_time(NaiveTime::MIN))
        }

        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
            if *utc < self.change {
                self.before
            } else {
                self.after
            }
        }
    }

    fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(year, month, day)
            .and_then(|day| day.and_hms_opt(hour, minute, 0))
            .unwrap()
    }

    fn ms(moment: NaiveDateTime) -> i64 {
        moment.and_utc().timestamp_millis()
    }

    fn hours(east: i32) -> FixedOffset {
        FixedOffset::east_opt(east * 3600).unwrap()
    }

    /// Central Europe in 2026: clocks go forward at 01:00 UTC on March 29
    /// (02:00 becomes 03:00) and back at 01:00 UTC on October 25 (03:00
    /// becomes 02:00).
    fn spring() -> Changing {
        Changing {
            change: utc(2026, 3, 29, 1, 0),
            before: hours(1),
            after: hours(2),
        }
    }

    fn autumn() -> Changing {
        Changing {
            change: utc(2026, 10, 25, 1, 0),
            before: hours(2),
            after: hours(1),
        }
    }

    thread_local! {
        /// What the clock of a test's model says: milliseconds since 1970.
        static NOW_MS: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    }

    /// 21:00 UTC on December 20, 2026.
    const START_MS: i64 = 1_797_800_400_000;

    /// A model with three tracks whose clock is the test's, at [`START_MS`].
    fn app() -> Model {
        let track = |id: i64| {
            let path = std::path::PathBuf::from(format!("/music/album/{id}.flac"));
            crate::library::test_track(id, path, Some("album"))
        };
        let mut app = Model::default();
        let _ = app.set_tracks((1..=3).map(track).collect());
        app.clock = || crate::library::Moment {
            utc_ms: NOW_MS.get(),
            offset_min: 0,
        };
        NOW_MS.set(START_MS);
        app
    }

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        super::super::update(app, super::super::Message::SleepTimer(message))
    }

    /// The tick `ms` after the test's start.
    fn tick_at(app: &mut Model, ms: i64) -> Vec<Effect> {
        NOW_MS.set(START_MS + ms);
        send(app, Message::Tick)
    }

    /// What `effects` ask of the player.
    fn commands(effects: &[Effect]) -> Vec<&audio::Command> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Player(command) => Some(command),
                _ => None,
            })
            .collect()
    }

    fn playing(app: &Model) -> bool {
        app.playback.transport() == super::super::playback::Transport::Playing
    }

    const PLAY_PAUSE: super::super::Message = super::super::Message::PlayPausePressed;

    /// What the tab and the bar's sign say of `app`'s timer.
    fn sentence(app: &Model) -> Option<String> {
        status(app).and_then(Status::says)
    }

    #[test]
    fn a_timer_fades_what_plays_out_then_pauses_it_and_gives_the_volume_back() {
        let mut app = app();
        let _ = super::super::update(&mut app, super::super::Message::VolumeChanged(80));
        let _ = super::super::update(&mut app, PLAY_PAUSE);
        assert!(playing(&app));

        assert!(send(&mut app, Message::Set(When::In(10))).is_empty());
        assert_eq!(app.sleep_timer.pace(), Pace::Waiting);
        // The time it says is the clock's where the test runs.
        let said = sentence(&app).unwrap();
        assert!(
            said.starts_with("Pausing at ") && said.ends_with(" (in 10 minutes)"),
            "{said}"
        );
        // It waits: the volume is the user's.
        assert!(tick_at(&mut app, 300_000).is_empty());
        assert!(tick_at(&mut app, 590_000).is_empty());
        assert_eq!(app.sleep_timer.pace(), Pace::Waiting);
        // A tick before the fade, the ticks come faster.
        assert!(tick_at(&mut app, 591_500).is_empty());
        assert_eq!(app.sleep_timer.pace(), Pace::Fading);

        // The last eight seconds: lower and lower, a volume told once.
        let effects = tick_at(&mut app, 596_000);
        assert_eq!(commands(&effects), [&audio::Command::Volume(40)]);
        assert!(tick_at(&mut app, 596_000).is_empty());
        let effects = tick_at(&mut app, 599_000);
        assert_eq!(commands(&effects), [&audio::Command::Volume(10)]);
        // The user's own volume is what it was: nothing of the fade is
        // saved with the session.
        assert_eq!(app.playback.volume(), 80);
        assert!(
            effects
                .iter()
                .all(|effect| matches!(effect, Effect::Player(_)))
        );

        // Due: paused, and the engine has the user's volume back.
        let effects = tick_at(&mut app, 600_000);
        assert_eq!(
            commands(&effects),
            [&audio::Command::Pause, &audio::Command::Volume(80)]
        );
        assert!(!effects.contains(&Effect::Quit));
        assert!(!playing(&app));
        assert!(!app.sleep_timer.is_armed());
        assert_eq!(app.sleep_timer.pace(), Pace::Idle);
        assert_eq!(status(&app), None);
        // It is done with: a later tick does nothing.
        assert!(tick_at(&mut app, 601_000).is_empty());
    }

    #[test]
    fn a_timer_slept_through_is_done_at_the_first_tick_after_with_no_fade() {
        let mut app = app();
        let _ = super::super::update(&mut app, PLAY_PAUSE);
        let _ = send(&mut app, Message::Set(When::In(30)));
        assert!(tick_at(&mut app, 60_000).is_empty());
        // The computer slept for five hours: the timer was due long ago.
        let effects = tick_at(&mut app, 5 * 3_600_000);
        assert_eq!(commands(&effects), [&audio::Command::Pause]);
        assert!(!playing(&app));
        assert!(!app.sleep_timer.is_armed());
    }

    #[test]
    fn a_timer_starts_nothing_that_is_silent() {
        // Paused by the user before it is due: it stays paused.
        let mut app = app();
        let _ = super::super::update(&mut app, PLAY_PAUSE);
        let _ = send(&mut app, Message::Set(When::In(1)));
        let _ = super::super::update(&mut app, PLAY_PAUSE);
        assert!(tick_at(&mut app, 58_000).is_empty());
        assert!(commands(&tick_at(&mut app, 60_000)).is_empty());
        assert!(!playing(&app));
        assert!(!app.sleep_timer.is_armed());

        // Nothing was ever played: nothing is loaded.
        let mut app = self::app();
        let _ = send(&mut app, Message::Set(When::In(1)));
        assert!(commands(&tick_at(&mut app, 60_000)).is_empty());
        assert_eq!(
            app.playback.transport(),
            super::super::playback::Transport::Stopped
        );
    }

    #[test]
    fn a_new_timer_takes_the_place_of_the_old_and_a_cancelled_one_is_gone() {
        let mut app = app();
        let _ = super::super::update(&mut app, PLAY_PAUSE);
        let _ = send(&mut app, Message::Set(When::In(1)));
        // Half faded, a new one is set: the volume is back, and the old
        // one's time passes with nothing done.
        let effects = tick_at(&mut app, 56_000);
        assert_eq!(commands(&effects), [&audio::Command::Volume(50)]);
        let effects = send(&mut app, Message::Set(When::In(15)));
        assert_eq!(commands(&effects), [&audio::Command::Volume(100)]);
        assert_eq!(app.sleep_timer.pace(), Pace::Waiting);
        assert!(tick_at(&mut app, 60_000).is_empty());
        assert!(playing(&app));
        assert!(sentence(&app).unwrap().ends_with("(in 15 minutes)"));

        // Cancelled while it fades: the volume is back, and nothing stops.
        let effects = tick_at(&mut app, 56_000 + 15 * 60_000 - 2_000);
        assert_eq!(commands(&effects), [&audio::Command::Volume(25)]);
        let effects = send(&mut app, Message::CancelPressed);
        assert_eq!(commands(&effects), [&audio::Command::Volume(100)]);
        assert_eq!(app.sleep_timer.pace(), Pace::Idle);
        assert!(tick_at(&mut app, 3_600_000).is_empty());
        assert!(playing(&app));
        // Cancelling none is nothing.
        assert!(send(&mut app, Message::CancelPressed).is_empty());
    }

    #[test]
    fn a_volume_changed_while_it_fades_is_faded_from_and_given_back() {
        let mut app = app();
        let _ = super::super::update(&mut app, PLAY_PAUSE);
        let _ = send(&mut app, Message::Set(When::In(1)));
        let _ = tick_at(&mut app, 56_000);
        let _ = super::super::update(&mut app, super::super::Message::VolumeChanged(60));
        // The same moment, the other volume: told again.
        let effects = tick_at(&mut app, 56_000);
        assert_eq!(commands(&effects), [&audio::Command::Volume(30)]);
        let effects = tick_at(&mut app, 60_000);
        assert_eq!(
            commands(&effects),
            [&audio::Command::Pause, &audio::Command::Volume(60)]
        );
    }

    #[test]
    fn a_timer_set_for_a_time_on_the_clock_is_due_then() {
        let mut app = app();
        let _ = super::super::update(&mut app, PLAY_PAUSE);
        // Where the test runs decides what time that is: the next minute
        // on the clock there is at most a minute away, wherever.
        let soon = Local.timestamp_millis_opt(START_MS + 60_000).unwrap();
        let when = When::At {
            hour: soon.hour(),
            minute: soon.minute(),
        };
        let _ = send(&mut app, Message::Set(when));
        let armed = app.sleep_timer.armed.unwrap();
        assert!(
            (1..=60_000).contains(&(armed.due_ms - START_MS)),
            "{armed:?}"
        );
        // A time no clock says arms nothing, and leaves the one armed.
        let wrong = When::At {
            hour: 25,
            minute: 0,
        };
        assert!(send(&mut app, Message::Set(wrong)).is_empty());
        assert_eq!(app.sleep_timer.armed, Some(armed));
    }

    #[test]
    fn a_timer_that_closes_pauses_first_and_closing_saves_the_session() {
        let mut app = app();
        let _ = super::super::update(&mut app, PLAY_PAUSE);
        let _ = send(&mut app, Message::ActionChosen(Action::Close));
        let _ = send(&mut app, Message::Set(When::In(5)));
        let said = sentence(&app).unwrap();
        assert!(
            said.starts_with("Pausing and closing at ") && said.ends_with(" (in 5 minutes)"),
            "{said}"
        );
        // The armed timer's too: chosen again, it only pauses.
        let _ = send(&mut app, Message::ActionChosen(Action::Pause));
        assert!(sentence(&app).unwrap().starts_with("Pausing at"));
        let _ = send(&mut app, Message::ActionChosen(Action::Close));

        let effects = tick_at(&mut app, 300_000);
        let pause = Effect::Player(audio::Command::Pause);
        let paused = effects.iter().position(|effect| *effect == pause);
        let quit = effects.iter().position(|effect| *effect == Effect::Quit);
        assert!(paused.is_some() && paused < quit, "{effects:?}");
        // What the quit then has the store do: the window's closing.
        let effects = super::super::update(&mut app, super::super::Message::Closing);
        assert!(effects.contains(&Effect::SyncLibrary));
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::FlushSession(_)))
        );
    }

    #[test]
    fn a_hosts_timer_pauses_its_room_as_its_pause_cell_does() {
        use crate::platform::room::{Event, Heard, test_invite};

        let linked =
            |heard| super::super::Message::Room(room::Message::Linked(Event { session: 1, heard }));
        let mut app = app();
        let _ = super::super::update(&mut app, PLAY_PAUSE);
        let created = super::super::Message::Room(room::Message::CreatePressed);
        let _ = super::super::update(&mut app, created);
        let _ = super::super::update(&mut app, linked(Heard::Opened(Ok(test_invite()))));
        assert_eq!(app.room.stage(), room::Stage::Hosting);
        let _ = send(&mut app, Message::Set(When::In(1)));

        // The host's pause is its engine's, which is where its guests are
        // told the room's track is: the timer's is that very pause.
        let mut pressed = app.clone();
        let by_hand = super::super::update(&mut pressed, PLAY_PAUSE);
        let effects = tick_at(&mut app, 60_000);
        assert_eq!(commands(&by_hand), [&audio::Command::Pause]);
        assert_eq!(effects, by_hand);
        assert!(!playing(&app));
        assert_eq!(app.room.stage(), room::Stage::Hosting);
    }

    #[test]
    fn a_guests_timer_stops_its_own_listening_and_not_the_room() {
        use crate::audio::{Arriving, Timeline};
        use crate::platform::room::{Entered, Event, Heard, Programme, Song, Timing, test_invite};

        let linked =
            |heard| super::super::Message::Room(room::Message::Linked(Event { session: 1, heard }));
        let told = Heard::Told(Programme {
            playing: Some(Song {
                title: "One".to_owned(),
                artist: "Someone".to_owned(),
                album: String::new(),
                year: None,
            }),
            people: Vec::new(),
        });
        let folder = tempfile::tempdir().unwrap();
        let source = Arriving::create(folder.path().join("1"), 1_000).unwrap();
        let offered = Heard::Offered {
            track: 1,
            source,
            next: false,
        };
        let timed = Heard::Timed(Some(Timing {
            track: 1,
            timeline: Timeline {
                position: Duration::from_secs(30),
                at: std::time::Instant::now(),
                playing: true,
            },
        }));

        let mut app = app();
        let pasted = room::Message::JoinPressed(test_invite().to_string());
        let _ = super::super::update(&mut app, super::super::Message::Room(pasted));
        let _ = super::super::update(&mut app, linked(Heard::Joined(Ok(Entered::test("Studio")))));
        let _ = super::super::update(&mut app, linked(told));
        let _ = super::super::update(&mut app, linked(offered));
        let _ = super::super::update(&mut app, linked(timed));
        assert!(app.room.listening());

        let _ = send(&mut app, Message::Set(When::In(1)));
        // The room's track fades here as a track of the guest's own would.
        let effects = tick_at(&mut app, 56_000);
        assert_eq!(commands(&effects), [&audio::Command::Volume(50)]);

        let mut pressed = app.clone();
        let by_hand = super::super::update(&mut pressed, PLAY_PAUSE);
        assert_eq!(commands(&by_hand), [&audio::Command::Pause]);
        let effects = tick_at(&mut app, 60_000);
        // The guest's own pause, which asks nothing of the room's link,
        // and the volume back.
        assert_eq!(
            commands(&effects),
            [&audio::Command::Pause, &audio::Command::Volume(100)]
        );
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::Room(_)))
        );
        // It no longer listens, and is still in the room, which plays on.
        assert!(!app.room.listening());
        assert!(app.room.tuned());
        assert_eq!(app.room.stage(), pressed.room.stage());
        // Paused here already, the timer does not start it listening again.
        let _ = send(&mut app, Message::Set(When::In(1)));
        assert!(commands(&tick_at(&mut app, 120_000)).is_empty());
        assert!(!app.room.listening());
    }

    #[test]
    fn a_time_still_to_come_is_todays_and_one_that_passed_is_tomorrows() {
        let zone = hours(1);
        // 22:00 here.
        let now = ms(utc(2026, 12, 20, 21, 0));
        assert_eq!(
            next_at(&zone, now, 23, 30),
            Some(ms(utc(2026, 12, 20, 22, 30)))
        );
        // Across midnight: 00:15 is tomorrow's, 2 hours 15 minutes on.
        assert_eq!(
            next_at(&zone, now, 0, 15),
            Some(ms(utc(2026, 12, 20, 23, 15)))
        );
        assert_eq!(
            next_at(&zone, now, 21, 59),
            Some(ms(utc(2026, 12, 21, 20, 59)))
        );
        // The minute it is now has passed: a whole day on.
        assert_eq!(next_at(&zone, now, 22, 0), Some(now + 24 * 3_600_000));
        // The year's last day.
        let now = ms(utc(2026, 12, 31, 22, 30));
        assert_eq!(
            next_at(&zone, now, 0, 5),
            Some(ms(utc(2026, 12, 31, 23, 5)))
        );
        assert_eq!(next_at(&zone, now, 24, 0), None);
        assert_eq!(next_at(&zone, now, 7, 60), None);
    }

    #[test]
    fn tomorrow_is_the_next_day_of_the_calendar_when_the_clocks_change() {
        // 23:00 on the eve of the clocks going forward: 07:00 is 7 hours
        // on, not 8, the night being an hour short.
        let now = ms(utc(2026, 3, 28, 22, 0));
        assert_eq!(next_at(&spring(), now, 7, 0), Some(now + 7 * 3_600_000));
        // And 22:30 tomorrow is 22 and a half hours on, not 23 and a half.
        assert_eq!(next_at(&spring(), now, 22, 30), Some(now + 45 * 1_800_000));
        // 23:00 on the eve of their going back: the night is an hour long.
        let now = ms(utc(2026, 10, 24, 21, 0));
        assert_eq!(next_at(&autumn(), now, 7, 0), Some(now + 9 * 3_600_000));
        assert_eq!(next_at(&autumn(), now, 22, 30), Some(now + 49 * 1_800_000));
    }

    #[test]
    fn a_time_the_clock_skips_is_the_moment_it_skips_to() {
        // 01:30 on the night 02:00 to 03:00 does not exist.
        let now = ms(utc(2026, 3, 29, 0, 30));
        assert_eq!(
            next_at(&spring(), now, 2, 30),
            Some(ms(utc(2026, 3, 29, 1, 0)))
        );
        assert_eq!(
            next_at(&spring(), now, 3, 0),
            Some(ms(utc(2026, 3, 29, 1, 0)))
        );
        assert_eq!(
            next_at(&spring(), now, 3, 10),
            Some(ms(utc(2026, 3, 29, 1, 10)))
        );
        // Past the gap, 02:30 is tomorrow's, which has one.
        let now = ms(utc(2026, 3, 29, 1, 5));
        assert_eq!(
            next_at(&spring(), now, 2, 30),
            Some(ms(utc(2026, 3, 30, 0, 30)))
        );
    }

    #[test]
    fn a_time_the_clock_says_twice_is_the_first_of_them_still_to_come() {
        // 01:30 on the night 02:00 to 03:00 comes twice.
        let now = ms(utc(2026, 10, 24, 23, 30));
        assert_eq!(
            next_at(&autumn(), now, 2, 30),
            Some(ms(utc(2026, 10, 25, 0, 30)))
        );
        // Between the two 02:30s: the second.
        let now = ms(utc(2026, 10, 25, 0, 45));
        assert_eq!(
            next_at(&autumn(), now, 2, 30),
            Some(ms(utc(2026, 10, 25, 1, 30)))
        );
        // After both: tomorrow's.
        let now = ms(utc(2026, 10, 25, 1, 45));
        assert_eq!(
            next_at(&autumn(), now, 2, 30),
            Some(ms(utc(2026, 10, 26, 1, 30)))
        );
    }

    #[test]
    fn a_time_is_read_on_either_clock() {
        assert_eq!(parse_time("23:30"), Some((23, 30)));
        assert_eq!(parse_time(" 7:05 "), Some((7, 5)));
        assert_eq!(parse_time("0:00"), Some((0, 0)));
        assert_eq!(parse_time("2330"), Some((23, 30)));
        assert_eq!(parse_time("730"), Some((7, 30)));
        assert_eq!(parse_time("7.05"), Some((7, 5)));
        assert_eq!(parse_time("11:30 pm"), Some((23, 30)));
        assert_eq!(parse_time("11:30PM"), Some((23, 30)));
        assert_eq!(parse_time("12:10 am"), Some((0, 10)));
        assert_eq!(parse_time("12 pm"), Some((12, 0)));
        assert_eq!(parse_time("7am"), Some((7, 0)));
        for wrong in [
            "", "7", "24:00", "23:60", "13 pm", "0 am", "7:5", "1:234", "abc", "m", "７:05",
        ] {
            assert_eq!(parse_time(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn minutes_are_read_up_to_a_day_of_them() {
        assert_eq!(parse_minutes(" 20 "), Some(20));
        assert_eq!(parse_minutes("1440"), Some(MOST_MINUTES));
        for wrong in ["", "0", "1441", "-5", "1.5", "20m", "99999999999"] {
            assert_eq!(parse_minutes(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn what_a_timer_will_do_is_said_with_when_and_how_long_that_is() {
        let due = NaiveTime::from_hms_opt(23, 30, 0).unwrap();
        let said = says(Action::Pause, due, Hours::TwentyFour, 42 * 60);
        assert_eq!(said, "Pausing at 23:30 (in 42 minutes)");
        let said = says(Action::Close, due, Hours::Twelve, 65 * 60);
        assert_eq!(
            said,
            "Pausing and closing at 11:30 PM (in 1 hour 5 minutes)"
        );
        // A started minute is a whole one; under one, seconds.
        let left = |left_ms| left(said_seconds(left_ms));
        assert_eq!(left(41 * 60_000 + 1), "42 minutes");
        assert_eq!(left(60_000), "1 minute");
        assert_eq!(left(59_001), "1 minute");
        assert_eq!(left(59_000), "59 seconds");
        assert_eq!(left(1), "1 second");
        assert_eq!(left(-5_000), "0 seconds");
        assert_eq!(left(120 * 60_000), "2 hours");
        assert_eq!(left(24 * 3_600_000), "24 hours");
    }

    #[test]
    fn the_fade_goes_from_the_users_volume_to_nothing() {
        assert_eq!(faded_volume(80, 8_000, 8_000), 80);
        assert_eq!(faded_volume(80, 4_000, 8_000), 40);
        assert_eq!(faded_volume(80, 0, 8_000), 0);
        assert_eq!(faded_volume(80, -300, 8_000), 0);
        assert_eq!(faded_volume(100, 9_000, 8_000), 100);
        assert_eq!(faded_volume(80, 1_000, 0), 0);
        let steps: Vec<u8> = (0..=80)
            .rev()
            .map(|step| faded_volume(100, step * 100, 8_000))
            .collect();
        assert!(
            steps
                .windows(2)
                .all(|pair| pair[0] >= pair[1] && pair[0] - pair[1] <= 2)
        );
    }

    #[test]
    fn the_ticker_ticks_at_its_pace_and_rests_while_idle() {
        let (ticks, ticked) = std::sync::mpsc::channel();
        let ticker = Ticker::spawn(move || ticks.send(()).is_ok());
        // Idle: nothing comes.
        assert!(ticked.recv_timeout(Duration::from_millis(300)).is_err());
        ticker.set(Pace::Fading);
        assert!(ticked.recv_timeout(Duration::from_secs(5)).is_ok());
        assert!(ticked.recv_timeout(Duration::from_secs(5)).is_ok());
        ticker.set(Pace::Idle);
        // One that was already on its way may still come.
        let _ = ticked.recv_timeout(Duration::from_millis(300));
        assert!(ticked.recv_timeout(Duration::from_millis(400)).is_err());
    }
}
