//! What VRChat is to be told, and when: no faster than it takes it, and
//! nothing while nothing changes. It knows no clock and no socket: it is
//! told what happened and asked for the next [`Step`].

use std::time::{Duration, Instant};

use super::worlds::World;
use super::{NowPlaying, Player, Remote, avatar, is_local};
use crate::status::Credits;
use crate::status::vrchat::{self as status, LONG_NAME, Long, Moment, Part, Preferences};

/// VRChat mutes who writes to its chatbox more often.
const GAP: Duration = Duration::from_millis(1_500);
/// VRChat takes a text down after 30 seconds: it is told again before.
const REFRESH: Duration = Duration::from_secs(20);
/// How long a new song is announced.
const ANNOUNCED: Duration = Duration::from_secs(5);
/// How soon the system knows that nothing listens at a port of its own.
const ANSWER: Duration = Duration::from_millis(100);
/// How long to wait before looking for VRChat again.
const RETRY: Duration = Duration::from_secs(15);
/// How often the avatar is told the position.
const POSITION: Duration = Duration::from_millis(200);
/// What the avatar set itself it is not told for half a second, in which
/// the app follows: this long after, it is told whatever came of it.
const SETTLED: Duration = Duration::from_millis(600);
/// Playing on drifts by less than this; more is a seek.
const DRIFT_MS: u64 = 2_000;

/// What the thread is to do next.
#[derive(Debug, PartialEq)]
pub(super) enum Step {
    /// The chatbox is to show this.
    Say(String),
    /// It is to show nothing.
    Clear,
    /// It may have passed over that, so soon after a text: once more.
    ClearAgain,
    /// Something is to be sent that shows nothing, to learn whether VRChat
    /// is there.
    Probe,
    /// Whether what was sent came back is known by now.
    Listen,
    /// The app is to be told whether VRChat is there.
    Report(Option<bool>),
    /// The avatar's end could not be started: it is to be tried again.
    Attend,
    /// The avatar is to be told this.
    Tell(avatar::State),
    /// Nothing before this has passed, or before an order comes.
    Sleep(Option<Duration>),
}

struct Song {
    now: NowPlaying,
    /// When it was where `now` says it is.
    at: Instant,
    /// Since when it is; none while it plays.
    paused: Option<Instant>,
    /// It was announced, or is nothing new.
    begun: bool,
    announced_until: Option<Instant>,
}

impl Song {
    fn position_ms(&self, at: Instant) -> u64 {
        let since = if self.now.playing {
            u64::try_from(at.saturating_duration_since(self.at).as_millis()).unwrap_or(u64::MAX)
        } else {
            0
        };
        let position = self.now.position_ms.saturating_add(since);
        self.now.duration_ms.map_or(position, |end| position.min(end))
    }
}

/// Whether the user paused it, and not the host of a room, say, after whom
/// it goes on by itself.
fn paused_by_user(now: &NowPlaying) -> bool {
    !now.playing && !now.waiting
}

/// What the chatbox was made to show.
struct Said {
    /// Empty when there was nothing to say of the song.
    text: String,
    /// When it was last made up, which may have come to the same text.
    at: Instant,
}

/// What VRChat is to be told, and when.
pub(super) struct Chatbox {
    pub(super) preferences: Preferences,
    player: Player,
    song: Option<Song>,
    /// VRChat is in a world of the chatbox club list.
    club: bool,
    /// VRChat left a world while the song was paused, and may have quit: the
    /// song plays once it is known to be there still.
    leaving: bool,
    /// The song plays only while VRChat goes from one world to another.
    carried: bool,
    said: Option<Said>,
    /// When the chatbox was last told anything.
    pub(super) sent: Option<Instant>,
    /// When it is to be cleared once more.
    again_at: Option<Instant>,
    /// It is to be told anew as soon as it may be.
    changed: bool,
    /// How often the text was made up for this song.
    turn: u32,
    /// Whether VRChat is there, as far as is known.
    pub(super) reached: Option<bool>,
    /// That is no old news: something is still sent that tells.
    current: bool,
    /// What the app was told of it.
    pub(super) reported: Option<bool>,
    listen_at: Option<Instant>,
    /// When something was last sent to be listened for.
    asked: Option<Instant>,
    /// While it is not there: when it is looked for again.
    retry_at: Option<Instant>,
    avatar: bool,
    /// When its end is to be started, which failed.
    attend_at: Option<Instant>,
    /// The avatar is to be told of something new.
    pub(super) untold: bool,
    told_at: Option<Instant>,
    /// When what the avatar set itself has [`SETTLED`].
    settles_at: Option<Instant>,
}

