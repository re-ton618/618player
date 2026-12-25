//! A Linux desktop's sound server, PulseAudio or PipeWire in its place: the
//! outputs it has, and the stream on the one the user chose. ALSA, which
//! the system's default goes through, knows cards and not these.
//!
//! The server is spoken to over one connection of the app's own, which is
//! made with the first question and kept: one who plays on the system's
//! default and never opens the list has none. A dead one is made anew. The
//! connection's thread calls back for the sound as the server asks for it,
//! and sleeps while a stream is stopped.
//!
//! Nothing here waits on the server without a bound, as it may hang: what
//! has an answer that is needed is waited for [`PATIENCE`] long, and the
//! rest is sent and looked after as the engine comes by ([`Stream::tend`]).

use std::cell::RefCell;
use std::ffi::CString;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;
use std::time::{Duration, Instant, SystemTime};

use pulseaudio::protocol::stream::{BufferAttr, StreamFlags};
use pulseaudio::protocol::{
    ChannelMap, PlaybackLatency, PlaybackStreamParams, Prop, Props, PulseError, SampleFormat,
    SampleSpec,
};
use pulseaudio::{AsPlaybackSource, Client, ClientError, PlaybackStream};

use super::Format;
use super::device::{Device, Look};

/// What an id of this server's outputs starts with, before the sink's name.
const ID: &str = "pulseaudio:";
/// How long the server may take to answer.
const PATIENCE: Duration = Duration::from_secs(1);
/// The parts of a second the server asks for at a time. It would else hold
/// two seconds of sound, and a pause or a new volume would be heard that
/// much later.
const PERIODS_PER_SECOND: u32 = 40;
/// How many of them it is to hold, the sink's part among them. PulseAudio
/// gives the sink half of what is beyond two: with no more than those the
/// sink would run as short as it can, and dry sooner. PipeWire holds three.
const PERIODS_HELD: usize = 4;
/// How often the server is asked how late it plays, while it does.
const TIMING_INTERVAL: Duration = Duration::from_millis(100);
/// The sink a server makes up while it has none.
const NO_SINK: &[u8] = b"auto_null";
/// The bytes of a sample, a 32-bit float.
const SAMPLE: usize = size_of::<f32>();

static CLIENT: Mutex<Option<Client>> = Mutex::new(None);
/// A server is being connected to, or was and has not greeted yet.
static CONNECTING: AtomicBool = AtomicBool::new(false);

/// The name of the sink the device of `id` is, when it is one of a server's.
pub(super) fn sink_of(id: &str) -> Option<&str> {
    id.strip_prefix(ID)
}

/// The outputs the server has: none where there is no server. An error is a
/// server that hangs, or an answer that is not understood, as that of one
/// with an HDMI output set to pass on a sound this crate does not know
/// (TrueHD, DTS-HD): one such output keeps them all from being read.
pub(super) fn list() -> Result<Vec<Device>, String> {
    if pulseaudio::socket_path_from_env().is_none() {
        return Ok(Vec::new());
    }
    let sinks = ask(|client| async move { client.list_sinks().await })
        .map_err(|error| error.to_string())?;
    Ok(sinks
        .into_iter()
        .filter(|sink| sink.name.as_bytes() != NO_SINK)
        .map(|sink| Device {
            id: format!("{ID}{}", sink.name.to_string_lossy()),
            name: called(sink.description.as_ref(), &sink.name),
        })
        .collect())
}

fn called(description: Option<&CString>, name: &CString) -> String {
    description.unwrap_or(name).to_string_lossy().into_owned()
}

/// A sink that is there.
pub(super) struct Sink {
    place: Place,
    /// What the desktop calls it.
    pub(super) called: String,
    pub(super) format: Format,
    channels: ChannelMap,
}

/// Which sink it is: one that goes and comes back has the same name and
/// another index.
struct Place {
    name: CString,
    index: u32,
}

impl Place {
    fn found(&self, index: &Result<u32, ClientError>) -> Look {
        match index {
            Ok(index) if *index != self.index => Look::Back,
            Err(ClientError::ServerError(PulseError::NoEntity)) => Look::Gone,
            _ => Look::There,
        }
    }
}

