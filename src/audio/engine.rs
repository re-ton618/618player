//! The engine's thread: takes the app's commands, keeps the output's ring
//! full of the loaded file's frames, and reports where playback is.
//!
//! A room's track ([`Command::Stream`]) is a file that is still arriving,
//! heard where its host has it: the engine opens what has arrived of it at
//! the place the room is in, learns from the output when its frames are
//! heard, and from then on trims its pace so that it stays there. Nothing
//! here waits for the file: what has not arrived is tried again once more
//! has.

use std::collections::VecDeque;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use super::arriving::Arriving;
use super::convert::Converter;
use super::decoder::{Decoder, Lack};
use super::equalizer::Curve;
use super::mix::{Mix, block_frames};
use super::device::Look;
use super::output::{Feed, Output};
use super::{Clock, Command, Event, Format, Heard, Hush, Timeline};

/// How often the ring is topped up while it drains.
const FILL_INTERVAL: Duration = Duration::from_millis(20);
/// The least two files overlap by, where they do: a shorter one would be
/// heard as a slip.
const LEAST_OVERLAP: Duration = Duration::from_secs(1);
/// How much sooner than it has to a file's end begins to be held back, as
/// the length its container tells may be more than it has.
const HOLD_AHEAD: Duration = Duration::from_secs(1);
/// The least change of position worth reporting.
const POSITION_STEP: Duration = Duration::from_millis(200);
/// What a silent output is given to fade out before its stream rests.
const REST_DELAY: Duration = Duration::from_millis(250);
/// An output that breaks again this soon after it was opened is given up.
const REOPEN_INTERVAL: Duration = Duration::from_secs(1);
/// How often it is looked, while it plays, whether a chosen output device
/// is still there, where nothing else tells.
const LOOK_INTERVAL: Duration = Duration::from_secs(1);

/// How far ahead of now a room's track is opened: the time it takes to
/// open it, and for the output to say when it hears it.
const LEAD: Duration = Duration::from_millis(150);
/// The silence a room's track starts with in its feed, and what is added
/// to it while the output has not said when it takes the feed.
const SILENCE: Duration = Duration::from_millis(40);
/// How long the output has to say so before the track plays on as it is;
/// and how long it is let run on silence first, as what an output says
/// while it starts is not yet how late it plays.
const ALIGN_PATIENCE: Duration = Duration::from_secs(1);
const SETTLE: Duration = Duration::from_millis(80);
/// What a room's track fades in over, once it is where the room is.
const FADE: Duration = Duration::from_millis(10);
/// How far from the room a track may be heard, in seconds, before it is
/// opened again where the room is; and for how long, as one measure may
/// be off.
const MOST_OFF: f64 = 0.080;
const OFF_PATIENCE: Duration = Duration::from_millis(400);
/// How much of a measure of how far off the track is moves the one that
/// is reckoned with.
const OFF_SHARE: f64 = 0.1;
/// How often the pace is trimmed, the seconds it is to take to bring the
/// track back to where the room is, and how far from its own pace the
/// track goes for it: a twentieth of a semitone, which nobody hears.
const TRIM_INTERVAL: Duration = Duration::from_millis(500);
const TRIM_SECONDS: f64 = 5.0;
const MOST_TRIM: f64 = 0.003;
/// How long after a room's track was looked for the log is told how near
/// the room it is held.
const SETTLED: Duration = Duration::from_secs(20);
/// How long a room's track may take to be heard before it is said to wait.
const WAIT_SAID: Duration = Duration::from_millis(400);
/// How far into the queued track the room may be for the loaded one to be
/// let run out into it, rather than cut.
const HAND_OVER: f64 = 3.0;

/// Tells the system's log what became of a room's track: stderr on a
/// computer, the log on a phone, which drops stderr. Said when the track is
/// looked for again or given up, not as it plays.
fn note(said: std::fmt::Arguments<'_>) {
    crate::platform::report_error(&format!("Playback: {said}"));
}

pub(super) fn run(commands: Receiver<Command>, emit: impl FnMut(Event) -> bool, clock: Clock) {
    let mut engine = Engine::new(emit, clock);

    while engine.listening {
        let command = match engine.wait() {
            Some(wait) if wait.is_zero() => match commands.try_recv() {
                Ok(command) => Some(command),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            },
            Some(wait) => match commands.recv_timeout(wait) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match commands.recv() {
                Ok(command) => Some(command),
                Err(_) => return,
            },
        };

        // Everything asked so far.
        let pending: Vec<Command> = command.into_iter().chain(commands.try_iter()).collect();
        engine.handle_all(pending);

        engine.advance();
    }
}

struct Engine<E> {
    emit: E,
    /// Somebody still takes the events.
    listening: bool,
    /// Opened with the first file, and again when it breaks.
    output: Option<Output>,
    /// The output device the user chose: none for the system's default,
    /// which also stands in while the chosen one is not there.
    device: Option<String>,
    /// Opens an output: [`Output::open`], but in the tests.
    open_output: fn(Option<&str>) -> Result<Output, String>,
    /// When the chosen device was last looked for.
    looked_at: Option<Instant>,
    /// That look did not find it.
    missed: bool,
    /// The output is to be where it should once no two files overlap: it
    /// would drop the one that ends.
    unsettled: bool,
    session: Option<Session>,
    /// The room's track that is followed, while one is: the session is
    /// then of it.
    stream: Option<Stream>,
    playing: bool,
    /// The volume's factor, and what holds the sound down apart from it.
    gain: f32,
    hush: Hush,
    /// What the equalizer plays, on this output and the next one opened.
    curve: Curve,
    /// When the silent output's stream may rest.
    rest_at: Option<Instant>,
    /// When the output was last opened.
    opened_at: Option<Instant>,
    /// Where what is heard is told.
    clock: Clock,
}

/// A room's track, and how far the engine is in following it.
struct Stream {
    ticket: u64,
    source: Arriving,
    /// What it plays at ([`Command::Level`]).
    level: i32,
    /// Where the room is in it.
    timeline: Timeline,
    phase: Phase,
    /// When it last began to be looked for.
    since: Instant,
    /// Its start was reported.
    started: bool,
    /// It was said to wait.
    waiting: bool,
    /// How near the room it is held was told the log, since it was last
    /// looked for.
    settled: bool,
    /// The track queued behind it, and the one queued behind that while
    /// the room is in the queued one already and this player still runs
    /// out into it.
    next: Option<Queued>,
    after: Option<Queued>,
    /// Where the room is in the queued track, told while the loaded one
    /// was still running out into it.
    ahead: Option<(u64, Timeline)>,
    /// How far from the room the track is heard, in seconds, evened out;
    /// since when it is too far; and when its pace was last trimmed.
    off: Option<f64>,
    off_since: Option<Instant>,
    trimmed_at: Instant,
}

/// A room's track queued behind the one that is heard.
struct Queued {
    ticket: u64,
    source: Arriving,
    level: i32,
    /// How much of it had arrived when it was last tried to be opened.
    tried: Option<u64>,
}

/// How far the engine is in following a room's track.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    /// No decoder reads where the room is yet: one is tried whenever more
    /// of the file than at the last try has arrived.
    Seeking { tried: Option<u64> },
    /// A decoder waits at `landed`, and silence flows until the output has
    /// said when it takes the feed.
    Aligning { landed: Duration, since: Instant },
    Playing,
    /// The room is paused.
    Held,
    /// The room is past the track's end.
    Over,
}

impl Stream {
    fn new(ticket: u64, source: Arriving, level: i32, timeline: Timeline) -> Self {
        let now = Instant::now();
        Self {
            ticket,
            source,
            level,
            timeline,
            phase: Phase::Seeking { tried: None },
            since: now,
            started: false,
            waiting: false,
            settled: false,
            next: None,
            after: None,
            ahead: None,
            off: None,
            off_since: None,
            trimmed_at: now,
        }
    }

    /// Has the track looked for again, where the room is now.
    fn seek(&mut self) {
        self.phase = Phase::Seeking { tried: None };
        self.since = Instant::now();
        self.settled = false;
        self.off = None;
        self.off_since = None;
        // Opened for the session that goes, the queued one is opened again
        // for the next: nothing more of it may be coming.
        if let Some(next) = &mut self.next {
            next.tried = None;
        }
    }
}

/// The file that is heard, and the feed its frames go out in. It stays
/// loaded at its end, so that a seek back into it plays on.
struct Session {
    ticket: u64,
    /// The file, when it is one of the user's own.
    path: Option<Arc<Path>>,
    decoder: Decoder,
    /// What the file plays at ([`Command::Level`]).
    level: i32,
    /// The feed holds frames at another level than they are to play at.
    stale: bool,
    /// The decoder reached the end; the feed may still hold frames.
    decoded: bool,
    /// Where in the file the feed's frame `origin` is from.
    base: Duration,
    origin: u64,
    /// The end was reported.
    finished: bool,
    reported: Option<Duration>,
    /// The file that plays on in the same feed when this one ends.
    next: Option<Next>,

    feed: Feed,
    /// Brings frames to the output's layout; made for the layout of the
    /// first ones, and again when a file comes in another.
    converter: Option<Converter>,
    /// Converted samples the ring had no room for, from `queued_from` on.
    queued: Vec<f32>,
    queued_from: usize,
    /// The frames converted for this feed so far, but for those held back.
    fed: u64,
    /// The file's last frames, held back for the next one to come in over,
    /// and the frame of the file they began to be at. They are held until
    /// it was decoded to its end, wherever its container has that; the
    /// more of them the nearer that is, so that it is never decoded much
    /// faster than it plays.
    held: VecDeque<f32>,
    held_from: Option<u64>,
    /// What mixes the file that is decoded with the end of the one before
    /// it, and the feed's frames they overlap at.
    mix: Option<Mix>,
    overlap: Range<u64>,

    /// A room's track: its pace is trimmed, by `pace` now and by what
    /// `paces` tell before.
    trimmed: bool,
    pace: f64,
    paces: Vec<Pace>,
    /// Nothing is decoded for now: silence stands in the feed until the
    /// output has said when it takes it.
    holding: bool,
    /// The frames the file still fades in over.
    fade: usize,
    /// Too little of an arriving file lies ahead for more to be decoded.
    starving: bool,
    /// The decoder was stopped by what has not arrived of its file.
    lacked: bool,
    /// Why the file that is heard could not be decoded to its end, when
    /// that is not its end: kept of a file of this player's own that is
    /// read as a room's, which alone is given up for it.
    broke: Option<String>,
    /// Where the file before ended, in seconds, as this one took over.
    handed: Option<f64>,
}

/// From the feed's frame `frame` on, which is from `at` seconds into the
/// file, the file plays `pace` times as fast as its own rate has it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pace {
    frame: u64,
    at: f64,
    pace: f64,
}

/// A file queued behind the one that is heard.
struct Next {
    ticket: u64,
    decoder: Decoder,
    level: i32,
    /// How long before the end of the one that is heard it comes in.
    fade: Duration,
    /// The feed's frame its first one is, once it has begun to be decoded.
    start: Option<u64>,
    decoded: bool,
    /// Why it could not be decoded to its end ([`Session::broke`]).
    broke: Option<String>,
}

impl<E: FnMut(Event) -> bool> Engine<E> {
    fn new(emit: E, clock: Clock) -> Self {
        Self {
            emit,
            listening: true,
            output: None,
            device: None,
            open_output: Output::open,
            looked_at: None,
            missed: false,
            unsettled: false,
            session: None,
            stream: None,
            playing: false,
            gain: 1.0,
            hush: Hush::Off,
            curve: Curve::FLAT,
            rest_at: None,
            opened_at: None,
            clock,
        }
    }

    fn emit(&mut self, event: Event) {
        if !(self.emit)(event) {
            self.listening = false;
        }
    }

    /// How long nothing needs doing without a command: forever (`None`)
    /// when nothing plays.
    fn wait(&self) -> Option<Duration> {
        let rest = self
            .rest_at
            .map(|at| at.saturating_duration_since(Instant::now()));
        let draining = self.playing
            && self
                .session
                .as_ref()
                .is_some_and(|session| !session.finished);
        let following = self.playing
            && self.stream.as_ref().is_some_and(|stream| {
                stream.timeline.playing && !matches!(stream.phase, Phase::Held | Phase::Over)
            });
        if draining || following {
            Some(FILL_INTERVAL)
        } else {
            rest
        }
    }