impl Chatbox {
    pub(super) fn new(preferences: Preferences, player: Player) -> Self {
        Self {
            preferences,
            player,
            song: None,
            club: false,
            leaving: false,
            carried: false,
            said: None,
            sent: None,
            again_at: None,
            changed: false,
            turn: 0,
            reached: None,
            current: false,
            reported: None,
            listen_at: None,
            asked: None,
            retry_at: None,
            avatar: false,
            attend_at: None,
            untold: false,
            told_at: None,
            settles_at: None,
        }
    }

    /// `now` plays, or is paused, and was where it says it is at `at`.
    pub(super) fn show(&mut self, now: NowPlaying, at: Instant) {
        self.untold = true;
        let last = self.song.take();
        let first = last.is_none();
        let last = last.filter(|last| {
            last.now.title == now.title
                && last.now.artist == now.artist
                && last.now.path == now.path
        });
        let mut song = Song {
            paused: (!now.playing).then_some(at),
            // What was paused before anything was shown is resumed.
            begun: first && !now.playing,
            announced_until: None,
            now,
            at,
        };
        if let Some(mut last) = last {
            let reckoned = last.position_ms(at);
            let drift = reckoned.abs_diff(song.now.position_ms);
            last.now.position_ms = song.now.position_ms;
            self.changed |= last.now != song.now || drift > if song.now.playing { DRIFT_MS } else { 0 };
            // The user paused it: it is not to be paused again.
            self.carried &= !paused_by_user(&song.now) || paused_by_user(&last.now);
            song.paused = song.paused.map(|at| last.paused.unwrap_or(at));
            song.begun = last.begun;
            song.announced_until = last.announced_until;
        } else {
            self.changed = true;
            self.turn = 0;
        }
        if song.now.playing && !song.begun {
            song.begun = true;
            song.announced_until = self.preferences.announce.then(|| at + ANNOUNCED);
        }
        self.song = Some(song);
    }

    /// Nothing plays, and the chatbox was cleared as that was told.
    pub(super) fn stop(&mut self, now: Instant) {
        self.song = None;
        self.leaving = false;
        self.carried = false;
        self.untold = true;
        self.listen_at = None;
        if self.said.take().is_some_and(|said| !said.text.is_empty()) {
            let soon = self.sent.is_some_and(|at| now < at + GAP);
            self.again_at = soon.then(|| now + GAP);
            self.sent = Some(now);
        }
    }

    pub(super) fn tell(&mut self, player: Player) {
        self.changed |= self.player.volume != player.volume && self.preferences.shows(Part::Volume);
        self.untold = true;
        self.player = player;
    }

    /// True when VRChat is to be found elsewhere from now on, where nothing
    /// was told yet.
    pub(super) fn choose(&mut self, preferences: Preferences) -> bool {
        let moved = self.preferences.address != preferences.address;
        if moved {
            // The song goes on, and what the app was told is still to be
            // taken back.
            *self = Self {
                song: self.song.take(),
                turn: self.turn,
                reported: self.reported,
                ..Self::new(preferences, self.player)
            };
        } else {
            self.club &= preferences.quiet_in_clubs;
            self.leaving &= preferences.between_worlds;
            self.carried &= preferences.between_worlds;
            self.preferences = preferences;
        }
        self.changed = true;
        moved
    }

    /// The avatar's end was started, or is wanted and could not be.
    pub(super) fn has_avatar(&mut self, avatar: bool, now: Instant) {
        self.untold |= avatar && !self.avatar;
        self.avatar = avatar;
        self.attend_at = (self.preferences.avatar && !avatar).then(|| now + RETRY);
    }

    /// The avatar set something itself.
    pub(super) fn settle(&mut self, now: Instant) {
        self.settles_at = Some(now + SETTLED);
    }

    fn paused(&self) -> bool {
        self.song.as_ref().is_some_and(|song| paused_by_user(&song.now))
    }

    /// VRChat went from one world to another: what that asks of the player.
    /// It leaves its world as it quits, too: it is first asked whether it is
    /// there.
    pub(super) fn world(&mut self, world: World) -> Option<Remote> {
        match world {
            World::Left => {
                self.leaving = self.preferences.between_worlds && self.paused();
                None
            }
            World::Joined { club } => {
                self.club = club;
                self.leaving = false;
                std::mem::take(&mut self.carried).then_some(Remote::Pause)
            }
        }
    }