/// The sink called `name`.
pub(super) fn find(name: &str) -> Result<Sink, String> {
    let name = CString::new(name).map_err(|error| error.to_string())?;
    let sink = ask(|client| {
        let name = name.clone();
        async move { client.sink_info_by_name(name).await }
    })
    .map_err(|error| match error {
        ClientError::ServerError(PulseError::NoEntity) => {
            "the audio output device is not connected".to_owned()
        }
        error => format!("audio output: {error}"),
    })?;
    let format = Format {
        rate: sink.sample_spec.sample_rate,
        channels: usize::from(sink.channel_map.num_channels()),
    };
    if format.rate == 0 || format.channels == 0 {
        return Err("audio output has no channels".to_owned());
    }
    Ok(Sink {
        called: called(sink.description.as_ref(), &sink.name),
        place: Place {
            name: sink.name,
            index: sink.index,
        },
        format,
        channels: sink.channel_map,
    })
}

/// A stream on a sink. Dropped, it goes from the server.
pub(super) struct Stream {
    stream: PlaybackStream,
    place: Place,
    clock: Arc<Clock>,
    timing: RefCell<Timing>,
}

type Answer = Pin<Box<dyn Future<Output = Result<PlaybackLatency, ClientError>>>>;

/// How long from now what is given to a stream is heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Delay {
    /// By the server's word.
    Told(Duration),
    /// It has not said since the stream started: what it holds, without
    /// what the sink takes after that.
    Guessed(Duration),
}

/// What the server is asked of how late it plays.
#[derive(Default)]
struct Timing {
    asked: Option<(Instant, Answer)>,
    /// When it last answered.
    told: Option<Instant>,
}

impl Stream {
    /// Opens a stream on `sink`, stopped, of 32-bit floats at its rate and
    /// in its channels. `fill` is called for the next samples whenever the
    /// server asks for some, and told how long from then the first of them
    /// is heard.
    pub(super) fn open(
        sink: Sink,
        mut fill: impl FnMut(&mut [f32], Delay) + Send + 'static,
    ) -> Result<Self, String> {
        let Sink {
            place,
            format,
            channels,
            ..
        } = sink;
        let frame = format.channels * SAMPLE;
        let period = (format.rate / PERIODS_PER_SECOND).max(1) as usize * frame;
        let clock = Arc::new(Clock::new(format, PERIODS_HELD * period));

        let told = clock.clone();
        let mut written = 0_u64;
        // As large as the most that is asked for, which is the first time.
        let mut samples = Vec::new();
        let source = move |bytes: &mut [u8]| {
            samples.resize(bytes.len() / frame * format.channels, 0.0_f32);
            fill(&mut samples, told.delay(written, Instant::now()));
            let (whole, rest) = bytes.split_at_mut(samples.len() * SAMPLE);
            for (bytes, sample) in whole.as_chunks_mut::<SAMPLE>().0.iter_mut().zip(&samples) {
                *bytes = sample.to_ne_bytes();
            }
            rest.fill(0);
            written += bytes.len() as u64;
            // None given is the end, for good.
            bytes.len()
        };

        let mut props = Props::new();
        props.set(Prop::MediaName, c"Playback");
        if let Ok(icon) = CString::new(crate::settings::APP_ID) {
            props.set(Prop::ApplicationIconName, icon);
        }
        let length = |bytes: usize| u32::try_from(bytes).unwrap_or(u32::MAX);
        let params = PlaybackStreamParams {
            sample_spec: SampleSpec {
                format: if cfg!(target_endian = "little") {
                    SampleFormat::Float32Le
                } else {
                    SampleFormat::Float32Be
                },
                channels: u8::try_from(format.channels).unwrap_or(u8::MAX),
                sample_rate: format.rate,
            },
            channel_map: channels,
            sink_index: Some(place.index),
            buffer_attr: BufferAttr {
                target_length: length(PERIODS_HELD * period),
                minimum_request_length: length(period),
                ..BufferAttr::default()
            },
            props,
            flags: StreamFlags {
                start_corked: true,
                adjust_latency: true,
                ..StreamFlags::default()
            },
            ..PlaybackStreamParams::default()
        };
        // On the connection the sink was just found over.
        let client = kept().ok_or_else(|| "audio output: no sound server".to_owned())?;
        let stream = wait_for(client.create_playback_stream(params, source.as_playback_source()))
            .unwrap_or_else(|| {
                // Made after all once the server answers, it goes with the
                // connection.
                forget();
                Err(ClientError::ServerUnavailable)
            })
            .map_err(|error| format!("audio output: {error}"))?;
        clock.holds(stream.buffer_attr().target_length as usize);
        Ok(Self {
            stream,
            place,
            clock,
            timing: RefCell::default(),
        })
    }

