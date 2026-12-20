//! The short sounds that tell a room's host what happens while it looks
//! elsewhere: someone asks to join, or a guest leaves. Each plays once on a
//! stream of its own beside the player's, so it is heard over the music or
//! without any. The sounds are built into the app (`sounds/`, Kenney, CC0).

use std::sync::Arc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};

use super::Format;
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
}

/// Plays `chime` once, off the calling thread, at the player's volume (in
/// percent): as loud as the music it is heard over.
pub(crate) fn play(chime: Chime, volume: u8) {
    let spawned = std::thread::Builder::new()
        .name("chime".to_owned())
        .spawn(move || {
            if let Err(error) = play_now(chime, super::gain(volume)) {
                crate::platform::report_error(&format!("A sound failed to play: {error}"));
            }
        });
    if let Err(error) = spawned {
        crate::platform::report_error(&format!("A sound failed to start: {error}"));
    }
}

/// Plays `chime` on the default output, its samples scaled by `gain`, and
/// returns once it was heard.
fn play_now(chime: Chime, gain: f32) -> Result<(), String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| "no audio output device".to_owned())?;
    let supported = device
        .default_output_config()
        .map_err(|error| format!("audio output: {error}"))?;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let format = Format {
        rate: config.sample_rate,
        channels: usize::from(config.channels),
    };
    if format.rate == 0 || format.channels == 0 {
        return Err("audio output has no channels".to_owned());
    }

    if gain <= 0.0 {
        return Ok(());
    }
    let mut samples = decode(chime, format)?;
    for sample in &mut samples {
        *sample *= gain;
    }
    let samples: Arc<[f32]> = samples.into();
    let length =
        Duration::from_secs_f64((samples.len() / format.channels) as f64 / f64::from(format.rate));
    let stream = match sample_format {
        SampleFormat::F32 => build::<f32>(&device, config, samples),
        SampleFormat::F64 => build::<f64>(&device, config, samples),
        SampleFormat::I8 => build::<i8>(&device, config, samples),
        SampleFormat::I16 => build::<i16>(&device, config, samples),
        SampleFormat::I24 => build::<cpal::I24>(&device, config, samples),
        SampleFormat::I32 => build::<i32>(&device, config, samples),
        SampleFormat::I64 => build::<i64>(&device, config, samples),
        SampleFormat::U8 => build::<u8>(&device, config, samples),
        SampleFormat::U16 => build::<u16>(&device, config, samples),
        SampleFormat::U32 => build::<u32>(&device, config, samples),
        SampleFormat::U64 => build::<u64>(&device, config, samples),
        other => return Err(format!("unsupported sample format {other}")),
    }
    .map_err(|error| format!("audio output: {error}"))?;
    stream
        .play()
        .map_err(|error| format!("audio output: {error}"))?;
    std::thread::sleep(length + TAIL);
    Ok(())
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
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let mut at = 0;
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            for slot in data {
                *slot = T::from_sample(samples.get(at).copied().unwrap_or(0.0));
                at += 1;
            }
        },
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
            assert!(samples.len() % 2 == 0, "{chime:?}");
            assert!((0.05..2.0).contains(&seconds), "{chime:?}: {seconds} s");
            assert!(
                samples.iter().any(|sample| sample.abs() > 0.01),
                "{chime:?}"
            );
        }
    }
}