    /// Handles all that was asked, in order. A seek that another seek or a
    /// load follows is skipped: dragging the position asks for many.
    fn handle_all(&mut self, pending: Vec<Command>) {
        let last_move = pending.iter().rposition(|command| {
            matches!(
                command,
                Command::Seek { .. }
                    | Command::Load { .. }
                    | Command::Cue { .. }
                    | Command::Stream { .. }
            )
        });
        // As is an output that another is chosen after: each takes a moment
        // to open.
        let last_output = pending
            .iter()
            .rposition(|command| matches!(command, Command::Output(_)));
        for (index, command) in pending.into_iter().enumerate() {
            let last = match command {
                Command::Seek { .. } => last_move,
                Command::Output(_) => last_output,
                _ => None,
            };
            let superseded = last.is_some_and(|last| index < last);
            if !superseded {
                self.handle(command);
            } else if let Command::Seek { ticket, .. } = command {
                // What follows it names the file by it all the same.
                self.rename(ticket);
            }
        }
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Load {
                ticket,
                path,
                level,
            } => match self.load(ticket, &path, level) {
                Ok(duration) => {
                    self.emit(Event::Started { ticket, duration });
                    self.set_playing(true);
                }
                Err(error) => {
                    self.silence();
                    self.emit(Event::Failed { ticket, error });
                }
            },
            Command::Cue {
                ticket,
                path,
                position,
                level,
            } => match self.load(ticket, &path, level) {
                Ok(duration) => {
                    self.emit(Event::Started { ticket, duration });
                    self.seek(ticket, position);
                    // Loaded and silent until it is played.
                    self.set_playing(false);
                }
                Err(error) => {
                    self.silence();
                    self.emit(Event::Failed { ticket, error });
                }
            },
            Command::Queue {
                ticket,
                path,
                level,
                fade,
            } => self.queue(ticket, &path, level, fade),
            Command::Unqueue => self.unqueue(),
            Command::Stream {
                ticket,
                source,
                timeline,
            } => {
                self.session = None;
                self.silence();
                // The room takes the output over: heard once it arrives.
                self.playing = true;
                self.rest_at = None;
                self.stream = Some(Stream::new(ticket, source, 0, timeline));
            }
            Command::QueueStream { ticket, source } => {
                let queued = Queued {
                    ticket,
                    source,
                    level: 0,
                    tried: None,
                };
                // The room is in the queued track, into which this player
                // still runs out: this one follows that, and nothing is
                // taken back out of the feed.
                let handing = self.stream.as_ref().is_some_and(|stream| {
                    stream.ahead.is_some()
                        && stream.next.as_ref().is_some_and(|next| next.ticket != ticket)
                });
                if handing {
                    if let Some(stream) = &mut self.stream {
                        stream.after = Some(queued);
                    }
                } else {
                    self.unqueue();
                    if let Some(stream) = &mut self.stream {
                        stream.next = Some(queued);
                    }
                }
            }
            Command::Follow { ticket, timeline } => self.told(ticket, timeline),
            Command::Play => {
                // The chosen device may be back, or have gone in the pause.
                if !self.playing && !self.leave_lost_device() {
                    self.settle_in_time();
                }
                if let Some(stream) = &mut self.stream {
                    // Back where the room is by now, not where it was left.
                    if !self.playing {
                        stream.seek();
                        self.session = None;
                        self.playing = true;
                        self.rest_at = None;
                    }
                } else if self.session.is_some() {
                    self.set_playing(true);
                }
            }
            Command::Pause => {
                self.set_playing(false);
                // A desktop pauses what plays when its device goes: nothing
                // looks for that in the pause.
                self.leave_lost_device();
            }
            Command::Seek { ticket, position } => {
                // A room's track is where its host has it.
                if self.stream.is_none() {
                    self.seek(ticket, position);
                }
            }
            Command::Level { ticket, level } => self.level(ticket, level),
            Command::Volume(percent) => {
                self.gain = super::gain(percent);
                self.set_loudness();
            }
            Command::Hush(hush) => {
                self.hush = hush;
                self.set_loudness();
            }
            Command::Equalizer(curve) => {
                self.curve = curve;
                if let Some(output) = &self.output {
                    output.set_equalizer(curve);
                }
            }
            Command::Output(device) => {
                let changed = self.device != device;
                self.device = device;
                if changed {
                    // A new choice, whatever the output did before it.
                    self.opened_at = None;
                }
                // Always answered: by the output that is opened, or by the
                // one there is, which is the right one already.
                if !(changed && self.settle_in_time())
                    && let Some(output) = &self.output
                {
                    let opened = output.opened().clone();
                    self.emit(Event::Output(opened));
                }
            }
            Command::Stop => {
                self.session = None;
                self.stream = None;
                self.silence();
            }
        }
    }

    /// Replaces the loaded file, and tells the new one's length.
    fn load(&mut self, ticket: u64, path: &Path, level: i32) -> Result<Option<Duration>, String> {
        self.session = None;
        self.stream = None;
        let decoder = Decoder::open(path)?;
        let duration = decoder.duration();
        self.settle_output();
        let feed = self.ensure_output()?.begin();
        let mut session = Session::new(ticket, decoder, feed);
        session.level = level;
        self.session = Some(session);
        Ok(duration)
    }

    /// Has the file at `path` play on when the loaded one ends. One that
    /// does not open is left out: the loaded file then just ends.
    fn queue(&mut self, ticket: u64, path: &Path, level: i32, fade: Duration) {
        if self.stream.is_some() || self.session.as_ref().is_none_or(|session| session.finished) {
            return;
        }
        self.unqueue();
        let next = match Decoder::open(path) {
            Ok(decoder) => Some(Next {
                ticket,
                decoder,
                level,
                fade,
                start: None,
                decoded: false,
                broke: None,
            }),
            Err(error) => {
                eprintln!("Queued file failed to open: {error}");
                None
            }
        };
        if let Some(session) = &mut self.session {
            session.next = next;
        }
    }

    /// Takes the queued file back: the loaded one ends with nothing
    /// behind it.
    fn unqueue(&mut self) {
        if let Some(stream) = &mut self.stream {
            stream.next = None;
            stream.after = None;
            stream.ahead = None;
            // In the feed already, behind a room's track: the track is
            // opened again without it.
            if self
                .session
                .as_ref()
                .is_some_and(|session| session.next_start().is_some())
            {
                stream.seek();
                self.session = None;
            } else if let Some(session) = &mut self.session {
                session.next = None;
            }
            return;
        }
        if let (Some(session), Some(output)) = (&mut self.session, &self.output) {
            session.unqueue(output.format(), || output.begin());
        }
    }

    /// Moves within the loaded file; false when it could not.
    fn seek(&mut self, ticket: u64, position: Duration) -> bool {
        let (Some(session), Some(output)) = (&mut self.session, &self.output) else {
            return false;
        };
        session.seek(ticket, position, || output.begin())
    }

    /// The loaded file goes by `ticket`, of a seek in it that another one
    /// made needless.
    fn rename(&mut self, ticket: u64) {
        if self.stream.is_none()
            && let Some(session) = &mut self.session
        {
            session.ticket = ticket;
        }
    }

    /// Has the file loaded or queued with `ticket` play at `level`.
    fn level(&mut self, ticket: u64, level: i32) {
        // A room's track is opened again and again: it keeps its level for
        // the next time, and the queued ones for the first.
        if let Some(stream) = &mut self.stream {
            if stream.ticket == ticket {
                stream.level = level;
            }
            for queued in [&mut stream.next, &mut stream.after].into_iter().flatten() {
                if queued.ticket == ticket {
                    queued.level = level;
                }
            }
        }
        if let Some(session) = &mut self.session {
            session.set_level(ticket, level);
        }
    }

    /// Has what the feed holds at another level than it is to play at made
    /// again from what is heard now: the ring holds seconds of it.
    fn make_again(&mut self) {
        let Some(session) = self.session.as_mut().filter(|session| session.stale) else {
            return;
        };
        if let Some(stream) = &mut self.stream {
            // Opened again where the room is by then.
            stream.seek();
            self.session = None;
        } else if let Some(output) = &self.output {
            session.make_again(output.format(), || output.begin());
        }
    }

    /// The room's word on where the track loaded or queued with `ticket`
    /// is.
    fn told(&mut self, ticket: u64, timeline: Timeline) {
        let now = Instant::now();
        let Some(stream) = &mut self.stream else {
            return;
        };
        if stream.ticket == ticket {
            let was = std::mem::replace(&mut stream.timeline, timeline);
            if !timeline.playing {
                // The room paused: silent, and shown where it paused.
                if stream.phase != Phase::Held {
                    stream.phase = Phase::Held;
                    self.session = None;
                    self.rest_at = Some(now + REST_DELAY);
                    if let Some(output) = &self.output {
                        output.set_playing(false);
                    }
                    let position = timeline.position;
                    self.emit(Event::Position { ticket, position });
                }
                return;
            }
            // A leap is the host's doing (a seek): followed at once. What
            // is less is drift, and trimmed away.
            let leap = timeline.seconds_at(now) - was.seconds_at(now);
            let leapt = leap.abs() > MOST_OFF;
            if leapt && was.playing {
                note(format_args!(
                    "the room is {:+.0} ms from where it was: its track is opened there",
                    leap * 1000.0
                ));
            }
            match stream.phase {
                Phase::Held | Phase::Over => {
                    stream.seek();
                    self.session = None;
                }
                Phase::Playing | Phase::Aligning { .. } if leapt || !was.playing => {
                    stream.seek();
                    self.session = None;
                }
                Phase::Seeking { .. } if leapt => stream.phase = Phase::Seeking { tried: None },
                _ => {}
            }
            return;
        }
        if stream.next.as_ref().is_none_or(|next| next.ticket != ticket) {
            return;
        }
        // The room is in the queued track. When the loaded one is running
        // out into it here as well, it is let: no gap is cut into that.
        let handing = self
            .session
            .as_ref()
            .is_some_and(|session| session.next_start().is_some())
            && timeline.playing
            && timeline.seconds_at(now) < HAND_OVER;
        if handing {
            stream.ahead = Some((ticket, timeline));
        } else if let Some(next) = stream.next.take() {
            *stream = Stream::new(next.ticket, next.source, next.level, timeline);
            self.session = None;
            if let Some(output) = &self.output {
                drop(output.begin());
            }
        }
    }

    /// Fills the ring, reports the position and the end, and looks after
    /// the output.
    fn advance(&mut self) {
        // While songs overlap as well: a server that hangs is to be noticed.
        if self.playing
            && let Some(output) = &self.output
        {
            output.tend();
        }
        if self.output.as_ref().is_some_and(Output::failed)
            || (!self.overlaps() && self.device_left())
        {
            self.reopen_output();
        }
        self.make_again();

        if let Some(mut stream) = self.stream.take()
            && self.follow(&mut stream)
        {
            self.stream = Some(stream);
        }

        let mut went_on = false;
        if let (Some(session), Some(output)) = (&mut self.session, &self.output) {
            let events = session.advance(output.format());
            for event in events.into_iter().flatten() {
                went_on |= matches!(event, Event::Started { .. });
                self.emit(event);
            }
        }
        self.hand_over();
        // The next track began: the chosen device may be back.
        if went_on || self.unsettled {
            self.settle_in_time();
        }
        self.tell_clock();
        crate::diagnostics::audio_tick();

        // Over with even where there is no output to rest: what stays due
        // is never waited for, and the thread would run without a pause.
        if self.rest_at.is_some_and(|at| at <= Instant::now()) {
            self.rest_at = None;
            if let Some(output) = &self.output {
                output.rest();
            }
        }
    }

    /// Keeps a room's track where the room is: opens it there once enough
    /// of it has arrived, starts it when the output says it is heard, and
    /// trims its pace from then on. False when the track is given up.
    fn follow(&mut self, stream: &mut Stream) -> bool {
        let now = Instant::now();
        if !self.playing || !stream.timeline.playing {
            return true;
        }
        match stream.phase {
            Phase::Seeking { tried } => {
                if stream.source.is_gone() {
                    return self.give_up(stream, "the room took the track back".to_owned());
                }
                let version = stream.source.version();
                if tried == Some(version) {
                    self.say_waiting(stream, now);
                    return true;
                }
                stream.phase = Phase::Seeking {
                    tried: Some(version),
                };
                self.open(stream, now)
            }
            Phase::Aligning { landed, since } => {
                let (Some(session), Some(output)) = (&mut self.session, &self.output) else {
                    stream.seek();
                    return true;
                };
                let format = output.format();
                match session.feed.taken().filter(|_| since.elapsed() >= SETTLE) {
                    Some(taken) => {
                        // The feed's frame that is heard when the room is
                        // where the decoder waits.
                        let due = stream.timeline.instant_of(landed);
                        let first = taken.frame as f64
                            + seconds_between(taken.heard, due) * f64::from(format.rate);
                        session.release(first, format);
                    }
                    None if since.elapsed() > ALIGN_PATIENCE => {
                        session.release(session.fed as f64, format);
                    }
                    None => {
                        session.keep_silent(format);
                        return true;
                    }
                }
                stream.phase = Phase::Playing;
                stream.trimmed_at = now;
                if std::mem::take(&mut stream.waiting) {
                    let ticket = stream.ticket;
                    self.emit(Event::Waiting {
                        ticket,
                        waiting: false,
                    });
                }
                true
            }
            Phase::Playing => {
                let (Some(session), Some(output)) = (&mut self.session, &self.output) else {
                    stream.seek();
                    return true;
                };
                let format = output.format();
                // A file of this player's own cannot be decoded any further,
                // short of its end: given up, so that the room's is played.
                if session.ticket == stream.ticket
                    && stream.source.was_here()
                    && let Some(error) = session.broke.take()
                {
                    return self.give_up(stream, error);
                }
                // What it takes has not arrived: silent until it has, and
                // then back where the room is by then.
                if session.lacked || (session.starving && session.is_played_out()) {
                    note(format_args!("a room's track waits for more of its file"));
                    self.session = None;
                    stream.seek();
                    stream.since = now.checked_sub(WAIT_SAID).unwrap_or(now);
                    self.say_waiting(stream, now);
                    return true;
                }
                if let Some(error) = session.queue_arriving(&mut stream.next) {
                    // Of a file of this player's own it is told, so that
                    // the room's is queued in its place.
                    if let Some(next) = stream.next.take().filter(|next| next.source.was_here()) {
                        let ticket = next.ticket;
                        self.emit(Event::Failed { ticket, error });
                    }
                    return true;
                }
                let Some(heard) = session.heard_seconds(format, now) else {
                    return true;
                };
                let off = heard - stream.timeline.seconds_at(now);
                let evened = stream
                    .off
                    .map_or(off, |evened| evened + (off - evened) * OFF_SHARE);
                stream.off = Some(evened);
                if off.abs() > MOST_OFF {
                    if stream.off_since.get_or_insert(now).elapsed() > OFF_PATIENCE {
                        note(format_args!(
                            "a room's track is heard {:+.0} ms from the room: opened again",
                            off * 1000.0
                        ));
                        self.session = None;
                        stream.seek();
                    }
                    return true;
                }
                stream.off_since = None;
                // Once it has settled, how near the room it is held.
                if !stream.settled && now.duration_since(stream.since) >= SETTLED {
                    stream.settled = true;
                    note(format_args!(
                        "a room's track is held {:+.1} ms from the room",
                        evened * 1000.0
                    ));
                }
                if now.duration_since(stream.trimmed_at) >= TRIM_INTERVAL {
                    stream.trimmed_at = now;
                    // Ahead of the room it slows, behind it hurries.
                    let trim = (evened / TRIM_SECONDS).clamp(-MOST_TRIM, MOST_TRIM);
                    session.set_pace(1.0 - trim, format);
                }
                true
            }
            Phase::Held | Phase::Over => true,
        }
    }

    /// Opens a room's track a little ahead of where the room is, in a feed
    /// of its own that starts silent. False when the track cannot be
    /// played.
    fn open(&mut self, stream: &mut Stream, now: Instant) -> bool {
        let target = stream.timeline.position_at(now + LEAD);
        let mut decoder = match Decoder::open_arriving(&stream.source) {
            Ok(decoder) => decoder,
            Err(Lack::NotYet) => {
                self.say_waiting(stream, now);
                return true;
            }
            Err(Lack::Failed(error)) => return self.give_up(stream, error),
        };
        let duration = decoder.duration();
        let first = !std::mem::replace(&mut stream.started, true);
        if first {
            let ticket = stream.ticket;
            self.emit(Event::Started { ticket, duration });
        }
        let over = duration.is_some_and(|end| target >= end);
        let landed = if over || target.is_zero() {
            Ok(Duration::ZERO)
        } else {
            decoder.seek_arriving(target)
        };
        let landed = match landed {
            // Found, with too little behind it to play: not yet.
            Ok(_) if !over && decoder.starved() => {
                self.say_waiting(stream, now);
                return true;
            }
            Ok(landed) if !over => landed,
            Err(Lack::NotYet) => {
                self.say_waiting(stream, now);
                return true;
            }
            // A file of this player's own that cannot be read where the
            // room is: given up, so that the room's is played.
            Err(Lack::Failed(error)) if stream.source.was_here() => {
                return self.give_up(stream, error);
            }
            // The room is past the end of what there is of the track.
            Ok(_) | Err(Lack::Failed(_)) => {
                stream.phase = Phase::Over;
                self.session = None;
                return true;
            }
        };
        // Not each time it is opened again, which a device that breaks is
        // one cause of.
        if first {
            self.settle_output();
        }
        let output = match self.ensure_output() {
            Ok(output) => output,
            Err(error) => return self.give_up(stream, error),
        };
        let format = output.format();
        let mut session = Session::new(stream.ticket, decoder, output.begin());
        session.level = stream.level;
        session.hold(landed, format);
        output.set_playing(true);
        self.rest_at = None;
        self.session = Some(session);
        stream.phase = Phase::Aligning { landed, since: now };
        true
    }

    /// A room's track cannot be played: said, and no longer followed.
    fn give_up(&mut self, stream: &Stream, error: String) -> bool {
        note(format_args!("a room's track is given up: {error}"));
        self.session = None;
        self.silence();
        let ticket = stream.ticket;
        self.emit(Event::Failed { ticket, error });
        false
    }

    /// Says a room's track waits for what has not arrived, once it has
    /// for a moment.
    fn say_waiting(&mut self, stream: &mut Stream, now: Instant) {
        if !stream.waiting && now.duration_since(stream.since) >= WAIT_SAID {
            stream.waiting = true;
            let ticket = stream.ticket;
            self.emit(Event::Waiting {
                ticket,
                waiting: true,
            });
        }
    }

    /// The room's queued track took over in the feed: it is the one
    /// followed from here, where the room said it is or, before the room
    /// said, where the track before it ended.
    fn hand_over(&mut self) {
        let (Some(stream), Some(session)) = (&mut self.stream, &mut self.session) else {
            return;
        };
        if session.finished && stream.phase == Phase::Playing {
            stream.phase = Phase::Over;
        }
        if session.ticket == stream.ticket {
            return;
        }
        let Some(next) = stream.next.take().filter(|next| next.ticket == session.ticket) else {
            return;
        };
        let ended = session.handed.take().unwrap_or_default();
        let told = stream.ahead.take().filter(|(ticket, _)| *ticket == next.ticket);
        let timeline = told.map_or_else(
            || Timeline {
                position: Duration::ZERO,
                at: stream
                    .timeline
                    .instant_of(Duration::try_from_secs_f64(ended).unwrap_or_default()),
                playing: true,
            },
            |(_, timeline)| timeline,
        );
        stream.ticket = next.ticket;
        stream.source = next.source;
        stream.level = next.level;
        stream.timeline = timeline;
        stream.next = stream.after.take();
        stream.started = true;
        stream.off = None;
        stream.off_since = None;
    }

    /// Tells the clock what is heard now.
    fn tell_clock(&mut self) {
        let heard = match (&self.session, &self.output) {
            (Some(session), Some(output)) => {
                let (now, format) = (Instant::now(), output.format());
                let playing = self.playing && !session.finished;
                let seconds = session
                    .heard_seconds(format, now)
                    .filter(|_| playing && !session.holding)
                    .unwrap_or_else(|| session.position(format).as_secs_f64());
                // Before its first frame is heard, a file is at its start
                // a moment from now.
                let ahead = Duration::try_from_secs_f64(-seconds).unwrap_or_default();
                Some(Heard {
                    path: session.path.clone(),
                    timeline: Timeline {
                        position: Duration::try_from_secs_f64(seconds).unwrap_or_default(),
                        at: now + ahead,
                        playing,
                    },
                })
            }
            _ => None,
        };
        self.clock.set(heard);
    }

    /// The output, opened when there is none or it broke.
    fn ensure_output(&mut self) -> Result<&Output, String> {
        if self.output.as_ref().is_none_or(Output::failed) {
            self.close_output();
            let output = self.open_somewhere()?;
            self.adopt(output);
        }
        self.output
            .as_ref()
            .ok_or_else(|| "no audio output".to_owned())
    }

    /// An output on the chosen device or, when that is not there, on the
    /// system's default.
    fn open_somewhere(&self) -> Result<Output, String> {
        if let Some(device) = &self.device {
            match (self.open_output)(Some(device)) {
                Ok(output) => return Ok(output),
                Err(error) => note(format_args!("the chosen output is not there: {error}")),
            }
        }
        (self.open_output)(None)
    }

    /// `output` is the one from now on.
    fn adopt(&mut self, output: Output) {
        self.close_output();
        output.set_gain(self.loudness());
        output.set_equalizer(self.curve);
        let now = Instant::now();
        self.opened_at = Some(now);
        self.looked_at = Some(now);
        self.missed = false;
        let opened = output.opened().clone();
        self.output = Some(output);
        self.emit(Event::Output(opened));
    }

    fn close_output(&mut self) {
        if let Some(output) = self.output.take() {
            output.close();
        }
    }

    /// The chosen device is gone and the output was not told: looked for
    /// now and then while it plays. It is left once two looks in a row do
    /// not find it, as a headset that changes its profile is gone for a
    /// moment: the sound server has the sound play elsewhere meanwhile, and
    /// a desktop that pauses for a device that goes has done so by then.
    fn device_left(&mut self) -> bool {
        let Some(output) = &self.output else {
            return false;
        };
        let due = self
            .looked_at
            .is_none_or(|at| at.elapsed() >= LOOK_INTERVAL);
        if !self.playing || !due {
            return false;
        }
        self.looked_at = Some(Instant::now());
        match output.look() {
            Look::There => {
                self.missed = false;
                false
            }
            Look::Back => true,
            Look::Gone => std::mem::replace(&mut self.missed, true),
        }
    }

    /// Goes to another output when the chosen device is not found, at one
    /// look: nothing sounds meanwhile, and what plays next is to be heard.
    /// True when it did.
    fn leave_lost_device(&mut self) -> bool {
        let lost = self
            .output
            .as_ref()
            .is_some_and(|output| output.look() != Look::There);
        if lost {
            self.reopen_output();
        }
        lost
    }

    /// Whether the end of one file is heard under the start of the next.
    fn overlaps(&self) -> bool {
        self.session.as_ref().is_some_and(Session::overlaps)
    }

    /// As [`Self::settle_output`], but while it plays once no two files
    /// overlap: what goes on on another output is the file that came in,
    /// alone. In a pause that is not heard, and Play is to be on the right
    /// one. True as well when it is yet to tell of another one.
    fn settle_in_time(&mut self) -> bool {
        self.unsettled = self.playing && self.overlaps();
        if self.unsettled {
            let output = self.output.as_ref();
            return output.is_some_and(|output| output.opened().chosen != self.device);
        }
        self.settle_output()
    }

    /// Has the output, once there is one, on the device it is to be on, and
    /// what is loaded go on there. A chosen device that is not there leaves
    /// the system's default playing. True when it told which output it is,
    /// as it does unless that was the right one.
    fn settle_output(&mut self) -> bool {
        let Some(output) = &self.output else {
            return false;
        };
        if output.failed() {
            self.reopen_output();
            return true;
        }
        if output.opened().chosen == self.device {
            return false;
        }
        // Opened before the one there is goes, which plays on when it fails.
        let settled = match (self.open_output)(self.device.as_deref()) {
            // On a device that was chosen before this one.
            Err(_) if self.device.is_some() && output.opened().chosen.is_some() => {
                (self.open_output)(None)
            }
            settled => settled,
        };
        match settled {
            Ok(output) => {
                let position = self.position();
                self.adopt(output);
                self.go_on(Ok(()), position);
            }
            Err(error) => {
                note(format_args!("the output stays where it is: {error}"));
                let opened = output.opened().clone();
                self.emit(Event::Output(opened));
            }
        }
        true
    }

    /// Where in the loaded file the output is.
    fn position(&self) -> Duration {
        self.session
            .as_ref()
            .zip(self.output.as_ref())
            .map(|(session, output)| session.position(output.format()))
            .unwrap_or_default()
    }

    /// Opens the output again after it broke, and has the loaded file go
    /// on from where it was heard.
    fn reopen_output(&mut self) {
        let unstable = self
            .opened_at
            .is_some_and(|at| at.elapsed() < REOPEN_INTERVAL);
        let was_chosen = self
            .output
            .as_ref()
            .is_some_and(|output| output.opened().chosen.is_some());
        let position = self.position();
        // First: some systems let one output at a time have a device.
        self.close_output();
        if self.session.is_none() && self.stream.is_none() {
            return;
        }
        let reopened = if !unstable {
            self.open_somewhere()
        } else if was_chosen {
            // The chosen device is going, or does not work: not again now.
            (self.open_output)(None)
        } else {
            Err("audio output keeps failing".to_owned())
        };
        let reopened = reopened.map(|output| {
            let fell_back = was_chosen && output.opened().chosen.is_none();
            self.adopt(output);
            if fell_back {
                // It was the device that broke, not this output: one that
                // breaks as the system still settles is opened again.
                self.opened_at = None;
            }
        });
        self.go_on(reopened, position);
    }

    /// Has what is loaded go on, the file from `position`, on the output
    /// that was just `opened`; or gives it up when none was.
    fn go_on(&mut self, opened: Result<(), String>, position: Duration) {
        // A room's track is opened again where the room is by then.
        if let Some(stream) = &mut self.stream {
            note(format_args!("the output changed under a room's track"));
            self.session = None;
            match opened {
                Ok(()) => stream.seek(),
                Err(error) => {
                    let ticket = stream.ticket;
                    self.stream = None;
                    self.set_playing(false);
                    self.emit(Event::Failed { ticket, error });
                }
            }
            return;
        }
        let Some(session) = &mut self.session else {
            return;
        };
        // The new output may differ in rate and channels.
        session.converter = None;
        let ticket = session.ticket;
        let resumed = opened.and_then(|()| {
            if self.seek(ticket, position) {
                Ok(())
            } else {
                Err("playback could not resume on the new output".to_owned())
            }
        });
        match resumed {
            Ok(()) => {
                if let Some(output) = &self.output {
                    output.set_playing(self.playing);
                }
            }
            Err(error) => {
                self.session = None;
                self.silence();
                self.emit(Event::Failed { ticket, error });
            }
        }
    }

    /// What the output scales the samples by: the volume, held down.
    fn loudness(&self) -> f32 {
        self.gain * self.hush.gain()
    }

    fn set_loudness(&self) {
        if let Some(output) = &self.output {
            output.set_gain(self.loudness());
        }
    }

    fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        self.rest_at = (!playing).then(|| Instant::now() + REST_DELAY);
        if let Some(output) = &self.output {
            output.set_playing(playing);
        }
    }

    /// Nothing is loaded: the feed is dropped and the output goes quiet.
    fn silence(&mut self) {
        self.set_playing(false);
        if let Some(output) = &self.output {
            drop(output.begin());
        }
    }
}

