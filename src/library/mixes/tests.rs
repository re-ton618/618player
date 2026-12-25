use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;

use super::*;
use crate::audio::analysis::Key;
use crate::library::listens::{ListenEnd, Moment};
use crate::library::track::tests::track_at;
use crate::library::track::Metadata;

const ARTISTS: usize = 40;

fn day() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 6, 15).unwrap()
}

/// Track `id` of a library: forty artists, each album of four tracks,
/// five genres, years from 1970 on, last written long ago.
fn track(id: i64) -> Track {
    let artist = id as usize % ARTISTS;
    let genre = ["Rock", "Jazz", "Pop", "Ambient", "Techno"][id as usize % 5];
    let mut track = track_at(
        id,
        &format!("{id}.flac"),
        Metadata {
            title: format!("Song {id}"),
            artist: Some(format!("Artist {artist}")),
            album: Some(format!("Album {}", id / 4)),
            genre: Some(genre.to_owned()),
            year: Some(1970 + (id as u32 * 7) % 55),
            ..Metadata::default()
        },
    );
    track.modified_ns = 1_000_000_000;
    track
}

fn library(count: i64) -> Vec<Track> {
    (1..=count).map(track).collect()
}

/// What track `id` might sound like: spread over every tempo and energy.
fn sound(id: i64) -> Features {
    let spread = |step: i64, of: i64| ((id * step) % of) as f32 / of as f32;
    Features {
        bpm: 70.0 + 110.0 * spread(37, 101),
        bpm_confidence: 0.3 + 0.6 * spread(11, 17),
        loudness_db: -22.0 + 16.0 * spread(53, 97),
        loudness_range_db: 1.0 + 9.0 * spread(29, 31),
        brightness_hz: 900.0 + 2600.0 * spread(41, 89),
        energy: 0.15 + 0.75 * spread(53, 97),
        key: Key::from_code((id % 24) as u8),
        key_clarity: 0.3 * spread(7, 13),
    }
}

fn sounds(tracks: &[Track]) -> HashMap<i64, Features> {
    tracks.iter().map(|track| (track.id, sound(track.id))).collect()
}

/// A listen of `track_id`, `days_ago` before [`day`] at noon.
fn listen(track_id: i64, days_ago: i64, counted: bool) -> Listen {
    Listen {
        track_id,
        started: Moment {
            utc_ms: start_ms(day()) - days_ago * DAY_MS + DAY_MS / 2,
            offset_min: 0,
        },
        heard_ms: if counted { 200_000 } else { 4_000 },
        counted,
        end: Some(if counted {
            ListenEnd::Finished
        } else {
            ListenEnd::Skipped
        }),
    }
}

/// A listener's year: some tracks on repeat this month, some loved long
/// ago, some skipped.
fn history() -> Vec<Listen> {
    let mut listens = Vec::new();
    for track in 1..=40 {
        for play in 0..(1 + track % 4) {
            listens.push(listen(track, 1 + (track + play * 3) % 12, true));
        }
    }
    for track in 100..=140 {
        for play in 0..4 {
            listens.push(listen(track, 90 + play * 20, true));
        }
    }
    for track in 200..=210 {
        for skip in 0..5 {
            listens.push(listen(track, 3 + skip, false));
        }
    }
    listens
}

fn made(tracks: &[Track], listens: &[Listen], features: &HashMap<i64, Features>) -> Mixes {
    build(tracks, &heard(listens, day()), features, day(), &[])
}

fn mix<'a>(mixes: &'a Mixes, rule: &Rule) -> Option<&'a Mix> {
    mixes.mixes.iter().find(|mix| &mix.rule == rule)
}

#[test]
fn the_mixes_of_a_day_are_the_same_all_day_and_others_the_day_after() {
    let tracks = library(600);
    let features = sounds(&tracks);
    let listens = history();
    let today = made(&tracks, &listens, &features);
    assert!(today.mixes.len() >= 5, "{:?}", today.awaited);

    // Made again, from the tracks in another order: the same.
    let mut shuffled = tracks.clone();
    shuffled.reverse();
    assert_eq!(made(&shuffled, &listens, &features), today);

    // What is listened to during the day changes nothing of it.
    let mut later = listens.clone();
    for track in 300..330 {
        later.push(listen(track, 0, true));
        later.push(listen(track, 0, false));
    }
    assert_eq!(made(&tracks, &later, &features), today);

    let tomorrow = day().succ_opt().unwrap();
    let next = build(&tracks, &heard(&listens, tomorrow), &features, tomorrow, &[]);
    assert_eq!(next.day, tomorrow);
    let mut differing = 0;
    for mix in &today.mixes {
        if next.mixes.iter().find(|other| other.rule == mix.rule).map(|other| &other.tracks)
            != Some(&mix.tracks)
        {
            differing += 1;
        }
    }
    assert!(differing >= today.mixes.len() - 1, "{differing} of {}", today.mixes.len());
}

