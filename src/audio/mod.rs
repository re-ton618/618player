//! Playback: decodes one file at a time and plays it on the system's
//! default output, or on the device the user chose. UI-free; the app drives it with [`Command`]s and learns
//! what happened from [`Event`]s. The file is one of the user's own or,
//! for a guest of a room, one its host sends, played as it arrives
//! ([`Arriving`]) and kept where the host is in it ([`Timeline`]).
//!
//! The engine runs on a thread of its own: it decodes (Symphonia), converts
//! to the output's layout and rate (Rubato) and feeds a ring that the
//! output's callback (CPAL) drains, through the equalizer.
//!
//! Apart from all that, [`waveform`] reads the shape of a whole file for
//! the seek bar, on the thread of whoever asks.

/// What a track sounds like, for the mixes.
pub(crate) mod analysis;
pub(crate) mod arriving;
mod chime;
mod convert;
mod decoder;
mod device;
mod engine;
pub(crate) mod equalizer;
/// How loud a whole file is, for playing songs as loud as each other.
pub(crate) mod loudness;
mod mix;
mod output;
pub(crate) mod tap;
pub(crate) mod waveform;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

pub(crate) use arriving::Arriving;
pub(crate) use chime::{Chime, play as play_chime};
#[cfg_attr(
    target_os = "android",
    allow(unused_imports, reason = "a phone's system switches its outputs")
)]
pub(crate) use device::{Device, list as output_devices};

/// What the app asks of the engine. A `ticket` names the load, the queued
/// file or the seek it comes with; every [`Event`] carries the latest one
/// of the file that is heard. A `level` is how much louder a file plays
/// than it is (or, less than none, how much quieter), in hundredths of a
/// dB; at none its samples are left as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    /// Replaces what plays with the file at `path`, from its start.
    Load {
        ticket: u64,
        path: PathBuf,
        level: i32,
    },
    /// Replaces what plays with the file at `path`, paused at `position`:
    /// where the last run left off. [`Command::Play`] starts it there.
    Cue {
        ticket: u64,
        path: PathBuf,
        position: Duration,
        level: i32,
    },
    /// Has the file at `path` play on when the loaded one ends, with no
    /// gap between them; or, with a `fade`, that long before it ends, the
    /// one going as the other comes. It is less where a file is too short
    /// for it, and none where one does not tell its length. It replaces
    /// the file queued before, and goes with the next load.
    Queue {
        ticket: u64,
        path: PathBuf,
        level: i32,
        fade: Duration,
    },
    /// Takes the queued file back: the loaded one ends with nothing
    /// behind it.
    Unqueue,
    Play,
    Pause,
    /// Moves within the loaded file.
    Seek {
        ticket: u64,
        position: Duration,
    },
    /// Replaces what plays with a room's track, a file that is still
    /// arriving: it is heard where `timeline` has it, as soon as enough of
    /// it has arrived, and kept there as it plays.
    Stream {
        ticket: u64,
        source: Arriving,
        timeline: Timeline,
    },
    /// As [`Command::Queue`], behind a room's track: the one its host
    /// plays next, which is arriving as well.
    QueueStream {
        ticket: u64,
        source: Arriving,
    },
    /// Where the room's track loaded or queued with `ticket` is now, by
    /// its host's word.
    Follow {
        ticket: u64,
        timeline: Timeline,
    },
    /// Has the file loaded or queued with `ticket` play at another level,
    /// heard at once: what is ready to be played of it at the one before
    /// is made again. It is also how a room's track is given its level:
    /// sent right behind [`Command::Stream`] or [`Command::QueueStream`],
    /// before any of the track is ready.
    Level {
        ticket: u64,
        level: i32,
    },
    /// The volume, in percent.
    Volume(u8),
    /// How far the sound is held down from outside the app, whatever the
    /// volume. What plays goes on: a host's guests hear it still.
    Hush(Hush),
    /// What the equalizer plays from now on.
    Equalizer(equalizer::Curve),
    /// The output device to play on ([`Device::id`]), or the system's
    /// default. What plays goes on there from where it is. While a chosen
    /// device is not there the system's default plays, and the device is
    /// tried again at the next track and at [`Command::Play`].
    Output(Option<String>),
    /// Drops the loaded file.
    Stop,
}