    /// VRChat is there, or what was sent last came back: what that asks of
    /// the player.
    pub(super) fn answered(&mut self, there: bool, now: Instant) -> Option<Remote> {
        if there {
            self.untold |= self.reached == Some(false);
            self.retry_at = None;
        } else {
            self.said = None;
            self.again_at = None;
            self.retry_at = Some(now + RETRY);
        }
        self.reached = Some(there);
        self.current = true;
        let left = std::mem::take(&mut self.leaving);
        if there {
            let plays = left && self.paused();
            self.carried |= plays;
            plays.then_some(Remote::Play)
        } else {
            // It quit: no next world is coming.
            std::mem::take(&mut self.carried).then_some(Remote::Pause)
        }
    }

    /// What the avatar is to say.
    pub(super) fn state(&self, now: Instant) -> avatar::State {
        let song = self.song.as_ref();
        let position = song.map_or(0, |song| song.position_ms(now)) as f64;
        avatar::State {
            playing: song.is_some_and(|song| song.now.playing),
            shuffled: self.player.shuffled,
            repeat: self.player.repeat,
            volume: f32::from(self.player.volume) / 100.0,
            position: self
                .duration_ms()
                .map_or(0.0, |duration| (position / duration as f64) as f32),
        }
    }

    pub(super) fn duration_ms(&self) -> Option<u64> {
        self.song.as_ref()?.now.duration_ms.filter(|&duration| duration > 0)
    }

    /// What is to be done at `now`: asked again until it is to sleep.
    pub(super) fn next(&mut self, now: Instant) -> Step {
        if self.listen_at.is_some_and(|at| at <= now) {
            self.listen_at = None;
            return Step::Listen;
        }
        if self.attend_at.is_some_and(|at| at <= now) {
            self.attend_at = None;
            return Step::Attend;
        }
        let tell_at = self.tells_at(now);
        if tell_at.is_some_and(|at| at <= now) {
            self.untold = false;
            self.told_at = Some(now);
            self.settles_at = self.settles_at.filter(|&at| at > now);
            return Step::Tell(self.state(now));
        }
        match self.speak(now) {
            Step::Sleep(rest) => {
                let probe_at = self.probes_at(now);
                if probe_at.is_some_and(|at| at <= now) {
                    self.listen_after(now);
                    return Step::Probe;
                }
                // Nothing more is sent: whether it is there is soon old news.
                if rest.is_none() && probe_at.is_none() && self.listen_at.is_none() {
                    self.current = false;
                }
                let known = self.reached.filter(|_| self.current);
                if known != self.reported {
                    self.reported = known;
                    return Step::Report(known);
                }
                let others = [self.listen_at, tell_at, probe_at, self.attend_at]
                    .into_iter()
                    .flatten()
                    .map(|at| at.saturating_duration_since(now));
                Step::Sleep(rest.into_iter().chain(others).min())
            }
            step => step,
        }
    }

    /// Something was sent at `now`: whether it came back is soon known.
    fn listen_after(&mut self, now: Instant) {
        if is_local(self.preferences.address) {
            self.asked = Some(now);
            self.listen_at = Some(now + ANSWER);
        }
    }

    /// When VRChat is to be asked whether it is there, though there is
    /// nothing to tell it: only while a song plays, or is to, until the
    /// next world.
    fn probes_at(&self, now: Instant) -> Option<Instant> {
        if self.listen_at.is_some() {
            None
        } else if self.leaving {
            Some(now)
        } else if self.carried {
            Some(self.asked.map_or(now, |at| at + self.preferences.pace.every()))
        } else {
            None
        }
    }

    /// When the avatar is to be told something; none before anything
    /// changes.
    fn tells_at(&self, now: Instant) -> Option<Instant> {
        if !self.avatar || self.reached == Some(false) {
            return None;
        }
        if self.untold {
            return Some(now);
        }
        let playing = self.song.as_ref().is_some_and(|song| song.now.playing);
        let position = self.told_at.filter(|_| playing).map(|at| at + POSITION);
        position.into_iter().chain(self.settles_at).min()
    }