#[test]
fn a_rule_short_of_its_minimum_makes_no_mix_and_says_what_it_waits_for() {
    // Nothing: no mix, and nothing is one song short of anything.
    let nothing = made(&[], &[], &HashMap::new());
    assert!(nothing.mixes.is_empty());
    assert!(nothing.awaited.iter().all(|awaited| awaited.has == 0));

    // Seven tracks on repeat: one short. No other rule has enough either.
    let tracks = library(9);
    let mut listens = Vec::new();
    for track in 1..=7 {
        listens.push(listen(track, 2, true));
        listens.push(listen(track, 3, true));
    }
    let short = made(&tracks, &listens, &HashMap::new());
    assert!(short.mixes.is_empty(), "{:?}", short.mixes);
    let on_repeat = short
        .awaited
        .iter()
        .find(|awaited| awaited.title == "On Repeat")
        .unwrap();
    assert_eq!((on_repeat.has, on_repeat.needs), (7, LEAST_ON_REPEAT));
    // The nearest to a mix is told first.
    assert_eq!(short.awaited[0].title, "On Repeat");

    // The eighth makes it.
    listens.push(listen(8, 2, true));
    listens.push(listen(8, 5, true));
    let enough = made(&tracks, &listens, &HashMap::new());
    let on_repeat = mix(&enough, &Rule::OnRepeat).expect("On Repeat");
    assert_eq!(on_repeat.tracks.len(), 8);
    assert!(enough.awaited.iter().all(|awaited| awaited.title != "On Repeat"));
}

#[test]
fn the_mixes_by_sound_wait_for_the_analysis() {
    let tracks = library(600);
    let none = made(&tracks, &history(), &HashMap::new());
    for rule in [Rule::Calm, Rule::Energetic, Rule::Running, Rule::Focus, Rule::LikeLately] {
        assert!(mix(&none, &rule).is_none(), "{rule:?}");
        assert!(none.awaited.iter().any(|awaited| awaited.title == rule.title()));
    }
    // The ones by history are there without it.
    assert!(mix(&none, &Rule::OnRepeat).is_some());
    assert!(mix(&none, &Rule::Rediscover).is_some());

    let all = made(&tracks, &history(), &sounds(&tracks));
    let calm = mix(&all, &Rule::Calm).expect("Calm");
    assert!(calm.tracks.iter().all(|&id| sound(id).energy <= CALM_ENERGY));
    let energetic = mix(&all, &Rule::Energetic).expect("Energy");
    assert!(energetic.tracks.iter().all(|&id| sound(id).energy >= ENERGETIC_ENERGY));
    let running = mix(&all, &Rule::Running).expect("Running");
    for &id in &running.tracks {
        // At the pace, or told at half of it; never with a tempo unsure.
        let tempo = sound(id).tempo().expect("a tempo that is known");
        let pace = if tempo < 100.0 { tempo * 2.0 } else { tempo };
        assert!((RUNNING_BPM.0..=RUNNING_BPM.1).contains(&pace), "{tempo}");
    }
}

#[test]
fn no_mix_has_a_track_that_is_gone_from_disk() {
    let mut tracks = library(600);
    let gone: HashSet<i64> = (1..=600).filter(|id| id % 3 == 0).collect();
    for track in &mut tracks {
        track.present = !gone.contains(&track.id);
    }
    let mixes = made(&tracks, &history(), &sounds(&tracks));
    assert!(mixes.mixes.len() >= 5);
    for mix in &mixes.mixes {
        assert!(mix.tracks.iter().all(|id| !gone.contains(id)), "{:?}", mix.rule);
        assert!(mix.cover.iter().all(|id| mix.tracks.contains(id)));
        assert!(!mix.cover.is_empty() && mix.cover.len() <= 4);
    }
}

