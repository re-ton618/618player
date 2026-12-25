//! The short sounds that tell a room's host what happens while it looks
//! elsewhere: someone asks to join, or a guest leaves. Each plays once on a
//! stream of its own beside the player's, so it is heard over the music or
//! without any. The sounds are built into the app (`sounds/`, Kenney, CC0).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};

#[cfg(target_os = "linux")]
use super::pulse;
use super::{Format, device};
use super::convert::Converter;
use super::decoder::Decoder;

/// How long the stream stays open after the last frame, for the output to
/// play out what it was given.
const TAIL: Duration = Duration::from_millis(300);

/// A sound the app plays to tell the user something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chime {
    /// Someone asks to join the room this player hosts.
    JoinRequest,
    /// A guest left the room this player hosts.
    Left,
}

impl Chime {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::JoinRequest => include_bytes!("../../sounds/room-join-request.ogg"),
            Self::Left => include_bytes!("../../sounds/room-left.ogg"),
        }
    }

    /// Where the chime is kept decoded for the output it last played on,
    /// so that playing it again costs no decode.
    fn kept(self) -> &'static Mutex<Option<Decoded>> {
        static JOIN_REQUEST: Mutex<Option<Decoded>> = Mutex::new(None);
        static LEFT: Mutex<Option<Decoded>> = Mutex::new(None);
        match self {
            Self::JoinRequest => &JOIN_REQUEST,
            Self::Left => &LEFT,
        }
    }
}

/// A chime's samples in the output format it was last played in.
struct Decoded {
    format: Format,
    samples: Arc<[f32]>,
}

/// The gain `volume` (in percent) plays at, or `None` when it would not be
/// heard.
fn audible(volume: u8) -> Option<f32> {
    let gain = super::gain(volume);
    (gain > 0.0).then_some(gain)
}

/// Plays `chime` once, off the calling thread, at the player's volume (in
/// percent) and on the output device chosen for it: as loud as the music it
/// is heard over, and where that is heard.
pub(crate) fn play(chime: Chime, volume: u8, output: Option<String>) {
    let Some(gain) = audible(volume) else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("chime".to_owned())
        .spawn(move || {
            let played = device::or_default(output.as_deref(), |output| {
                play_now(chime, gain, output)
            });
            if let Err(error) = played {
                crate::platform::report_error(&format!("A sound failed to play: {error}"));
            }
        });
    if let Err(error) = spawned {
        crate::platform::report_error(&format!("A sound failed to start: {error}"));
    }
}

/// Plays `chime` on the chosen output device or, with none chosen, on the
/// system's default, its samples scaled by `gain`, and returns once it was
/// heard.
fn play_now(chime: Chime, gain: f32, output: Option<&str>) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if let Some(sink) = output.and_then(pulse::sink_of) {
        let sink = pulse::find(sink)?;
        let format = sink.format;
        let samples = decoded(chime, format)?;
        let length = length(&samples, format);
        let mut fill = filler(samples, gain);
        let stream = pulse::Stream::open(sink, move |out, _| fill(out))?;
        stream.play()?;
        std::thread::sleep(length + TAIL);
        return Ok(());
    }
    let device::Found {
        device,
        config,
        sample_format,
        ..
    } = device::find(output)?;
    let format = Format {
        rate: config.sample_rate,
        channels: usize::from(config.channels),
    };
    if format.rate == 0 || format.channels == 0 {
        return Err("audio output has no channels".to_owned());
    }

    let samples = decoded(chime, format)?;
    let length = length(&samples, format);
    let stream = match sample_format {
        SampleFormat::F32 => build::<f32>(&device, config, samples, gain),
        SampleFormat::F64 => build::<f64>(&device, config, samples, gain),
        SampleFormat::I8 => build::<i8>(&device, config, samples, gain),
        SampleFormat::I16 => build::<i16>(&device, config, samples, gain),
        SampleFormat::I24 => build::<cpal::I24>(&device, config, samples, gain),
        SampleFormat::I32 => build::<i32>(&device, config, samples, gain),
        SampleFormat::I64 => build::<i64>(&device, config, samples, gain),
        SampleFormat::U8 => build::<u8>(&device, config, samples, gain),
        SampleFormat::U16 => build::<u16>(&device, config, samples, gain),
        SampleFormat::U32 => build::<u32>(&device, config, samples, gain),
        SampleFormat::U64 => build::<u64>(&device, config, samples, gain),
        other => return Err(format!("unsupported sample format {other}")),
    }
    .map_err(|error| format!("audio output: {error}"))?;
    stream
        .play()
        .map_err(|error| format!("audio output: {error}"))?;
    std::thread::sleep(length + TAIL);
    Ok(())
}

