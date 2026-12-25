//! The quality box of the playback bar (a computer's; a phone has badges
//! of its own): how fine the file that plays is, in two short lines, and
//! what is told of it when the box is asked: the file's own figures, what
//! the app sends to the system, and what the app itself changes on the
//! way. What the system does with the sound after that is not known here,
//! and is not told. Whether the box shows is the user's choice, kept beside
//! the workspace.
//!
//! The panel's words are made only while it is open ([`told`]): the box's
//! two lines ([`lines`]) are all that is looked at as playback goes on.

use std::path::PathBuf;

use super::view::{channel_layout, sample_rate};
use super::{Effect, Model, room};
use crate::audio::Command;
use crate::settings::YesOrNo;

/// The choice's file: whether the box shows.
const CHOICE: YesOrNo = YesOrNo {
    header: "618player-quality-box-v1",
    key: "shown",
    yes: "true",
    no: "false",
    called: "quality box",
};
/// What a CD holds: a lossless file that is finer in either is "hi-res".
const CD_BITS: u8 = 16;
const CD_RATE: u32 = 48_000;
/// The bits of an integer a 32-bit float holds each of.
const FLOAT_BITS: u8 = 24;

/// Opus is decoded at this rate, whatever it was made from: its header
/// says only what that was.
const OPUS_RATE: u32 = 48_000;
/// The levels of a room's tracks that are remembered: of the one that is
/// heard, the one behind it, and those a leap to another leaves.
const MOST_LEVELS: usize = 4;

/// What the box tells when it is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Quality {
    /// The file's figures, a name and what it says each.
    pub(super) file: Vec<Line>,
    /// What the app sends to the system, once an output is open.
    pub(super) sent: Vec<Line>,
    /// What the app changes of the sound before it is sent.
    pub(super) changed: Vec<Line>,
}

pub(super) type Line = (&'static str, String);

/// Whether the box shows, and what it has to remember.
#[derive(Debug, Clone)]
pub(super) struct State {
    pub(super) shown: bool,
    /// What the player was told a room's tracks play at, by their tickets,
    /// the last told last.
    levels: Vec<(u64, i32)>,
}

impl Default for State {
    fn default() -> Self {
        Self::restored(true)
    }
}

impl State {
    pub(super) fn restored(shown: bool) -> Self {
        Self {
            shown,
            levels: Vec::new(),
        }
    }

    /// Remembers what `effects` tell the player a room's tracks play at.
    pub(super) fn follow(&mut self, effects: &[Effect]) {
        for effect in effects {
            if let Effect::Player(Command::Level { ticket, level }) = effect
                && room::State::owns(*ticket)
            {
                self.levels.retain(|(of, _)| of != ticket);
                self.levels.push((*ticket, *level));
                if self.levels.len() > MOST_LEVELS {
                    self.levels.remove(0);
                }
            }
        }
    }

    /// What a room's track plays at: as it is, unless the player was told
    /// otherwise.
    fn level(&self, ticket: Option<u64>) -> i32 {
        let told = self.levels.iter().find(|(of, _)| Some(*of) == ticket);
        told.map_or(0, |(_, level)| *level)
    }
}

/// What a file's stream is, whoever's file it is.
struct Stream<'a> {
    format: Option<&'a str>,
    sample_rate: Option<u32>,
    bit_depth: Option<u8>,
    channels: Option<u8>,
    bitrate_kbps: Option<u32>,
}

impl<'a> Stream<'a> {
    fn new(
        format: Option<&'a str>,
        sample_rate: Option<u32>,
        bit_depth: Option<u8>,
        channels: Option<u8>,
        bitrate_kbps: Option<u32>,
    ) -> Self {
        Self {
            format,
            sample_rate: match format {
                Some("Opus") => Some(OPUS_RATE),
                _ => sample_rate.filter(|&rate| rate > 0),
            },
            bit_depth,
            channels,
            bitrate_kbps,
        }
    }

    /// Its samples are integers finer than the 32-bit floats they are
    /// decoded to hold. A PCM or WavPack file of 32 bits may hold floats
    /// itself, which is not told of it here.
    fn is_rounded(&self) -> bool {
        self.bit_depth.is_some_and(|bits| bits > FLOAT_BITS)
            && matches!(self.format, Some("FLAC" | "ALAC" | "Monkey's Audio"))
    }