#[test]
fn neighbours_in_a_mix_are_not_by_one_artist_nor_off_one_album() {
    let tracks = library(600);
    let by_id: HashMap<i64, &Track> = tracks.iter().map(|track| (track.id, track)).collect();
    let mixes = made(&tracks, &history(), &sounds(&tracks));
    assert!(mixes.mixes.len() >= 5);
    for mix in &mixes.mixes {
        assert!(mix.tracks.len() >= 8);
        for pair in mix.tracks.windows(2) {
            let (left, right) = (by_id[&pair[0]], by_id[&pair[1]]);
            assert_ne!(left.artist_key(), right.artist_key(), "{:?}", mix.rule);
            assert_ne!(left.album_identity(), right.album_identity(), "{:?}", mix.rule);
        }
        // No track twice.
        let once: HashSet<&i64> = mix.tracks.iter().collect();
        assert_eq!(once.len(), mix.tracks.len());
    }
}

#[test]
fn two_artists_alternate_and_one_artist_alone_still_makes_a_mix() {
    // Eight tracks by Ann and eight by Bo, all on repeat.
    let mut tracks = library(16);
    for track in &mut tracks {
        let name = if track.id <= 8 { "Ann" } else { "Bo" };
        *track = track_at(
            track.id,
            &format!("{}.flac", track.id),
            Metadata {
                title: format!("Song {}", track.id),
                artist: Some(name.to_owned()),
                ..Metadata::default()
            },
        );
    }
    let listens: Vec<Listen> = (1..=16)
        .flat_map(|track| [listen(track, 2, true), listen(track, 4, true)])
        .collect();
    let mixes = made(&tracks, &listens, &HashMap::new());
    let on_repeat = mix(&mixes, &Rule::OnRepeat).expect("On Repeat");
    // Four of each at most while both are to be had: eight, alternating.
    assert_eq!(on_repeat.tracks.len(), 8);
    for pair in on_repeat.tracks.windows(2) {
        assert_ne!(pair[0] <= 8, pair[1] <= 8, "{:?}", on_repeat.tracks);
    }

    // Ann alone: unavoidable, and a mix all the same.
    let alone: Vec<Track> = tracks.into_iter().filter(|track| track.id <= 8).collect();
    let mixes = made(&alone, &listens, &HashMap::new());
    assert_eq!(mix(&mixes, &Rule::OnRepeat).map(|mix| mix.tracks.len()), Some(8));
}

#[test]
fn neighbours_are_near_in_tempo_and_energy() {
    let tracks = library(600);
    let features = sounds(&tracks);
    let mixes = made(&tracks, &history(), &features);
    let unheard = mixes
        .mixes
        .iter()
        .find(|mix| matches!(mix.rule, Rule::Genre(_)))
        .expect("a genre's mix");
    let step = |ids: &[i64]| -> f32 {
        let gaps: Vec<f32> = ids
            .windows(2)
            .map(|pair| (features[&pair[0]].energy - features[&pair[1]].energy).abs())
            .collect();
        gaps.iter().sum::<f32>() / gaps.len() as f32
    };
    // The same tracks by id are in no order at all: the mix's steps in
    // energy are well under theirs.
    let mut unordered = unheard.tracks.clone();
    unordered.sort_unstable();
    assert!(
        step(&unheard.tracks) < step(&unordered) * 0.6,
        "{} against {}",
        step(&unheard.tracks),
        step(&unordered)
    );
}

#[test]
fn keys_that_go_together_sit_together() {
    let key = |tonic: u8| Features {
        bpm: 120.0,
        bpm_confidence: 0.9,
        loudness_db: -10.0,
        loudness_range_db: 4.0,
        brightness_hz: 2000.0,
        energy: 0.6,
        key: Some(Key::new(tonic, false)),
        key_clarity: 0.5,
    };
    // C major, F# major, G major, C# major: alike in all but key.
    let features = [key(0), key(6), key(7), key(1)];
    let placed: Vec<Placed<'_>> = features
        .iter()
        .enumerate()
        .map(|(at, features)| Placed {
            id: at as i64,
            artists: "",
            album: "",
            features: Some(features),
        })
        .collect();
    let names: Vec<String> = features.iter().map(|f| f.key().unwrap().name()).collect();
    let arranged = order::arranged(&placed);
    // C goes on to G, a fifth up, not to F# across the circle.
    let second = &names[arranged[1] as usize];
    assert!(
        Key::new(0, false).distance(features[arranged[1] as usize].key().unwrap()) <= 1,
        "{names:?} arranged {arranged:?}, second {second}"
    );
}