/// The seconds from `from` to `to`: less than none when `to` is the
/// earlier.
fn seconds_between(from: Instant, to: Instant) -> f64 {
    if to >= from {
        to.duration_since(from).as_secs_f64()
    } else {
        -from.duration_since(to).as_secs_f64()
    }
}

impl Session {
    fn new(ticket: u64, decoder: Decoder, feed: Feed) -> Self {
        Self {
            ticket,
            path: decoder.path().map(Arc::from),
            decoder,
            level: 0,
            stale: false,
            decoded: false,
            base: Duration::ZERO,
            origin: 0,
            finished: false,
            reported: None,
            next: None,
            feed,
            converter: None,
            queued: Vec::new(),
            queued_from: 0,
            fed: 0,
            held: VecDeque::new(),
            held_from: None,
            mix: None,
            overlap: 0..0,
            trimmed: false,
            pace: 1.0,
            paces: Vec::new(),
            holding: false,
            fade: 0,
            starving: false,
            lacked: false,
            broke: None,
            handed: None,
        }
    }

    /// The feed's frame the queued file starts at, once it is in the feed.
    fn next_start(&self) -> Option<u64> {
        self.next.as_ref().and_then(|next| next.start)
    }

    /// Has the room's track `next` play on when the loaded one ends, once
    /// enough of it has arrived: tried whenever more of it has. Why it
    /// cannot be played, when it cannot.
    fn queue_arriving(&mut self, next: &mut Option<Queued>) -> Option<String> {
        let next = next.as_mut().filter(|_| self.next.is_none() && !self.finished)?;
        let version = next.source.version();
        if next.tried.replace(version) == Some(version) {
            return None;
        }
        match Decoder::open_arriving(&next.source) {
            Ok(decoder) => {
                self.next = Some(Next {
                    ticket: next.ticket,
                    decoder,
                    level: next.level,
                    // A room's tracks follow each other as its host has it.
                    fade: Duration::ZERO,
                    start: None,
                    decoded: false,
                    broke: None,
                });
                None
            }
            Err(Lack::NotYet) => None,
            Err(Lack::Failed(error)) => {
                eprintln!("Queued track failed to open: {error}");
                Some(error)
            }
        }
    }

    /// Has the file loaded or queued with `ticket` play at `level` from
    /// here on; frames of it that are in the feed already are to be made
    /// again.
    fn set_level(&mut self, ticket: u64, level: i32) {
        if self.ticket == ticket && self.level != level {
            self.level = level;
            // Silence is all a held feed holds; one that was played to its
            // end is not heard again.
            self.stale |= self.fed > 0 && !self.holding && !self.finished;
        }
        if let Some(next) = &mut self.next
            && next.ticket == ticket
            && next.level != level
        {
            next.level = level;
            self.stale |= next.start.is_some();
        }
    }

    /// Starts the feed again from what is heard (`begin` makes one), at the
    /// levels the files play at now. A file that cannot be sought in plays
    /// on, and is heard at its own once the feed is past what it holds.
    fn make_again(&mut self, format: Format, begin: impl FnOnce() -> Feed) {
        self.stale = false;
        let (heard, position) = (self.ticket, self.position(format));
        self.seek(heard, position, begin);
    }

    /// Where in the file the output is; `format` is the output's.
    fn position(&self, format: Format) -> Duration {
        let played = self.feed.played_frames();
        let position = if self.paces.is_empty() {
            let played = played.saturating_sub(self.origin);
            self.base + Duration::from_secs_f64(played as f64 / f64::from(format.rate))
        } else {
            let seconds = self.seconds_at(played.max(self.origin) as f64, format);
            Duration::try_from_secs_f64(seconds).unwrap_or_default()
        };
        self.decoder
            .duration()
            .map_or(position, |end| position.min(end))
    }

    /// Where in the file, in seconds, the feed's frame `frame` is from:
    /// before the file's first frame in the feed, less than where that is.
    fn seconds_at(&self, frame: f64, format: Format) -> f64 {
        let mut from = (self.origin as f64, self.base.as_secs_f64(), 1.0);
        for pace in &self.paces {
            if pace.frame as f64 > frame {
                break;
            }
            from = (pace.frame as f64, pace.at, pace.pace);
        }
        let (start, at, pace) = from;
        at + (frame - start) * pace / f64::from(format.rate)
    }

    /// Where in the file, in seconds, what is heard at `when` is from:
    /// while the output takes from the feed.
    fn heard_seconds(&self, format: Format, when: Instant) -> Option<f64> {
        let frame = self.feed.heard_at(when)?;
        Some(self.seconds_at(frame, format))
    }

    /// Has the file play `pace` times as fast as its own rate has it from
    /// what is converted next, when its pace is one that is trimmed.
    fn set_pace(&mut self, pace: f64, format: Format) {
        if !self.trimmed || (pace - self.pace).abs() < 1e-6 {
            return;
        }
        let pending = match &mut self.converter {
            Some(converter) => {
                if !converter.set_pace(pace) {
                    return;
                }
                converter.pending()
            }
            // Made with the first frames, at this pace.
            None => 0,
        };
        let frame = self.fed + pending;
        let at = self.seconds_at(frame as f64, format);
        // What the output is past tells nothing any more.
        let played = self.feed.played_frames();
        while self.paces.get(1).is_some_and(|pace| pace.frame <= played) {
            self.paces.remove(0);
        }
        self.paces.push(Pace { frame, at, pace });
        self.pace = pace;
    }

    /// Makes this the session of a room's track, whose decoder waits at
    /// `landed`: its feed starts with silence, and nothing of the file
    /// goes in until the output has said when it takes the feed
    /// ([`Session::release`]).
    fn hold(&mut self, landed: Duration, format: Format) {
        self.path = None;
        self.trimmed = true;
        self.holding = true;
        self.base = landed;
        self.pad(frames_of(SILENCE, format), format);
        self.origin = self.fed;
    }

    /// Adds silence while the output has not said when it takes the feed,
    /// so that it has something to take.
    fn keep_silent(&mut self, format: Format) {
        self.queued_from += self.feed.push(&self.queued[self.queued_from..]);
        if self.feed.queued() + (self.queued.len() - self.queued_from)
            < frames_of(SILENCE, format) as usize * format.channels
        {
            self.pad(frames_of(SILENCE, format) / 2, format);
        }
        self.origin = self.fed;
    }

    /// Lets the file into the feed so that where its decoder waits is the
    /// feed's frame `first`: behind more silence when that is still to
    /// come, and from further into the file when the feed is past it.
    fn release(&mut self, first: f64, format: Format) {
        let rate = f64::from(format.rate);
        let fed = self.fed as f64;
        if first >= fed {
            let silent = (first - fed).round().min(rate * 2.0) as u64;
            self.pad(silent, format);
        } else {
            let late = Duration::from_secs_f64((fed - first) / rate);
            self.decoder.skip(late);
            self.base += late;
        }
        self.origin = self.fed;
        self.holding = false;
        self.fade = frames_of(FADE, format) as usize;
    }

    /// Appends `frames` of silence to the feed.
    fn pad(&mut self, frames: u64, format: Format) {
        let samples = frames as usize * format.channels;
        self.queued.resize(self.queued.len() + samples, 0.0);
        self.fed += frames;
        self.queued_from += self.feed.push(&self.queued[self.queued_from..]);
    }

    /// Moves within the file, in a feed of its own (`begin` makes it):
    /// what was queued of the old one is not heard. False when it could
    /// not, and nothing changed.
    fn seek(&mut self, ticket: u64, position: Duration, begin: impl FnOnce() -> Feed) -> bool {
        self.ticket = ticket;
        let landed = match self.decoder.seek(position) {
            Ok(landed) => {
                self.decoded = false;
                landed
            }
            // Past the last frame: the file is over.
            Err(_) if self.decoder.duration().is_some_and(|end| position >= end) => {
                self.decoded = true;
                position
            }
            Err(error) => {
                eprintln!("Seek failed: {error}");
                return false;
            }
        };
        if let Some(converter) = &mut self.converter {
            converter.reset();
        }
        self.queued.clear();
        self.queued_from = 0;
        self.fed = 0;
        self.held.clear();
        self.held_from = None;
        self.mix = None;
        self.overlap = 0..0;
        self.feed = begin();
        self.base = landed;
        self.origin = 0;
        self.paces.clear();
        self.finished = false;
        self.stale = false;
        self.reported = None;

        // What the queued file had in the old feed went with it.
        if let Some(next) = &mut self.next
            && next.start.take().is_some()
        {
            next.decoded = false;
            if let Err(error) = next.decoder.restart() {
                eprintln!("Queued file failed to open: {error}");
                self.next = None;
            }
        }
        true
    }

    /// Takes the queued file back. It may be in the feed already, behind
    /// the file that is heard: the feed (`begin` makes one) then starts
    /// again from what is heard. `format` is the output's.
    fn unqueue(&mut self, format: Format, begin: impl FnOnce() -> Feed) {
        if self.next_start().is_some() {
            let (heard, position) = (self.ticket, self.position(format));
            // The file can not be opened any more: what there is of it is
            // heard, the end that was mixed fading out by itself.
            if !self.seek(heard, position, begin)
                && let Some(mut mix) = self.mix.take()
            {
                let before = self.queued.len();
                mix.finish(&mut self.queued);
                self.fed += ((self.queued.len() - before) / format.channels) as u64;
            }
        }
        self.next = None;
    }

    /// Tops the ring up, then tells what happened: the queued file began
    /// to be heard, the position moved, the last frame was played.
    fn advance(&mut self, format: Format) -> [Option<Event>; 3] {
        self.fill(format);

        let started = self.hand_over(format).then(|| Event::Started {
            ticket: self.ticket,
            duration: self.decoder.duration(),
        });
        let position = self.position(format);
        let moved = self
            .reported
            .is_none_or(|reported| position.abs_diff(reported) >= POSITION_STEP);
        let ended = self.decoded && self.next.is_none() && !self.finished && self.is_played_out();
        let position_event = (moved || ended).then(|| {
            self.reported = Some(position);
            Event::Position {
                ticket: self.ticket,
                position,
            }
        });
        let finished_event = ended.then(|| {
            self.finished = true;
            Event::Finished {
                ticket: self.ticket,
            }
        });
        [started, position_event, finished_event]
    }

