//! The analysis held against sound that is made to measure: clicks at a
//! tempo, tones at a level, chords in a key.

use super::*;

const RATE: u32 = 44_100;
const SECONDS: f32 = 20.0;

/// A generator of noise that is the same every run (xorshift32).
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// What sounds on a beat.
#[derive(Clone, Copy)]
enum Hit {
    /// A short burst of noise: a click, a hi-hat.
    Click,
    /// A low thump that falls in pitch: a kick drum.
    Kick,
    /// A burst of noise over a tone: a snare.
    Snare,
}

/// `seconds` of a bar of `beats` at `bpm`, played over and over: each
/// hit at its place in the bar, in beats, as loud as it says.
fn rhythm(bpm: f32, beats: f32, bar: &[(f32, Hit, f32)], seconds: f32) -> Vec<f32> {
    let mut samples = vec![0.0f32; (seconds * RATE as f32) as usize];
    let beat = 60.0 / bpm * RATE as f32;
    let mut noise = Noise(0x2545_F491);
    let mut start = 0.0;
    while (start as usize) < samples.len() {
        for &(at, hit, level) in bar {
            let from = (start + at * beat) as usize;
            let length = match hit {
                Hit::Click => RATE as usize / 100,
                Hit::Kick | Hit::Snare => RATE as usize / 8,
            };
            for index in 0..length {
                let Some(sample) = samples.get_mut(from + index) else {
                    break;
                };
                let time = index as f32 / RATE as f32;
                let fade = 1.0 - index as f32 / length as f32;
                *sample += level
                    * fade
                    * fade
                    * match hit {
                        Hit::Click => noise.next(),
                        Hit::Kick => (std::f32::consts::TAU * (50.0 + 80.0 * fade) * time).sin(),
                        Hit::Snare => {
                            0.6 * noise.next() + 0.4 * (std::f32::consts::TAU * 190.0 * time).sin()
                        }
                    };
            }
        }
        start += beats * beat;
    }
    samples
}

/// A click on every beat at `bpm`.
fn clicks(bpm: f32, seconds: f32) -> Vec<f32> {
    rhythm(bpm, 1.0, &[(0.0, Hit::Click, 0.8)], seconds)
}

/// A sine of `hz` at sample `index`: its phase in `f64`, which an hour
/// of samples does not wear.
fn sine(hz: f32, index: usize) -> f32 {
    (std::f64::consts::TAU * f64::from(hz) * index as f64 / f64::from(RATE)).sin() as f32
}

/// A sine of `hz` at `level` of full scale.
fn tone(hz: f32, level: f32, seconds: f32) -> Vec<f32> {
    (0..(seconds * RATE as f32) as usize)
        .map(|index| level * sine(hz, index))
        .collect()
}

fn noise(level: f32, seconds: f32) -> Vec<f32> {
    let mut noise = Noise(0x9E37_79B9);
    (0..(seconds * RATE as f32) as usize)
        .map(|_| level * noise.next())
        .collect()
}

/// The notes of `chords` (MIDI), a second each, each note with a few
/// overtones, over and over for `seconds`.
fn chords(chords: &[&[i32]], seconds: f32) -> Vec<f32> {
    let length = (seconds * RATE as f32) as usize;
    (0..length)
        .map(|index| {
            let time = index as f32 / RATE as f32;
            let chord = chords[time as usize % chords.len()];
            // Each chord swells and fades: no click where they meet.
            let swell = (std::f32::consts::PI * time.fract()).sin();
            chord
                .iter()
                .map(|note| {
                    let hz = 440.0 * 2f32.powf((*note - 69) as f32 / 12.0);
                    (1..=4)
                        .map(|overtone| {
                            sine(hz * overtone as f32, index) / (overtone * overtone) as f32
                        })
                        .sum::<f32>()
                })
                .sum::<f32>()
                * swell
                * 0.1
        })
        .collect()
}

fn told(samples: &[f32]) -> Features {
    // Two excerpts, as a file gives.
    let (first, second) = samples.split_at(samples.len() / 2);
    analyse(&[first, second], RATE).expect("something to hear")
}