#[test]
fn a_track_is_in_one_mix_where_that_can_be() {
    let tracks = library(600);
    let mixes = made(&tracks, &history(), &sounds(&tracks));
    let mut seen: HashMap<i64, usize> = HashMap::new();
    let mut total = 0;
    for mix in &mixes.mixes {
        total += mix.tracks.len();
        for &id in &mix.tracks {
            *seen.entry(id).or_default() += 1;
        }
    }
    let repeated = seen.values().filter(|&&times| times > 1).count();
    assert!(repeated * 20 <= total, "{repeated} of {total} are in two mixes");
}

#[test]
fn mixes_made_of_the_same_tracks_are_not_both_shown() {
    // Twelve tracks, all of one genre and one decade, all unheard: three
    // rules have the same twelve, and one mix comes of them.
    let tracks: Vec<Track> = (1..=12)
        .map(|id| {
            track_at(
                id,
                &format!("{id}.flac"),
                Metadata {
                    title: format!("Song {id}"),
                    artist: Some(format!("Artist {id}")),
                    genre: Some("Rock".to_owned()),
                    year: Some(1994),
                    ..Metadata::default()
                },
            )
        })
        .collect();
    let mixes = made(&tracks, &[], &HashMap::new());
    assert_eq!(mixes.mixes.len(), 1, "{:?}", mixes.mixes);
}

#[test]
fn a_track_skipped_again_and_again_is_seldom_in_a_mix() {
    // A hundred and twenty tracks of one genre; forty of them played once and
    // skipped eight times since.
    let tracks: Vec<Track> = (1..=120)
        .map(|id| {
            track_at(
                id,
                &format!("{id}.flac"),
                Metadata {
                    title: format!("Song {id}"),
                    artist: Some(format!("Artist {id}")),
                    genre: Some("Rock".to_owned()),
                    ..Metadata::default()
                },
            )
        })
        .collect();
    let mut listens = Vec::new();
    for track in 1..=40 {
        listens.push(listen(track, 200, true));
        for skip in 0..8 {
            listens.push(listen(track, 100 + skip, false));
        }
    }
    // Over a month of days: a third of the tracks, far less of the mix.
    let (mut skipped, mut all) = (0, 0);
    for days in 0..30 {
        let day = day() + chrono::Days::new(days);
        let mixes = build(&tracks, &heard(&listens, day), &HashMap::new(), day, &[]);
        let rock = mix(&mixes, &Rule::Genre("Rock".to_owned())).expect("Rock");
        skipped += rock.tracks.iter().filter(|&&id| id <= 40).count();
        all += rock.tracks.len();
    }
    assert!(skipped * 10 < all, "{skipped} of {all}");
    // One skip is no verdict.
    let once = heard(&[listen(1, 5, false)], day());
    let song = Song {
        track: &tracks[0],
        heard: once[&1],
        features: None,
    };
    assert_eq!(song.fondness(), 1.0);
}

#[test]
fn a_mix_on_show_stays_as_it_is_while_more_is_analysed() {
    let tracks = library(600);
    let listens = history();
    let heard = heard(&listens, day());
    // Half the library analysed, then all of it.
    let half: HashMap<i64, Features> = sounds(&tracks[..300]);
    let before = build(&tracks, &heard, &half, day(), &[]);
    let after = build(&tracks, &heard, &sounds(&tracks), day(), &before.mixes);
    for mix in before.mixes.iter().filter(|mix| mix.tracks.len() >= FULL_ENOUGH) {
        assert_eq!(
            after.mixes.iter().find(|other| other.rule == mix.rule),
            Some(mix),
            "{:?}",
            mix.rule
        );
    }
    assert!(after.mixes.len() >= before.mixes.len());
}