    /// Makes the queued file the one that is heard, once the output has
    /// played up to its first frame.
    fn hand_over(&mut self, format: Format) -> bool {
        let played = self.feed.played_frames();
        let Some(start) = self.next_start().filter(|&start| played >= start) else {
            return false;
        };
        let Some(next) = self.next.take() else {
            return false;
        };
        self.handed = Some(self.seconds_at(start as f64, format));
        self.ticket = next.ticket;
        self.path = next.decoder.path().map(Arc::from).filter(|_| !self.trimmed);
        self.decoder = next.decoder;
        self.level = next.level;
        self.decoded = next.decoded;
        self.broke = next.broke;
        self.base = Duration::ZERO;
        self.origin = start;
        self.held_from = None;
        // The pace it was brought to stays as it is.
        self.paces.clear();
        if self.trimmed {
            self.paces.push(Pace {
                frame: start,
                at: 0.0,
                pace: self.pace,
            });
        }
        self.reported = None;
        true
    }

    fn is_played_out(&self) -> bool {
        self.queued_from >= self.queued.len()
            && self.held.is_empty()
            && self.mix.is_none()
            && self.feed.is_drained()
    }

    /// Whether the end of the file before is heard under this one.
    fn overlaps(&self) -> bool {
        self.overlap.contains(&self.feed.played_frames())
    }

    /// The frames the queued file is to come in before the end of this one,
    /// as far as their containers tell: no more than half of what either
    /// plays, so that one overlap is over before the next begins. None when
    /// there is to be no overlap, or too short a one.
    fn wanted_overlap(&self, format: Format) -> Option<u64> {
        let next = self.next.as_ref()?;
        if next.fade.is_zero() || self.trimmed {
            return None;
        }
        let plays = self.decoder.duration()?.saturating_sub(self.base);
        let most = next.fade.min(plays / 2).min(next.decoder.duration()? / 2);
        overlap_of(frames_of(most, format), format)
    }

    /// The frames they do overlap by, this file having been decoded to its
    /// end and its last `held` frames being there.
    fn overlap_with(&self, held: u64, format: Format) -> Option<u64> {
        let plays = (self.fed + held).saturating_sub(self.origin);
        let held = held.saturating_sub(block_frames(format.rate) as u64);
        let frames = self.wanted_overlap(format)?.min(held).min(plays / 2);
        overlap_of(frames, format)
    }

    fn held_frames(&self, format: Format) -> u64 {
        (self.held.len() / format.channels) as u64
    }

    /// Holds the file's last frames back from what was converted, when its
    /// end is near and the queued file comes in over it.
    fn hold_back(&mut self, format: Format) {
        let Some(wanted) = self.wanted_overlap(format) else {
            self.held_from = None;
            self.let_go();
            return;
        };
        // The mix takes a block more than they overlap by.
        let wanted = wanted + block_frames(format.rate) as u64;
        let more = (self.queued.len() / format.channels) as u64;
        let before = (self.fed + self.held_frames(format)).saturating_sub(self.origin);
        let end = self.decoder.duration().unwrap_or_default().saturating_sub(self.base);
        let near = frames_of(end, format)
            .saturating_sub(2 * wanted + frames_of(HOLD_AHEAD, format));
        if self.held_from.is_none() && before + more < near {
            return;
        }
        let from = *self.held_from.get_or_insert(before);
        let target = wanted.min((before + more - from) / 2) as usize * format.channels;
        self.held.extend(self.queued.drain(..));
        let over = self.held.len().saturating_sub(target);
        self.queued.extend(self.held.drain(..over));
    }

    /// Gives what was held back out, before what was converted since, and
    /// its memory with it.
    fn let_go(&mut self) {
        if !self.held.is_empty() {
            self.held.extend(self.queued.drain(..));
            self.queued = std::mem::take(&mut self.held).into();
        }
    }

    /// The queued file begins behind the frames held back or, when it
    /// `sounds` and there are enough of them, over them.
    fn come_in(&mut self, sounds: bool, format: Format) {
        let held = self.held_frames(format);
        let overlap = self.overlap_with(held, format).filter(|_| sounds);
        let block = block_frames(format.rate) as u64;
        let first = std::mem::take(&mut self.queued);
        let alone = overlap.map_or(held, |overlap| held - overlap - block);
        self.queued.extend(self.held.drain(..alone as usize * format.channels));
        let mut start = self.fed + alone;
        // Its memory goes with the mix, or now.
        let ending = std::mem::take(&mut self.held);
        if overlap.is_some() {
            start += block;
            self.mix = Some(Mix::new(ending.into(), format.channels, block as usize));
        }
        self.overlap = start..start + overlap.unwrap_or_default();
        if let Some(next) = &mut self.next {
            next.start = Some(start);
        }
        self.mixed(&first);
    }

    /// Appends `samples` of the file that is decoded to what goes in the
    /// feed: through the mix, while there is one.
    fn mixed(&mut self, samples: &[f32]) {
        let Some(mix) = &mut self.mix else {
            self.queued.extend_from_slice(samples);
            return;
        };
        mix.push(samples, &mut self.queued);
        if mix.is_over() {
            self.mix = None;
        }
    }

    /// Decodes into the ring until it is full: the file, then the queued
    /// one right behind its last frame.
    fn fill(&mut self, format: Format) {
        loop {
            if self.queued_from < self.queued.len() {
                self.queued_from += self.feed.push(&self.queued[self.queued_from..]);
                if self.queued_from < self.queued.len() {
                    // The ring is full.
                    return;
                }
            }
            // All of it is in the ring, silence that was added as well:
            // what is converted next is counted from nothing.
            self.queued.clear();
            self.queued_from = 0;
            // Seconds that were held back went through here: their memory
            // is not kept for the packets that follow.
            if self.queued.capacity() > format.rate as usize * format.channels {
                self.queued = Vec::new();
            }
            if self.holding {
                return;
            }

            let (decoder, level, queued) = if !self.decoded {
                (&mut self.decoder, self.level, false)
            } else {
                match &mut self.next {
                    Some(next) if !next.decoded => {
                        // Over the frames held back, it starts where the
                        // first of it is mixed in.
                        if next.start.is_none() && self.held.is_empty() {
                            // Behind what the converter still holds of
                            // the file before it.
                            let pending = self.converter.as_ref().map_or(0, Converter::pending);
                            next.start = Some(self.fed + pending);
                        }
                        (&mut next.decoder, next.level, true)
                    }
                    _ => {
                        // Held back for a queued file that was taken back.
                        if !self.held.is_empty() {
                            self.let_go();
                            self.fed += (self.queued.len() / format.channels) as u64;
                            continue;
                        }
                        // Nothing is left to decode. What the converter
                        // kept for a queued file that never came is due.
                        let converter = self.converter.as_mut();
                        if let Some(converter) = converter.filter(|held| held.pending() > 0) {
                            converter.finish(&mut self.queued);
                            if self.trimmed {
                                bound(&mut self.queued);
                            }
                            self.fed += (self.queued.len() / format.channels) as u64;
                            continue;
                        }
                        return;
                    }
                }
            };

            // An arriving file waits for more of it to arrive.
            self.starving = decoder.starved();
            if self.starving {
                return;
            }
            let ended = match decoder.next() {
                Ok(Some((from, samples))) => {
                    let mut converted = true;
                    if self
                        .converter
                        .as_ref()
                        .is_none_or(|converter| converter.from() != from)
                    {
                        // Another layout: what the converter holds of the
                        // frames before these comes out first.
                        if let Some(converter) = &mut self.converter {
                            converter.finish(&mut self.queued);
                        }
                        let converter = if self.trimmed {
                            Converter::trimmed(from, format).map(|mut converter| {
                                converter.set_pace(self.pace);
                                converter
                            })
                        } else {
                            Converter::new(from, format)
                        };
                        self.converter = converter
                            .inspect_err(|error| {
                                crate::platform::report_error(&format!("Playback stopped: {error}"));
                            })
                            .ok();
                        converted = self.converter.is_some();
                    }
                    // Before the converter, which holds the end of one file
                    // while the next one starts: behind it, a gain would be
                    // the wrong file's there.
                    if level != 0 {
                        let factor = super::factor(level);
                        samples.iter_mut().for_each(|sample| *sample *= factor);
                    }
                    // And before what is no sound can get into it.
                    if self.trimmed {
                        bound(samples);
                    }
                    if let Some(converter) = &mut self.converter {
                        let before = self.queued.len();
                        converter.push(samples, &mut self.queued);
                        if self.fade > 0 {
                            let whole = frames_of(FADE, format) as usize;
                            for frame in self.queued[before..].chunks_mut(format.channels) {
                                if self.fade == 0 {
                                    break;
                                }
                                self.fade -= 1;
                                let level = 1.0 - self.fade as f32 / whole.max(1) as f32;
                                frame.iter_mut().for_each(|sample| *sample *= level);
                            }
                        }
                    }
                    !converted
                }
                Ok(None) => true,
                Err(error) => {
                    // Stopped by what has not arrived: not its end.
                    if decoder.lacked() {
                        self.lacked = true;
                        return;
                    }
                    crate::platform::report_error(&format!("Playback stopped: {error}"));
                    if decoder.was_here() {
                        match &mut self.next {
                            Some(next) if queued => next.broke = Some(error),
                            _ => self.broke = Some(error),
                        }
                    }
                    true
                }
            };
            if ended {
                match &mut self.next {
                    Some(next) if queued => next.decoded = true,
                    _ => self.decoded = true,
                }
            }
            let ends_under = ended && !queued && {
                let pending = self.converter.as_ref().map_or(0, Converter::pending);
                let there = self.held_frames(format)
                    + (self.queued.len() / format.channels) as u64
                    + pending;
                !self.held.is_empty() && self.overlap_with(there, format).is_some()
            };
            // Nothing follows in this feed, or what does comes in over the
            // end: the converter gives what it holds. Before a queued file
            // it keeps it, so that the two run on as one.
            if ended
                && (queued || self.next.is_none() || ends_under)
                && let Some(converter) = &mut self.converter
            {
                converter.finish(&mut self.queued);
            }
            if queued && !self.held.is_empty() {
                self.come_in(!ended || !self.queued.is_empty(), format);
            } else if self.mix.is_some() {
                let samples = std::mem::take(&mut self.queued);
                self.mixed(&samples);
            }
            if ended && let Some(mut mix) = self.mix.take() {
                mix.finish(&mut self.queued);
            }
            if !queued {
                if ends_under {
                    self.held.extend(self.queued.drain(..));
                } else if ended {
                    self.let_go();
                } else {
                    self.hold_back(format);
                }
            }
            // What the converter made of it may be over again.
            if self.trimmed {
                bound(&mut self.queued);
            }
            self.fed += (self.queued.len() / format.channels) as u64;
        }
    }
}

/// Holds what a room plays to full scale, and what is no number to
/// silence. The volume is applied behind this: whatever a host says of how
/// loud its files are, and whatever is in them, none is louder than the
/// user has it. Anything else is left as it is, to the bit.
fn bound(samples: &mut [f32]) {
    for sample in samples {
        if !(-1.0..=1.0).contains(sample) {
            *sample = if sample.is_finite() { sample.clamp(-1.0, 1.0) } else { 0.0 };
        }
    }
}

/// An overlap of `frames` at the most: whole blocks of the mix, or none
/// when that is too short a one.
fn overlap_of(frames: u64, format: Format) -> Option<u64> {
    let block = block_frames(format.rate) as u64;
    let frames = frames / block * block;
    (frames >= frames_of(LEAST_OVERLAP, format) / block * block).then_some(frames)
}

/// The frames of `time` in `format`.
fn frames_of(time: Duration, format: Format) -> u64 {
    (time.as_secs_f64() * f64::from(format.rate)).round() as u64
}

#[cfg(test)]
pub(super) mod tests {
    use std::path::{Path, PathBuf};

    use super::super::Opened;
    use super::super::output::Source;
    use super::*;

    const RATE: u32 = 44_100;
    const PITCH: f64 = 440.0;
    /// The frames of each of the two files the tone is cut into: not a
    /// whole number of its waves, so the cut is mid-wave.
    const HALF: usize = 30_000;

    #[test]
    fn with_no_output_a_stopped_engine_waits_for_a_command() {
        let mut engine = Engine::new(|_| true, Clock::default());
        engine.silence();
        engine.rest_at = Some(Instant::now());

        engine.advance();

        assert_eq!(engine.wait(), None);
    }

    thread_local! {
        /// The output devices a test has: the system's default is one of
        /// them, as [`DEFAULT`].
        static CONNECTED: std::cell::RefCell<Vec<&'static str>> =
            const { std::cell::RefCell::new(Vec::new()) };
        /// Those that were opened.
        static OPENED: std::cell::RefCell<Vec<String>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }
    const DEFAULT: &str = "default";
    const HEADPHONES: &str = "headphones";