/// How far a call or another app holds the sound down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Hush {
    #[default]
    Off,
    /// Something short is said over it.
    Lowered,
    Silent,
}

impl Hush {
    /// The factor it scales the samples by, on top of the volume's.
    /// Lowered, by the 14 dB Android lowers other players by.
    fn gain(self) -> f32 {
        match self {
            Self::Off => 1.0,
            Self::Lowered => 0.2,
            Self::Silent => 0.0,
        }
    }
}

/// What the engine reports of the file that is heard, the one loaded or
/// queued with `ticket` or sought in with it, and of the output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    /// The file opened or, queued, began to be heard as the one before it
    /// ended; its length, when the container tells it.
    Started {
        ticket: u64,
        duration: Option<Duration>,
    },
    /// Where playback is.
    Position { ticket: u64, position: Duration },
    /// The file played to its end, and nothing was queued behind it.
    Finished { ticket: u64 },
    /// The file cannot be played, or no output can be opened.
    Failed { ticket: u64, error: String },
    /// A room's track is not heard for now, as what it takes has not
    /// arrived; or is heard again.
    Waiting { ticket: u64, waiting: bool },
    /// This output plays from now on; or still does, as the chosen device
    /// is not there.
    Output(Opened),
}

/// An output as it was really opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Opened {
    /// What the chosen device calls itself, when it could be asked: none for
    /// the system's default, which goes wherever the system has it go.
    #[allow(dead_code, reason = "told for what shows the output's format")]
    pub(crate) device: Option<String>,
    /// The chosen device this is ([`Device::id`]): none for the system's
    /// default, which also plays while the chosen one is not there.
    pub(crate) chosen: Option<String>,
    /// The frames a second it is given.
    #[allow(dead_code, reason = "told for what shows the output's format")]
    pub(crate) rate: u32,
    /// What it is given its samples as.
    #[allow(dead_code, reason = "told for what shows the output's format")]
    pub(crate) sample: cpal::SampleFormat,
}

/// Where a room's track is: `position` of it is heard at `at`, and what
/// follows right behind while it is `playing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Timeline {
    pub(crate) position: Duration,
    pub(crate) at: Instant,
    pub(crate) playing: bool,
}

impl Timeline {
    /// Where the track is at `when`, in seconds: before its start, less
    /// than none.
    pub(crate) fn seconds_at(&self, when: Instant) -> f64 {
        let position = self.position.as_secs_f64();
        if !self.playing {
            position
        } else if when >= self.at {
            position + when.duration_since(self.at).as_secs_f64()
        } else {
            position - self.at.duration_since(when).as_secs_f64()
        }
    }

    /// Where the track is at `when`.
    pub(crate) fn position_at(&self, when: Instant) -> Duration {
        Duration::try_from_secs_f64(self.seconds_at(when)).unwrap_or_default()
    }

    /// When `position` of the track is heard, while it plays.
    pub(crate) fn instant_of(&self, position: Duration) -> Instant {
        if position >= self.position {
            self.at + (position - self.position)
        } else {
            self.at
                .checked_sub(self.position - position)
                .unwrap_or(self.at)
        }
    }
}

/// What is heard, as the engine last told it: for whoever tells others
/// where this player is (a room's host).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Heard {
    /// The file that is heard, when it is one of the user's own.
    pub(crate) path: Option<Arc<std::path::Path>>,
    pub(crate) timeline: Timeline,
}

/// Where the engine tells what is heard, and anyone may look.
#[derive(Clone, Default)]
pub(crate) struct Clock(Arc<Mutex<Option<Heard>>>);