    /// What the chatbox is to be told at `now`.
    fn speak(&mut self, now: Instant) -> Step {
        let sleep = |until: Option<Instant>| {
            Step::Sleep(until.map(|at| at.saturating_duration_since(now)))
        };
        let free_at = self.sent.map_or(now, |at| at + GAP);
        let Some(lapse) = self.shows_until(now) else {
            if self.said.as_ref().is_none_or(|said| said.text.is_empty()) {
                self.said = None;
                if self.again_at.is_some_and(|at| at <= now) {
                    return self.clear_again(now);
                }
                return sleep(self.again_at);
            }
            if free_at > now {
                return sleep(Some(free_at));
            }
            self.said = None;
            self.sent = Some(now);
            return Step::Clear;
        };
        if let Some(retry_at) = self.retry_at.filter(|&at| at > now) {
            return sleep(Some(retry_at));
        }
        if let Some(song) = &mut self.song
            && song.announced_until.is_some_and(|at| at <= now)
        {
            song.announced_until = None;
            self.changed = true;
        }
        let announced_until = self.song.as_ref().and_then(|song| song.announced_until);
        loop {
            let pace = self.preferences.pace.every();
            let (due, ticks) = match &self.said {
                Some(said) if !self.changed => {
                    let tick = self.moves().then(|| said.at + pace);
                    let again = self.sent.filter(|_| !said.text.is_empty()).map(|at| at + REFRESH);
                    let due = [tick, again].into_iter().flatten().min();
                    (due, tick.is_some_and(|at| at <= now))
                }
                _ => (Some(free_at), false),
            };
            if due.is_none_or(|at| at > now) {
                return sleep([due, lapse, announced_until].into_iter().flatten().min());
            }
            self.turn = self.turn.wrapping_add(ticks.into());
            self.changed = false;
            let text = self.text(now);
            let before = self.said.replace(Said {
                text: text.clone(),
                at: now,
            });
            let before = before.map(|said| said.text).unwrap_or_default();
            if text.is_empty() && self.again_at.is_some() {
                return self.clear_again(now);
            }
            let stale = self.sent.is_none_or(|at| at + REFRESH <= now);
            if text == before && (text.is_empty() || !stale) {
                continue;
            }
            self.sent = Some(now);
            if text.is_empty() {
                return Step::Clear;
            }
            self.again_at = None;
            self.listen_after(now);
            return Step::Say(text);
        }
    }

    fn clear_again(&mut self, now: Instant) -> Step {
        self.again_at = None;
        self.sent = Some(now);
        Step::ClearAgain
    }

    /// Until when the song shows if nothing changes (`Some(None)`: for as
    /// long as it is there); none when it does not at `now`.
    fn shows_until(&self, now: Instant) -> Option<Option<Instant>> {
        let song = self.song.as_ref()?;
        if self.club && self.preferences.quiet_in_clubs {
            return None;
        }
        let lapse = song
            .paused
            .zip(self.preferences.paused.shows_for())
            .map(|(since, shows)| since + shows);
        lapse.is_none_or(|at| at > now).then_some(lapse)
    }

    /// The text may be another by itself as time goes by. A long name stands
    /// still while the song does.
    fn moves(&self) -> bool {
        let Some(Song { now, .. }) = self.song.as_ref().filter(|song| song.now.playing) else {
            return false;
        };
        let long = |name: &str| name.chars().nth(LONG_NAME).is_some();
        let goes_by = |name: Option<&str>| {
            self.preferences.long == Long::Scroll && name.is_some_and(long)
        };
        let credits = now.credits.as_deref();
        self.preferences.parts.iter().any(|placed| match placed.part {
            Part::Time | Part::Progress => true,
            Part::Title => goes_by(Some(&now.title)),
            Part::Artist => goes_by(now.artist.as_deref()),
            Part::Album => goes_by(now.album.as_deref()),
            Part::AlbumArtist => goes_by(credits.and_then(|of| of.album_artist.as_deref())),
            Part::Genre => goes_by(credits.and_then(|of| of.genre.as_deref())),
            Part::Words => goes_by(Some(&self.preferences.words)),
            Part::TrackNumber | Part::Volume => false,
        })
    }