    fn connect(devices: &[&'static str]) {
        CONNECTED.set(devices.to_vec());
    }

    /// Opens one of the test's devices; the chosen ones have a rate of
    /// their own.
    fn open_connected(chosen: Option<&str>) -> Result<Output, String> {
        let device = chosen.unwrap_or(DEFAULT);
        if !CONNECTED.with_borrow(|connected| connected.contains(&device)) {
            return Err(format!("no {device}"));
        }
        OPENED.with_borrow_mut(|opened| opened.push(device.to_owned()));
        Ok(Output::unheard(Opened {
            device: chosen.map(str::to_owned),
            chosen: chosen.map(str::to_owned),
            rate: if chosen.is_some() { 48_000 } else { RATE },
            channels: 1,
            sample: cpal::SampleFormat::F32,
        }))
    }

    /// An engine on the test's devices, and what it reports.
    fn engine_on_devices() -> (Engine<impl FnMut(Event) -> bool>, Receiver<Event>) {
        let (sender, events) = std::sync::mpsc::channel();
        let mut engine = Engine::new(move |event| sender.send(event).is_ok(), Clock::default());
        engine.open_output = open_connected;
        (engine, events)
    }

    /// The engine playing five seconds of tone.
    fn load_tone<E: FnMut(Event) -> bool>(engine: &mut Engine<E>, folder: &Path, ticket: u64) {
        let path = folder.join("tone.wav");
        wav(&path, RATE, &tone(RATE as usize * 5, RATE));
        engine.handle(Command::Load { ticket, path, level: 0 });
    }

    /// The device takes `seconds` of sound, a tenth at a time, and the
    /// engine keeps up: the loudest sample of it.
    fn hear<E: FnMut(Event) -> bool>(engine: &mut Engine<E>, seconds: f64) -> f32 {
        let output = engine.output.as_ref().expect("an output is open");
        let tenth = output.format().rate as usize / 10;
        let mut loudest = 0.0_f32;
        for _ in 0..(seconds * 10.0).round() as usize {
            engine.advance();
            let output = engine.output.as_ref().expect("an output is open");
            let mut taken = vec![0.0; tenth];
            output.take(&mut taken);
            loudest = taken.iter().fold(loudest, |most, sample| most.max(sample.abs()));
        }
        loudest
    }

    fn playing_on<E>(engine: &Engine<E>) -> &str {
        let opened = engine.output.as_ref().expect("an output is open").opened();
        opened.chosen.as_deref().unwrap_or(DEFAULT)
    }

    fn output_breaks<E: FnMut(Event) -> bool>(engine: &mut Engine<E>) {
        engine.output.as_ref().expect("an output is open").break_off();
        engine.advance();
    }

    /// The devices the engine told of, and that no file failed.
    fn devices_told(events: &Receiver<Event>) -> Vec<String> {
        events
            .try_iter()
            .filter_map(|event| match event {
                Event::Output(opened) => Some(opened.chosen.unwrap_or(DEFAULT.to_owned())),
                Event::Failed { error, .. } => panic!("a file failed: {error}"),
                _ => None,
            })
            .collect()
    }

    fn assert_at<E: FnMut(Event) -> bool>(engine: &Engine<E>, seconds: f64) {
        let at = engine.position().as_secs_f64();
        assert!((at - seconds).abs() < 0.03, "at {at}, not {seconds}");
    }

    #[test]
    fn a_device_chosen_as_a_file_plays_takes_it_over_where_it_is() {
        let folder = tempfile::tempdir().unwrap();
        connect(&[DEFAULT, HEADPHONES]);
        let (mut engine, events) = engine_on_devices();
        load_tone(&mut engine, folder.path(), 1);
        assert!(hear(&mut engine, 1.0) > 0.4);

        engine.handle(Command::Output(Some(HEADPHONES.to_owned())));
        assert_eq!(playing_on(&engine), HEADPHONES);
        assert_at(&engine, 1.0);
        assert!(hear(&mut engine, 1.0) > 0.4);
        assert_at(&engine, 2.0);

        engine.handle(Command::Output(None));
        assert_eq!(playing_on(&engine), DEFAULT);
        assert!(hear(&mut engine, 1.0) > 0.4);
        assert_at(&engine, 3.0);
        assert_eq!(devices_told(&events), [DEFAULT, HEADPHONES, DEFAULT]);
    }

    #[test]
    fn a_device_chosen_in_a_pause_leaves_the_file_paused_where_it_is() {
        let folder = tempfile::tempdir().unwrap();
        connect(&[DEFAULT, HEADPHONES]);
        let (mut engine, _events) = engine_on_devices();
        load_tone(&mut engine, folder.path(), 1);
        hear(&mut engine, 1.0);
        engine.handle(Command::Pause);
        hear(&mut engine, 0.1);
        let paused = engine.position();

        engine.handle(Command::Output(Some(HEADPHONES.to_owned())));
        assert_eq!(playing_on(&engine), HEADPHONES);
        assert_eq!(hear(&mut engine, 0.5), 0.0);
        assert_at(&engine, paused.as_secs_f64());

        engine.handle(Command::Play);
        assert!(hear(&mut engine, 0.5) > 0.4);
    }

    #[test]
    fn a_chosen_device_that_goes_leaves_the_file_playing_on_the_systems_default() {
        let folder = tempfile::tempdir().unwrap();
        connect(&[DEFAULT, HEADPHONES]);
        let (mut engine, events) = engine_on_devices();
        engine.handle(Command::Output(Some(HEADPHONES.to_owned())));
        load_tone(&mut engine, folder.path(), 1);
        hear(&mut engine, 1.0);

        // Broken a moment after it was opened, which gives a default up.
        connect(&[DEFAULT]);
        output_breaks(&mut engine);
        assert_eq!(playing_on(&engine), DEFAULT);
        assert_at(&engine, 1.0);
        assert!(hear(&mut engine, 1.0) > 0.4);
        assert_at(&engine, 2.0);

        // The system is still settling: the default breaks as well, once.
        output_breaks(&mut engine);
        assert_eq!(playing_on(&engine), DEFAULT);
        assert!(hear(&mut engine, 1.0) > 0.4);
        assert_at(&engine, 3.0);
        assert_eq!(devices_told(&events), [HEADPHONES, DEFAULT, DEFAULT]);
    }

    #[test]
    fn a_chosen_device_that_breaks_at_once_each_time_is_not_opened_again_and_again() {
        let folder = tempfile::tempdir().unwrap();
        connect(&[DEFAULT, HEADPHONES]);
        let (mut engine, events) = engine_on_devices();
        engine.handle(Command::Output(Some(HEADPHONES.to_owned())));
        load_tone(&mut engine, folder.path(), 1);
        output_breaks(&mut engine);
        assert!(hear(&mut engine, 0.5) > 0.4);
        assert_eq!(devices_told(&events), [HEADPHONES, DEFAULT]);
    }

    #[test]
    fn a_default_output_that_keeps_breaking_is_given_up() {
        let folder = tempfile::tempdir().unwrap();
        connect(&[DEFAULT]);
        let (mut engine, events) = engine_on_devices();
        load_tone(&mut engine, folder.path(), 1);
        output_breaks(&mut engine);
        let failed = |event: Event| matches!(event, Event::Failed { ticket: 1, .. });
        assert!(events.try_iter().any(failed));
        // The next file has another try.
        load_tone(&mut engine, folder.path(), 2);
        assert!(hear(&mut engine, 0.5) > 0.4);
        assert_eq!(devices_told(&events), [DEFAULT]);
    }

    #[test]
    fn a_chosen_device_that_is_back_plays_from_the_next_play_or_track_and_not_before() {
        let folder = tempfile::tempdir().unwrap();
        connect(&[DEFAULT]);
        let (mut engine, events) = engine_on_devices();
        engine.handle(Command::Output(Some(HEADPHONES.to_owned())));
        load_tone(&mut engine, folder.path(), 1);
        hear(&mut engine, 1.0);
        assert_eq!(playing_on(&engine), DEFAULT);

        // In the middle of a file nothing is tried.
        connect(&[DEFAULT, HEADPHONES]);
        hear(&mut engine, 1.0);
        assert_eq!(playing_on(&engine), DEFAULT);
        engine.handle(Command::Pause);
        engine.handle(Command::Play);
        assert_eq!(playing_on(&engine), HEADPHONES);
        assert_at(&engine, 2.0);

        // Gone and back again, a file that is loaded is on it,
        connect(&[DEFAULT]);
        output_breaks(&mut engine);
        assert_eq!(playing_on(&engine), DEFAULT);
        connect(&[DEFAULT, HEADPHONES]);
        load_tone(&mut engine, folder.path(), 2);
        assert_eq!(playing_on(&engine), HEADPHONES);

        // and so is the one that was queued, from its start.
        connect(&[DEFAULT]);
        output_breaks(&mut engine);
        let path = folder.path().join("tone.wav");
        engine.handle(Command::Queue { ticket: 3, path, level: 0, fade: Duration::ZERO });
        connect(&[DEFAULT, HEADPHONES]);
        hear(&mut engine, 4.9);
        assert_eq!(playing_on(&engine), DEFAULT);
        hear(&mut engine, 0.2);
        engine.advance();
        assert_eq!(playing_on(&engine), HEADPHONES);
        assert_eq!(engine.session.as_ref().unwrap().ticket, 3);
        assert!(engine.position() < Duration::from_millis(200));
        assert!(hear(&mut engine, 0.5) > 0.4);
        let _ = devices_told(&events);
    }

    #[test]
    fn a_desktop_that_pauses_as_the_chosen_device_goes_is_obeyed_and_play_goes_on() {
        let folder = tempfile::tempdir().unwrap();
        connect(&[DEFAULT, HEADPHONES]);
        let (mut engine, events) = engine_on_devices();
        engine.handle(Command::Output(Some(HEADPHONES.to_owned())));
        load_tone(&mut engine, folder.path(), 1);
        hear(&mut engine, 1.0);

        // The sound server moved the stream, then the desktop paused.
        connect(&[DEFAULT]);
        engine.output.as_ref().unwrap().have_found(Look::Gone);
        engine.handle(Command::Pause);
        assert_eq!(playing_on(&engine), DEFAULT);
        assert_eq!(hear(&mut engine, 0.5), 0.0);
        assert_at(&engine, 1.0);
        // Still missing, the default plays from where it was,
        engine.handle(Command::Play);
        assert_eq!(playing_on(&engine), DEFAULT);
        assert!(hear(&mut engine, 0.5) > 0.4);
        assert_at(&engine, 1.5);
        // and back, the chosen one does.
        connect(&[DEFAULT, HEADPHONES]);
        engine.handle(Command::Pause);
        engine.handle(Command::Play);
        assert_eq!(playing_on(&engine), HEADPHONES);
        assert!(hear(&mut engine, 0.5) > 0.4);
        assert_at(&engine, 2.0);
        let told = devices_told(&events);
        assert_eq!(told.first().map(String::as_str), Some(HEADPHONES));
        assert_eq!(told.last().map(String::as_str), Some(HEADPHONES));
    }

    #[test]
    fn an_output_that_is_chosen_is_always_told_of_also_when_it_plays_already() {
        let folder = tempfile::tempdir().unwrap();
        connect(&[DEFAULT]);
        let (mut engine, events) = engine_on_devices();
        engine.handle(Command::Output(Some(HEADPHONES.to_owned())));
        load_tone(&mut engine, folder.path(), 1);
        hear(&mut engine, 0.5);
        assert_eq!(devices_told(&events), [DEFAULT]);

        // The default stands in for the headphones, and is chosen itself.
        engine.handle(Command::Output(None));
        assert_eq!(devices_told(&events), [DEFAULT]);
        // As after another choice that was skipped for this one.
        engine.handle(Command::Output(None));
        assert_eq!(devices_told(&events), [DEFAULT]);
        assert_at(&engine, 0.5);
    }

    /// Has the engine look for the chosen device now, and find this.
    fn look<E: FnMut(Event) -> bool>(engine: &mut Engine<E>, finds: Look) {
        engine.output.as_ref().unwrap().have_found(finds);
        engine.looked_at = None;
        engine.advance();
    }

    #[test]
    fn a_device_that_one_look_does_not_find_is_kept_and_left_after_two_in_a_row() {
        let folder = tempfile::tempdir().unwrap();
        connect(&[DEFAULT, HEADPHONES]);
        let (mut engine, events) = engine_on_devices();
        engine.handle(Command::Output(Some(HEADPHONES.to_owned())));
        load_tone(&mut engine, folder.path(), 1);
        hear(&mut engine, 0.5);
        connect(&[DEFAULT]);

        // Missed, found, missed: never two in a row.
        for finds in [Look::Gone, Look::There, Look::Gone] {
            look(&mut engine, finds);
            assert_eq!(playing_on(&engine), HEADPHONES);
        }
        assert_eq!(devices_told(&events), [HEADPHONES]);

        look(&mut engine, Look::Gone);
        assert_eq!(playing_on(&engine), DEFAULT);
        assert_at(&engine, 0.5);
        assert!(hear(&mut engine, 0.5) > 0.4);
        assert_eq!(devices_told(&events), [DEFAULT]);
    }

    #[test]
    fn a_device_that_is_back_as_another_one_is_opened_again_at_the_first_look() {
        let folder = tempfile::tempdir().unwrap();
        connect(&[DEFAULT, HEADPHONES]);
        let (mut engine, events) = engine_on_devices();
        engine.handle(Command::Output(Some(HEADPHONES.to_owned())));
        load_tone(&mut engine, folder.path(), 1);
        hear(&mut engine, 0.5);
        // Opened a while ago, as a device that changes its profile was.
        engine.opened_at = Instant::now().checked_sub(REOPEN_INTERVAL);

        look(&mut engine, Look::Gone);
        look(&mut engine, Look::Back);
        assert_eq!(playing_on(&engine), HEADPHONES);
        assert_at(&engine, 0.5);
        assert!(hear(&mut engine, 0.5) > 0.4);
        assert_eq!(devices_told(&events), [HEADPHONES, HEADPHONES]);
    }

    #[test]
    fn of_the_outputs_chosen_in_a_row_only_the_last_is_opened() {
        const SPEAKERS: &str = "speakers";
        connect(&[DEFAULT, HEADPHONES, SPEAKERS]);
        let folder = tempfile::tempdir().unwrap();
        let (mut engine, _events) = engine_on_devices();
        load_tone(&mut engine, folder.path(), 1);
        OPENED.set(Vec::new());

        let chosen = |device: &str| Command::Output(Some(device.to_owned()));
        engine.handle_all(vec![
            chosen(HEADPHONES),
            Command::Volume(50),
            Command::Output(None),
            chosen(SPEAKERS),
        ]);
        assert_eq!(playing_on(&engine), SPEAKERS);
        assert_eq!(OPENED.take(), [SPEAKERS]);
        assert!((engine.gain - crate::audio::gain(50)).abs() < 1e-6);
    }

    #[test]
    fn a_rooms_track_goes_on_when_the_chosen_device_goes() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("tone.wav");
        wav(&path, RATE, &tone(RATE as usize * 30, RATE));
        connect(&[DEFAULT, HEADPHONES]);
        let (mut engine, events) = engine_on_devices();
        engine.handle(Command::Output(Some(HEADPHONES.to_owned())));
        engine.handle(Command::Stream {
            ticket: 1,
            source: Arriving::whole(path).unwrap(),
            timeline: Timeline {
                position: Duration::from_secs(5),
                at: Instant::now(),
                playing: true,
            },
        });
        engine.advance();
        assert_eq!(playing_on(&engine), HEADPHONES);

        connect(&[DEFAULT]);
        output_breaks(&mut engine);
        assert_eq!(playing_on(&engine), DEFAULT);
        engine.advance();
        assert!(engine.stream.is_some() && engine.session.is_some());
        assert_eq!(devices_told(&events), [HEADPHONES, DEFAULT]);
    }

    #[test]
    fn a_hushed_engine_plays_on_in_silence_whatever_the_volume_is_set_to() {
        let mut engine = Engine::new(|_| true, Clock::default());
        engine.set_playing(true);
        engine.handle(Command::Volume(50));
        engine.handle(Command::Hush(Hush::Silent));
        assert_eq!(engine.loudness(), 0.0);
        // The slider and the sleep timer's fade do not bring it back.
        engine.handle(Command::Volume(100));
        assert_eq!(engine.loudness(), 0.0);
        assert!(engine.playing);

        engine.handle(Command::Hush(Hush::Lowered));
        assert!(engine.loudness() > 0.0 && engine.loudness() < 0.5);
        // The volume set meanwhile is the one it comes back at.
        engine.handle(Command::Hush(Hush::Off));
        assert_eq!(engine.loudness(), 1.0);
    }

    /// A 440 Hz tone at half scale, as 16-bit samples.
    fn tone(frames: usize, rate: u32) -> Vec<i16> {
        (0..frames)
            .map(|frame| {
                let phase = frame as f64 * PITCH * std::f64::consts::TAU / f64::from(rate);
                (phase.sin() * 0.5 * 32_767.0).round() as i16
            })
            .collect()
    }

    /// Writes `samples` as a mono 16-bit WAV file.
    fn wav(path: &Path, rate: u32, samples: &[i16]) {
        std::fs::write(path, crate::audio::test_wav(rate, samples)).unwrap();
    }

    /// The tone cut into two files, and the folder that holds them.
    fn two_halves() -> (tempfile::TempDir, PathBuf, PathBuf, Vec<i16>) {
        let folder = tempfile::tempdir().unwrap();
        let (first, second) = (folder.path().join("1.wav"), folder.path().join("2.wav"));
        let whole = tone(HALF * 2, RATE);
        wav(&first, RATE, &whole[..HALF]);
        wav(&second, RATE, &whole[HALF..]);
        (folder, first, second, whole)
    }

    /// A session of `first` with `second` queued, feeding an output of
    /// `format` that the test stands in for.
    fn session(first: &Path, second: &Path, format: Format) -> (Session, Source) {
        let (feed, source) = Feed::new(format);
        let mut session = Session::new(1, Decoder::open(first).unwrap(), feed);
        session.next = Some(Next {
            ticket: 2,
            decoder: Decoder::open(second).unwrap(),
            level: 0,
            fade: Duration::ZERO,
            start: None,
            decoded: false,
            broke: None,
        });
        (session, source)
    }

    /// Plays the session to its end: what the output took, and what the
    /// session reported.
    fn play_out(
        session: &mut Session,
        source: &mut Source,
        format: Format,
    ) -> (Vec<f32>, Vec<Event>) {
        let (mut heard, mut events) = (Vec::new(), Vec::new());
        for _ in 0..1_000 {
            events.extend(session.advance(format).into_iter().flatten());
            if matches!(events.last(), Some(Event::Finished { .. })) {
                return (heard, events);
            }
            source.take(&mut heard, format.channels);
        }
        panic!("the session never finished: {events:?}");
    }

    fn assert_same(heard: &[f32], samples: &[i16]) {
        assert_eq!(heard.len(), samples.len());
        for (frame, (heard, sample)) in heard.iter().zip(samples).enumerate() {
            let expected = f32::from(*sample) / 32_768.0;
            assert!(
                (heard - expected).abs() < 1e-6,
                "frame {frame}: {heard} vs {expected}"
            );
        }
    }

    #[test]
    fn a_queued_file_plays_on_without_a_gap_or_a_changed_sample() {
        let (_folder, first, second, whole) = two_halves();
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        let (mut session, mut source) = session(&first, &second, format);

        let (heard, events) = play_out(&mut session, &mut source, format);

        assert_same(&heard, &whole);
        assert_eq!(session.origin, HALF as u64);
        // The first file never ends for the app: the second starts.
        let milestones: Vec<&Event> = events
            .iter()
            .filter(|event| !matches!(event, Event::Position { .. }))
            .collect();
        assert!(matches!(
            milestones[..],
            [
                Event::Started { ticket: 2, duration: Some(duration) },
                Event::Finished { ticket: 2 }
            ] if duration.abs_diff(Duration::from_secs_f64(HALF as f64 / f64::from(RATE))) < Duration::from_millis(1)
        ));
        assert!(matches!(
            events.first(),
            Some(Event::Position { ticket: 1, position }) if position.is_zero()
        ));
    }