impl Clock {
    /// What is heard now; none while nothing is loaded.
    pub(crate) fn heard(&self) -> Option<Heard> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub(crate) fn set(&self, heard: Option<Heard>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = heard;
    }
}

/// The handle of the engine's thread, which ends when this is dropped.
pub(crate) struct Player {
    commands: mpsc::Sender<Command>,
    clock: Clock,
}

impl Player {
    /// Starts the engine, which reports through `emit` until it returns
    /// false (nobody listens any more).
    pub(crate) fn spawn(emit: impl FnMut(Event) -> bool + Send + 'static) -> Self {
        let (commands, receiver) = mpsc::channel();
        let clock = Clock::default();
        let told = clock.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("playback".to_owned())
            .spawn(move || engine::run(receiver, emit, told))
        {
            eprintln!("Playback thread failed to start: {error}");
        }
        Self { commands, clock }
    }

    /// Where the engine tells what is heard.
    pub(crate) fn clock(&self) -> Clock {
        self.clock.clone()
    }

    pub(crate) fn send(&self, command: Command) {
        // The engine only goes away with the app.
        let _ = self.commands.send(command);
    }

    /// Another way in, for a thread outside the app's: the system's media
    /// controls, which stop what plays when the app's UI went away with its
    /// store.
    pub(crate) fn sender(&self) -> mpsc::Sender<Command> {
        self.commands.clone()
    }
}

/// The factor a volume, in percent, scales the samples by: squared, which
/// is closer to how loud a setting sounds. Full volume leaves the samples as
/// they are.
fn gain(percent: u8) -> f32 {
    let level = f32::from(percent.min(100)) / 100.0;
    level * level
}

/// The factor a level, in hundredths of a dB, scales the samples by.
fn factor(level: i32) -> f32 {
    10.0_f32.powf(level as f32 / 2_000.0)
}

/// The layout of interleaved frames: how many a second, of how many samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Format {
    rate: u32,
    channels: usize,
}

#[cfg(test)]
pub(crate) use engine::tests::played as test_played;

/// A sample of a test's WAV file: a 16-bit integer or a 32-bit float.
#[cfg(test)]
pub(crate) trait WavSample: Copy {
    /// What the file's header says its samples are: 1, integers; 3, floats.
    const FORMAT: u16;
    /// The sample's bytes, the least significant first.
    fn bytes(self) -> impl IntoIterator<Item = u8>;
}

#[cfg(test)]
impl WavSample for i16 {
    const FORMAT: u16 = 1;
    fn bytes(self) -> impl IntoIterator<Item = u8> {
        self.to_le_bytes()
    }
}

#[cfg(test)]
impl WavSample for f32 {
    const FORMAT: u16 = 3;
    fn bytes(self) -> impl IntoIterator<Item = u8> {
        self.to_le_bytes()
    }
}