    /// The box's lines, once enough of the file is known. A bit depth is
    /// what tells a lossless file: a lossy one has none.
    fn lines(&self) -> Option<[String; 2]> {
        let rate = |rate| sample_rate(rate).to_uppercase();
        let lossless = self.bit_depth;
        let fine_rate = self.sample_rate.filter(|&rate| rate > CD_RATE);
        let fine = match (lossless, fine_rate) {
            (Some(bits), _) if bits > CD_BITS => Some(format!("{bits}-BIT")),
            (Some(_), Some(fine)) => Some(rate(fine)),
            _ => None,
        };
        if let Some(fine) = fine {
            return Some(["HI-RES".to_owned(), fine]);
        }
        let figure = lossless
            .map(|bits| format!("{bits}-BIT"))
            .or(self.bitrate_kbps.map(|kbps| format!("{kbps} KBPS")))
            .or(self.sample_rate.map(rate))?;
        Some([short(self.format?), figure])
    }
}

/// The format's name as the box has room for it.
fn short(format: &str) -> String {
    match format {
        "Monkey's Audio" => "APE".to_owned(),
        "Musepack" => "MPC".to_owned(),
        "WavPack" => "WV".to_owned(),
        format => format.to_uppercase(),
    }
}

/// The box's two lines for what the playback bar shows: "HI-RES" over
/// "24-BIT", "MP3" over "320 KBPS". Of a room's track once its file is here
/// and read. None while the user has the box off, and while nothing is
/// known.
pub(super) fn lines(model: &Model) -> Option<[String; 2]> {
    if !model.quality.shown {
        return None;
    }
    on_the_bar(model, |stream, _| stream.lines())?
}

/// What the box tells of it when it is asked.
pub(super) fn told(model: &Model) -> Option<Quality> {
    on_the_bar(model, |stream, plays| of(model, stream, plays))
}

/// How a stream plays, beside what is the same for any.
#[derive(Debug, Clone, Copy, Default)]
struct Plays {
    /// At this level, in hundredths of a dB.
    level: i32,
    /// At the speed that keeps it where its room is.
    timed: bool,
}

