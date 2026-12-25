//! An output (CPAL), the system's default or the device the user chose: a
//! stream whose callback drains the ring the engine feeds, through the
//! equalizer, at the engine's volume.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, Sample, SampleFormat, SizedSample};

use super::equalizer::{self, Curve};
#[cfg(target_os = "linux")]
use super::pulse;
use super::{device, tap, Format, Opened};

/// What the ring holds, in seconds: the room decoding has to fall behind.
const RING_SECONDS: usize = 2;
/// The time the volume takes from silence to full, so that a pause, a
/// resume, a seek or a volume change does not click.
const RAMP_SECONDS: f32 = 0.012;
/// The frames the callback converts at a time.
const BLOCK_FRAMES: usize = 1024;
/// The longest an output is believed to take from its callback to the ear.
const MOST_DELAY: Duration = Duration::from_secs(1);
/// How much of the delay an output tells with a callback moves the one that
/// is reckoned with: what it tells wavers from one callback to the next.
const DELAY_SHARE: f64 = 0.1;
/// How long what the callback last told of a feed stays true of it.
const TOLD_FOR: Duration = Duration::from_millis(250);

pub(super) struct Output {
    /// None in a test.
    stream: Option<Stream>,
    shared: Arc<Shared>,
    format: Format,
    opened: Opened,
    /// The stream was started and not paused since: started again, some
    /// systems (Android's) say it failed.
    running: Cell<bool>,
    /// What stands in for the device's callback in a test.
    #[cfg(test)]
    renderer: std::cell::RefCell<Renderer>,
    #[cfg(test)]
    finds: Cell<Option<device::Look>>,
}

/// What calls back for the sound.
enum Stream {
    /// CPAL's: the system's default everywhere, and a chosen device but on
    /// Linux.
    Cpal(cpal::Stream),
    /// The sound server's.
    #[cfg(target_os = "linux")]
    Server(pulse::Stream),
}

impl Stream {
    fn play(&self) -> Result<(), String> {
        match self {
            Self::Cpal(stream) => stream.play().map_err(|error| error.to_string()),
            #[cfg(target_os = "linux")]
            Self::Server(stream) => stream.play(),
        }
    }

    fn pause(&self) {
        // One that cannot be stopped is over, or plays silence.
        let _ = match self {
            Self::Cpal(stream) => stream.pause().map_err(|error| error.to_string()),
            #[cfg(target_os = "linux")]
            Self::Server(stream) => stream.pause(),
        };
    }
}

/// What the engine and the callback both touch, without waiting.
struct Shared {
    playing: AtomicBool,
    /// The volume, as the bits of an `f32` factor.
    gain: AtomicU32,
    /// The curve the equalizer is asked for.
    equalizer: equalizer::Control,
    /// The stream broke and has to be opened again.
    failed: AtomicBool,
    /// The feed that replaces the callback's, set aside until it runs.
    incoming: Mutex<Option<Source>>,
    has_incoming: AtomicBool,
    /// The stream was started just now: its next callback follows none.
    fresh: AtomicBool,
}

impl Shared {
    fn new() -> Self {
        Self {
            playing: AtomicBool::new(false),
            gain: AtomicU32::new(1.0_f32.to_bits()),
            equalizer: equalizer::Control::new(),
            failed: AtomicBool::new(false),
            incoming: Mutex::new(None),
            has_incoming: AtomicBool::new(false),
            fresh: AtomicBool::new(true),
        }
    }

    /// Sets `source` aside for the callback to take over.
    fn replace_source(&self, source: Source) {
        // The callback only ever tries this lock, so it is never held long.
        *self
            .incoming
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(source);
        self.has_incoming.store(true, Ordering::Release);
    }
}

