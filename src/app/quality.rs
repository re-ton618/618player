//! The quality box of the playback bar (a computer's; a phone has badges
//! of its own): how fine the file that plays is, in two short lines, and
//! what is told of it when the box is asked: the file's own figures, what
//! the app sends to the system, and what the app itself changes on the
//! way. What the system does with the sound after that is not known here,
//! and is not told. Whether the box shows is the user's choice, kept beside
//! the workspace.

use std::path::PathBuf;

use super::view::{channel_layout, sample_rate};
use super::{Model, room};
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

/// What the box says, and what it tells when it is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Quality {
    /// The box's two lines: "HI-RES" over "24-BIT", "MP3" over "320 KBPS".
    pub(super) lines: [String; 2],
    /// The file's figures, a name and what it says each.
    pub(super) file: Vec<Line>,
    /// What the app sends to the system, once an output is open.
    pub(super) sent: Vec<Line>,
    /// What the app changes of the sound before it is sent.
    pub(super) changed: Vec<Line>,
}

pub(super) type Line = (&'static str, String);

/// What a file's stream is, whoever's file it is.
struct Stream<'a> {
    format: Option<&'a str>,
    sample_rate: Option<u32>,
    bit_depth: Option<u8>,
    channels: Option<u8>,
    bitrate_kbps: Option<u32>,
}

impl Stream<'_> {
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

/// What the box shows for `model`: of the track the playback bar shows, a
/// room's once its file is here and read. None while the user has the box
/// off, and while nothing is known.
pub(super) fn shown(model: &Model) -> Option<Quality> {
    if !model.quality_box {
        return None;
    }
    if room::showing(model).is_some() {
        let about = model.room.about()?;
        // A room's track is played at the level it has.
        return of(
            model,
            &Stream {
                format: about.codec,
                sample_rate: about.sample_rate,
                bit_depth: about.bit_depth,
                channels: about.channels,
                bitrate_kbps: about.bitrate_kbps,
            },
            0,
        );
    }
    let track = model.current_track()?;
    of(
        model,
        &Stream {
            format: track.format().as_deref(),
            sample_rate: track.sample_rate,
            bit_depth: track.bit_depth,
            channels: track.channels,
            bitrate_kbps: track.bitrate_kbps,
        },
        model.playback.level(),
    )
}

/// What is told of `stream` as it plays at `level`, in hundredths of a dB.
fn of(model: &Model, stream: &Stream<'_>, level: i32) -> Option<Quality> {
    let lines = stream.lines()?;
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
        if let Some(depth) = stream.bit_depth
            && whole
            && u32::from(depth) > bits
        {
            changed.push(("Bit depth", format!("{depth}-bit to {bits}-bit")));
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
    if level != 0 {
        let sign = if level < 0 { '\u{2212}' } else { '+' };
        let decibels = f64::from(level.abs()) / 100.0;
        changed.push(("ReplayGain", format!("{sign}{decibels:.1} dB")));
    }
    if model.equalizer.curve() != crate::audio::equalizer::Curve::FLAT {
        changed.push(("Equalizer", "On".to_owned()));
    }
    let volume = model.sleep_timer.given(model.playback.volume());
    if volume < 100 {
        changed.push(("Volume", format!("{volume}%")));
    }
    if model.room.tuned() {
        changed.push(("Speed", "Kept in time with the room".to_owned()));
    }
    Some(Quality {
        lines,
        file,
        sent,
        changed,
    })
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
        Stream {
            format: Some(format),
            sample_rate: Some(rate),
            bit_depth: bits,
            channels: Some(2),
            bitrate_kbps: kbps,
        }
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
        let unread = Stream {
            format: Some("FLAC"),
            sample_rate: None,
            bit_depth: None,
            channels: None,
            bitrate_kbps: None,
        };
        assert_eq!(lines(unread), None);
    }

    #[test]
    fn what_the_app_changes_of_the_sound_is_told_and_nothing_else_is() {
        use cpal::SampleFormat::{F32, I16};
        let hi_res = || stream("FLAC", 96_000, Some(24), None);
        let leveled = |app: &Model, file: Stream<'_>, level| {
            let told = of(app, &file, level).unwrap().changed;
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

        assert_eq!(leveled(&on(96_000, F32, 2), hi_res(), -650), ["ReplayGain: \u{2212}6.5 dB"]);
        assert_eq!(leveled(&on(96_000, F32, 2), hi_res(), 300), ["ReplayGain: +3.0 dB"]);

        let mut app = on(96_000, F32, 2);
        let _ = update(&mut app, Message::VolumeChanged(80));
        let _ = update(&mut app, Message::EqualizerChosen(true));
        assert_eq!(changed(&app, hi_res()), ["Equalizer: On", "Volume: 80%"]);
    }

    #[test]
    fn what_is_sent_is_told_once_an_output_is_open() {
        let file = stream("MP3", 44_100, None, Some(320));
        let mut app = Model::default();
        assert_eq!(of(&app, &file, 0).unwrap().sent, []);
        let _ = update(&mut app, opened(48_000, cpal::SampleFormat::F32, 2));
        let sent = of(&app, &file, 0).unwrap().sent;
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
        assert_eq!(shown(&app), None);
        let _ = update(&mut app, Message::TrackPressed(crate::app::Listing::Library, 1));
        assert_eq!(shown(&app).unwrap().lines, ["HI-RES", "24-BIT"]);
        assert_eq!(
            update(&mut app, Message::QualityBoxChosen(false)),
            [crate::app::Effect::SaveQualityBox(false)]
        );
        assert_eq!(shown(&app), None);
        assert_eq!(update(&mut app, Message::QualityBoxChosen(false)), []);
        assert_eq!(shown(&Model::default()), None);
    }
}