/// What `read` makes of the stream the playback bar shows.
fn on_the_bar<T>(model: &Model, read: impl FnOnce(&Stream<'_>, Plays) -> T) -> Option<T> {
    if room::showing(model).is_some() {
        let about = model.room.about()?;
        let stream = Stream::new(
            about.codec,
            about.sample_rate,
            about.bit_depth,
            about.channels,
            about.bitrate_kbps,
        );
        let plays = Plays {
            level: model.quality.level(model.room.ticket()),
            timed: model.room.tuned(),
        };
        return Some(read(&stream, plays));
    }
    let track = model.current_track()?;
    let format = track.format();
    let stream = Stream::new(
        format.as_deref(),
        track.sample_rate,
        track.bit_depth,
        track.channels,
        track.bitrate_kbps,
    );
    let plays = Plays {
        level: model.playback.level(),
        timed: false,
    };
    Some(read(&stream, plays))
}

fn of(model: &Model, stream: &Stream<'_>, plays: Plays) -> Quality {
    let file = [
        ("Format", stream.format.map(str::to_owned)),
        ("Sample rate", stream.sample_rate.map(sample_rate)),
        ("Bit depth", stream.bit_depth.map(|bits| format!("{bits}-bit"))),
        ("Channels", stream.channels.map(channel_layout)),
        ("Bitrate", stream.bitrate_kbps.map(|kbps| format!("{kbps} kbps"))),
    ]
    .into_iter()
    .filter_map(|(name, says)| Some((name, says?)))
    .collect();

    let mut sent = Vec::new();
    let mut changed = Vec::new();
    if let Some(opened) = model.output_device.opened() {
        let bits = opened.sample.bits_per_sample();
        let whole = !opened.sample.is_float();
        let samples = if whole {
            format!("{bits}-bit")
        } else {
            format!("{bits}-bit float")
        };
        sent = vec![
            ("Sample rate", sample_rate(opened.rate)),
            ("Samples", samples),
            ("Channels", channel_layout(opened.channels)),
            ("Device", model.output_device.called().to_owned()),
        ];

        if let Some(rate) = stream.sample_rate.filter(|&rate| rate != opened.rate) {
            let says = format!("{} to {}", sample_rate(rate), sample_rate(opened.rate));
            changed.push(("Sample rate", says));
        }
        if let Some(depth) = stream.bit_depth {
            if whole && u32::from(depth) > bits {
                changed.push(("Bit depth", format!("{depth}-bit to {bits}-bit")));
            } else if stream.is_rounded() {
                changed.push(("Bit depth", format!("{depth}-bit to 32-bit float")));
            }
        }
        if let Some(count) = stream.channels.filter(|&count| count != opened.channels) {
            let says = format!(
                "{} to {}",
                channel_layout(count),
                channel_layout(opened.channels).to_lowercase()
            );
            changed.push(("Channels", says));
        }
    }
    if plays.level != 0 {
        let sign = if plays.level < 0 { '\u{2212}' } else { '+' };
        let decibels = f64::from(plays.level.abs()) / 100.0;
        changed.push(("ReplayGain", format!("{sign}{decibels:.2} dB")));
    }
    if !model.equalizer.curve().is_at_rest() {
        changed.push(("Equalizer", "On".to_owned()));
    }
    let volume = model.sleep_timer.given(model.playback.volume());
    if volume < 100 {
        changed.push(("Volume", format!("{volume}%")));
    }
    if plays.timed {
        changed.push(("Speed", "Kept in time with the room".to_owned()));
    }
    Quality {
        file,
        sent,
        changed,
    }
}

/// Whether the user had the box shown last: so, unless they turned it off.
pub(super) fn saved() -> bool {
    match CHOICE.load_from(&choice_path()) {
        Ok(shown) => shown.unwrap_or(true),
        Err(error) => {
            eprintln!("Quality box restore failed: {error}");
            true
        }
    }
}

/// Keeps `shown` for the next launch.
pub(super) fn save(shown: bool) {
    if let Err(error) = CHOICE.save_to(&choice_path(), shown) {
        eprintln!("Quality box save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/quality-box-v1.txt")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Message, update};
    use crate::audio::{Event, Opened};

    fn stream(format: &str, rate: u32, bits: Option<u8>, kbps: Option<u32>) -> Stream<'_> {
        Stream::new(Some(format), Some(rate), bits, Some(2), kbps)
    }

    fn opened(rate: u32, sample: cpal::SampleFormat, channels: u8) -> Message {
        Message::Player(Event::Output(Opened {
            device: None,
            chosen: None,
            rate,
            channels,
            sample,
        }))
    }

    /// A player as it is at first, on an output of `rate`.
    fn on(rate: u32, sample: cpal::SampleFormat, channels: u8) -> Model {
        let mut app = Model::default();
        let _ = update(&mut app, Message::VolumeChanged(100));
        let _ = update(&mut app, opened(rate, sample, channels));
        app
    }

    #[test]
    fn hi_res_is_a_lossless_file_finer_than_16_bit_or_48_khz_and_no_other() {
        let lines = |stream: Stream<'_>| stream.lines().map(|lines| lines.join(" "));
        for (file, says) in [
            (stream("FLAC", 96_000, Some(24), Some(2_800)), "HI-RES 24-BIT"),
            (stream("FLAC", 44_100, Some(24), None), "HI-RES 24-BIT"),
            // Fine for its rate: "16-BIT" would say nothing of why.
            (stream("FLAC", 96_000, Some(16), None), "HI-RES 96 KHZ"),
            (stream("FLAC", 48_000, Some(16), Some(900)), "FLAC 16-BIT"),
            (stream("ALAC", 44_100, Some(16), None), "ALAC 16-BIT"),
            (stream("MP3", 44_100, None, Some(320)), "MP3 320 KBPS"),
            // Lossy, whatever its rate.
            (stream("AAC", 96_000, None, Some(256)), "AAC 256 KBPS"),
            (stream("Opus", 48_000, None, None), "OPUS 48 KHZ"),
            (stream("Monkey's Audio", 44_100, Some(16), None), "APE 16-BIT"),
        ] {
            assert_eq!(lines(file).as_deref(), Some(says));
        }
        let unread = Stream::new(Some("FLAC"), None, None, None, None);
        assert_eq!(lines(unread), None);
    }

    #[test]
    fn what_the_app_changes_of_the_sound_is_told_and_nothing_else_is() {
        use cpal::SampleFormat::{F32, I16};
        let hi_res = || stream("FLAC", 96_000, Some(24), None);
        let leveled = |app: &Model, file: Stream<'_>, level| {
            let timed = false;
            let told = of(app, &file, Plays { level, timed }).changed;
            told.into_iter()
                .map(|(name, says)| format!("{name}: {says}"))
                .collect::<Vec<_>>()
        };
        let changed = |app: &Model, file: Stream<'_>| leveled(app, file, 0);
        assert_eq!(changed(&on(96_000, F32, 2), hi_res()), [""; 0]);
        assert_eq!(
            changed(&on(48_000, I16, 2), hi_res()),
            ["Sample rate: 96 kHz to 48 kHz", "Bit depth: 24-bit to 16-bit"]
        );
        assert_eq!(
            changed(&on(96_000, F32, 6), hi_res()),
            ["Channels: Stereo to 6 channels"]
        );

        assert_eq!(leveled(&on(96_000, F32, 2), hi_res(), -650), ["ReplayGain: \u{2212}6.50 dB"]);
        assert_eq!(leveled(&on(96_000, F32, 2), hi_res(), 300), ["ReplayGain: +3.00 dB"]);

        // A hundredth is told, not "0.0".
        assert_eq!(leveled(&on(96_000, F32, 2), hi_res(), -1), ["ReplayGain: \u{2212}0.01 dB"]);

        // More than a float holds each of: rounded on the way.
        let finest = |format| stream(format, 96_000, Some(32), None);
        assert_eq!(
            changed(&on(96_000, F32, 2), finest("FLAC")),
            ["Bit depth: 32-bit to 32-bit float"]
        );
        assert_eq!(
            changed(&on(96_000, I16, 2), finest("FLAC")),
            ["Bit depth: 32-bit to 16-bit"]
        );
        // This may hold floats itself.
        assert_eq!(changed(&on(96_000, F32, 2), finest("PCM")), [""; 0]);

        // On and at rest, the equalizer changes nothing.
        let mut app = on(96_000, F32, 2);
        let _ = update(&mut app, Message::VolumeChanged(80));
        let _ = update(&mut app, Message::EqualizerChosen(true));
        assert_eq!(changed(&app, hi_res()), ["Volume: 80%"]);
        let _ = update(&mut app, Message::EqualizerBandChanged(0, 30));
        assert_eq!(changed(&app, hi_res()), ["Equalizer: On", "Volume: 80%"]);
    }

    #[test]
    fn opus_plays_at_48_khz_whatever_its_header_says_it_was_made_from() {
        use cpal::SampleFormat::F32;
        for header in [0, 44_100, 48_000] {
            let file = stream("Opus", header, None, Some(128));
            let told = of(&on(48_000, F32, 2), &file, Plays::default());
            assert!(told.file.contains(&("Sample rate", "48 kHz".to_owned())));
            assert_eq!(told.changed, [], "{header}");
            let told = of(&on(44_100, F32, 2), &file, Plays::default());
            assert_eq!(told.changed, [("Sample rate", "48 kHz to 44.1 kHz".to_owned())]);
        }
        // One that says nothing of its rate is not said to be at none.
        let told = of(&on(48_000, F32, 2), &stream("MP3", 0, None, Some(128)), Plays::default());
        assert!(told.changed.is_empty() && !told.file.iter().any(|(name, _)| *name == "Sample rate"));
    }

    #[test]
    fn what_a_rooms_track_is_told_to_play_at_is_remembered_and_its_own_is_not() {
        let level = |ticket, level| Effect::Player(Command::Level { ticket, level });
        let mut state = State::default();
        let first = (0..64).map(|bit| 1_u64 << bit).find(|&ticket| room::State::owns(ticket));
        let first = first.expect("a room has tickets of its own");
        state.follow(&[level(first, -300), level(first + 1, 150), level(1, 900)]);
        assert_eq!(state.level(Some(first)), -300);
        assert_eq!(state.level(Some(first + 1)), 150);
        assert_eq!(state.level(Some(1)), 0);
        assert_eq!(state.level(None), 0);
        state.follow(&[level(first, -100)]);
        assert_eq!(state.level(Some(first)), -100);
        for later in 2..20 {
            state.follow(&[level(first + later, 1)]);
        }
        assert_eq!(state.levels.len(), MOST_LEVELS);
    }

    #[test]
    fn what_is_sent_is_told_once_an_output_is_open() {
        let file = stream("MP3", 44_100, None, Some(320));
        let mut app = Model::default();
        assert_eq!(of(&app, &file, Plays::default()).sent, []);
        let _ = update(&mut app, opened(48_000, cpal::SampleFormat::F32, 2));
        let sent = of(&app, &file, Plays::default()).sent;
        let says: Vec<_> = sent.iter().map(|(_, says)| says.as_str()).collect();
        assert_eq!(says, ["48 kHz", "32-bit float", "Stereo", "System default"]);
    }

    #[test]
    fn the_box_shows_for_the_current_track_until_it_is_turned_off() {
        let mut track = crate::library::test_track(1, PathBuf::from("/music/a.flac"), None);
        track.codec = Some("FLAC".to_owned());
        track.sample_rate = Some(96_000);
        track.bit_depth = Some(24);
        let mut app = Model::default();
        let _ = app.set_tracks(vec![track]);
        app.sync_listings();
        assert_eq!(lines(&app), None);
        let _ = update(&mut app, Message::TrackPressed(crate::app::Listing::Library, 1));
        assert_eq!(lines(&app).unwrap(), ["HI-RES", "24-BIT"]);
        assert_eq!(
            update(&mut app, Message::QualityBoxChosen(false)),
            [crate::app::Effect::SaveQualityBox(false)]
        );
        assert_eq!(lines(&app), None);
        assert_eq!(update(&mut app, Message::QualityBoxChosen(false)), []);
        assert_eq!(lines(&Model::default()), None);
    }
}