#[test]
fn a_click_on_every_beat_is_told_at_its_tempo() {
    for bpm in [50.0, 60.0, 72.0, 90.0, 100.0, 120.0, 128.0, 140.0, 150.0] {
        let features = told(&clicks(bpm, 2.0 * SECONDS));
        let tempo = features.tempo().unwrap_or_else(|| {
            panic!("{bpm}: unknown, {} at {}", features.bpm, features.bpm_confidence)
        });
        assert!(
            (tempo - bpm).abs() <= bpm * 0.01,
            "{bpm} was told as {tempo}"
        );
        assert!(features.bpm_confidence > 0.8, "{bpm}: {features:?}");
    }
}

#[test]
fn a_click_faster_than_music_is_counted_is_told_at_half() {
    // Nothing says whether these are the beats or the notes between
    // them: the pace nearer what music has is told.
    for bpm in [174.0, 200.0, 230.0] {
        let features = told(&clicks(bpm, 2.0 * SECONDS));
        let tempo = features.tempo().expect("a tempo");
        assert!(
            (tempo - bpm / 2.0).abs() <= bpm * 0.005,
            "{bpm} was told as {tempo}"
        );
    }
}

#[test]
fn a_tempo_between_whole_numbers_is_told_to_a_fraction() {
    let features = told(&clicks(133.3, 2.0 * SECONDS));
    assert!((features.bpm - 133.3).abs() < 0.7, "{}", features.bpm);
}

/// A rock beat: kick on one and three, snare on two and four, a hi-hat
/// on every eighth.
fn rock(bpm: f32) -> Vec<f32> {
    let mut bar = vec![
        (0.0, Hit::Kick, 0.9),
        (1.0, Hit::Snare, 0.7),
        (2.0, Hit::Kick, 0.9),
        (3.0, Hit::Snare, 0.7),
    ];
    bar.extend((0..8).map(|eighth| (eighth as f32 / 2.0, Hit::Click, 0.25)));
    rhythm(bpm, 4.0, &bar, 2.0 * SECONDS)
}

#[test]
fn eighth_notes_over_a_beat_do_not_double_its_tempo() {
    // The hi-hats alone would read as 200, 240 and 280.
    for bpm in [100.0, 120.0, 140.0] {
        let tempo = told(&rock(bpm)).tempo().expect("a tempo");
        assert!((tempo - bpm).abs() <= bpm * 0.01, "{bpm} was told as {tempo}");
    }
}

#[test]
fn notes_between_the_beats_do_not_make_the_tempo_theirs() {
    // Sixteenths at 120: 480 clicks a minute, every fourth one a kick.
    let mut bar = vec![(0.0, Hit::Kick, 0.9)];
    bar.extend((0..4).map(|sixteenth| (sixteenth as f32 / 4.0, Hit::Click, 0.4)));
    let tempo = told(&rhythm(120.0, 1.0, &bar, 2.0 * SECONDS)).tempo();
    assert!(tempo.is_some_and(|tempo| (tempo - 120.0).abs() < 1.2), "{tempo:?}");
    // A beat at 126 counted in halves: a kick on one, a clap on three,
    // as a dance track under a slow melody. Told as 126, not 63.
    let bar = [(0.0, Hit::Kick, 0.9), (1.0, Hit::Click, 0.3), (2.0, Hit::Snare, 0.8), (3.0, Hit::Click, 0.3)];
    let tempo = told(&rhythm(126.0, 4.0, &bar, 2.0 * SECONDS)).tempo();
    assert!(tempo.is_some_and(|tempo| (tempo - 126.0).abs() < 1.3), "{tempo:?}");
}

#[test]
fn a_beat_and_a_half_is_not_told_as_the_beat() {
    // Eighths as loud as the beats at 160: every three of them come
    // round as surely as every two, and 106.7 is nearer what music has.
    let mut bar = vec![(0.0, Hit::Kick, 0.9), (1.0, Hit::Kick, 0.9)];
    bar.extend((0..4).map(|eighth| (eighth as f32 / 2.0, Hit::Click, 0.7)));
    let tempo = told(&rhythm(160.0, 2.0, &bar, 2.0 * SECONDS)).tempo().expect("a tempo");
    assert!(
        (tempo - 160.0).abs() < 1.6 || (tempo - 80.0).abs() < 0.8,
        "{tempo}"
    );
}

