//! Finds where in a song's lyrics a phrase is sung, for the Lyric Finder.

use std::ops::Range;

use super::identity::is_unseen;
use super::lyrics::Lyrics;
use super::search::{fold_name, is_whole, places};

/// What was typed, ready to be looked for: as in the main search
/// ([`super::search`]) accents, capitals and punctuation do not matter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Phrase(String);

impl Phrase {
    /// None of what is too short to look for: two characters it takes. None
    /// of what is only punctuation either.
    pub(crate) fn of(typed: &str) -> Option<Self> {
        let typed = typed.trim();
        typed.chars().nth(1)?;
        let folded = fold_name(typed);
        (!folded.is_empty()).then_some(Self(folded))
    }

    /// The part of `said`, a line as it is written, that is the phrase:
    /// from its first letter to its last, and the accents of that. A letter
    /// that folds to two ("ß") is in it when either is.
    pub(crate) fn part_of(&self, said: &str) -> Option<Range<usize>> {
        let folded = fold_name(said);
        let (place, _) = self.best(&folded)?;
        // Folding does not tell which letter became which, but what is
        // written up to one folds to what is folded up to it.
        let ends: Vec<usize> = (said.char_indices().map(|(at, _)| at))
            .chain([said.len()])
            .collect();
        let begun = ends.partition_point(|&end| fold_name(&said[..end]).len() <= place.start);
        let done = ends.partition_point(|&end| {
            !fold_name(&said[..end]).starts_with(&folded[..place.end])
        });
        let after = &said[ends[done]..];
        let marks = after.len()
            - after
                .trim_start_matches(|next| is_unseen(next) || matches!(next, '\u{300}'..='\u{36f}'))
                .len();
        Some(ends[begun - 1]..ends[done] + marks)
    }

    /// Where it is sung in the song: the first place it is there in whole
    /// words, else the first place at all.
    pub(super) fn place(&self, sung: &Sung) -> Option<Place> {
        let (place, whole) = self.best(&sung.folded)?;
        let first = sung.lines.partition_point(|line| line.folded as usize <= place.start) - 1;
        let next = sung.lines.partition_point(|line| (line.folded as usize) < place.end);
        let line = &sung.lines[first];
        // The space before the next line is of neither.
        let end = (sung.lines.get(next)).map_or(sung.written.len(), |next| next.written as usize - 1);
        Some(Place {
            whole,
            said: sung.written[line.written as usize..end].to_owned(),
            at_ms: line.at_ms,
        })
    }

    /// The first place `folded` has it in whole words, else the first at
    /// all, and whether it is whole there.
    fn best(&self, folded: &str) -> Option<(Range<usize>, bool)> {
        let mut first = None;
        let folded = folded.as_bytes();
        for place in places(folded, self.0.as_bytes()) {
            if is_whole(folded, &place) {
                return Some((place, true));
            }
            first.get_or_insert(place);
        }
        first.map(|place| (place, false))
    }
}

/// The words of a song, ready to be looked through: its lines one after
/// another with a space between them, but for those without words, so that a
/// phrase runs over from one into the next.
#[derive(Debug)]
pub(super) struct Sung {
    written: Box<str>,
    folded: Box<str>,
    lines: Box<[Begin]>,
}

/// Where a line begins in what is written and in what is folded of a song,
/// and when it is sung. Lyrics are never near 4 GB
/// ([`super::lyrics::MOST_LINES`]).
#[derive(Debug)]
struct Begin {
    written: u32,
    folded: u32,
    at_ms: Option<u64>,
}

impl Sung {
    pub(super) fn of(lyrics: &Lyrics) -> Self {
        let (mut written, mut folded, mut lines) = (String::new(), String::new(), Vec::new());
        for line in &lyrics.lines {
            let letters = fold_name(&line.text);
            // Symbols are kept in folding, and "♪" is no word.
            if !letters.contains(char::is_alphanumeric) {
                continue;
            }
            if !lines.is_empty() {
                written.push(' ');
                folded.push(' ');
            }
            lines.push(Begin {
                written: written.len() as u32,
                folded: folded.len() as u32,
                at_ms: line.at_ms,
            });
            written.push_str(&line.text);
            folded.push_str(&letters);
        }
        Self {
            written: written.into(),
            folded: folded.into(),
            lines: lines.into(),
        }
    }
}