/// How far the output is in a feed, as its callback tells it: without
/// waiting, to the engine that reads it.
struct Meter {
    played: AtomicU64,
    /// Odd while the two below are written, and none while never.
    turn: AtomicU32,
    /// The frames the callback had taken before it last took some, and
    /// when the first of those it took then is heard: in nanoseconds after
    /// `since`.
    before: AtomicU64,
    heard: AtomicU64,
    since: Instant,
}

impl Meter {
    fn new() -> Self {
        Self {
            played: AtomicU64::new(0),
            turn: AtomicU32::new(0),
            before: AtomicU64::new(0),
            heard: AtomicU64::new(0),
            since: Instant::now(),
        }
    }

    /// The callback's: it took `taken` frames, the first of them heard at
    /// `heard`; none while the output has not said how late it plays.
    fn take(&self, taken: u64, heard: Option<Instant>) {
        let before = self.played.load(Ordering::Relaxed);
        let Some(heard) = heard else {
            self.played.store(before + taken, Ordering::Relaxed);
            return;
        };
        let heard = heard.saturating_duration_since(self.since).as_nanos();
        self.turn.fetch_add(1, Ordering::AcqRel);
        self.before.store(before, Ordering::Relaxed);
        self.heard
            .store(u64::try_from(heard).unwrap_or(u64::MAX), Ordering::Relaxed);
        self.turn.fetch_add(1, Ordering::Release);
        self.played.store(before + taken, Ordering::Relaxed);
    }

    /// What the callback last told, when it told anything and was not
    /// telling just then.
    fn told(&self) -> Option<Taken> {
        for _ in 0..8 {
            let turn = self.turn.load(Ordering::Acquire);
            if turn == 0 {
                return None;
            }
            let before = self.before.load(Ordering::Relaxed);
            let heard = self.heard.load(Ordering::Relaxed);
            if turn.is_multiple_of(2) && self.turn.load(Ordering::Acquire) == turn {
                return Some(Taken {
                    frame: before,
                    heard: self.since + Duration::from_nanos(heard),
                });
            }
            std::hint::spin_loop();
        }
        None
    }
}

/// A frame of a feed, and when it is heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Taken {
    pub(super) frame: u64,
    pub(super) heard: Instant,
}

/// The callback's end of a feed.
pub(super) struct Source {
    samples: rtrb::Consumer<f32>,
    meter: Arc<Meter>,
}

#[cfg(test)]
impl Source {
    /// Takes what is queued, as the callback would, into `out`.
    pub(super) fn take(&mut self, out: &mut Vec<f32>, channels: usize) {
        self.take_frames(out, channels, usize::MAX);
    }

    /// As [`Source::take`], `most` frames at the most.
    pub(super) fn take_frames(&mut self, out: &mut Vec<f32>, channels: usize, most: usize) {
        let ready = (self.samples.slots() / channels).min(most) * channels;
        let start = out.len();
        out.resize(start + ready, 0.0);
        self.samples
            .pop_entire_slice(&mut out[start..])
            .expect("what is ready can be taken");
        self.meter.take((ready / channels) as u64, Some(Instant::now()));
    }
}

/// The engine's end of a feed: the ring it fills, and how much of it the
/// output has played.
pub(super) struct Feed {
    samples: rtrb::Producer<f32>,
    meter: Arc<Meter>,
    rate: u32,
}

impl Feed {
    /// A feed of frames in `format`, and the end the output takes it from.
    pub(super) fn new(format: Format) -> (Self, Source) {
        let capacity = format.rate as usize * format.channels * RING_SECONDS;
        let (producer, consumer) = rtrb::RingBuffer::new(capacity);
        let meter = Arc::new(Meter::new());
        let source = Source {
            samples: consumer,
            meter: meter.clone(),
        };
        let feed = Self {
            samples: producer,
            meter,
            rate: format.rate,
        };
        (feed, source)
    }

    /// Queues what fits of `samples`, and tells how many that was.
    pub(super) fn push(&mut self, samples: &[f32]) -> usize {
        let (_, rest) = self.samples.push_partial_slice(samples);
        samples.len() - rest.len()
    }