#[test]
fn half_and_double_time_are_the_same_pace_to_what_compares_tempos() {
    let (slow, fast, other) = (
        told(&clicks(87.0, 2.0 * SECONDS)),
        told(&clicks(174.0, 2.0 * SECONDS)),
        told(&clicks(120.0, 2.0 * SECONDS)),
    );
    assert!(slow.tempo_gap(&fast).unwrap() < 0.02);
    assert!(slow.tempo_gap(&other).unwrap() > 0.2);
}

#[test]
fn what_has_no_beat_has_no_tempo() {
    for (what, samples) in [
        ("noise", noise(0.3, 2.0 * SECONDS)),
        ("a tone", tone(440.0, 0.5, 2.0 * SECONDS)),
    ] {
        let features = told(&samples);
        assert_eq!(features.tempo(), None, "{what}: {features:?}");
    }
}

#[test]
fn excerpts_that_disagree_make_the_tempo_less_sure() {
    let (first, second) = (clicks(100.0, SECONDS), clicks(140.0, SECONDS));
    let mixed = analyse(&[&first, &second], RATE).unwrap();
    let even = told(&clicks(100.0, 2.0 * SECONDS));
    assert!(
        mixed.bpm_confidence < even.bpm_confidence * 0.7,
        "{} against {}",
        mixed.bpm_confidence,
        even.bpm_confidence
    );
}

#[test]
fn the_level_is_told_in_decibels_below_full_scale() {
    // A full-scale sine is 3 dB under full scale, RMS.
    for (level, db) in [(1.0, -3.01), (0.5, -9.03), (0.1, -23.01)] {
        let features = told(&tone(440.0, level, 2.0 * SECONDS));
        assert!(
            (features.loudness_db - db).abs() < 0.1,
            "{level}: {}",
            features.loudness_db
        );
        assert!(features.loudness_range_db < 0.1, "{features:?}");
    }
}

#[test]
fn quiet_and_loud_parts_are_told_as_a_range_and_pauses_are_not() {
    let mut samples = tone(440.0, 0.5, SECONDS);
    samples.extend(tone(440.0, 0.05, SECONDS));
    let features = told(&samples);
    assert!(
        (features.loudness_range_db - 20.0).abs() < 1.0,
        "{}",
        features.loudness_range_db
    );
    // Silence in the middle is not a quiet part.
    let mut paused = tone(440.0, 0.5, SECONDS);
    paused.extend(vec![0.0; RATE as usize * 5]);
    paused.extend(tone(440.0, 0.5, SECONDS - 5.0));
    let features = told(&paused);
    assert!(features.loudness_range_db < 0.5, "{features:?}");
    assert!((features.loudness_db + 9.03).abs() < 0.2, "{features:?}");
}

#[test]
fn the_brightness_is_where_the_spectrum_is() {
    for hz in [200.0, 1000.0, 4000.0] {
        let features = told(&tone(hz, 0.5, 2.0 * SECONDS));
        assert!(
            (features.brightness_hz - hz).abs() < hz * 0.05 + 20.0,
            "{hz}: {}",
            features.brightness_hz
        );
    }
    // White noise weighs in the middle of what the analysis hears.
    let features = told(&noise(0.3, 2.0 * SECONDS));
    assert!(
        (4500.0..6500.0).contains(&features.brightness_hz),
        "{features:?}"
    );
}