/// Where a phrase is in a song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    /// It begins and ends where words do.
    pub(super) whole: bool,
    /// The line it is in as it is written, with those it runs on into.
    pub(super) said: String,
    /// When that line starts; none of lyrics without times.
    pub(super) at_ms: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::lyrics::parse;

    fn place(typed: &str, lyrics: &str) -> Option<Place> {
        Phrase::of(typed).unwrap().place(&Sung::of(&parse(lyrics).unwrap()))
    }

    fn said(typed: &str, lyrics: &str) -> Option<String> {
        place(typed, lyrics).map(|place| place.said)
    }

    #[test]
    fn a_phrase_takes_two_characters_and_a_letter() {
        for typed in ["", " ", "a", " a ", "愛", "!?", "...  -"] {
            assert_eq!(Phrase::of(typed), None, "{typed:?}");
        }
        for typed in ["ab", " ab ", "a!", "愛し", "42"] {
            assert!(Phrase::of(typed).is_some(), "{typed:?}");
        }
    }

    #[test]
    fn a_phrase_is_found_as_the_main_search_finds_words() {
        for (typed, line) in [
            ("DONT SINK", "Don’t sink!"),
            ("don't, sink", "dont sink"),
            ("deja vu", "Déjà-vu"),
            ("de\u{301}ja\u{300}", "déjà vu"),
            ("strasse", "Auf der Straße"),
            ("고래가", "물 고래가"),
        ] {
            assert_eq!(said(typed, line).as_deref(), Some(line), "{typed}");
        }
        for (typed, line) in [("sink dont", "Don’t sink"), ("therapist", "The rapist"), ("か", "が")] {
            let phrase = Phrase(fold_name(typed));
            assert_eq!(phrase.place(&Sung::of(&parse(line).unwrap())), None, "{typed}");
        }
    }

    #[test]
    fn a_phrase_runs_over_from_one_line_into_those_that_follow() {
        let song = "Lantern,\nLantern, \n\n♪\n...\n(tin) kettle\nof moss\nagain";
        assert_eq!(said("lantern tin", song).as_deref(), Some("Lantern, (tin) kettle"));
        assert_eq!(said("lantern lantern tin kettle", song).as_deref(), Some("Lantern, Lantern, (tin) kettle"));
        assert_eq!(
            said("lantern tin kettle of moss", song).as_deref(),
            Some("Lantern, (tin) kettle of moss")
        );
        assert_eq!(said("kettle", song).as_deref(), Some("(tin) kettle"));
        assert_eq!(said("again", song).as_deref(), Some("again"));
        assert_eq!(said("lanternlantern", song), None);
        assert_eq!(said("kettle again", song), None);
    }

    #[test]
    fn whole_words_come_before_an_earlier_part_of_one() {
        let song = "Another\nI can't\nThe can-can\nthe end";
        let found = |typed: &str| place(typed, song).map(|place| (place.whole, place.said));
        assert_eq!(found("the"), Some((true, "The can-can".to_owned())));
        assert_eq!(found("can"), Some((true, "The can-can".to_owned())));
        assert_eq!(found("can't the"), Some((true, "I can't The can-can".to_owned())));
        // Of parts of words the first.
        assert_eq!(found("th"), Some((false, "Another".to_owned())));
        assert_eq!(found("other"), Some((false, "Another".to_owned())));
        assert_eq!(found("he end"), Some((false, "the end".to_owned())));
        // What is elided before a word is no part of it.
        assert!(place("encre", "Un seau d’encre").unwrap().whole);
        assert!(!place("can", "I can’t").unwrap().whole);
    }

    #[test]
    fn a_place_is_at_the_time_of_the_line_it_begins_in() {
        let song = "[00:01.00]One\n[00:02.00]\n[00:03.00]two\n[00:04.00]three two";
        let at = |typed: &str| place(typed, song).unwrap().at_ms;
        assert_eq!(at("one two"), Some(1_000));
        assert_eq!(at("two three"), Some(3_000));
        assert_eq!(at("three"), Some(4_000));
        assert_eq!(place("one", "One\ntwo").unwrap().at_ms, None);
    }

    #[test]
    fn the_part_that_is_the_phrase_is_from_its_first_letter_to_its_last() {
        for (typed, line, part) in [
            ("dont", "“Don’t” sink", "Don’t"),
            ("sink now", "Don't (sink) -- now!", "sink) -- now"),
            ("deja", "Un de\u{301}ja\u{300}, vu", "de\u{301}ja\u{300}"),
            ("vu", "Un de\u{301}ja\u{300} vu", "vu"),
            ("déjà", "DÉJÀ VU", "DÉJÀ"),
            // Half of a letter is painted with the whole of it.
            ("stras", "Die Straße!", "Straß"),
            ("se da", "Die Straße da", "ße da"),
            ("fin", "Of \u{fb01}ne \u{fb01}ns", "\u{fb01}n"),
            ("in", "de\u{fb01}ne", "\u{fb01}n"),
            ("고래", "물 고래가", "고래"),
            ("고래", "물 \u{1100}\u{1169}\u{1105}\u{1162}가", "\u{1100}\u{1169}\u{1105}\u{1162}"),
            ("がき", "「か\u{3099}き」", "か\u{3099}き"),
            ("ガキ", "！ｶﾞｷ！", "ｶﾞｷ"),
            ("мой", "Ты мои\u{306}!", "мои\u{306}"),
            ("boat ❤", "Boat ❤\u{fe0f}!", "Boat ❤\u{fe0f}"),
            // Where `place` has it: in whole words when there are any.
            ("the", "Another, the one", "the"),
        ] {
            let range = Phrase::of(typed).unwrap().part_of(line);
            assert_eq!(range.map(|range| &line[range]), Some(part), "{typed} in {line}");
        }
        assert_eq!(Phrase::of("sink").unwrap().part_of("Dry land"), None);
    }

    #[test]
    #[ignore = "a measurement, not a check"]
    fn scale_of_a_search_in_10_000_songs() {
        const LATIN: [&str; 24] = [
            "the", "paper", "and", "I", "you", "don't", "kettle", "tomorrow", "then", "there", "harbour",
            "a", "to", "nothing", "in", "gravel", "with", "nine", "tin", "that", "owls", "of", "barley", "moth",
        ];
        const CYRILLIC: [&str; 24] = [
            "и", "чайник", "на", "я", "ты", "не", "бумага", "завтра", "потом", "там", "гавань",
            "а", "к", "ничего", "в", "гравий", "с", "девять", "олово", "что", "совы", "из", "ячмень", "пароход",
        ];
        for (words, once, typed) in [
            (LATIN, "The moth they painted", [
                ("the moth they counted", 0),
                ("the moth they", 4),
                ("quilt", 0),
                ("th", 10_000),
            ]),
            (CYRILLIC, "Пароход покрасили", [
                ("пароход посчитали", 0),
                ("пароход покра", 4),
                ("щука", 0),
                ("па", 10_000),
            ]),
        ] {
            let mut seed = 1_u32;
            let mut line = || {
                let sung = [(); 8].map(|()| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    words[(seed >> 16) as usize % words.len()]
                });
                sung.join(" ")
            };
            let songs: Vec<Sung> = (0..10_000)
                .map(|song| {
                    let mut lyrics: String =
                        (0..40).map(|at| format!("[00:{at:02}.00]{}\n", line())).collect();
                    if song % 2_500 == 0 {
                        lyrics.push_str("[00:40.00]");
                        lyrics.push_str(once);
                    }
                    Sung::of(&parse(&lyrics).unwrap())
                })
                .collect();
            let bytes = |song: &Sung| {
                size_of_val(song) + song.written.len() + song.folded.len() + size_of_val(&*song.lines)
            };
            println!("{} bytes a song", songs.iter().map(bytes).sum::<usize>() / songs.len());
            for (typed, places) in typed {
                let phrase = Phrase::of(typed).unwrap();
                let begun = std::time::Instant::now();
                let found = songs.iter().filter_map(|song| phrase.place(song)).count();
                println!("{typed}: {found} songs in {:?}", begun.elapsed());
                assert_eq!(found, places);
            }
        }
    }
}