#[test]
fn a_decade_a_scan_brings_in_during_the_day_leaves_the_days_decade_mix() {
    // Three decades of a hundred songs each: the seventies have the turn.
    let mut tracks = library(300);
    for track in &mut tracks {
        track.year = Some(1970 + track.id as u32 % 30);
    }
    let of_a_decade = |mixes: &Mixes| {
        let decade = |mix: &&Mix| matches!(mix.rule, Rule::Decade(_));
        mixes.mixes.iter().find(decade).cloned()
    };
    let before = made(&tracks, &[], &HashMap::new());
    let kept = of_a_decade(&before).expect("a decade");
    assert_eq!(kept.rule, Rule::Decade(1970));

    // The sixties come in: of four decades, another would have the turn.
    tracks.extend((301..=320).map(|id| {
        let mut track = track(id);
        track.year = Some(1965);
        track
    }));
    let anew = made(&tracks, &[], &HashMap::new());
    assert_ne!(of_a_decade(&anew).map(|mix| mix.rule), Some(Rule::Decade(1970)));
    let after = build(&tracks, &HashMap::new(), &HashMap::new(), day(), &before.mixes);
    assert_eq!(of_a_decade(&after), Some(kept));
}

#[test]
fn a_genre_a_scan_brings_in_during_the_day_leaves_the_days_genre_mixes() {
    let mut tracks = library(300);
    let of_genres = |mixes: &Mixes| -> Vec<Mix> {
        let genre = |mix: &&Mix| matches!(mix.rule, Rule::Genre(_));
        mixes.mixes.iter().filter(genre).cloned().collect()
    };
    let before = made(&tracks, &[], &HashMap::new());
    let kept = of_genres(&before);
    assert_eq!(kept.len(), GENRE_MIXES);

    // More Blues comes in than there is of any genre: it would be the
    // first of them.
    tracks.extend((301..=370).map(|id| {
        let mut track = track(id);
        track.genre = Some("Blues".to_owned());
        track
    }));
    let anew = made(&tracks, &[], &HashMap::new());
    assert_eq!(of_genres(&anew)[0].rule, Rule::Genre("Blues".to_owned()));
    let after = build(&tracks, &HashMap::new(), &HashMap::new(), day(), &before.mixes);
    assert_eq!(of_genres(&after), kept);
}

#[test]
fn a_song_of_two_genres_counts_for_each_and_one_of_two_artists_for_both() {
    let tagged = |id: i64, artist: String, genre: &str| {
        track_at(
            id,
            &format!("{id}/{id}.flac"),
            Metadata {
                title: format!("Song {id}"),
                artist: Some(artist),
                genre: Some(genre.to_owned()),
                ..Metadata::default()
            },
        )
    };
    // Blues is only ever the second genre of a song.
    let tracks: Vec<Track> = (1..=80)
        .map(|id| tagged(id, format!("Band {id}"), "Rock; Blues"))
        .collect();
    let mixes = made(&tracks, &[], &HashMap::new());
    for genre in ["Rock", "Blues"] {
        let rule = Rule::Genre(genre.to_owned());
        assert!(mixes.mixes.iter().any(|mix| mix.rule == rule), "{genre}");
    }

    // One guest on every song: no more of theirs than of any artist.
    let tracks: Vec<Track> = (1..=80)
        .map(|id| {
            let artist = if id <= 40 { format!("Band {id}; Guest") } else { format!("Band {id}") };
            tagged(id, artist, "Rock")
        })
        .collect();
    let mixes = made(&tracks, &[], &HashMap::new());
    let rock = mixes.mixes.iter().find(|mix| mix.rule == Rule::Genre("Rock".into())).unwrap();
    let guested = rock.tracks.iter().filter(|&&id| id <= 40).count();
    assert!(guested <= MOST_OF_AN_ARTIST, "{guested}");
}

#[test]
fn what_was_heard_is_counted_up_to_the_day() {
    let listens = [
        listen(1, 1, true),
        listen(1, 20, true),
        listen(1, 45, true),
        listen(1, 2, false),
        listen(1, 0, true),
        listen(2, 0, false),
    ];
    let heard = heard(&listens, day());
    assert_eq!(
        heard[&1],
        Heard {
            plays: 3,
            plays_this_month: 2,
            plays_lately: 1,
            skips: 1,
            last_played_ms: Some(start_ms(day()) - DAY_MS / 2),
        }
    );
    assert!(!heard.contains_key(&2));
}