    /// The frames the output took from this feed.
    pub(super) fn played_frames(&self) -> u64 {
        self.meter.played.load(Ordering::Relaxed)
    }

    /// A frame of the feed and when it is heard, as the output last told
    /// it: none before it took any.
    pub(super) fn taken(&self) -> Option<Taken> {
        self.meter.told()
    }

    /// The frame of the feed that is heard at `when`, and how far into it:
    /// while the output takes from the feed, which it tells every few
    /// milliseconds. Before the feed's first frame is heard, less than
    /// none.
    pub(super) fn heard_at(&self, when: Instant) -> Option<f64> {
        let told = self.taken()?;
        let rate = f64::from(self.rate);
        let frame = if when >= told.heard {
            let since = when.duration_since(told.heard);
            if since > TOLD_FOR {
                return None;
            }
            told.frame as f64 + since.as_secs_f64() * rate
        } else {
            told.frame as f64 - told.heard.duration_since(when).as_secs_f64() * rate
        };
        Some(frame)
    }

    /// The samples the output has yet to take.
    pub(super) fn queued(&self) -> usize {
        self.samples.buffer().capacity() - self.samples.slots()
    }

    /// Everything queued was taken.
    pub(super) fn is_drained(&self) -> bool {
        self.samples.slots() == self.samples.buffer().capacity()
    }
}

impl Output {
    /// Opens the chosen device or, with none chosen, the system's default,
    /// with the configuration it prefers. The stream waits, silent, until
    /// [`Output::set_playing`].
    pub(super) fn open(chosen: Option<&str>) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        if let Some(sink) = chosen.and_then(pulse::sink_of) {
            return Self::open_sink(sink, chosen);
        }
        let device::Found {
            device,
            name,
            config,
            sample_format,
        } = device::find(chosen)?;
        let format = Format {
            rate: config.sample_rate,
            channels: usize::from(config.channels),
        };
        if format.rate == 0 || format.channels == 0 {
            return Err("audio output has no channels".to_owned());
        }