#[test]
fn a_loud_busy_bright_track_has_more_energy_than_a_quiet_still_one() {
    let calm = told(&chords(&[&[48, 52, 55], &[53, 57, 60]], 2.0 * SECONDS));
    let mut driving = rock(140.0);
    for (sample, noise) in driving.iter_mut().zip(noise(0.2, 2.0 * SECONDS)) {
        *sample = (*sample + noise).clamp(-1.0, 1.0);
    }
    let driving = told(&driving);
    assert!(calm.energy < 0.3, "{calm:?}");
    assert!(driving.energy > 0.6, "{driving:?}");
    for features in [calm, driving] {
        assert!((0.0..=1.0).contains(&features.energy));
    }
}

#[test]
fn chords_of_a_key_tell_it_and_what_has_no_key_tells_none() {
    // I, IV, V, I in C major, then in A major; i, iv, v, i in A minor.
    let progressions: [(&[&[i32]], Key); 3] = [
        (
            &[&[48, 60, 64, 67], &[53, 60, 65, 69], &[55, 59, 62, 67], &[48, 60, 64, 67]],
            Key::new(0, false),
        ),
        (
            &[&[57, 61, 64, 69], &[50, 62, 66, 69], &[52, 64, 68, 71], &[57, 61, 64, 69]],
            Key::new(9, false),
        ),
        (
            &[&[57, 60, 64, 69], &[50, 62, 65, 69], &[52, 64, 67, 71], &[57, 60, 64, 69]],
            Key::new(9, true),
        ),
    ];
    for (progression, key) in progressions {
        let features = told(&chords(progression, 2.0 * SECONDS));
        assert_eq!(features.key(), Some(key), "{}: {features:?}", key.name());
    }
    for (what, samples) in [
        ("noise", noise(0.3, 2.0 * SECONDS)),
        ("clicks", clicks(120.0, 2.0 * SECONDS)),
    ] {
        let features = told(&samples);
        assert_eq!(features.key(), None, "{what}: {features:?}");
    }
}

#[test]
fn silence_and_too_little_tell_nothing() {
    assert_eq!(analyse(&[&vec![0.0; RATE as usize * 20]], RATE), None);
    assert_eq!(analyse(&[], RATE), None);
    assert_eq!(analyse(&[&[0.5; 100]], RATE), None);
    // A few seconds have a level, but no tempo to go by.
    let short = analyse(&[&clicks(120.0, 3.0)], RATE).unwrap();
    assert_eq!(short.tempo(), None);
}

#[test]
fn a_file_at_another_rate_is_told_the_same() {
    let at = |rate: u32| {
        let beat = rate as f32 / 2.0;
        let samples: Vec<f32> = (0..rate as usize * 40)
            .map(|index| {
                let since = (index as f32 % beat) / rate as f32;
                if since < 0.01 {
                    0.8 * (std::f32::consts::TAU * 1500.0 * since).sin()
                } else {
                    0.0
                }
            })
            .collect();
        analyse(&[&samples], rate).unwrap()
    };
    for rate in [22_050, 48_000, 96_000, 192_000] {
        let features = at(rate);
        assert!((features.bpm - 120.0).abs() < 1.0, "{rate}: {features:?}");
    }
}