    pub(super) fn play(&self) -> Result<(), String> {
        // It stood still: what was known of when it plays is over.
        self.clock.forget();
        *self.timing.borrow_mut() = Timing::default();
        send(self.stream.uncork())
    }

    /// Stops the stream: the server asks for nothing more, and nothing is
    /// asked of it.
    pub(super) fn pause(&self) -> Result<(), String> {
        *self.timing.borrow_mut() = Timing::default();
        send(self.stream.cork())
    }

    /// Asks the server now and then how late it plays, without waiting: to
    /// be called every so often while the stream plays. An error is a
    /// stream that is over, or a server that is gone or hangs.
    pub(super) fn tend(&self) -> Result<(), String> {
        let mut timing = self.timing.borrow_mut();
        let now = Instant::now();
        if timing.asked.is_none() {
            if timing
                .told
                .is_some_and(|told| now.duration_since(told) < TIMING_INTERVAL)
            {
                return Ok(());
            }
            let stream = self.stream.clone();
            let answer: Answer = Box::pin(async move { stream.timing_info().await });
            timing.asked = Some((now, answer));
        }
        let Some((asked, answer)) = &mut timing.asked else {
            return Ok(());
        };
        match answer.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(Ok(told)) => {
                // One that tells nothing is asked again at the next call.
                let tells = self.clock.tell(&told, now, SystemTime::now());
                *timing = Timing {
                    asked: None,
                    told: tells.then_some(now),
                };
                Ok(())
            }
            Poll::Ready(Err(error)) => Err(error.to_string()),
            Poll::Pending if now.duration_since(*asked) > PATIENCE => {
                Err("the sound server does not answer".to_owned())
            }
            Poll::Pending => Ok(()),
        }
    }

    /// Looks for the sink: the server moves the streams of one that goes to
    /// another. A server that does not answer tells nothing: the stream
    /// itself is over then.
    pub(super) fn look(&self) -> Look {
        self.place.found(&ask(|client| {
            let name = self.place.name.clone();
            async move { client.lookup_sink_by_name(name).await }
        }))
    }
}

/// When what is given to a stream is heard, as the server tells it: without
/// waiting, to the callback that gives it.
struct Clock {
    since: Instant,
    bytes_per_second: i64,
    /// When the first byte ever given is or would have been heard had the
    /// stream played from there to here, in nanoseconds after `since`; or
    /// [`Self::UNKNOWN`].
    first: AtomicI64,
    /// What the server holds ahead of what it plays, in nanoseconds.
    held: AtomicI64,
}

impl Clock {
    const UNKNOWN: i64 = i64::MIN;

    fn new(format: Format, held: usize) -> Self {
        let clock = Self {
            since: Instant::now(),
            bytes_per_second: i64::from(format.rate) * (format.channels * SAMPLE) as i64,
            first: AtomicI64::new(Self::UNKNOWN),
            held: AtomicI64::new(0),
        };
        clock.holds(held);
        clock
    }

    fn nanoseconds(&self, bytes: i64) -> i64 {
        let nanoseconds = i128::from(bytes) * 1_000_000_000 / i128::from(self.bytes_per_second);
        i64::try_from(nanoseconds).unwrap_or(i64::MAX)
    }

    fn after(&self, at: Instant) -> i64 {
        i64::try_from(at.saturating_duration_since(self.since).as_nanos()).unwrap_or(i64::MAX)
    }

    fn holds(&self, bytes: usize) {
        let held = self.nanoseconds(i64::try_from(bytes).unwrap_or(i64::MAX));
        self.held.store(held, Ordering::Relaxed);
    }

    fn forget(&self) {
        self.first.store(Self::UNKNOWN, Ordering::Relaxed);
    }