    #[test]
    fn a_queued_file_runs_through_the_resampler_as_one_with_the_file_before() {
        let (_folder, first, second, _) = two_halves();
        let format = Format {
            rate: 48_000,
            channels: 2,
        };
        let (mut session, mut source) = session(&first, &second, format);

        let (heard, events) = play_out(&mut session, &mut source, format);

        let frames = (HALF * 2 * 48_000).div_ceil(RATE as usize);
        assert_eq!(heard.len(), frames * 2);
        let seam = HALF * 48_000 / RATE as usize;
        assert!(session.origin.abs_diff(seam as u64) <= 1);
        assert!(events.contains(&Event::Finished { ticket: 2 }));

        // Around the seam the tone goes on: as loud, and with no step
        // larger than its own.
        let around: Vec<f32> = heard[(seam - 2_000) * 2..(seam + 2_000) * 2]
            .chunks(2)
            .map(|frame| frame[0])
            .collect();
        let largest_step = around
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0, f32::max);
        let own_step = (0.5 * PITCH * std::f64::consts::TAU / 48_000.0) as f32;
        assert!(
            largest_step < own_step * 1.01,
            "{largest_step} vs {own_step}"
        );
        let level =
            (around.iter().map(|sample| sample * sample).sum::<f32>() / around.len() as f32).sqrt();
        assert!((level - 0.5 / 2.0_f32.sqrt()).abs() < 0.002, "{level}");
    }

    #[test]
    fn a_queued_file_in_another_layout_follows_at_its_own_length() {
        let (folder, first, _, whole) = two_halves();
        let slow = folder.path().join("slow.wav");
        wav(&slow, RATE / 2, &tone(HALF / 2, RATE / 2));
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        let (mut session, mut source) = session(&first, &slow, format);

        let (heard, events) = play_out(&mut session, &mut source, format);

        assert_eq!(heard.len(), HALF * 2);
        assert_same(&heard[..HALF], &whole[..HALF]);
        assert_eq!(session.origin, HALF as u64);
        assert!(events.contains(&Event::Finished { ticket: 2 }));
    }

    #[test]
    fn a_seek_takes_the_queued_file_back_out_of_the_feed() {
        let (_folder, first, second, whole) = two_halves();
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        let (mut session, _source) = session(&first, &second, format);
        // Both files fit the ring: the queued one is in it already.
        let _ = session.advance(format);
        assert_eq!(session.next_start(), Some(HALF as u64));

        let (feed, mut source) = Feed::new(format);
        assert!(session.seek(3, Duration::from_millis(500), || feed));
        assert_eq!(session.next_start(), None);
        let (heard, events) = play_out(&mut session, &mut source, format);

        let from = RATE as usize / 2;
        assert_same(&heard, &whole[from..]);
        assert!(matches!(
            events.first(),
            Some(Event::Position { ticket: 3, position }) if *position == Duration::from_millis(500)
        ));
        assert!(events.contains(&Event::Finished { ticket: 2 }));
    }

    #[test]
    fn a_queued_file_taken_back_leaves_the_loaded_one_to_end_alone() {
        let (_folder, first, second, whole) = two_halves();
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        let (mut session, _source) = session(&first, &second, format);
        // Both files fit the ring: the queued one is in it already.
        let _ = session.advance(format);
        assert_eq!(session.next_start(), Some(HALF as u64));

        let (feed, mut source) = Feed::new(format);
        session.unqueue(format, || feed);
        assert!(session.next.is_none());
        let (heard, events) = play_out(&mut session, &mut source, format);

        // Nothing was heard yet: the first file plays whole, and ends.
        assert_same(&heard, &whole[..HALF]);
        assert_eq!(events.last(), Some(&Event::Finished { ticket: 1 }));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::Started { .. }))
        );

        // Queued again after it was taken back, a file plays on as ever.
        let (feed, mut source) = Feed::new(format);
        let mut session = Session::new(1, Decoder::open(&first).unwrap(), feed);
        session.unqueue(format, || unreachable!("nothing is queued"));
        session.next = Some(Next {
            ticket: 2,
            decoder: Decoder::open(&second).unwrap(),
            level: 0,
            fade: Duration::ZERO,
            start: None,
            decoded: false,
            broke: None,
        });
        let (heard, _) = play_out(&mut session, &mut source, format);
        assert_same(&heard, &whole);
    }

    #[test]
    fn a_file_queued_behind_itself_repeats_without_a_gap() {
        let (_folder, first, _, whole) = two_halves();
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        let (mut session, mut source) = session(&first, &first, format);

        let (heard, events) = play_out(&mut session, &mut source, format);

        assert_eq!(heard.len(), HALF * 2);
        assert_same(&heard[..HALF], &whole[..HALF]);
        assert_same(&heard[HALF..], &whole[..HALF]);
        assert!(events.contains(&Event::Finished { ticket: 2 }));
    }

    #[test]
    fn a_cued_file_waits_at_its_position_and_plays_on_from_there() {
        let (_folder, first, second, whole) = two_halves();
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        // What the engine does for `Command::Cue`: a load, then a seek.
        let (feed, _unheard) = Feed::new(format);
        let mut session = Session::new(4, Decoder::open(&first).unwrap(), feed);
        let (feed, mut source) = Feed::new(format);
        assert!(session.seek(4, Duration::from_millis(250), || feed));

        // Paused, nothing takes from the feed: however often the engine
        // looks, the position holds and nothing ends.
        let mut events = Vec::new();
        for _ in 0..5 {
            events.extend(session.advance(format).into_iter().flatten());
        }
        assert_eq!(
            events,
            [Event::Position {
                ticket: 4,
                position: Duration::from_millis(250)
            }]
        );

        // The file that follows is queued behind it as behind any other.
        session.next = Some(Next {
            ticket: 5,
            decoder: Decoder::open(&second).unwrap(),
            level: 0,
            fade: Duration::ZERO,
            start: None,
            decoded: false,
            broke: None,
        });
        let (heard, events) = play_out(&mut session, &mut source, format);

        let from = RATE as usize / 4;
        assert_same(&heard, &whole[from..]);
        assert!(events.contains(&Event::Finished { ticket: 5 }));
    }

    #[test]
    fn a_file_with_nothing_queued_finishes() {
        let (_folder, first, _, whole) = two_halves();
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        let (feed, mut source) = Feed::new(format);
        let mut session = Session::new(7, Decoder::open(&first).unwrap(), feed);

        let (heard, events) = play_out(&mut session, &mut source, format);

        assert_same(&heard, &whole[..HALF]);
        assert_eq!(events.last(), Some(&Event::Finished { ticket: 7 }));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::Started { .. }))
        );
    }

    /// A long tone as one file, and what has arrived of it somewhere else:
    /// nothing yet.
    fn arriving(seconds: usize) -> (tempfile::TempDir, Vec<u8>, Arriving, Vec<i16>, Asks) {
        let folder = tempfile::tempdir().unwrap();
        let whole = tone(RATE as usize * seconds, RATE);
        let sent = folder.path().join("sent.wav");
        wav(&sent, RATE, &whole);
        let bytes = std::fs::read(&sent).unwrap();
        let arriving = Arriving::create(folder.path().join("1"), bytes.len() as u64).unwrap();
        let (asked, asks) = std::sync::mpsc::channel();
        arriving.on_lack(move |offset| {
            let _ = asked.send(offset);
        });
        (folder, bytes, arriving, whole, asks)
    }

    /// What an arriving file's readers lacked, as they asked for it.
    type Asks = std::sync::mpsc::Receiver<u64>;

    /// Opens what has arrived of the file as its host would have it
    /// opened: whatever the reader lacks is sent, a piece at a time.
    fn open_as_asked(arriving: &Arriving, bytes: &[u8], asks: &Asks) -> Decoder {
        for _ in 0..64 {
            match Decoder::open_arriving(arriving) {
                Ok(decoder) => return decoder,
                Err(Lack::NotYet) => {
                    let from = usize::try_from(asks.try_recv().expect("it says what it lacks"))
                        .unwrap();
                    let to = (from + 65_536).min(bytes.len());
                    arriving.write(from as u64, &bytes[from..to]).unwrap();
                }
                Err(Lack::Failed(error)) => panic!("{error}"),
            }
        }
        panic!("it never opened");
    }

    /// As `assert_same`, of frames that went through the trimmed
    /// resampler at their own pace: the same but for what its filter does.
    fn assert_close(heard: &[f32], samples: &[i16]) {
        assert_eq!(heard.len(), samples.len());
        for (frame, (heard, sample)) in heard.iter().zip(samples).enumerate() {
            let expected = f32::from(*sample) / 32_768.0;
            assert!(
                (heard - expected).abs() < 2e-3,
                "frame {frame}: {heard} vs {expected}"
            );
        }
    }

    #[test]
    fn an_arriving_file_plays_what_arrived_and_waits_for_the_rest() {
        let (_folder, bytes, arriving, whole, asks) = arriving(30);
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        // Nothing arrived: it cannot be told what the file is yet.
        assert!(matches!(Decoder::open_arriving(&arriving), Err(Lack::NotYet)));
        assert_eq!(asks.try_iter().count(), 1);

        // With its first half it still cannot: a reader looks at a file's
        // end for what may be written there, which is asked for.
        let half = bytes.len() / 2;
        arriving.write(0, &bytes[..half]).unwrap();
        std::thread::sleep(Duration::from_millis(1_100));
        let (feed, mut source) = Feed::new(format);
        let decoder = open_as_asked(&arriving, &bytes, &asks);
        let mut session = Session::new(1, decoder, feed);
        assert!(session.path.is_none());

        // It plays as far as it has arrived, short of what a decoder needs
        // ahead of itself, and then waits: it does not end.
        let mut heard = Vec::new();
        for _ in 0..200 {
            let events = session.advance(format);
            assert!(!events.iter().flatten().any(|event| matches!(event, Event::Finished { .. })));
            source.take(&mut heard, format.channels);
        }
        assert!(session.starving && session.is_played_out() && !session.lacked);
        assert!(heard.len() > RATE as usize && heard.len() < whole.len() / 2);
        assert_same(&heard, &whole[..heard.len()]);

        // The rest arrives: it plays on from where it waited, to its end.
        arriving.write(half as u64, &bytes[half..]).unwrap();
        let (rest, events) = play_out(&mut session, &mut source, format);
        heard.extend(rest);
        assert_same(&heard, &whole);
        assert_eq!(events.last(), Some(&Event::Finished { ticket: 1 }));
    }

    #[test]
    fn a_file_that_was_here_all_along_plays_whole_and_says_so_when_it_breaks_off() {
        let (folder, bytes, _, whole, _) = arriving(30);
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        // This player's own file of a room's track: read as an arriving
        // one, with nothing to wait for, to its end.
        let path = folder.path().join("sent.wav");
        let own = Arriving::whole(path.clone()).unwrap();
        let (feed, mut source) = Feed::new(format);
        let decoder = Decoder::open_arriving(&own).unwrap();
        let mut session = Session::new(1, decoder, feed);
        let (heard, events) = play_out(&mut session, &mut source, format);
        assert_same(&heard, &whole);
        assert_eq!(events.last(), Some(&Event::Finished { ticket: 1 }));
        assert!(session.broke.is_none() && !session.lacked);

        // Cut short while it plays, it does not wait for what will never
        // come, as an arriving file would: it broke, which is said, so
        // that the room's file is asked for.
        let own = Arriving::whole(path.clone()).unwrap();
        let (feed, mut source) = Feed::new(format);
        let decoder = Decoder::open_arriving(&own).unwrap();
        let mut session = Session::new(2, decoder, feed);
        let mut heard = Vec::new();
        session.advance(format);
        source.take(&mut heard, format.channels);
        assert!(!heard.is_empty() && heard.len() < whole.len() / 4 && session.broke.is_none());
        std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
        for _ in 0..1_000 {
            session.advance(format);
            source.take(&mut heard, format.channels);
            if session.broke.is_some() {
                break;
            }
        }
        assert!(!session.lacked && !session.starving);
        assert!(session.broke.as_deref().is_some_and(|error| !error.is_empty()), "{:?}", session.broke);
        assert!(heard.len() < whole.len());

        // One that is no sound at all is not opened, and does not wait.
        std::fs::write(&path, vec![7; 4_096]).unwrap();
        let own = Arriving::whole(path).unwrap();
        assert!(matches!(Decoder::open_arriving(&own), Err(Lack::Failed(_))));
    }

    #[test]
    fn an_arriving_file_is_sought_in_once_what_that_takes_has_arrived() {
        let (_folder, bytes, arriving, whole, asks) = arriving(30);
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        arriving.write(0, &bytes[..4_096]).unwrap();
        let mut decoder = open_as_asked(&arriving, &bytes, &asks);

        // Twenty seconds in is two thirds into the file: the place is
        // found, and nothing of it is there to play.
        let target = Duration::from_secs(20);
        assert_eq!(decoder.seek_arriving(target), Ok(target));
        assert!(decoder.starved());
        let lacked = asks.try_iter().last().expect("what it lacks is asked for");
        assert!(lacked as usize > bytes.len() / 2);

        // Sent from there on, it is found and played to the end.
        let from = lacked as usize;
        arriving.write(lacked, &bytes[from..]).unwrap();
        let mut decoder = Decoder::open_arriving(&arriving).unwrap();
        let landed = decoder.seek_arriving(target).unwrap();
        assert_eq!(landed, target);
        assert!(!decoder.starved());
        let (feed, mut source) = Feed::new(format);
        let mut session = Session::new(1, decoder, feed);
        session.base = landed;
        let (heard, _) = play_out(&mut session, &mut source, format);
        assert_same(&heard, &whole[RATE as usize * 20..]);
    }

    #[test]
    fn a_held_file_is_let_in_at_the_frame_it_is_due() {
        let (_folder, first, _, whole) = two_halves();
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        let silence = frames_of(SILENCE, format) as usize;
        let fade = frames_of(FADE, format) as usize;

        // Due later than the silence the feed started with: more silence.
        let (feed, mut source) = Feed::new(format);
        let mut session = Session::new(1, Decoder::open(&first).unwrap(), feed);
        session.hold(Duration::ZERO, format);
        let _ = session.advance(format);
        assert_eq!(session.fed as usize, silence);
        session.release(3_000.0, format);
        let (heard, _) = play_out(&mut session, &mut source, format);
        // But for a few frames the resampler leaves out at the very end.
        assert!(heard.len().abs_diff(3_000 + HALF) <= 4, "{}", heard.len());
        let heard = &heard[..heard.len().min(3_000 + HALF) - 256];
        assert!(heard[..3_000].iter().all(|&sample| sample == 0.0));
        assert_close(&heard[3_000 + fade..], &whole[fade..heard.len() - 3_000]);
        // It fades in from nothing.
        assert!(heard[3_000].abs() < 1e-3);

        // Due before the feed's silence ends: from further into the file.
        let (feed, mut source) = Feed::new(format);
        let mut session = Session::new(1, Decoder::open(&first).unwrap(), feed);
        session.hold(Duration::ZERO, format);
        session.release(1_000.0, format);
        let late = silence - 1_000;
        assert_eq!(session.origin as usize, silence);
        assert!(session.base.abs_diff(Duration::from_secs_f64(late as f64 / f64::from(RATE))) < Duration::from_micros(1));
        let (heard, _) = play_out(&mut session, &mut source, format);
        assert!(heard.len().abs_diff(silence + HALF - late) <= 4, "{}", heard.len());
        let heard = &heard[..heard.len().min(silence + HALF - late) - 256];
        assert_close(&heard[silence + fade..], &whole[late + fade..heard.len() - silence + late]);
    }

    #[test]
    fn a_file_queued_behind_a_held_one_takes_over_where_that_one_ends() {
        let (_folder, first, second, whole) = two_halves();
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        let fade = frames_of(FADE, format) as usize;
        let (feed, mut source) = Feed::new(format);
        let mut session = Session::new(1, Decoder::open(&first).unwrap(), feed);
        session.hold(Duration::ZERO, format);
        let _ = session.advance(format);
        session.release(3_000.0, format);
        session.next = Some(Next {
            ticket: 2,
            decoder: Decoder::open(&second).unwrap(),
            level: 0,
            fade: Duration::ZERO,
            start: None,
            decoded: false,
            broke: None,
        });

        let (heard, events) = play_out(&mut session, &mut source, format);

        // The silence the feed began with is counted once: the second
        // file starts right behind the first one's last frame, and that
        // is where it is taken to start.
        assert!(session.origin.abs_diff(3_000 + HALF as u64) <= 2, "{}", session.origin);
        assert!((session.handed.unwrap() - HALF as f64 / f64::from(RATE)).abs() < 1e-4);
        assert!(heard.len().abs_diff(3_000 + 2 * HALF) <= 4, "{}", heard.len());
        let heard = &heard[..heard.len().min(3_000 + 2 * HALF) - 256];
        assert_close(&heard[3_000 + fade..], &whole[fade..heard.len() - 3_000]);
        assert!(events.contains(&Event::Finished { ticket: 2 }));
    }

    #[test]
    fn a_trimmed_pace_shortens_what_is_heard_and_not_where_the_file_is() {
        let (_folder, first, _, _) = two_halves();
        let format = Format {
            rate: RATE,
            channels: 1,
        };
        let (feed, mut source) = Feed::new(format);
        let mut session = Session::new(1, Decoder::open(&first).unwrap(), feed);
        session.hold(Duration::ZERO, format);
        session.release(session.fed as f64, format);
        session.set_pace(1.003, format);
        assert_eq!(session.paces.len(), 1);

        let (heard, events) = play_out(&mut session, &mut source, format);

        // A file played faster takes fewer frames of the output.
        let silence = frames_of(SILENCE, format) as usize;
        let frames = (HALF as f64 / 1.003).round() as usize;
        assert!((heard.len() - silence).abs_diff(frames) <= 4, "{}", heard.len());
        // Its end is still its end.
        let end = Duration::from_secs_f64(HALF as f64 / f64::from(RATE));
        let last = events.iter().rev().find_map(|event| match event {
            Event::Position { position, .. } => Some(*position),
            _ => None,
        });
        assert!(last.unwrap().abs_diff(end) < Duration::from_micros(200), "{last:?}");
        // And the frame a quarter of a second in is from a little further.
        let at = session.seconds_at((silence + RATE as usize / 4) as f64, format);
        assert!((at - 0.25 * 1.003).abs() < 1e-6, "{at}");
    }

    /// What the output is given of the file at `path`, played whole at
    /// `level` in an output of this layout.
    pub(crate) fn played(path: &Path, level: i32, rate: u32, channels: usize) -> Vec<f32> {
        let format = Format { rate, channels };
        let (feed, mut source) = Feed::new(format);
        let mut session = Session::new(1, Decoder::open(path).unwrap(), feed);
        session.level = level;
        play_out(&mut session, &mut source, format).0
    }

    /// `samples` as they are heard at `level`.
    fn leveled(samples: &[i16], level: i32) -> Vec<f32> {
        let factor = 10.0_f32.powf(level as f32 / 2_000.0);
        samples.iter().map(|&sample| f32::from(sample) / 32_768.0 * factor).collect()
    }

    fn assert_equal(heard: &[f32], expected: &[f32]) {
        assert_eq!(heard.len(), expected.len());
        let differs = heard.iter().zip(expected).position(|(heard, expected)| heard != expected);
        assert_eq!(differs, None, "the first sample that differs");
    }

    #[test]
    fn a_file_at_no_level_is_heard_to_the_bit_as_its_decoder_and_the_converter_give_it() {
        let (_folder, first, _, whole) = two_halves();
        // Nothing touches it where nothing is to be converted.
        assert_equal(&played(&first, 0, RATE, 1), &leveled(&whole[..HALF], 0));
        // Else the converter alone does.
        let to = Format { rate: 48_000, channels: 2 };
        let mut converter = Converter::new(Format { rate: RATE, channels: 1 }, to).unwrap();
        let mut expected = Vec::new();
        converter.push(&leveled(&whole[..HALF], 0), &mut expected);
        converter.finish(&mut expected);
        assert_equal(&played(&first, 0, 48_000, 2), &expected);
    }

    #[test]
    fn the_level_changes_at_the_very_frame_the_queued_file_starts_at() {
        let (_folder, first, second, whole) = two_halves();
        let format = Format { rate: RATE, channels: 1 };
        let (quieter, louder) = (-620, 450);
        for (one, two) in [(quieter, louder), (0, quieter), (louder, 0)] {
            let (mut session, mut source) = session(&first, &second, format);
            session.level = one;
            session.next.as_mut().unwrap().level = two;

            let (heard, _) = play_out(&mut session, &mut source, format);

            // Not a frame sooner or later, and with none between them.
            let expected = [leveled(&whole[..HALF], one), leveled(&whole[HALF..], two)].concat();
            assert_equal(&heard, &expected);
            assert_eq!((session.origin, session.level), (HALF as u64, two));
        }
    }

    #[test]
    fn a_resampler_that_holds_the_end_of_one_file_as_the_next_starts_mixes_no_levels() {
        let (_folder, first, second, whole) = two_halves();
        let format = Format { rate: 48_000, channels: 1 };
        let (mut session, mut source) = session(&first, &second, format);
        session.level = -900;
        session.next.as_mut().unwrap().level = 300;

        let (heard, _) = play_out(&mut session, &mut source, format);

        // As if one file held the two as loud as they are to be.
        let mut converter = Converter::new(Format { rate: RATE, channels: 1 }, format).unwrap();
        let mut expected = Vec::new();
        converter.push(&leveled(&whole[..HALF], -900), &mut expected);
        converter.push(&leveled(&whole[HALF..], 300), &mut expected);
        converter.finish(&mut expected);
        assert_equal(&heard, &expected);
    }

    #[test]
    fn another_level_is_heard_from_where_the_file_is_and_not_after_what_was_ready() {
        let (_folder, first, second, whole) = two_halves();
        let format = Format { rate: RATE, channels: 1 };
        let (mut session, mut source) = session(&first, &second, format);
        let _ = session.advance(format);
        let mut heard = Vec::new();
        source.take_frames(&mut heard, format.channels, 10_000);
        assert_equal(&heard, &leveled(&whole[..10_000], 0));
        // Both files are ready to be played as they were.
        assert_eq!(session.next_start(), Some(HALF as u64));

        session.set_level(1, -600);
        session.set_level(2, 250);
        assert!(session.stale);
        let (feed, mut source) = Feed::new(format);
        session.make_again(format, || feed);
        assert!(!session.stale);
        let (heard, events) = play_out(&mut session, &mut source, format);

        // Each on from there at its own, to its end.
        let rest = [leveled(&whole[10_000..HALF], -600), leveled(&whole[HALF..], 250)].concat();
        assert_equal(&heard, &rest);
        assert!(events.contains(&Event::Finished { ticket: 2 }));
    }

    #[test]
    fn a_level_makes_nothing_again_that_it_does_not_change() {
        let (_folder, first, second, _) = two_halves();
        let format = Format { rate: RATE, channels: 1 };
        // Before anything is ready, it is what the file starts at.
        let (mut session, _source) = session(&first, &second, format);
        session.set_level(1, -600);
        session.set_level(2, -600);
        assert!(!session.stale);
        // The level a file has, and another file's.
        let _ = session.advance(format);
        session.set_level(1, -600);
        session.set_level(2, -600);
        session.set_level(9, 300);
        assert!(!session.stale);
        // The queued file is ready behind the one that is heard.
        session.set_level(2, 100);
        assert!(session.stale);
        assert_eq!(session.level, -600);

        // A held file has nothing but silence ready.
        let (feed, _source) = Feed::new(format);
        let mut held = Session::new(1, Decoder::open(&first).unwrap(), feed);
        held.hold(Duration::ZERO, format);
        held.set_level(1, -600);
        assert!(!held.stale);
        assert_eq!(held.level, -600);
    }

    /// A file of 32-bit float samples, as they are.
    fn float_wav(path: &Path, rate: u32, samples: &[f32]) {
        let bytes = u32::try_from(samples.len() * 4).unwrap();
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&3_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * 4).to_le_bytes());
        wav.extend_from_slice(&4_u16.to_le_bytes());
        wav.extend_from_slice(&32_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&bytes.to_le_bytes());
        for sample in samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        std::fs::write(path, wav).unwrap();
    }

    #[test]
    fn whatever_a_room_plays_stays_within_full_scale_and_the_users_own_songs_are_as_they_are() {
        let folder = tempfile::tempdir().unwrap();
        // The file at `path` as a room's, in an output of `rate`: what is
        // heard of it.
        let in_a_room = |path: &Path, level: i32, rate: u32| {
            let format = Format { rate, channels: 1 };
            let (feed, mut source) = Feed::new(format);
            let mut session = Session::new(1, Decoder::open(path).unwrap(), feed);
            session.level = level;
            session.hold(Duration::ZERO, format);
            session.release(session.fed as f64, format);
            let heard = play_out(&mut session, &mut source, format).0;
            heard[frames_of(SILENCE, format) as usize..].to_vec()
        };
        let tone = |at: usize| (at as f32 * 0.05).sin();

        // Far beyond full scale, square, and in places no sound at all.
        let wild: Vec<f32> = (0..RATE as usize)
            .map(|at| match at % 1_000 {
                100 => f32::NAN,
                200 => f32::INFINITY,
                300 => f32::NEG_INFINITY,
                400 => f32::MAX,
                _ if tone(at) < 0.0 => -40.0,
                _ => 40.0,
            })
            .collect();
        let path = folder.path().join("wild.wav");
        float_wav(&path, RATE, &wild);
        for (level, rate) in [(0, RATE), (3_000, RATE), (-600, RATE), (0, 48_000), (3_000, 48_000)] {
            let heard = in_a_room(&path, level, rate);
            assert!(heard.len() > rate as usize * 9 / 10);
            let over = heard.iter().find(|sample| !(-1.0..=1.0).contains(*sample));
            assert_eq!(over, None, "at {level} in {rate}");
        }
        // A loud song a false peak has made louder yet, too.
        let loud: Vec<f32> = (0..RATE as usize).map(|at| tone(at) * 0.99).collect();
        let path = folder.path().join("loud.wav");
        float_wav(&path, RATE, &loud);
        assert!(in_a_room(&path, 3_000, RATE).iter().all(|sample| sample.abs() <= 1.0));

        // What is within it is what the converter makes of the file, once it
        // has faded in.
        let tame: Vec<f32> = (0..RATE as usize).map(|at| tone(at) * 0.5).collect();
        let path = folder.path().join("tame.wav");
        float_wav(&path, RATE, &tame);
        let format = Format { rate: RATE, channels: 1 };
        let mut converter = Converter::trimmed(format, format).unwrap();
        let mut expected = Vec::new();
        converter.push(&tame, &mut expected);
        converter.finish(&mut expected);
        let fade = frames_of(FADE, format) as usize;
        assert_equal(&in_a_room(&path, 0, RATE)[fade..], &expected[fade..]);

        // And the user's own go as they are, whatever is in them.
        let path = folder.path().join("own.wav");
        let own: Vec<f32> = tame.iter().map(|sample| sample * 5.0).collect();
        float_wav(&path, RATE, &own);
        assert_equal(&played(&path, 0, RATE, 1), &own);
    }

    #[test]
    fn a_rooms_tracks_keep_the_levels_they_were_given_until_they_are_opened() {
        let (_folder, first, second, _) = two_halves();
        let source = |path: &Path| Arriving::whole(path.to_path_buf()).unwrap();
        let timeline = Timeline {
            position: Duration::ZERO,
            at: Instant::now(),
            playing: true,
        };
        let mut engine = Engine::new(|_| true, Clock::default());
        engine.handle(Command::Stream { ticket: 1, source: source(&first), timeline });
        engine.handle(Command::Level { ticket: 1, level: -300 });
        engine.handle(Command::QueueStream { ticket: 2, source: source(&second) });
        engine.handle(Command::Level { ticket: 2, level: 450 });
        // One that is gone by now changes neither.
        engine.handle(Command::Level { ticket: 9, level: 700 });
        let stream = engine.stream.as_ref().unwrap();
        assert_eq!((stream.level, stream.next.as_ref().unwrap().level), (-300, 450));

        // The room goes on to the queued one before this player does.
        engine.handle(Command::Follow { ticket: 2, timeline });
        let stream = engine.stream.as_ref().unwrap();
        assert_eq!((stream.ticket, stream.level), (2, 450));
    }

    #[test]
    fn another_level_for_a_rooms_track_leaves_the_queued_one_to_follow_without_a_gap() {
        let (_folder, first, second, whole) = two_halves();
        let format = Format { rate: RATE, channels: 1 };
        let source = |path: &Path| Arriving::whole(path.to_path_buf()).unwrap();
        let timeline = Timeline {
            position: Duration::ZERO,
            at: Instant::now(),
            playing: true,
        };
        let mut engine = Engine::new(|_| true, Clock::default());
        engine.handle(Command::Stream { ticket: 1, source: source(&first), timeline });
        engine.handle(Command::QueueStream { ticket: 2, source: source(&second) });
        // The track plays, with the queued one behind it, both here whole.
        let opened = |engine: &mut Engine<_>| {
            let stream = engine.stream.as_mut().unwrap();
            let (feed, output) = Feed::new(format);
            let decoder = Decoder::open_arriving(&stream.source).unwrap();
            let mut session = Session::new(stream.ticket, decoder, feed);
            session.level = stream.level;
            assert_eq!(session.queue_arriving(&mut stream.next), None);
            assert!(session.next.is_some());
            (session, output)
        };
        let (mut session, _output) = opened(&mut engine);
        let _ = session.advance(format);
        engine.session = Some(session);

        engine.handle(Command::Level { ticket: 1, level: -600 });
        engine.make_again();

        // The track is looked for again where the room is, and the queued
        // one is opened behind it though nothing more of it arrives.
        assert!(engine.session.is_none());
        assert_eq!(engine.stream.as_ref().unwrap().phase, Phase::Seeking { tried: None });
        let (mut session, mut output) = opened(&mut engine);
        let (heard, _) = play_out(&mut session, &mut output, format);
        assert_equal(&heard, &[leveled(&whole[..HALF], -600), leveled(&whole[HALF..], 0)].concat());
    }

    #[test]
    fn a_level_reaches_a_file_by_the_ticket_of_a_seek_that_was_passed_over() {
        let (_folder, first, _, _) = two_halves();
        let format = Format { rate: RATE, channels: 1 };
        let mut engine = Engine::new(|_| true, Clock::default());
        let (feed, _source) = Feed::new(format);
        engine.session = Some(Session::new(1, Decoder::open(&first).unwrap(), feed));
        // A seek with another right behind it is not made, and the level
        // sent between the two names the file by it.
        engine.rename(2);
        engine.handle(Command::Level { ticket: 2, level: -300 });
        assert_eq!(engine.session.as_ref().unwrap().level, -300);
    }

    /// `seconds` of a tone of `pitch` at `level` of full scale: a whole
    /// number of its waves, for whole pitches and seconds.
    fn sound(pitch: f64, level: f64, seconds: f64) -> Vec<i16> {
        (0..(seconds * f64::from(RATE)) as usize)
            .map(|frame| {
                let phase = frame as f64 * pitch * std::f64::consts::TAU / f64::from(RATE);
                (phase.sin() * level * 32_767.0).round() as i16
            })
            .collect()
    }

    /// Two files of these samples, the second queued to come in `fade`
    /// seconds before the first ends.
    fn crossed(
        first: &[i16],
        second: &[i16],
        fade: u64,
        format: Format,
    ) -> (tempfile::TempDir, Session, Source) {
        let folder = tempfile::tempdir().unwrap();
        let paths = [folder.path().join("1.wav"), folder.path().join("2.wav")];
        wav(&paths[0], RATE, first);
        wav(&paths[1], RATE, second);
        let (mut session, source) = session(&paths[0], &paths[1], format);
        session.next.as_mut().unwrap().fade = Duration::from_secs(fade);
        (folder, session, source)
    }

    /// The file at `path` has only the first `seconds` of what its header
    /// tells.
    fn cut_short(path: &Path, seconds: f64) {
        let whole = std::fs::read(path).unwrap();
        let header = whole.len() % (RATE as usize * 2);
        let bytes = (seconds * f64::from(RATE)) as usize * 2;
        std::fs::write(path, &whole[..header + bytes]).unwrap();
    }

    fn largest_step(heard: &[f32]) -> f32 {
        heard.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f32::max)
    }

    /// The most two tones of these pitches and levels change by from one
    /// sample to the next.
    fn steepest(tones: [(f64, f64); 2]) -> f32 {
        let steps = tones.map(|(pitch, level)| {
            pitch * level * std::f64::consts::TAU / f64::from(RATE)
        });
        steps[0].hypot(steps[1]) as f32 * 1.02
    }

    const SECOND: usize = RATE as usize;
    const MONO: Format = Format { rate: RATE, channels: 1 };

    #[test]
    fn a_queued_file_comes_in_over_the_end_for_as_long_as_asked_with_no_dip_and_no_click() {
        let (first, second) = (sound(311.0, 0.4, 8.0), sound(740.0, 0.4, 8.0));
        let (_folder, mut session, mut source) = crossed(&first, &second, 3, MONO);
        let (heard, events) = play_out(&mut session, &mut source, MONO);
        assert_eq!(heard.len(), 13 * SECOND);
        assert_eq!(session.overlap, 5 * SECOND as u64..8 * SECOND as u64);
        assert!(events.iter().any(|event| matches!(event, Event::Started { ticket: 2, .. })));
        // Each is alone, to the bit, but for the block the mix takes on
        // either side, that had nothing to hold down.
        assert_equal(&heard[..5 * SECOND], &leveled(&first[..5 * SECOND], 0));
        assert_equal(&heard[8 * SECOND..], &leveled(&second[3 * SECOND..], 0));
        for tenth in heard.as_chunks::<{ SECOND / 10 }>().0 {
            let power = tenth.iter().map(|sample| sample * sample).sum::<f32>();
            let db = 10.0 * (power / tenth.len() as f32 / 0.08).log10();
            assert!(db.abs() < 0.5, "{db} dB");
        }
        let most = steepest([(311.0, 0.4), (740.0, 0.4)]);
        assert!(largest_step(&heard) <= most, "{} of {most}", largest_step(&heard));
    }

    #[test]
    fn two_loud_files_of_other_layouts_and_levels_overlap_within_full_scale() {
        let format = Format { rate: 48_000, channels: 2 };
        let folder = tempfile::tempdir().unwrap();
        let paths = [folder.path().join("1.wav"), folder.path().join("2.wav")];
        wav(&paths[0], RATE, &sound(200.0, 0.99, 8.0));
        // Twice as fast, so of half the rate it is 200 Hz as well.
        wav(&paths[1], RATE / 2, &sound(400.0, 0.7, 16.0)[..8 * SECOND / 2]);
        let (mut session, mut source) = session(&paths[0], &paths[1], format);
        let next = session.next.as_mut().unwrap();
        next.fade = Duration::from_secs(2);
        next.level = 300;
        let (heard, _) = play_out(&mut session, &mut source, format);
        assert_eq!(session.overlap.end - session.overlap.start, 96_000);
        assert!((heard.len() as i64 / 2 - 14 * 48_000).abs() < 96, "{}", heard.len() / 2);
        // What the converter itself goes over by is not the mix's.
        let peak = |heard: &[f32]| heard.iter().fold(0.0_f32, |most, sample| most.max(sample.abs()));
        assert!(peak(&heard) <= 1.001, "{}", peak(&heard));
        assert!(peak(&heard[13 * 48_000..][..9_600]) > 0.9);
        let alone = played(&paths[0], 0, 48_000, 2);
        let start = session.overlap.start as usize * 2;
        assert_equal(&heard[..start - 960], &alone[..start - 960]);
        let channel: Vec<f32> = heard.iter().step_by(2).copied().collect();
        assert!(largest_step(&channel) < 0.04, "{}", largest_step(&channel));
    }

    #[test]
    fn a_file_that_ends_before_its_container_tells_overlaps_where_it_does_end() {
        let (first, second) = (sound(311.0, 0.4, 10.0), sound(740.0, 0.4, 10.0));
        for (has, least) in [(9.7, 3.0), (6.0, 1.2)] {
            let (folder, _, _) = crossed(&first, &second, 3, MONO);
            let paths = [folder.path().join("1.wav"), folder.path().join("2.wav")];
            cut_short(&paths[0], has);
            let (mut session, mut source) = session(&paths[0], &paths[1], MONO);
            session.next.as_mut().unwrap().fade = Duration::from_secs(3);
            assert_eq!(session.decoder.duration(), Some(Duration::from_secs(10)));
            let (heard, _) = play_out(&mut session, &mut source, MONO);
            let overlap = (session.overlap.end - session.overlap.start) as usize;
            assert!(overlap >= (least * f64::from(RATE)) as usize, "{overlap}");
            // It is whole but for the packet it was cut in.
            assert!(session.overlap.end as usize <= (has * f64::from(RATE)) as usize);
            assert_eq!(heard.len(), session.overlap.start as usize + second.len());
            assert!(largest_step(&heard) <= steepest([(311.0, 0.4), (740.0, 0.4)]));
        }
    }

    #[test]
    fn short_files_overlap_by_no_more_than_half_of_either_and_very_short_ones_not_at_all() {
        for (one, two, least, most) in [
            (0.5, 5.0, 0.0, 0.0),
            (5.0, 0.5, 0.0, 0.0),
            (5.0, 6.0, 2.4, 2.5),
            (20.0, 5.0, 2.5, 2.5),
        ] {
            let (first, second) = (sound(311.0, 0.4, one), sound(740.0, 0.4, two));
            let (_folder, mut session, mut source) = crossed(&first, &second, 12, MONO);
            let (heard, _) = play_out(&mut session, &mut source, MONO);
            let overlap = (session.overlap.end - session.overlap.start) as usize;
            let seconds = overlap as f64 / f64::from(RATE);
            assert!((least..=most).contains(&seconds), "{one} and {two}: {seconds}");
            assert_eq!(heard.len(), first.len() + second.len() - overlap);
            if overlap == 0 {
                assert_same(&heard, &[first, second].concat());
            }
        }
    }

    #[test]
    fn a_file_comes_in_over_one_that_came_in_itself() {
        let sounds = [311.0, 740.0, 523.0].map(|pitch| sound(pitch, 0.4, 5.0));
        let (folder, mut session, mut source) = crossed(&sounds[0], &sounds[1], 12, MONO);
        let third = folder.path().join("3.wav");
        wav(&third, RATE, &sounds[2]);
        let (mut heard, mut overlaps) = (Vec::new(), Vec::new());
        for _ in 0..1_000 {
            let events = session.advance(MONO);
            if events.iter().flatten().any(|event| matches!(event, Event::Started { .. })) {
                overlaps.push(session.overlap.clone());
                if overlaps.len() == 1 {
                    session.next = Some(Next {
                        ticket: 3,
                        decoder: Decoder::open(&third).unwrap(),
                        level: 0,
                        fade: Duration::from_secs(12),
                        start: None,
                        decoded: false,
                        broke: None,
                    });
                }
            }
            if session.finished {
                break;
            }
            source.take_frames(&mut heard, 1, SECOND / 10);
        }
        assert!(session.finished);
        let [one, two] = &overlaps[..] else { panic!("{overlaps:?}") };
        // One is over before the other begins.
        assert!(one.end <= two.start && two.start < two.end, "{overlaps:?}");
        assert_eq!(heard.len(), two.start as usize + sounds[2].len());
        assert!(largest_step(&heard) <= steepest([(740.0, 0.4), (523.0, 0.4)]));
    }

    #[test]
    fn a_next_file_with_nothing_in_it_leaves_the_one_before_whole() {
        let (first, second) = (sound(311.0, 0.4, 8.0), sound(740.0, 0.4, 8.0));
        let (folder, _, _) = crossed(&first, &second, 3, MONO);
        let paths = [folder.path().join("1.wav"), folder.path().join("2.wav")];
        cut_short(&paths[1], 0.0);
        let (mut session, mut source) = session(&paths[0], &paths[1], MONO);
        session.next.as_mut().unwrap().fade = Duration::from_secs(3);
        let (heard, events) = play_out(&mut session, &mut source, MONO);
        assert_same(&heard, &first);
        assert_eq!(events.last(), Some(&Event::Finished { ticket: 2 }));

        // One that breaks off on its way in: the end fades out by itself.
        wav(&paths[1], RATE, &second);
        cut_short(&paths[1], 1.0);
        let (mut session, mut source) = self::session(&paths[0], &paths[1], MONO);
        session.next.as_mut().unwrap().fade = Duration::from_secs(3);
        let (heard, events) = play_out(&mut session, &mut source, MONO);
        assert_eq!(heard.len(), first.len());
        assert!(heard[heard.len() - 100..].iter().all(|sample| sample.abs() < 0.001));
        assert_eq!(events.last(), Some(&Event::Finished { ticket: 2 }));
    }

    #[test]
    fn a_seek_before_in_and_after_an_overlap_is_in_the_file_that_is_heard() {
        let (first, second) = (sound(311.0, 0.4, 8.0), sound(740.0, 0.4, 8.0));
        // (heard before the seek, sought to in whichever is heard then)
        for (before, to, ticket) in [(2.0, 1, 1), (4.75, 1, 1), (6.0, 2, 2), (9.0, 1, 2)] {
            let (_folder, mut session, mut source) = crossed(&first, &second, 3, MONO);
            let mut heard = Vec::new();
            while (heard.len() as f64) < before * f64::from(RATE) {
                let _ = session.advance(MONO);
                source.take_frames(&mut heard, 1, SECOND / 10);
            }
            let _ = session.advance(MONO);
            assert_eq!(session.ticket, ticket, "after {before}");
            let mut replaced = None;
            assert!(session.seek(ticket, Duration::from_secs(to as u64), || {
                let (feed, source) = Feed::new(MONO);
                replaced = Some(source);
                feed
            }));
            source = replaced.unwrap();
            assert!(!session.overlaps());
            let (heard, _) = play_out(&mut session, &mut source, MONO);
            if ticket == 1 {
                // It comes in again, from its first frame.
                assert_eq!(heard.len(), (7 + 5) * SECOND);
                assert_equal(&heard[7 * SECOND..], &leveled(&second[3 * SECOND..], 0));
            } else {
                assert_same(&heard, &second[to * SECOND..]);
            }
        }
    }

    #[test]
    fn a_file_whose_next_is_taken_back_is_heard_to_its_end() {
        let (first, second) = (sound(311.0, 0.4, 8.0), sound(740.0, 0.4, 8.0));
        // While its end is held back, and once that is mixed in the ring.
        for before in [1.0, 2.5, 4.5] {
            let (_folder, mut session, mut source) = crossed(&first, &second, 3, MONO);
            let mut heard = Vec::new();
            while (heard.len() as f64) < before * f64::from(RATE) {
                let _ = session.advance(MONO);
                source.take_frames(&mut heard, 1, SECOND / 10);
            }
            assert!(!session.held.is_empty() || session.next_start().is_some());
            let mut replaced = None;
            session.unqueue(MONO, || {
                let (feed, source) = Feed::new(MONO);
                replaced = Some(source);
                feed
            });
            source = replaced.unwrap_or(source);
            heard.extend(play_out(&mut session, &mut source, MONO).0);
            assert_same(&heard, &first);
        }
    }

    #[test]
    fn a_file_that_is_gone_as_its_next_is_taken_back_still_finishes() {
        let (first, second) = (sound(311.0, 0.4, 8.0), sound(740.0, 0.4, 8.0));
        let (folder, mut session, mut source) = crossed(&first, &second, 3, MONO);
        let mut heard = Vec::new();
        while heard.len() < 9 * SECOND / 2 {
            let _ = session.advance(MONO);
            source.take_frames(&mut heard, 1, SECOND / 10);
        }
        assert!(session.mix.is_some());
        std::fs::remove_file(folder.path().join("1.wav")).unwrap();
        session.unqueue(MONO, || panic!("it can not be opened again"));
        let (rest, events) = play_out(&mut session, &mut source, MONO);
        assert_eq!(events.last(), Some(&Event::Finished { ticket: 1 }));
        // To where it ends, but for what the converter had of the other.
        assert_eq!(heard.len() + rest.len(), first.len());
    }

    #[test]
    fn the_memory_of_what_was_held_back_is_given_back_with_and_without_an_overlap() {
        let (first, second) = (sound(311.0, 0.4, 12.0), sound(740.0, 0.4, 12.0));
        for called_off in [false, true] {
            let (_folder, mut session, mut source) = crossed(&first, &second, 5, MONO);
            let mut heard = Vec::new();
            while session.held.len() < 5 * SECOND / 2 {
                let _ = session.advance(MONO);
                source.take_frames(&mut heard, 1, SECOND / 10);
            }
            if called_off {
                session.next.as_mut().unwrap().fade = Duration::ZERO;
            }
            let _ = play_out(&mut session, &mut source, MONO);
            assert_eq!(session.held.capacity(), 0, "called off: {called_off}");
            assert!(session.queued.capacity() <= SECOND, "{}", session.queued.capacity());
        }
    }

    #[test]
    fn the_end_of_a_file_is_not_decoded_much_faster_than_it_plays() {
        let first = sound(311.0, 0.4, 30.0);
        let (_folder, mut session, mut source) = crossed(&first, &first, 6, MONO);
        let (mut heard, mut before) = (Vec::new(), 0);
        loop {
            let _ = session.advance(MONO);
            if session.decoded {
                break;
            }
            let decoded = session.fed as usize + session.held.len();
            // The ring is filled at first.
            assert!(before == 0 || decoded - before < SECOND / 10 * 3, "{}", decoded - before);
            before = decoded;
            source.take_frames(&mut heard, 1, SECOND / 10);
        }
        assert_eq!(session.overlap.end - session.overlap.start, 6 * SECOND as u64);
    }

    /// The engine a second into the overlap of two files of 8 and 9
    /// seconds, that is 3 long.
    fn overlapping<E: FnMut(Event) -> bool>(engine: &mut Engine<E>, folder: &Path) {
        for (name, pitch, seconds) in [("1.wav", 311.0, 8.0), ("2.wav", 740.0, 9.0)] {
            wav(&folder.join(name), RATE, &sound(pitch, 0.4, seconds));
        }
        engine.handle(Command::Load { ticket: 1, path: folder.join("1.wav"), level: 0 });
        engine.handle(Command::Queue {
            ticket: 2,
            path: folder.join("2.wav"),
            level: 0,
            fade: Duration::from_secs(3),
        });
        hear(engine, 6.0);
        engine.advance();
        assert!(engine.overlaps());
        assert_at(engine, 1.0);
    }

    #[test]
    fn an_output_chosen_while_two_files_overlap_is_gone_to_once_they_do_not() {
        connect(&[DEFAULT, HEADPHONES]);
        let folder = tempfile::tempdir().unwrap();
        let (mut engine, events) = engine_on_devices();
        overlapping(&mut engine, folder.path());

        engine.handle(Command::Output(Some(HEADPHONES.to_owned())));
        hear(&mut engine, 1.5);
        assert_eq!(playing_on(&engine), DEFAULT);
        // Told of once it is gone to: until then the app knows it is due.
        assert_eq!(devices_told(&events), [DEFAULT]);
        // Back to the one there is, and to the other again.
        engine.handle(Command::Output(None));
        assert_eq!(devices_told(&events), [DEFAULT]);
        engine.handle(Command::Output(Some(HEADPHONES.to_owned())));
        hear(&mut engine, 0.7);
        assert_eq!(playing_on(&engine), HEADPHONES);
        // From where it was heard: the last tenths were of the new rate.
        let at = engine.position().as_secs_f64();
        assert!((3.05..3.25).contains(&at), "{at}");
        assert_eq!(devices_told(&events), [HEADPHONES]);
    }

    #[test]
    fn an_output_chosen_in_a_pause_is_gone_to_at_once_also_while_two_files_overlap() {
        // Chosen in the pause, or just before it.
        for paused_first in [true, false] {
            connect(&[DEFAULT, HEADPHONES]);
            let folder = tempfile::tempdir().unwrap();
            let (mut engine, events) = engine_on_devices();
            overlapping(&mut engine, folder.path());
            let choice = Command::Output(Some(HEADPHONES.to_owned()));
            let both = if paused_first { [Command::Pause, choice] } else { [choice, Command::Pause] };
            both.into_iter().for_each(|command| engine.handle(command));
            engine.advance();
            assert_eq!(playing_on(&engine), HEADPHONES);
            assert_eq!(devices_told(&events), [DEFAULT, HEADPHONES]);

            engine.handle(Command::Play);
            assert!(!engine.overlaps());
            assert_at(&engine, 1.0);
            assert!(hear(&mut engine, 0.5) > 0.3);
        }
    }

    #[test]
    fn a_file_cued_and_played_over_two_that_overlap_is_heard_from_its_position_and_nothing_before_it() {
        // Loud before the position, and quiet from there on.
        let (loud, quiet) = (29_491, 3_277);
        let samples = [vec![loud; 2 * SECOND], vec![quiet; 2 * SECOND]].concat();
        for at_once in [true, false] {
            connect(&[DEFAULT]);
            let folder = tempfile::tempdir().unwrap();
            let (mut engine, _events) = engine_on_devices();
            overlapping(&mut engine, folder.path());
            let path = folder.path().join("3.wav");
            wav(&path, RATE, &samples);
            let cue = Command::Cue {
                ticket: 3,
                path: path.clone(),
                position: Duration::from_secs(2),
                level: 0,
            };
            let batches = if at_once {
                vec![vec![cue, Command::Play]]
            } else {
                vec![vec![cue], vec![Command::Play]]
            };

            let mut heard = Vec::new();
            for pending in batches.into_iter().chain([Vec::new()]) {
                engine.handle_all(pending);
                engine.advance();
                let mut taken = vec![0.0; SECOND / 10];
                engine.output.as_ref().unwrap().take(&mut taken);
                heard.extend(taken);
            }

            // What played goes out as it does for any other file.
            let gone = (0.012 * f64::from(RATE)) as usize + 2;
            let most = f32::from(quiet) / 32_768.0;
            assert!(heard[gone..].iter().all(|sample| (0.0..=most).contains(sample)));
            assert_eq!(heard.last(), Some(&most));
            let step = steepest([(311.0, 0.4), (740.0, 0.4)]) + 0.8 / 529.0;
            assert!(largest_step(&heard) <= step, "{} of {step}", largest_step(&heard));
            // As a room is told it.
            engine.tell_clock();
            let told = engine.clock.heard().unwrap();
            assert!(told.path.as_deref() == Some(path.as_path()) && told.timeline.playing);
            let since = told.timeline.position.saturating_sub(Duration::from_secs(2));
            assert!(told.timeline.position >= Duration::from_secs(2) && since < Duration::from_millis(400));
        }
    }

    #[test]
    fn an_output_that_breaks_while_two_files_overlap_has_the_new_one_go_on_at_once() {
        connect(&[DEFAULT]);
        let folder = tempfile::tempdir().unwrap();
        let (mut engine, events) = engine_on_devices();
        engine.opened_at = None;
        overlapping(&mut engine, folder.path());
        engine.opened_at = None;

        output_breaks(&mut engine);
        assert!(!engine.overlaps());
        assert_at(&engine, 1.0);
        assert!(hear(&mut engine, 0.5) > 0.3);
        assert_at(&engine, 1.5);
        assert_eq!(devices_told(&events), [DEFAULT, DEFAULT]);
    }
}