/// A WAV file of one channel of `samples` at `rate`, as the tests write
/// the sound they play, read and analyse.
#[cfg(test)]
pub(crate) fn test_wav<S: WavSample>(rate: u32, samples: &[S]) -> Vec<u8> {
    let width = size_of::<S>() as u16;
    let size = samples.len() as u32 * u32::from(width);
    let mut bytes = Vec::with_capacity(44 + size as usize);
    bytes.extend(b"RIFF");
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend(S::FORMAT.to_le_bytes());
    // One channel.
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * u32::from(width)).to_le_bytes());
    bytes.extend(width.to_le_bytes());
    bytes.extend((width * 8).to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    bytes.extend(samples.iter().flat_map(|sample| sample.bytes()));
    bytes
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Receiver};
    use std::time::{Duration, Instant};

    use super::*;

    const PATIENCE: Duration = Duration::from_secs(10);

    /// The next event that `wanted` picks, within [`PATIENCE`].
    fn expect<T>(events: &Receiver<Event>, what: &str, wanted: impl Fn(&Event) -> Option<T>) -> T {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let event = events
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no {what} in time"));
            if let Event::Failed { error, .. } = &event {
                panic!("waiting for {what}: {error}");
            }
            if let Some(found) = wanted(&event) {
                return found;
            }
        }
    }

    /// Plays real files on the machine's output, at no volume:
    /// `PLAYER_SMOKE_FILES="a.flac;b.opus" cargo test -- --ignored smoke`.
    #[test]
    #[ignore = "needs an audio output and PLAYER_SMOKE_FILES"]
    fn smoke_plays_seeks_pauses_and_finishes() {
        let files = std::env::var("PLAYER_SMOKE_FILES").expect("PLAYER_SMOKE_FILES is set");
        for path in files.split(';').filter(|path| !path.is_empty()) {
            let (sender, events) = mpsc::channel();
            let player = Player::spawn(move |event| sender.send(event).is_ok());
            player.send(Command::Volume(0));
            player.send(Command::Load {
                ticket: 1,
                path: PathBuf::from(path),
                level: 0,
            });

            let duration = expect(&events, "start", |event| match event {
                Event::Started {
                    ticket: 1,
                    duration,
                } => Some(*duration),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{path}: no duration"));
            expect(&events, "progress", |event| match event {
                Event::Position {
                    ticket: 1,
                    position,
                } => (*position >= Duration::from_millis(400)).then_some(()),
                _ => None,
            });

            // Paused, the position holds.
            player.send(Command::Pause);
            std::thread::sleep(Duration::from_millis(300));
            while events.try_recv().is_ok() {}
            std::thread::sleep(Duration::from_millis(500));
            assert!(events.try_recv().is_err(), "{path}: moved while paused");
            player.send(Command::Play);

            // A second before the end, then to the end.
            let target = duration.saturating_sub(Duration::from_secs(1));
            player.send(Command::Seek {
                ticket: 2,
                position: target,
            });
            let landed = expect(&events, "seek", |event| match event {
                Event::Position {
                    ticket: 2,
                    position,
                } => Some(*position),
                _ => None,
            });
            assert!(
                landed.abs_diff(target) < Duration::from_millis(250),
                "{path}: sought {target:?}, landed {landed:?}"
            );
            let sought = Instant::now();
            expect(&events, "finish", |event| {
                matches!(event, Event::Finished { ticket: 2 }).then_some(())
            });
            let took = sought.elapsed();
            assert!(
                took.abs_diff(Duration::from_secs(1)) < Duration::from_millis(600),
                "{path}: the last second took {took:?}"
            );

            // Back from the end, it plays on.
            player.send(Command::Seek {
                ticket: 3,
                position: Duration::ZERO,
            });
            expect(&events, "progress after the end", |event| match event {
                Event::Position {
                    ticket: 3,
                    position,
                } => (*position >= Duration::from_millis(300)).then_some(()),
                _ => None,
            });
            println!("{path}: ok, {duration:?}");
        }
    }

    /// As the smoke test above, for the first two files: the second,
    /// queued, starts as the first ends.
    #[test]
    #[ignore = "needs an audio output and PLAYER_SMOKE_FILES"]
    fn smoke_plays_a_queued_file_on() {
        let files = std::env::var("PLAYER_SMOKE_FILES").expect("PLAYER_SMOKE_FILES is set");
        let mut files = files.split(';').filter(|path| !path.is_empty());
        let (first, second) = (files.next().unwrap(), files.next().unwrap());
        let (sender, events) = mpsc::channel();
        let player = Player::spawn(move |event| sender.send(event).is_ok());
        player.send(Command::Volume(0));
        player.send(Command::Load {
            ticket: 1,
            path: PathBuf::from(first),
            level: 0,
        });
        player.send(Command::Queue {
            ticket: 2,
            path: PathBuf::from(second),
            level: 0,
            fade: Duration::ZERO,
        });
        let duration = expect(&events, "start", |event| match event {
            Event::Started {
                ticket: 1,
                duration,
            } => Some(*duration),
            _ => None,
        })
        .expect("the first file tells its length");

        // A second before the first file's end, the second is a second away.
        player.send(Command::Seek {
            ticket: 3,
            position: duration.saturating_sub(Duration::from_secs(1)),
        });
        expect(&events, "seek", |event| {
            matches!(event, Event::Position { ticket: 3, .. }).then_some(())
        });
        let sought = Instant::now();
        expect(&events, "the queued file's start", |event| match event {
            Event::Finished { .. } => panic!("the first file ended instead"),
            Event::Started { ticket: 2, .. } => Some(()),
            _ => None,
        });
        let took = sought.elapsed();
        assert!(
            took.abs_diff(Duration::from_secs(1)) < Duration::from_millis(300),
            "the last second took {took:?}"
        );
        expect(&events, "the queued file's progress", |event| match event {
            Event::Position {
                ticket: 2,
                position,
            } => (*position >= Duration::from_millis(400)).then_some(()),
            _ => None,
        });
    }

    /// As the smoke tests above, for the first file: cued, it waits where
    /// it was cued until it is played, and goes on from there.
    #[test]
    #[ignore = "needs an audio output and PLAYER_SMOKE_FILES"]
    fn smoke_cues_a_file_paused_at_a_position() {
        let files = std::env::var("PLAYER_SMOKE_FILES").expect("PLAYER_SMOKE_FILES is set");
        let path = files.split(';').find(|path| !path.is_empty()).unwrap();
        let (sender, events) = mpsc::channel();
        let player = Player::spawn(move |event| sender.send(event).is_ok());
        player.send(Command::Volume(0));
        let target = Duration::from_secs(2);
        player.send(Command::Cue {
            ticket: 1,
            path: PathBuf::from(path),
            position: target,
            level: 0,
        });
        expect(&events, "start", |event| {
            matches!(event, Event::Started { ticket: 1, .. }).then_some(())
        });
        let landed = expect(&events, "the cued position", |event| match event {
            Event::Position {
                ticket: 1,
                position,
            } => Some(*position),
            _ => None,
        });
        assert!(
            landed.abs_diff(target) < Duration::from_millis(250),
            "cued {target:?}, landed {landed:?}"
        );

        // Cued, it does not move.
        std::thread::sleep(Duration::from_millis(800));
        assert!(events.try_recv().is_err(), "{path}: moved while cued");

        // Played, it goes on from there, at the pace of a clock.
        player.send(Command::Play);
        let played = Instant::now();
        let position = expect(&events, "progress", |event| match event {
            Event::Position {
                ticket: 1,
                position,
            } => (*position >= target + Duration::from_millis(600)).then_some(*position),
            _ => None,
        });
        let took = played.elapsed();
        assert!(
            (position - target).abs_diff(took) < Duration::from_millis(400),
            "{:?} of the file took {took:?}",
            position - target
        );
    }

    /// A room's track played from a file of this player's own, which is
    /// cut short under the engine as it plays: said to have failed, where
    /// an arriving file would be waited for, so that the room's file is
    /// asked for. `cargo test -- --ignored smoke_an_own_file`.
    #[test]
    #[ignore = "needs an audio output"]
    fn smoke_an_own_file_of_a_rooms_track_that_breaks_off_is_said_to_have_failed() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("own.wav");
        // A minute of quiet, as a WAV file.
        let bytes = test_wav(44_100, &vec![0_i16; 44_100 * 60]);
        std::fs::write(&path, &bytes).unwrap();

        let (sender, events) = mpsc::channel();
        let player = Player::spawn(move |event| sender.send(event).is_ok());
        player.send(Command::Volume(0));
        // The room is ten seconds into the track.
        let timeline = Timeline {
            position: Duration::from_secs(10),
            at: Instant::now(),
            playing: true,
        };
        player.send(Command::Stream {
            ticket: 1,
            source: Arriving::whole(path.clone()).unwrap(),
            timeline,
        });
        let position = expect(&events, "progress", |event| match event {
            Event::Position { ticket: 1, position } => Some(*position),
            _ => None,
        });
        assert!(position >= Duration::from_secs(9), "{position:?}");

        // Cut to a third of itself, well ahead of where it plays.
        std::fs::write(&path, &bytes[..bytes.len() / 3]).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let failed = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match events.recv_timeout(left).expect("it is said in time") {
                Event::Failed { ticket: 1, error } => break error,
                Event::Finished { .. } => panic!("it ended as if it were whole"),
                Event::Waiting { waiting: true, .. } => panic!("it waits for what never comes"),
                _ => {}
            }
        };
        assert!(!failed.is_empty());
    }

    #[test]
    fn an_own_file_of_a_rooms_track_that_is_no_sound_fails_and_is_not_waited_for() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("own.flac");
        std::fs::write(&path, vec![7; 8_192]).unwrap();
        let (sender, events) = mpsc::channel();
        let player = Player::spawn(move |event| sender.send(event).is_ok());
        let timeline = Timeline {
            position: Duration::from_secs(10),
            at: Instant::now(),
            playing: true,
        };
        // What plays, and what is queued behind a track there is none of.
        player.send(Command::Stream {
            ticket: 1,
            source: Arriving::whole(path).unwrap(),
            timeline,
        });
        let failed = events.recv_timeout(PATIENCE).expect("the stream is answered");
        assert!(matches!(failed, Event::Failed { ticket: 1, .. }), "{failed:?}");
    }

    #[test]
    fn a_missing_file_fails_without_ending_the_engine() {
        let (sender, events) = mpsc::channel();
        let player = Player::spawn(move |event| sender.send(event).is_ok());
        for ticket in [1, 2] {
            player.send(Command::Load {
                ticket,
                path: PathBuf::from("/no/such/file.flac"),
                level: 0,
            });
            let failed = events.recv_timeout(PATIENCE).expect("the load is answered");
            assert!(matches!(failed, Event::Failed { ticket: failed, .. } if failed == ticket));
        }
        // Cued or taken back with nothing loaded, it goes on as well.
        player.send(Command::Unqueue);
        player.send(Command::Cue {
            ticket: 3,
            path: PathBuf::from("/no/such/file.flac"),
            position: Duration::from_secs(1),
            level: 0,
        });
        let failed = events.recv_timeout(PATIENCE).expect("the cue is answered");
        assert!(matches!(failed, Event::Failed { ticket: 3, .. }));
    }

    #[test]
    fn a_timeline_tells_where_a_track_is_and_when_it_is_somewhere() {
        let at = Instant::now();
        let second = Duration::from_secs(1);
        let timeline = Timeline {
            position: Duration::from_secs(10),
            at,
            playing: true,
        };
        assert_eq!(timeline.position_at(at + second), Duration::from_secs(11));
        assert_eq!(timeline.position_at(at - second), Duration::from_secs(9));
        assert_eq!(timeline.instant_of(Duration::from_secs(12)), at + 2 * second);
        assert_eq!(timeline.instant_of(Duration::from_secs(9)), at - second);
        // Before its start it is at its start, and less than none in seconds.
        let early = Timeline {
            position: Duration::ZERO,
            ..timeline
        };
        assert_eq!(early.position_at(at - second), Duration::ZERO);
        assert!((early.seconds_at(at - second) + 1.0).abs() < 1e-9);
        // Paused, it stays where it is.
        let paused = Timeline {
            playing: false,
            ..timeline
        };
        assert_eq!(paused.position_at(at + second), Duration::from_secs(10));
    }
}