/// Reads real files and prints what the analysis makes of them, with
/// how long each took: `MIXES_ANALYSE=/path/to/music cargo test --lib
/// analysis -- --ignored --nocapture what_real_files`.
#[test]
#[ignore = "a measurement, not a check"]
fn what_real_files_are_told_as() {
    let Some(folder) = std::env::var_os("MIXES_ANALYSE") else {
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    let started = std::time::Instant::now();
    let mut told = 0;
    for path in &files {
        let began = std::time::Instant::now();
        match analyse_file(path, &|| false) {
            Ok(features) => {
                told += 1;
                println!(
                    "{:.1}\t{:.2}\t{:.1}\t{:.1}\t{:.0}\t{:.2}\t{}\t{:.2}\t{}\t{}",
                    features.bpm,
                    features.bpm_confidence,
                    features.loudness_db,
                    features.loudness_range_db,
                    features.brightness_hz,
                    features.energy,
                    features.key.map_or_else(|| "-".to_owned(), Key::name),
                    features.key_clarity,
                    began.elapsed().as_millis(),
                    path.file_name().unwrap().to_string_lossy()
                );
            }
            Err(error) => println!("# {}: {error:?}", path.display()),
        }
    }
    println!(
        "# {told} files in {:.1} s",
        started.elapsed().as_secs_f32()
    );
}

/// A WAV file of `samples` at [`RATE`], one channel of 32-bit floats.
fn wav(directory: &std::path::Path, samples: &[f32]) -> std::path::PathBuf {
    let size = samples.len() as u32 * 4;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    // IEEE float, one channel.
    bytes.extend(3_u16.to_le_bytes());
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(RATE.to_le_bytes());
    bytes.extend((RATE * 4).to_le_bytes());
    bytes.extend(4_u16.to_le_bytes());
    bytes.extend(32_u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    for sample in samples {
        bytes.extend(sample.to_le_bytes());
    }
    let path = directory.join("sound.wav");
    std::fs::write(&path, bytes).expect("the file is written");
    path
}

#[test]
fn broken_samples_are_silence_and_the_file_is_told_all_the_same() {
    let directory = tempfile::tempdir().expect("a directory");
    let mut samples = clicks(120.0, 30.0);
    // Three of them, in the excerpt that is read (from 5 s to 25 s).
    for (second, broken) in [(10, f32::NAN), (12, f32::NEG_INFINITY), (14, f32::MAX)] {
        samples[second * RATE as usize] = broken;
    }
    let features = analyse_file(&wav(directory.path(), &samples), &|| false)
        .expect("the file is analysed");
    assert!(features.finite(), "{features:?}");
    assert!(features.loudness_db < 0.0, "{features:?}");
    let tempo = features.tempo().expect("a tempo");
    assert!((tempo - 120.0).abs() < 1.2, "{tempo}");
}

/// The samples of `seconds` of sound at [`RATE`], from `from` seconds in.
fn stretch(samples: &[f32], from: usize, seconds: usize) -> &[f32] {
    &samples[from * RATE as usize..][..seconds * RATE as usize]
}

#[test]
fn a_long_file_is_told_from_two_excerpts_past_its_intro_and_before_its_outro() {
    // Ninety seconds at 140, but for the twenty from 27 s and from 54 s
    // (three and six tenths in), which are at 100.
    let mut samples = clicks(140.0, 90.0);
    let inside = clicks(100.0, 20.0);
    for from in [27, 54] {
        samples[from * RATE as usize..][..inside.len()].copy_from_slice(&inside);
    }
    let directory = tempfile::tempdir().expect("a directory");
    let features = analyse_file(&wav(directory.path(), &samples), &|| false)
        .expect("the file is analysed");

    let tempo = features.tempo().expect("a tempo");
    assert!((tempo - 100.0).abs() < 1.0, "{features:?}");
    let excerpts = [stretch(&samples, 27, 20), stretch(&samples, 54, 20)];
    assert_eq!(Some(features), analyse(&excerpts, RATE));
}

#[test]
fn a_short_file_is_told_from_one_excerpt_from_its_middle() {
    // Thirty seconds at 140, but for the twenty in the middle.
    let mut samples = clicks(140.0, 30.0);
    let inside = clicks(100.0, 20.0);
    samples[5 * RATE as usize..][..inside.len()].copy_from_slice(&inside);
    let directory = tempfile::tempdir().expect("a directory");
    let features = analyse_file(&wav(directory.path(), &samples), &|| false)
        .expect("the file is analysed");

    assert_eq!(Some(features), analyse(&[stretch(&samples, 5, 20)], RATE));
}

#[test]
fn a_file_is_left_once_it_is_said_to_be_whether_at_once_or_some_packets_in() {
    let directory = tempfile::tempdir().expect("a directory");
    let path = wav(directory.path(), &clicks(120.0, 30.0));
    assert_eq!(analyse_file(&path, &|| true), Err(Failure::Left));

    let asked = std::cell::Cell::new(0);
    let leave = || {
        asked.set(asked.get() + 1);
        asked.get() > 3
    };
    assert_eq!(analyse_file(&path, &leave), Err(Failure::Left));
    assert_eq!(asked.get(), 4);
}