    /// The song at `now`, as it goes to the chatbox.
    fn text(&self, now: Instant) -> String {
        let Some(song) = &self.song else {
            return String::new();
        };
        let none = Credits::default();
        let moment = Moment {
            title: &song.now.title,
            artist: song.now.artist.as_deref(),
            album: song.now.album.as_deref(),
            credits: song.now.credits.as_deref().unwrap_or(&none),
            duration_ms: song.now.duration_ms,
            position_ms: song.position_ms(now),
            playing: song.now.playing,
            volume: self.player.volume,
            announced: song.announced_until.is_some(),
            turn: self.turn,
        };
        status::on_the_wire(&status::compose(&self.preferences, &moment), self.preferences.small)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::net::{Ipv4Addr, SocketAddr};
    use std::path::PathBuf;

    use super::*;
    use crate::status::Paused;
    use crate::status::vrchat::{Placed, Repeat};

    pub(in super::super) const SECOND: Duration = Duration::from_secs(1);

    pub(in super::super) fn song(title: &str, playing: bool) -> NowPlaying {
        NowPlaying {
            title: title.into(),
            artist: Some("Artist".into()),
            album: None,
            path: PathBuf::from(title),
            modified_ns: 0,
            duration_ms: Some(200_000),
            position_ms: 0,
            playing,
            waiting: false,
            credits: Some(Box::default()),
        }
    }

    /// Shows `parts`, on another device: there is no answer to listen for.
    pub(in super::super) fn showing(parts: &[Part]) -> Preferences {
        Preferences {
            shown: true,
            parts: parts
                .iter()
                .map(|&part| Placed {
                    part,
                    new_line: true,
                })
                .collect(),
            address: SocketAddr::from(([192, 168, 1, 20], 9000)),
            ..Preferences::default()
        }
    }

    fn chatbox(preferences: Preferences) -> Chatbox {
        let player = Player {
            volume: 40,
            shuffled: false,
            repeat: Repeat::Off,
        };
        Chatbox::new(preferences, player)
    }

    fn says(step: Step) -> String {
        match step {
            Step::Say(text) => text,
            other => panic!("nothing said: {other:?}"),
        }
    }

    #[test]
    fn songs_skipped_through_are_told_no_faster_than_vrchat_takes_them() {
        let start = Instant::now();
        let mut chatbox = chatbox(showing(&[Part::Title]));
        chatbox.show(song("One", true), start);
        assert_eq!(says(chatbox.next(start)), "One");
        chatbox.show(song("Two", true), start + SECOND / 2);
        assert_eq!(chatbox.next(start + SECOND / 2), Step::Sleep(Some(SECOND)));
        chatbox.show(song("Three", true), start + SECOND);
        assert_eq!(chatbox.next(start + SECOND), Step::Sleep(Some(SECOND / 2)));
        assert_eq!(says(chatbox.next(start + GAP)), "Three");
    }

    #[test]
    fn a_text_that_stays_is_told_again_before_vrchat_drops_it_and_nothing_wakes_before() {
        let start = Instant::now();
        let mut chatbox = chatbox(showing(&[Part::Title]));
        chatbox.show(song("One", true), start);
        assert_eq!(says(chatbox.next(start)), "One");
        assert_eq!(chatbox.next(start), Step::Sleep(Some(REFRESH)));
        // The app telling where it is by now is nothing new.
        let mut on = song("One", true);
        on.position_ms = 10_500;
        chatbox.show(on, start + 10 * SECOND);
        assert_eq!(chatbox.next(start + 10 * SECOND), Step::Sleep(Some(10 * SECOND)));
        assert_eq!(says(chatbox.next(start + REFRESH)), "One");
    }

    #[test]
    fn the_time_goes_on_at_the_chosen_pace() {
        let start = Instant::now();
        let mut chatbox = chatbox(Preferences {
            pace: status::Pace::Slow,
            ..showing(&[Part::Time])
        });
        chatbox.show(song("One", true), start);
        assert_eq!(says(chatbox.next(start)), "[0:00/3:20]");
        assert_eq!(chatbox.next(start), Step::Sleep(Some(5 * SECOND)));
        assert_eq!(says(chatbox.next(start + 5 * SECOND)), "[0:05/3:20]");
        // A seek is told before the pace has it.
        let mut far = song("One", true);
        far.position_ms = 60_000;
        chatbox.show(far, start + 7 * SECOND);
        assert_eq!(says(chatbox.next(start + 7 * SECOND)), "[1:00/3:20]");
    }

    #[test]
    fn a_drawn_time_that_looks_the_same_is_not_told_at_every_look() {
        let start = Instant::now();
        let mut chatbox = chatbox(showing(&[Part::Progress]));
        chatbox.show(song("One", true), start);
        says(chatbox.next(start));
        assert_eq!(chatbox.next(start + GAP), Step::Sleep(Some(GAP)));
        assert_eq!(chatbox.next(start + 2 * GAP), Step::Sleep(Some(GAP)));
    }

    #[test]
    fn a_long_name_goes_by_while_it_plays_and_stands_while_paused() {
        let start = Instant::now();
        let mut chatbox = chatbox(Preferences {
            long: Long::Scroll,
            paused: Paused::Kept,
            ..showing(&[Part::Title])
        });
        let long = "A title of many more characters than are shown";
        chatbox.show(song(long, true), start);
        let first = says(chatbox.next(start));
        assert_ne!(says(chatbox.next(start + GAP)), first);
        chatbox.show(song(long, false), start + 2 * GAP);
        says(chatbox.next(start + 2 * GAP));
        assert_eq!(chatbox.next(start + 2 * GAP), Step::Sleep(Some(REFRESH)));
    }

    #[test]
    fn a_pause_is_taken_down_once_after_thirty_seconds_and_nothing_wakes_after() {
        let start = Instant::now();
        let mut chatbox = chatbox(showing(&[Part::Title]));
        chatbox.show(song("One", false), start);
        says(chatbox.next(start));
        // Told of again, it is paused since it was.
        let mut seeked = song("One", false);
        seeked.position_ms = 5_000;
        chatbox.show(seeked, start + REFRESH);
        says(chatbox.next(start + REFRESH));
        assert_eq!(chatbox.next(start + REFRESH), Step::Sleep(Some(10 * SECOND)));
        assert_eq!(chatbox.next(start + 30 * SECOND), Step::Clear);
        assert_eq!(chatbox.next(start + 30 * SECOND), Step::Sleep(None));
        chatbox.show(song("One", true), start + 60 * SECOND);
        assert_eq!(says(chatbox.next(start + 60 * SECOND)), "One");
    }

    #[test]
    fn a_hidden_pause_shows_nothing_and_a_kept_one_stays() {
        let start = Instant::now();
        let mut hidden = chatbox(Preferences {
            paused: Paused::Hidden,
            ..showing(&[Part::Title])
        });
        hidden.show(song("One", false), start);
        assert_eq!(hidden.next(start), Step::Sleep(None));
        let mut kept = chatbox(Preferences {
            paused: Paused::Kept,
            ..showing(&[Part::Title])
        });
        kept.show(song("One", false), start);
        says(kept.next(start));
        says(kept.next(start + 1_000 * SECOND));
    }

    #[test]
    fn what_stopped_was_cleared_already_and_nothing_wakes() {
        let start = Instant::now();
        let mut chatbox = chatbox(showing(&[Part::Time]));
        chatbox.show(song("One", true), start);
        says(chatbox.next(start));
        chatbox.stop(start + 10 * SECOND);
        assert_eq!(chatbox.next(start + 10 * SECOND), Step::Sleep(None));
        // The clearing counts among what VRChat takes no faster.
        chatbox.show(song("Two", true), start + 10 * SECOND);
        assert_eq!(chatbox.next(start + 10 * SECOND), Step::Sleep(Some(GAP)));
    }

    #[test]
    fn a_song_with_nothing_to_say_of_it_sends_nothing_and_sleeps() {
        let start = Instant::now();
        let mut chatbox = chatbox(showing(&[Part::Album]));
        chatbox.show(song("One", true), start);
        assert_eq!(chatbox.next(start), Step::Sleep(None));
    }

    #[test]
    fn a_new_song_is_announced_for_five_seconds_and_a_resumed_one_is_not() {
        let start = Instant::now();
        let mut chatbox = chatbox(Preferences {
            announce: true,
            ..showing(&[Part::Title])
        });
        chatbox.show(song("One", false), start);
        says(chatbox.next(start));
        let resumed = start + 5 * SECOND;
        chatbox.show(song("One", true), resumed);
        assert_eq!(says(chatbox.next(resumed)), "One");
        // Loaded first, playing a moment later.
        let next = start + 10 * SECOND;
        chatbox.show(song("Two", false), next);
        says(chatbox.next(next));
        chatbox.show(song("Two", true), next + GAP);
        assert_eq!(says(chatbox.next(next + GAP)), "Now Playing\u{b}Two");
        assert_eq!(chatbox.next(next + GAP), Step::Sleep(Some(ANNOUNCED)));
        assert_eq!(says(chatbox.next(next + GAP + ANNOUNCED)), "Two");
    }

    #[test]
    fn vrchat_not_being_there_is_tried_every_fifteen_seconds_until_it_is() {
        let start = Instant::now();
        let mut chatbox = chatbox(Preferences {
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, 9000)),
            ..showing(&[Part::Title])
        });
        chatbox.show(song("One", true), start);
        says(chatbox.next(start));
        assert_eq!(chatbox.next(start), Step::Sleep(Some(ANSWER)));
        assert_eq!(chatbox.next(start + ANSWER), Step::Listen);
        chatbox.answered(false, start + ANSWER);
        assert_eq!(chatbox.next(start + ANSWER), Step::Report(Some(false)));
        chatbox.show(song("Two", true), start + ANSWER + 5 * SECOND);
        assert_eq!(
            chatbox.next(start + ANSWER + 5 * SECOND),
            Step::Sleep(Some(10 * SECOND))
        );
        let again = start + ANSWER + RETRY;
        assert_eq!(says(chatbox.next(again)), "Two");
        assert_eq!(chatbox.next(again + ANSWER), Step::Listen);
        chatbox.answered(true, again + ANSWER);
        assert_eq!(chatbox.next(again + ANSWER), Step::Report(Some(true)));
        assert_eq!(
            chatbox.next(again + ANSWER),
            Step::Sleep(Some(REFRESH - ANSWER))
        );
    }

    #[test]
    fn whether_vrchat_is_there_is_not_claimed_once_nothing_asks_it() {
        let start = Instant::now();
        let mut chatbox = chatbox(Preferences {
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, 9000)),
            ..showing(&[Part::Title])
        });
        chatbox.show(song("One", true), start);
        says(chatbox.next(start));
        assert_eq!(chatbox.next(start + ANSWER), Step::Listen);
        chatbox.answered(true, start + ANSWER);
        assert_eq!(chatbox.next(start + ANSWER), Step::Report(Some(true)));
        chatbox.stop(start + 5 * SECOND);
        assert_eq!(chatbox.next(start + 5 * SECOND), Step::Report(None));
        assert_eq!(chatbox.next(start + 5 * SECOND), Step::Sleep(None));
        // What was known is not told again before it is known anew.
        let next = start + 60 * SECOND;
        chatbox.show(song("Two", true), next);
        says(chatbox.next(next));
        assert_eq!(chatbox.next(next), Step::Sleep(Some(ANSWER)));
        assert_eq!(chatbox.next(next + ANSWER), Step::Listen);
        chatbox.answered(true, next + ANSWER);
        assert_eq!(chatbox.next(next + ANSWER), Step::Report(Some(true)));
    }

    #[test]
    fn a_text_cleared_too_soon_for_vrchat_is_cleared_once_more() {
        let start = Instant::now();
        let mut chatbox = chatbox(showing(&[Part::Title]));
        chatbox.show(song("One", true), start);
        says(chatbox.next(start));
        let stopped = start + SECOND;
        chatbox.stop(stopped);
        assert_eq!(chatbox.next(stopped), Step::Sleep(Some(GAP)));
        assert_eq!(chatbox.next(stopped + GAP), Step::ClearAgain);
        assert_eq!(chatbox.next(stopped + GAP), Step::Sleep(None));
        // A song that shows by then takes its place.
        let next = start + 60 * SECOND;
        chatbox.show(song("Two", true), next);
        says(chatbox.next(next));
        chatbox.stop(next + SECOND);
        chatbox.show(song("Three", true), next + SECOND);
        assert_eq!(says(chatbox.next(next + SECOND + GAP)), "Three");
        assert_eq!(chatbox.next(next + SECOND + GAP), Step::Sleep(Some(REFRESH)));
    }

    #[test]
    fn an_avatar_that_could_not_be_started_is_tried_again_while_it_is_wanted() {
        let start = Instant::now();
        let wanted = Preferences {
            avatar: true,
            ..showing(&[Part::Title])
        };
        let mut chatbox = chatbox(wanted.clone());
        chatbox.has_avatar(false, start);
        assert_eq!(chatbox.next(start), Step::Sleep(Some(RETRY)));
        assert_eq!(chatbox.next(start + RETRY), Step::Attend);
        chatbox.has_avatar(false, start + RETRY);
        assert_eq!(chatbox.next(start + RETRY), Step::Sleep(Some(RETRY)));
        chatbox.choose(Preferences { avatar: false, ..wanted });
        chatbox.has_avatar(false, start + RETRY);
        assert_eq!(chatbox.next(start + 2 * RETRY), Step::Sleep(None));
    }

    #[test]
    fn a_club_is_quiet_and_the_next_world_is_not() {
        let start = Instant::now();
        let mut chatbox = chatbox(Preferences {
            quiet_in_clubs: true,
            ..showing(&[Part::Title])
        });
        chatbox.show(song("One", true), start);
        says(chatbox.next(start));
        let joined = start + 5 * SECOND;
        chatbox.world(World::Joined { club: true });
        assert_eq!(chatbox.next(joined), Step::Clear);
        assert_eq!(chatbox.next(joined), Step::Sleep(None));
        chatbox.world(World::Joined { club: false });
        assert_eq!(says(chatbox.next(joined + GAP)), "One");
    }

    #[test]
    fn only_music_played_between_worlds_is_paused_in_the_next() {
        let start = Instant::now();
        let there = World::Joined { club: false };
        let leaves = |chatbox: &mut Chatbox| {
            assert_eq!(chatbox.world(World::Left), None);
            chatbox.answered(true, start)
        };
        let mut chatbox = chatbox(Preferences {
            between_worlds: true,
            ..showing(&[Part::Title])
        });
        chatbox.show(song("One", false), start);
        assert_eq!(leaves(&mut chatbox), Some(Remote::Play));
        chatbox.show(song("One", true), start);
        assert_eq!(chatbox.world(there), Some(Remote::Pause));
        // It played already: it plays on.
        assert_eq!(leaves(&mut chatbox), None);
        assert_eq!(chatbox.world(there), None);
        // The user paused it on the way, and may have started it again.
        chatbox.show(song("One", false), start);
        assert_eq!(leaves(&mut chatbox), Some(Remote::Play));
        chatbox.show(song("One", true), start);
        chatbox.show(song("One", false), start);
        chatbox.show(song("One", true), start);
        assert_eq!(chatbox.world(there), None);
        // The host of a room paused it, which is not the user's to undo.
        let mut waiting = song("One", false);
        waiting.waiting = true;
        chatbox.show(waiting, start);
        assert_eq!(leaves(&mut chatbox), None);
    }

    #[test]
    fn a_vrchat_elsewhere_is_in_none_of_the_worlds_known_here() {
        let start = Instant::now();
        let here = Preferences {
            quiet_in_clubs: true,
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, 9000)),
            ..showing(&[Part::Title])
        };
        let elsewhere = showing(&[]).address;
        let mut chatbox = chatbox(here.clone());
        chatbox.world(World::Joined { club: true });
        chatbox.show(song("One", true), start);
        assert_eq!(chatbox.next(start), Step::Sleep(None));
        assert!(chatbox.choose(Preferences { address: elsewhere, ..here }));
        assert_eq!(says(chatbox.next(start)), "One");
    }

    /// A song paused before a VRChat on this computer, which left its world.
    fn left_while_paused(start: Instant) -> Chatbox {
        let mut chatbox = chatbox(Preferences {
            between_worlds: true,
            quiet_in_clubs: true,
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, 9000)),
            ..showing(&[Part::Title])
        });
        // Quiet, so that no text tells whether VRChat is there.
        chatbox.world(World::Joined { club: true });
        chatbox.show(song("One", false), start);
        assert_eq!(chatbox.next(start), Step::Sleep(None));
        assert_eq!(chatbox.world(World::Left), None);
        assert_eq!(chatbox.next(start), Step::Probe);
        assert_eq!(chatbox.next(start), Step::Sleep(Some(ANSWER)));
        assert_eq!(chatbox.next(start + ANSWER), Step::Listen);
        chatbox
    }

    #[test]
    fn music_played_between_worlds_is_paused_when_vrchat_quits_on_the_way() {
        let start = Instant::now();
        let mut chatbox = left_while_paused(start);
        assert_eq!(chatbox.answered(true, start + ANSWER), Some(Remote::Play));
        chatbox.show(song("One", true), start + ANSWER);
        assert_eq!(chatbox.next(start + ANSWER), Step::Report(Some(true)));
        assert_eq!(chatbox.next(start + ANSWER), Step::Sleep(Some(GAP - ANSWER)));
        assert_eq!(chatbox.next(start + GAP), Step::Probe);
        assert_eq!(chatbox.next(start + GAP + ANSWER), Step::Listen);
        assert_eq!(
            chatbox.answered(false, start + GAP + ANSWER),
            Some(Remote::Pause)
        );
        // It is forgotten: nothing is probed or paused for it any more.
        assert_eq!(chatbox.next(start + 2 * GAP), Step::Report(None));
        assert_eq!(chatbox.next(start + 2 * GAP), Step::Sleep(None));
        assert_eq!(chatbox.world(World::Joined { club: false }), None);
    }

    #[test]
    fn a_vrchat_that_quit_already_starts_no_music() {
        let start = Instant::now();
        let mut chatbox = left_while_paused(start);
        assert_eq!(chatbox.answered(false, start + ANSWER), None);
        assert_eq!(chatbox.next(start + ANSWER), Step::Sleep(None));
    }

    #[test]
    fn the_avatar_is_told_the_position_only_while_it_goes_on() {
        let start = Instant::now();
        let mut chatbox = chatbox(showing(&[Part::Title]));
        chatbox.has_avatar(true, start);
        let mut half = song("One", true);
        half.position_ms = 100_000;
        chatbox.show(half, start);
        let Step::Tell(state) = chatbox.next(start) else {
            panic!("the avatar was told nothing");
        };
        assert!(state.playing);
        assert!((state.position - 0.5).abs() < 0.001);
        assert!((state.volume - 0.4).abs() < 0.001);
        says(chatbox.next(start));
        assert_eq!(chatbox.next(start), Step::Sleep(Some(POSITION)));
        assert!(matches!(chatbox.next(start + POSITION), Step::Tell(_)));
        let stopped = start + 2 * SECOND;
        chatbox.stop(stopped);
        assert!(matches!(chatbox.next(stopped), Step::Tell(state) if !state.playing));
        assert_eq!(chatbox.next(stopped), Step::Sleep(None));
        // What the avatar set itself is told once more, once it has settled.
        chatbox.settle(stopped);
        assert_eq!(chatbox.next(stopped), Step::Sleep(Some(SETTLED)));
        assert!(matches!(chatbox.next(stopped + SETTLED), Step::Tell(_)));
        assert_eq!(chatbox.next(stopped + SETTLED), Step::Sleep(None));
    }
}