fn length(samples: &[f32], format: Format) -> Duration {
    Duration::from_secs_f64((samples.len() / format.channels) as f64 / f64::from(format.rate))
}

/// Gives an output `samples`, scaled by `gain`, then silence.
fn filler<T: FromSample<f32>>(samples: Arc<[f32]>, gain: f32) -> impl FnMut(&mut [T]) {
    let mut at = 0;
    move |out| {
        for slot in out {
            *slot = T::from_sample_(samples.get(at).copied().unwrap_or(0.0) * gain);
            at += 1;
        }
    }
}

/// The chime's frames in the output's layout, decoded on the first play in
/// that layout and shared after.
fn decoded(chime: Chime, to: Format) -> Result<Arc<[f32]>, String> {
    let mut kept = chime.kept().lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(decoded) = kept.as_ref().filter(|decoded| decoded.format == to) {
        return Ok(Arc::clone(&decoded.samples));
    }
    let samples: Arc<[f32]> = decode(chime, to)?.into();
    *kept = Some(Decoded {
        format: to,
        samples: Arc::clone(&samples),
    });
    Ok(samples)
}

/// The chime's frames in the output's layout, at the file's own level.
fn decode(chime: Chime, to: Format) -> Result<Vec<f32>, String> {
    let mut decoder = Decoder::open_bytes(chime.bytes(), "ogg")?;
    let mut converter: Option<Converter> = None;
    let mut out = Vec::new();
    while let Some((format, samples)) = decoder.next()? {
        if converter
            .as_ref()
            .is_none_or(|converter| converter.from() != format)
        {
            if let Some(mut before) = converter.take() {
                before.finish(&mut out);
            }
            converter = Some(Converter::new(format, to)?);
        }
        if let Some(converter) = &mut converter {
            converter.push(samples, &mut out);
        }
    }
    if let Some(mut converter) = converter {
        converter.finish(&mut out);
    }
    Ok(out)
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    samples: Arc<[f32]>,
    gain: f32,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32> + 'static,
{
    let mut fill = filler(samples, gain);
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| fill(data),
        |error: cpal::Error| {
            crate::platform::report_error(&format!("A sound's output failed: {error}"));
        },
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_chime_decodes_to_a_short_sound_in_the_outputs_layout() {
        for chime in [Chime::JoinRequest, Chime::Left] {
            let to = Format {
                rate: 48_000,
                channels: 2,
            };
            let samples = decode(chime, to).unwrap();
            let seconds = (samples.len() / 2) as f64 / 48_000.0;
            assert!(samples.len().is_multiple_of(2), "{chime:?}");
            assert!((0.05..2.0).contains(&seconds), "{chime:?}: {seconds} s");
            assert!(
                samples.iter().any(|sample| sample.abs() > 0.01),
                "{chime:?}"
            );
        }
    }

    #[test]
    fn a_silent_volume_plays_nothing() {
        assert_eq!(audible(0), None);
        assert!(audible(1).is_some());
    }

    #[test]
    fn a_second_play_in_the_same_format_reuses_the_first_decode() {
        let to = Format {
            rate: 44_100,
            channels: 1,
        };
        let first = decoded(Chime::Left, to).unwrap();
        let second = decoded(Chime::Left, to).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
    }
}