    /// The server told `told`, which is read at `now`, `clock` on the clock
    /// on the wall: a moment after it was so. False when that is nothing to
    /// go by: the stream does not play yet, and what is told is of before
    /// it was stopped, or the answer has lain about.
    fn tell(&self, told: &PlaybackLatency, now: Instant, clock: SystemTime) -> bool {
        let ago = clock.duration_since(told.remote_time).unwrap_or_default();
        if !told.playing || ago > PATIENCE {
            return false;
        }
        let ago = i64::try_from(ago.as_nanos()).unwrap_or(0);
        let sink = i64::try_from(told.sink_usec.saturating_mul(1_000)).unwrap_or(0);
        // It passes on the byte at `read_offset` then, which the sink has
        // heard that much later.
        let first = self.after(now) - ago + sink - self.nanoseconds(told.read_offset);
        self.first.store(first, Ordering::Relaxed);
        true
    }

    /// How long from `now` the byte given after `written` others is heard.
    fn delay(&self, written: u64, now: Instant) -> Delay {
        let duration = |nanoseconds| Duration::from_nanos(u64::try_from(nanoseconds).unwrap_or(0));
        let first = self.first.load(Ordering::Relaxed);
        if first == Self::UNKNOWN {
            return Delay::Guessed(duration(self.held.load(Ordering::Relaxed)));
        }
        let written = i64::try_from(written).unwrap_or(i64::MAX);
        Delay::Told(duration(first + self.nanoseconds(written) - self.after(now)))
    }
}

/// Sends what `answer` asks and does not wait for it.
fn send(answer: impl Future<Output = Result<(), ClientError>>) -> Result<(), String> {
    match pin!(answer).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(Err(error)) => Err(error.to_string()),
        _ => Ok(()),
    }
}