        let shared = Arc::new(Shared::new());
        let stream = match sample_format {
            SampleFormat::F32 => build::<f32>(&device, config, format, &shared),
            SampleFormat::F64 => build::<f64>(&device, config, format, &shared),
            SampleFormat::I8 => build::<i8>(&device, config, format, &shared),
            SampleFormat::I16 => build::<i16>(&device, config, format, &shared),
            SampleFormat::I24 => build::<cpal::I24>(&device, config, format, &shared),
            SampleFormat::I32 => build::<i32>(&device, config, format, &shared),
            SampleFormat::I64 => build::<i64>(&device, config, format, &shared),
            SampleFormat::U8 => build::<u8>(&device, config, format, &shared),
            SampleFormat::U16 => build::<u16>(&device, config, format, &shared),
            SampleFormat::U32 => build::<u32>(&device, config, format, &shared),
            SampleFormat::U64 => build::<u64>(&device, config, format, &shared),
            other => return Err(format!("audio output: unsupported sample format {other}")),
        }
        .map_err(|error| format!("audio output: {error}"))?;
        // Some hosts start a stream as it is built.
        let _ = stream.pause();
        let stream = Stream::Cpal(stream);
        Ok(Self::opened_as(stream, shared, format, sample_format, name, chosen))
    }

    /// As [`Output::open`], the output of the sound server called `sink`.
    #[cfg(target_os = "linux")]
    fn open_sink(sink: &str, chosen: Option<&str>) -> Result<Self, String> {
        let sink = pulse::find(sink)?;
        let (format, name) = (sink.format, sink.called.clone());
        let shared = Arc::new(Shared::new());
        let mut renderer = Renderer::new(shared.clone(), format);
        let stream = pulse::Stream::open(sink, move |samples, delay| {
            match delay {
                pulse::Delay::Told(delay) => renderer.stamp(delay),
                pulse::Delay::Guessed(delay) => renderer.stamp_untold(delay),
            }
            renderer.render(samples);
        })?;
        let stream = Stream::Server(stream);
        Ok(Self::opened_as(stream, shared, format, SampleFormat::F32, Some(name), chosen))
    }

    fn opened_as(
        stream: Stream,
        shared: Arc<Shared>,
        format: Format,
        sample: SampleFormat,
        device: Option<String>,
        chosen: Option<&str>,
    ) -> Self {
        // Only now: the output there was plays on when this one fails to open.
        tap::set_rate(format.rate);
        crate::diagnostics::output_opened(format.rate, format.channels, &sample.to_string());
        #[cfg(test)]
        let renderer = Renderer::new(shared.clone(), format);
        Self {
            stream: Some(stream),
            shared,
            format,
            opened: Opened {
                device,
                chosen: chosen.map(str::to_owned),
                rate: format.rate,
                channels: u8::try_from(format.channels).unwrap_or(u8::MAX),
                sample,
            },
            running: Cell::new(false),
            #[cfg(test)]
            renderer: std::cell::RefCell::new(renderer),
            #[cfg(test)]
            finds: Cell::new(None),
        }
    }

    /// What was opened, and in which format.
    pub(super) fn opened(&self) -> &Opened {
        &self.opened
    }

    /// Looks for the chosen device: it may go, or go and come back, and the
    /// system have the sound play elsewhere without the stream being told.
    /// This asks the sound server.
    pub(super) fn look(&self) -> device::Look {
        #[cfg(test)]
        if let Some(look) = self.finds.get() {
            return look;
        }
        match &self.stream {
            #[cfg(target_os = "linux")]
            Some(Stream::Server(stream)) => stream.look(),
            _ => device::Look::There,
        }
    }

    /// Looks after the stream while it plays: to be called every so often.
    pub(super) fn tend(&self) {
        #[cfg(target_os = "linux")]
        if let Some(Stream::Server(stream)) = &self.stream
            && self.running.get()
            && !self.failed()
            && let Err(error) = stream.tend()
        {
            crate::platform::report_error(&format!("Audio output failed: {error}"));
            self.shared.failed.store(true, Ordering::Relaxed);
        }
    }

    /// Lets go of the device.
    pub(super) fn close(self) {
        self.shared.playing.store(false, Ordering::Relaxed);
    }

    /// The layout of the frames a feed takes.
    pub(super) fn format(&self) -> Format {
        self.format
    }

    /// The stream broke (its device went away): open another.
    pub(super) fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed)
    }

    /// Starts a new feed, which the output takes over from the one before
    /// once that has faded out; what was still queued of it is dropped.
    pub(super) fn begin(&self) -> Feed {
        let (feed, source) = Feed::new(self.format);
        self.shared.replace_source(source);
        feed
    }

    /// Fades the feed in or out. Playing wakes the stream; [`Output::rest`]
    /// lets it sleep once the fade out is over.
    pub(super) fn set_playing(&self, playing: bool) {
        self.shared.playing.store(playing, Ordering::Relaxed);
        if !playing || self.running.get() {
            return;
        }
        self.shared.fresh.store(true, Ordering::Relaxed);
        match self.stream.as_ref().map_or(Ok(()), Stream::play) {
            Ok(()) => self.running.set(true),
            Err(error) => {
                crate::platform::report_error(&format!("Audio output failed to start: {error}"));
                self.shared.failed.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Stops the stream's callbacks, so that a silent player neither wakes
    /// the processor nor keeps the system awake.
    pub(super) fn rest(&self) {
        if !self.shared.playing.load(Ordering::Relaxed) {
            if let Some(stream) = &self.stream {
                stream.pause();
            }
            self.running.set(false);
        }
    }

    pub(super) fn set_gain(&self, gain: f32) {
        self.shared.gain.store(gain.to_bits(), Ordering::Relaxed);
    }

    /// Has the equalizer move to `curve`.
    pub(super) fn set_equalizer(&self, curve: Curve) {
        self.shared.equalizer.set(curve, self.format.rate);
    }
}

#[cfg(test)]
impl Output {
    /// An output with no device behind it: a test takes from it.
    pub(super) fn unheard(opened: Opened) -> Self {
        let shared = Arc::new(Shared::new());
        let format = Format {
            rate: opened.rate,
            channels: usize::from(opened.channels),
        };
        Self {
            stream: None,
            renderer: std::cell::RefCell::new(Renderer::new(shared.clone(), format)),
            finds: Cell::new(None),
            shared,
            format,
            opened,
            running: Cell::new(false),
        }
    }

    /// What the device would do: takes the next samples to be heard.
    pub(super) fn take(&self, data: &mut [f32]) {
        let mut renderer = self.renderer.borrow_mut();
        renderer.stamp(Duration::ZERO);
        renderer.render(data);
    }

    /// What a look for the device finds from now on.
    pub(super) fn have_found(&self, look: device::Look) {
        self.finds.set(Some(look));
    }

    /// The device breaks.
    pub(super) fn break_off(&self) {
        self.shared.failed.store(true, Ordering::Relaxed);
    }
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    format: Format,
    shared: &Arc<Shared>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let mut renderer = Renderer::new(shared.clone(), format);
    let shared = shared.clone();
    device.build_output_stream(
        config,
        move |data: &mut [T], told: &cpal::OutputCallbackInfo| {
            let stamp = told.timestamp();
            renderer.stamp(stamp.playback.duration_since(stamp.callback));
            renderer.render(data);
        },
        move |error: cpal::Error| match error.kind() {
            // The stream goes on: it moved to the new default device, or
            // it glitched.
            ErrorKind::Xrun => crate::diagnostics::xrun(),
            ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {}
            _ => {
                crate::platform::report_error(&format!("Audio output failed: {error}"));
                shared.failed.store(true, Ordering::Relaxed);
            }
        },
        None,
    )
}

/// The callback's state. Nothing here waits or allocates.
struct Renderer {
    shared: Arc<Shared>,
    channels: usize,
    source: Option<Source>,
    /// The feed that takes over once `source` has faded out.
    next: Option<Source>,
    equalizer: equalizer::Processor,
    /// The volume now, on its way to the one asked for.
    gain: f32,
    /// How far the volume moves in a frame.
    ramp_step: f32,
    block: Vec<f32>,
    rate: f64,
    /// When the callback was called, where the output told how long what
    /// it is given then takes to be heard.
    called: Option<Instant>,
    /// That time, in seconds, evened out over the callbacks; and whether it
    /// was told last, not guessed, or ever was.
    delay: Option<f64>,
    told: bool,
    measured: bool,
    /// When the callback before this one was called, and the seconds of
    /// sound it was asked for: when this one is due.
    last: Option<(Instant, f64)>,
}

impl Renderer {
    fn new(shared: Arc<Shared>, format: Format) -> Self {
        Self {
            shared,
            channels: format.channels,
            source: None,
            next: None,
            equalizer: equalizer::Processor::new(format),
            gain: 0.0,
            ramp_step: 1.0 / (RAMP_SECONDS * format.rate as f32),
            block: vec![0.0; BLOCK_FRAMES * format.channels],
            rate: f64::from(format.rate),
            called: None,
            delay: None,
            told: false,
            measured: false,
            last: None,
        }
    }

    /// The callback is called now, and the output takes `delay` from now
    /// to have what it is given heard.
    fn stamp(&mut self, delay: Duration) {
        let told = delay.min(MOST_DELAY).as_secs_f64();
        let now = Instant::now();
        // How much later than the one before asked for it this one comes:
        // an output that is kept waiting runs dry, which is heard.
        let last = self.last.take();
        if !self.shared.fresh.swap(false, Ordering::Relaxed)
            && self.shared.playing.load(Ordering::Relaxed)
            && let Some((at, asked)) = last
            && let Ok(late) =
                Duration::try_from_secs_f64(now.duration_since(at).as_secs_f64() - asked)
        {
            crate::diagnostics::callback_late(late);
        }
        self.called = Some(now);
        self.delay = Some(match self.delay {
            Some(delay) if self.told => delay + (told - delay) * DELAY_SHARE,
            // The first that is told is taken as it is: a room's track is
            // put where the room is by it, long before an average is there.
            _ => told,
        });
        self.told = true;
        self.measured = true;
    }

    /// The callback is called before the output has told how late it plays,
    /// which `guess` stands in for: as it starts, and starts again. What
    /// it told before is the better guess.
    #[cfg(target_os = "linux")]
    fn stamp_untold(&mut self, guess: Duration) {
        let before = self.delay;
        let measured = self.measured;
        self.stamp(guess);
        self.delay = before.or(self.delay);
        self.measured = measured;
        self.told = false;
    }

    fn render<T>(&mut self, data: &mut [T])
    where
        T: Sample + FromSample<f32>,
    {
        if self.shared.has_incoming.swap(false, Ordering::Acquire) {
            match self.shared.incoming.try_lock() {
                Ok(mut incoming) => {
                    if let Some(source) = incoming.take() {
                        self.next = Some(source);
                    }
                }
                // The engine is setting one aside right now: next time.
                Err(_) => self.shared.has_incoming.store(true, Ordering::Release),
            }
        }
        let playing = self.shared.playing.load(Ordering::Relaxed);
        let volume = f32::from_bits(self.shared.gain.load(Ordering::Relaxed));
        // When the first frame of `data` is heard.
        let called = self.called.take();
        let whole = data.len();
        self.last = called.map(|at| (at, (whole / self.channels) as f64 / self.rate));
        let first = called.unwrap_or_else(Instant::now)
            + Duration::from_secs_f64(self.delay.unwrap_or(0.0));

        let mut rest = data;
        while !rest.is_empty() {
            // A feed that is replaced fades out, then the new one fades
            // in: a seek or a skip cuts no wave in two.
            if self.next.is_some() && (self.source.is_none() || self.gain <= 0.0) {
                self.source = self.next.take();
                self.gain = 0.0;
            }
            let replaced = self.next.is_some();
            let target = if playing && !replaced { volume } else { 0.0 };

            // As far as the fade out goes, when one is under way.
            let frames = if replaced {
                (self.gain / self.ramp_step).ceil() as usize
            } else {
                BLOCK_FRAMES
            }
            .clamp(1, BLOCK_FRAMES);
            let length = (frames * self.channels).min(rest.len());
            let (out, tail) = std::mem::take(&mut rest).split_at_mut(length);
            rest = tail;
            let done = (whole - rest.len() - length) / self.channels;

            let source = match &mut self.source {
                // A paused feed is still taken from until it has faded out.
                Some(source) if playing || self.gain > 0.0 => source,
                _ => {
                    out.fill(T::EQUILIBRIUM);
                    continue;
                }
            };
            let block = &mut self.block[..out.len()];
            // Whole frames only: the engine may be mid-frame.
            let ready = source.samples.slots() / self.channels * self.channels;
            let taken = ready.min(block.len() / self.channels * self.channels);
            if source
                .samples
                .pop_entire_slice(&mut block[..taken])
                .is_err()
            {
                block.fill(0.0);
            } else {
                block[taken..].fill(0.0);
                if taken > 0 {
                    let heard = first + Duration::from_secs_f64(done as f64 / self.rate);
                    let heard = self.measured.then_some(heard);
                    source.meter.take((taken / self.channels) as u64, heard);
                }
                // Before the tap: what is drawn is what is heard.
                self.equalizer
                    .process(&self.shared.equalizer, &mut block[..taken]);
                if tap::listening() {
                    tap::write(&block[..taken], self.channels);
                }
            }

            for (frame, out) in block
                .chunks(self.channels)
                .zip(out.chunks_mut(self.channels))
            {
                self.gain = if self.gain < target {
                    (self.gain + self.ramp_step).min(target)
                } else {
                    (self.gain - self.ramp_step).max(target)
                };
                for (sample, out) in frame.iter().zip(out) {
                    *out = T::from_sample(sample * self.gain);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: Format = Format {
        rate: 48_000,
        channels: 2,
    };

    /// A renderer, playing at full volume, and what it shares.
    fn renderer() -> (Renderer, Arc<Shared>) {
        let shared = Arc::new(Shared::new());
        shared.playing.store(true, Ordering::Relaxed);
        (Renderer::new(shared.clone(), FORMAT), shared)
    }

    /// A feed of one second of `level`, set aside for the renderer.
    fn feed(shared: &Shared, level: f32) -> Feed {
        let (mut feed, source) = Feed::new(FORMAT);
        let second = vec![level; FORMAT.rate as usize * FORMAT.channels];
        assert_eq!(feed.push(&second), second.len());
        shared.replace_source(source);
        feed
    }

    /// The largest step between frames of `samples`' left channel.
    fn largest_step(samples: &[f32]) -> f32 {
        samples
            .chunks(FORMAT.channels)
            .map(|frame| frame[0])
            .fold((samples[0], 0.0_f32), |(previous, largest), sample| {
                (sample, largest.max((sample - previous).abs()))
            })
            .1
    }

    #[test]
    fn a_feed_fades_in_and_plays_untouched_at_full_volume() {
        let (mut renderer, shared) = renderer();
        let feed = feed(&shared, 0.5);
        let mut out = vec![0.0_f32; 4_800 * FORMAT.channels];

        renderer.render(&mut out);

        assert_eq!(feed.played_frames(), 4_800);
        assert!(largest_step(&out) <= 0.5 * renderer.ramp_step + 1e-6);
        // Past the fade, the samples are the feed's own.
        assert!(out[1_200 * FORMAT.channels..]
            .iter()
            .all(|&sample| sample == 0.5));
    }

    #[test]
    fn a_replaced_feed_fades_out_before_the_new_one_fades_in() {
        let (mut renderer, shared) = renderer();
        let old = feed(&shared, 1.0);
        let mut out = vec![0.0_f32; 2_400 * FORMAT.channels];
        renderer.render(&mut out);
        assert_eq!(out.last(), Some(&1.0));

        let new = feed(&shared, -1.0);
        let played = old.played_frames();
        let mut swapped = vec![0.0_f32; 2_400 * FORMAT.channels];
        renderer.render(&mut swapped);

        // No step is larger than the fade's: nothing clicks.
        out.extend_from_slice(&swapped);
        assert!(largest_step(&out) <= renderer.ramp_step + 1e-6);
        assert_eq!(swapped.last(), Some(&-1.0));
        // The old feed gave only its fade out; the new one the rest.
        let faded = (old.played_frames() - played) as usize;
        let ramp = (RAMP_SECONDS * FORMAT.rate as f32).ceil() as usize;
        assert!(faded.abs_diff(ramp) <= 1, "{faded} vs {ramp}");
        assert_eq!(new.played_frames() as usize, 2_400 - faded);
    }

    #[test]
    fn a_paused_feed_fades_out_and_holds_its_place() {
        let (mut renderer, shared) = renderer();
        let feed = feed(&shared, 1.0);
        let mut out = vec![0.0_f32; 2_400 * FORMAT.channels];
        renderer.render(&mut out);

        shared.playing.store(false, Ordering::Relaxed);
        renderer.render(&mut out);
        assert!(largest_step(&out) <= renderer.ramp_step + 1e-6);
        assert_eq!(out.last(), Some(&0.0));
        let held = feed.played_frames();
        renderer.render(&mut out);
        assert_eq!(feed.played_frames(), held);
        assert!(out.iter().all(|&sample| sample == 0.0));
    }

    #[test]
    fn a_feed_at_no_volume_is_silent_and_still_taken_at_its_pace() {
        let (mut renderer, shared) = renderer();
        let feed = feed(&shared, 1.0);
        let mut out = vec![0.0_f32; 2_400 * FORMAT.channels];
        renderer.render(&mut out);

        shared.gain.store(0.0_f32.to_bits(), Ordering::Relaxed);
        renderer.render(&mut out);
        renderer.render(&mut out);

        assert!(out.iter().all(|&sample| sample == 0.0));
        assert_eq!(feed.played_frames(), 3 * 2_400);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_guess_tells_no_time_and_gives_way_whole_to_the_first_delay_that_is_told() {
        let (mut renderer, shared) = renderer();
        let feed = feed(&shared, 0.5);
        let mut out = vec![0.0_f32; 480 * FORMAT.channels];
        let ms = Duration::from_millis;

        renderer.stamp_untold(ms(50));
        renderer.render(&mut out);
        // Played, and not said when it is heard: nothing is put by it.
        assert_eq!(feed.played_frames(), 480);
        assert_eq!(feed.taken(), None);

        // A headset 200 ms late: at once, not a tenth of the way.
        renderer.stamp(ms(200));
        assert_eq!(renderer.delay, Some(0.2));
        renderer.render(&mut out);
        assert!(feed.taken().is_some());
        // From then on it is evened out.
        renderer.stamp(ms(210));
        assert!((renderer.delay.unwrap() - 0.201).abs() < 1e-9);

        // Started again, what was told before stands until it is told anew,
        // and that is taken whole again.
        renderer.stamp_untold(ms(50));
        assert!((renderer.delay.unwrap() - 0.201).abs() < 1e-9);
        renderer.stamp(ms(120));
        assert_eq!(renderer.delay, Some(0.12));
    }

    #[test]
    fn a_feed_tells_which_of_its_frames_is_heard_when() {
        let (mut renderer, shared) = renderer();
        let feed = feed(&shared, 0.5);
        assert_eq!(feed.taken(), None);
        assert_eq!(feed.heard_at(Instant::now()), None);

        // The output says what it is given is heard 30 ms from now.
        let mut out = vec![0.0_f32; 4_800 * FORMAT.channels];
        renderer.stamp(Duration::from_millis(30));
        renderer.render(&mut out);
        renderer.stamp(Duration::from_millis(30));
        let called = renderer.called.unwrap();
        renderer.render(&mut out);

        // The second callback's frames follow the 4,800 of the first; a
        // block of 1,024 is taken at a time, and the last one told is the
        // one that began at frame 4,096 of the callback's.
        let taken = feed.taken().unwrap();
        assert_eq!(taken.frame, 4_800 + 4_096);
        let heard = taken.heard.duration_since(called);
        let expected = Duration::from_millis(30) + Duration::from_secs_f64(4_096.0 / 48_000.0);
        assert!(
            heard.abs_diff(expected) < Duration::from_millis(2),
            "{heard:?}"
        );
        // Between two callbacks the frame that is heard moves with the clock.
        let frame = feed
            .heard_at(taken.heard + Duration::from_millis(10))
            .unwrap();
        assert!((frame - (taken.frame as f64 + 480.0)).abs() < 1e-6);
        let frame = feed
            .heard_at(taken.heard - Duration::from_millis(10))
            .unwrap();
        assert!((frame - (taken.frame as f64 - 480.0)).abs() < 1e-6);
        // Long after the last callback, nothing is known.
        assert_eq!(feed.heard_at(taken.heard + Duration::from_secs(1)), None);
    }
}