fn kept() -> Option<Client> {
    CLIENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Lets go of the connection: it is closed once nothing uses it and the
/// server says another word.
fn forget() {
    *CLIENT.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// The server's answer to `question`; asked again over a new connection
/// when the kept one is dead, as after the server started anew.
fn ask<T, F>(question: impl Fn(Client) -> F) -> Result<T, ClientError>
where
    F: Future<Output = Result<T, ClientError>>,
{
    let mut kept = CLIENT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(client) = &*kept {
        match wait_for(question(client.clone())) {
            Some(Err(error)) if is_dead(&error) => *kept = None,
            Some(answer) => return answer,
            None => {
                // It hangs: so would a new connection.
                *kept = None;
                return Err(ClientError::ServerUnavailable);
            }
        }
    }
    let client = connect()?;
    let answer = wait_for(question(client.clone())).ok_or(ClientError::ServerUnavailable)?;
    *kept = Some(client);
    answer
}

/// The connection is over. One whose answer was refused, or not understood,
/// is not: let go of, it would stay open unused, as the server says nothing
/// more on it.
fn is_dead(error: &ClientError) -> bool {
    !matches!(error, ClientError::ServerError(_) | ClientError::Protocol(_))
}

/// Connects on a thread of its own: the server's greeting is waited for
/// with no bound there. While one waits, no other is started.
fn connect() -> Result<Client, ClientError> {
    if CONNECTING.swap(true, Ordering::AcqRel) {
        return Err(ClientError::ServerUnavailable);
    }
    let (sender, connected) = mpsc::channel();
    let waits = std::thread::Builder::new()
        .name("sound-server".to_owned())
        .spawn(move || {
            // What mixers show, and keep this app's volume by.
            let client = CString::new(crate::settings::TITLE)
                .map_err(|_| ClientError::ServerUnavailable)
                .and_then(Client::from_env);
            CONNECTING.store(false, Ordering::Release);
            let _ = sender.send(client);
        });
    if let Err(error) = waits {
        CONNECTING.store(false, Ordering::Release);
        return Err(error.into());
    }
    connected
        .recv_timeout(PATIENCE)
        .unwrap_or(Err(ClientError::ServerUnavailable))
}

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Waits for `answer` on this thread, at most [`PATIENCE`]: none by then.
fn wait_for<T>(answer: impl Future<Output = T>) -> Option<T> {
    let deadline = Instant::now() + PATIENCE;
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut answer = pin!(answer);
    loop {
        if let Poll::Ready(answer) = answer.as_mut().poll(&mut context) {
            return Some(answer);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        std::thread::park_timeout(left);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_tells_a_sink_that_is_gone_from_one_that_is_back_and_no_answer_from_both() {
        let place = Place {
            name: c"headset".to_owned(),
            index: 7,
        };
        assert_eq!(place.found(&Ok(7)), Look::There);
        assert_eq!(place.found(&Ok(9)), Look::Back);
        let missing = ClientError::ServerError(PulseError::NoEntity);
        assert_eq!(place.found(&Err(missing)), Look::Gone);
        assert_eq!(place.found(&Err(ClientError::Disconnected)), Look::There);
    }

    #[test]
    fn a_connection_is_kept_when_its_answer_is_refused_or_not_understood() {
        use pulseaudio::protocol::ProtocolError;

        assert!(!is_dead(&ClientError::ServerError(PulseError::NoEntity)));
        let unknown = ProtocolError::Invalid("invalid format encoding: 0x7".to_owned());
        assert!(!is_dead(&ClientError::Protocol(unknown)));
        assert!(is_dead(&ClientError::Disconnected));
        assert!(is_dead(&ClientError::Io(std::io::ErrorKind::BrokenPipe.into())));
    }

    #[test]
    fn an_answer_is_waited_for_and_one_that_never_comes_is_not_for_long() {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let asked = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            let _ = sender.send(7);
        });
        assert_eq!(wait_for(receiver), Some(Ok(7)));
        asked.join().unwrap();

        let since = Instant::now();
        assert_eq!(wait_for(std::future::pending::<()>()), None);
        assert!(since.elapsed() < PATIENCE * 2);
    }

    #[test]
    fn the_clock_tells_when_what_is_given_is_heard() {
        // 48,000 frames of 8 bytes a second; the server holds 50 ms.
        let format = Format {
            rate: 48_000,
            channels: 2,
        };
        let millisecond = 384;
        let clock = Clock::new(format, 50 * millisecond);
        let start = clock.since;
        let at = |milliseconds| start + Duration::from_millis(milliseconds);
        let told_in = |ms| Delay::Told(Duration::from_millis(ms));
        assert_eq!(clock.delay(0, start), Delay::Guessed(Duration::from_millis(50)));

        // Read 5 ms after it was so: it played the byte at 200 ms, 30 ms
        // before the sink has it heard.
        let wall = SystemTime::now();
        let told = PlaybackLatency {
            sink_usec: 30_000,
            source_usec: 0,
            playing: true,
            local_time: wall,
            remote_time: wall - Duration::from_millis(5),
            write_offset: 250 * millisecond as i64,
            read_offset: 200 * millisecond as i64,
            underrun_for: 0,
            playing_for: 0,
        };
        // Not yet playing, it tells of before; and an old answer is as bad.
        let still = PlaybackLatency {
            playing: false,
            ..told
        };
        assert!(!clock.tell(&still, at(1_005), wall));
        assert!(!clock.tell(&told, at(3_000), wall + Duration::from_secs(2)));
        assert!(matches!(clock.delay(0, at(1_005)), Delay::Guessed(_)));
        assert!(clock.tell(&told, at(1_005), wall));
        // The byte at 250 ms is heard 80 ms after that moment.
        let written = 250 * millisecond as u64;
        assert_eq!(clock.delay(written, at(1_000)), told_in(80));
        // It comes nearer as time passes, and is as far once more is given.
        assert_eq!(clock.delay(written, at(1_020)), told_in(60));
        let more = written + 20 * millisecond as u64;
        assert_eq!(clock.delay(more, at(1_020)), told_in(80));
        // Late already: now.
        assert_eq!(clock.delay(written, at(1_200)), told_in(0));

        // Stopped and started, it is as much as the server holds again.
        clock.forget();
        assert_eq!(clock.delay(more, at(9_000)), Delay::Guessed(Duration::from_millis(50)));
    }

    #[test]
    fn an_id_names_the_servers_sink_and_no_other_systems_device() {
        assert_eq!(sink_of("pulseaudio:bluez_output.AC_12:1"), Some("bluez_output.AC_12:1"));
        assert_eq!(sink_of("wasapi:{0.0.0}"), None);
        assert_eq!(sink_of("alsa:default"), None);
    }

    /// The rest play, silently, on a sound server of their own, which
    /// `scripts/test-sound-server.sh` starts with two sinks and stops,
    /// kills and starts again as they ask: never the one of the desktop.
    mod server {
        use std::path::PathBuf;
        use std::process::Command as Shell;
        use std::sync::mpsc::Receiver;

        use super::*;
        use crate::audio::{Command, Event, Player, test_wav};

        const SINKS: [&str; 2] = ["pulseaudio:test_a", "pulseaudio:test_b"];

        /// Has the script do this to the server.
        fn server(action: &str) -> String {
            let script = std::env::var("PLAYER_TEST_SERVER").expect("run by the script");
            let done = Shell::new(script).arg(action).output().unwrap();
            assert!(done.status.success(), "{action}: {done:?}");
            String::from_utf8(done.stdout).unwrap()
        }

        struct Playing {
            player: Player,
            events: Receiver<Event>,
            ticket: u64,
            _folder: tempfile::TempDir,
        }

        /// The player on the first sink, five minutes of quiet loaded.
        fn playing() -> Playing {
            let folder = tempfile::tempdir().unwrap();
            let path: PathBuf = folder.path().join("quiet.wav");
            std::fs::write(&path, test_wav(44_100, &vec![0_i16; 44_100 * 300])).unwrap();
            let (sender, events) = mpsc::channel();
            let player = Player::spawn(move |event| sender.send(event).is_ok());
            player.send(Command::Output(Some(SINKS[0].to_owned())));
            player.send(Command::Load { ticket: 1, path, level: 0 });
            let playing = Playing {
                player,
                events,
                ticket: 1,
                _folder: folder,
            };
            assert_eq!(playing.output(), Some(SINKS[0].to_owned()));
            playing.position();
            playing
        }

        impl Playing {
            fn next<T>(&self, wanted: impl Fn(Event) -> Option<T>) -> T {
                let deadline = Instant::now() + Duration::from_secs(10);
                loop {
                    let left = deadline.saturating_duration_since(Instant::now());
                    match self.events.recv_timeout(left).expect("it is told in time") {
                        Event::Failed { error, .. } => panic!("it failed: {error}"),
                        event => {
                            if let Some(found) = wanted(event) {
                                return found;
                            }
                        }
                    }
                }
            }

            /// The output it goes to next.
            fn output(&self) -> Option<String> {
                self.next(|event| match event {
                    Event::Output(opened) => Some(opened.chosen),
                    _ => None,
                })
            }

            /// Where it is, once it moved.
            fn position(&self) -> Duration {
                let ticket = self.ticket;
                self.next(|event| match event {
                    Event::Position { ticket: of, position } if of == ticket => Some(position),
                    _ => None,
                })
            }
        }

        /// How often this process's threads woke in `span`, but this one.
        fn wakes(span: Duration) -> u64 {
            let own = std::fs::read_link("/proc/thread-self").unwrap();
            let count = || {
                let tasks = std::fs::read_dir("/proc/self/task").unwrap();
                tasks
                    .filter_map(|task| {
                        let task = task.ok()?;
                        if Some(task.file_name().as_os_str()) == own.file_name() {
                            return None;
                        }
                        let status = std::fs::read_to_string(task.path().join("status")).ok()?;
                        let line = status
                            .lines()
                            .find_map(|line| line.strip_prefix("voluntary_ctxt_switches:"))?;
                        line.trim().parse::<u64>().ok()
                    })
                    .sum::<u64>()
            };
            let before = count();
            std::thread::sleep(span);
            count() - before
        }

        fn count(of: &str) -> usize {
            std::fs::read_dir(format!("/proc/self/{of}")).unwrap().count()
        }

        #[test]
        #[ignore = "needs a sound server of its own: scripts/test-sound-server.sh"]
        fn many_switches_leave_one_connection_one_stream_and_no_thread_behind() {
            let playing = playing();
            let start = playing.position();
            let since = Instant::now();
            let before = (count("task"), count("fd"));
            for turn in 0..60 {
                let sink = SINKS[(turn + 1) % 2].to_owned();
                playing.player.send(Command::Output(Some(sink.clone())));
                assert_eq!(playing.output(), Some(sink));
                playing.position();
            }
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!((count("task"), count("fd")), before);
            assert_eq!(server("clients").trim(), "1");
            assert_eq!(server("streams").trim(), "1");
            // What the turns took of the file is what they took of the time,
            // but for what each new stream has to fill.
            while playing.events.try_recv().is_ok() {}
            let moved = playing.position().saturating_sub(start);
            let took = since.elapsed();
            assert!(moved.abs_diff(took) < took / 5, "{moved:?} in {took:?}");
        }

        /// What a room's guests are kept in step by: clicks are given to the
        /// stream, and the sink's monitor, which hears what the sink plays,
        /// has each about when it was said to be heard.
        #[test]
        #[ignore = "needs a sound server of its own: scripts/test-sound-server.sh"]
        fn what_is_given_is_heard_when_it_is_said_to_be() {
            use std::io::Read;
            use std::process::Stdio;

            let sink = find(sink_of(SINKS[0]).unwrap()).unwrap();
            let format = sink.format;
            let (said, clicks) = mpsc::channel();
            let mut frames = 0;
            let stream = Stream::open(sink, move |samples, delay| {
                let now = Instant::now();
                samples.fill(0.0);
                for (at, frame) in samples.chunks_mut(format.channels).enumerate() {
                    // One each half second.
                    if frames % (format.rate as usize / 2) == 0 && frames > 0 {
                        frame.fill(1.0);
                        let after = Duration::from_secs_f64(at as f64 / f64::from(format.rate));
                        let (Delay::Told(delay) | Delay::Guessed(delay)) = delay;
                        let _ = said.send(now + delay + after);
                    }
                    frames += 1;
                }
            })
            .unwrap();
            let mut monitor = Shell::new("parec")
                .args(["-d", "test_a.monitor", "--format=float32ne", "--channels=1"])
                .args(["--latency-msec=5", "--raw"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut heard = monitor.stdout.take().unwrap();
            let (sender, arrived) = mpsc::channel();
            std::thread::spawn(move || {
                let mut bytes = [0_u8; 4_096];
                while let Ok(read @ 1..) = heard.read(&mut bytes) {
                    let samples = bytes[..read].as_chunks::<SAMPLE>().0;
                    // Quiet, as the mixer may have been left by a test.
                    if samples.iter().any(|&sample| f32::from_ne_bytes(sample) > 0.01) {
                        let _ = sender.send(Instant::now());
                    }
                }
            });
            std::thread::sleep(Duration::from_millis(500));
            let run = |seconds: u64| {
                stream.play().unwrap();
                let until = Instant::now() + Duration::from_secs(seconds);
                while Instant::now() < until {
                    stream.tend().unwrap();
                    std::thread::sleep(Duration::from_millis(20));
                }
            };
            run(4);
            // Stopped and started, it is as right.
            stream.pause().unwrap();
            std::thread::sleep(Duration::from_secs(1));
            run(4);
            let _ = monitor.kill();
            let _ = monitor.wait();
            let arrived: Vec<_> = arrived.try_iter().collect();
            let mut off = Vec::new();
            for said in clicks.try_iter() {
                let nearest = arrived
                    .iter()
                    .map(|&at| seconds(at, said) * 1_000.0)
                    .min_by(|a, b| a.abs().total_cmp(&b.abs()));
                off.extend(nearest.filter(|off| off.abs() < 240.0));
            }
            println!("heard after it was said, in ms: {off:.1?}");
            assert!(off.len() >= 12, "{off:?}");
            // The monitor tells a cycle or two of the sink later.
            off.sort_by(f64::total_cmp);
            let median = off[off.len() / 2];
            assert!((-10.0..60.0).contains(&median), "{median}");
            let steady = off.iter().filter(|off| (**off - median).abs() < 15.0).count();
            assert!(steady * 10 >= off.len() * 8, "{off:?}");
        }

        fn seconds(at: Instant, from: Instant) -> f64 {
            if at >= from {
                at.duration_since(from).as_secs_f64()
            } else {
                -from.duration_since(at).as_secs_f64()
            }
        }

        #[test]
        #[ignore = "needs a sound server of its own: scripts/test-sound-server.sh"]
        fn nothing_wakes_while_paused() {
            let playing = playing();
            assert!(wakes(Duration::from_secs(1)) > 50);
            playing.player.send(Command::Pause);
            std::thread::sleep(Duration::from_secs(1));
            let woke = wakes(Duration::from_secs(5));
            println!("woke {woke} times in 5 s of a pause");
            assert!(woke <= 1, "{woke}");
            playing.player.send(Command::Play);
            playing.position();
            // At the end of the queue as well.
            playing.player.send(Command::Stop);
            std::thread::sleep(Duration::from_secs(1));
            let woke = wakes(Duration::from_secs(5));
            println!("woke {woke} times in 5 s of nothing");
            assert!(woke <= 1, "{woke}");
        }

        #[test]
        #[ignore = "needs a sound server of its own: scripts/test-sound-server.sh"]
        fn a_server_that_hangs_leaves_the_engine_at_work_and_the_default_playing() {
            let playing = playing();
            let at = playing.position();
            server("stop");
            let since = Instant::now();
            assert_eq!(playing.output(), None);
            let took = since.elapsed();
            println!("on the default {took:?} after the server hung");
            assert!(took < Duration::from_secs(5), "{took:?}");
            let on = playing.position();
            assert!(on.saturating_sub(at) < Duration::from_secs(3), "{at:?} to {on:?}");

            // Commands are taken while it hangs, each in its time.
            let mut playing = playing;
            for ticket in 2..5 {
                let since = Instant::now();
                playing.player.send(Command::Pause);
                playing.player.send(Command::Play);
                playing.player.send(Command::Seek {
                    ticket,
                    position: Duration::from_secs(30),
                });
                playing.ticket = ticket;
                assert!(playing.position() >= Duration::from_secs(29));
                println!("a pause, a play and a seek took {:?}", since.elapsed());
                assert!(since.elapsed() < Duration::from_secs(3));
            }

            // It goes on, and so does the chosen output at the next Play.
            server("continue");
            std::thread::sleep(Duration::from_millis(500));
            while playing.events.try_recv().is_ok() {}
            playing.player.send(Command::Pause);
            playing.player.send(Command::Play);
            assert_eq!(playing.output(), Some(SINKS[0].to_owned()));
            playing.position();
            std::thread::sleep(Duration::from_millis(500));
            assert_eq!(server("clients").trim(), "1");
        }

        #[test]
        #[ignore = "needs a sound server of its own: scripts/test-sound-server.sh"]
        fn a_server_that_hangs_as_one_song_fades_into_the_next_is_noticed() {
            let mut playing = playing();
            playing.player.send(Command::Queue {
                ticket: 2,
                path: playing._folder.path().join("quiet.wav"),
                level: 0,
                fade: Duration::from_secs(12),
            });
            // Two seconds into the twelve they overlap for.
            playing.player.send(Command::Seek {
                ticket: 3,
                position: Duration::from_secs(287),
            });
            playing.ticket = 3;
            let mut into = playing.position();
            while into < Duration::from_secs(290) {
                // The next song is the one told of once it is heard.
                match playing.events.recv_timeout(Duration::from_secs(5)).unwrap() {
                    Event::Position { ticket: 3, position } => into = position,
                    Event::Started { ticket: 2, .. } => break,
                    _ => {}
                }
            }
            server("stop");
            let since = Instant::now();
            let output = playing.output();
            let took = since.elapsed();
            server("continue");
            assert_eq!(output, None);
            println!("on the default {took:?} after the server hung in a fade");
            assert!(took < Duration::from_secs(5), "{took:?}");
        }

        #[test]
        #[ignore = "needs a sound server of its own: scripts/test-sound-server.sh"]
        fn a_server_that_starts_anew_has_the_chosen_output_play_on() {
            let playing = playing();
            for round in 0..3 {
                server("restart");
                let mut to = playing.output();
                if to.is_none() {
                    // It was not there yet: at the next Play.
                    std::thread::sleep(Duration::from_secs(2));
                    while playing.events.try_recv().is_ok() {}
                    playing.player.send(Command::Pause);
                    playing.player.send(Command::Play);
                    to = playing.output();
                }
                assert_eq!(to, Some(SINKS[0].to_owned()), "round {round}");
                playing.position();
                std::thread::sleep(Duration::from_millis(1_200));
            }
        }

        #[test]
        #[ignore = "needs a sound server of its own: scripts/test-sound-server.sh"]
        fn the_mixer_knows_the_app_by_its_name_and_keeps_its_volume() {
            {
                let _playing = playing();
                assert_eq!(server("name").trim(), crate::settings::TITLE);
                server("quieter");
                std::thread::sleep(Duration::from_millis(1_500));
            }
            // Gone, and started again as another run is.
            forget();
            std::thread::sleep(Duration::from_secs(1));
            assert_eq!(server("streams").trim(), "0");
            let _playing = playing();
            std::thread::sleep(Duration::from_millis(500));
            assert_eq!(server("volume").trim(), "37%");
        }
    }
}
