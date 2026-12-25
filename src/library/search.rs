//! How text is looked for in tracks and names. It passes over accents and punctuation, those
//! typed as those of the tags: "sigur ros" finds "Sigur Rós", "björk"
//! finds "Bjork", and "acdc" finds "AC/DC" as "ac dc" does.
//!
//! Each track keeps what is searched of it folded ([`text_of`]), so that a
//! keystroke folds what was typed and nothing else. The folded text is
//! beside the keys the lists sort and group by, never in their place: an
//! album called "!!!" folds to nothing, and is an album all the same.
//!
//! In folded text a letter is without its accent, a space is one space,
//! and punctuation with no space beside it is a [`JOINT`], which is there
//! or not as the other side has it: "ac-dc" is found by "acdc", by "ac dc"
//! and by "ac/dc". A space is only ever found by a space or punctuation,
//! so "therapist" does not find "The Rapist".
//!
//! A search that is only punctuation, of which folding leaves nothing, is
//! looked for as it is typed.

use icu_normalizer::ComposingNormalizerBorrowed;

use super::identity::{decomposed, is_separator, is_unseen, plain_letters, takes_accents_off};
use super::track::Track;

/// Punctuation within a word. No other punctuation is in folded text.
const JOINT: char = '-';

/// Text ready to be looked for in many tracks: what was typed of it into a
/// search ([`super::Search`]), or what a rule asks of one tag
/// ([`super::rules`]).
#[derive(Debug)]
pub(crate) enum Words {
    /// Nothing was typed: every track is found.
    Everything,
    /// Only punctuation: looked for in the tags and the path as they are.
    Typed(String),
    /// Looked for in the folded text.
    Folded(String),
}

impl Words {
    pub(crate) fn of(typed: &str) -> Self {
        let typed = typed.trim().to_lowercase();
        if typed.is_empty() {
            return Self::Everything;
        }
        let mut folded = String::with_capacity(typed.len());
        fold(&mut folded, &typed, false);
        if folded.is_empty() {
            Self::Typed(typed)
        } else {
            Self::Folded(folded)
        }
    }

    /// Whether `track` has it in its tags or its path, be its file there
    /// or not.
    pub(crate) fn finds(&self, track: &Track) -> bool {
        match self {
            Self::Everything => true,
            Self::Typed(typed) => track.search_key().contains(typed.as_str()),
            Self::Folded(folded) => holds(track.search_text().as_bytes(), folded.as_bytes()),
        }
    }
}

impl Words {
    /// Whether `name` has it, for one tag, or what goes by a name no tag
    /// has.
    pub(crate) fn finds_in(&self, name: &str) -> bool {
        self.compare(name, |name, typed| name.contains(typed), holds)
    }

    /// Whether `name` is it and nothing more.
    pub(crate) fn is(&self, name: &str) -> bool {
        // Each goes on as the other does: neither has more.
        self.compare(name.trim(), |name, typed| name == typed, |name, wanted| {
            goes_on(name, wanted) && goes_on(wanted, name)
        })
    }

    /// A key that names written one way or another share, for those that
    /// are one to be told as one: "AC/DC" and "acdc". Two of different keys
    /// may still be each other's ([`Self::is`]), as "AC/DC" and "AC DC" are.
    pub(crate) fn key(name: &str) -> String {
        match Self::of(name) {
            Self::Everything => String::new(),
            Self::Typed(typed) => typed,
            Self::Folded(mut folded) => {
                folded.retain(|letter| letter != JOINT);
                folded
            }
        }
    }

    /// Compares `name` as it is typed, or both folded.
    fn compare(
        &self,
        name: &str,
        typed: impl Fn(&str, &str) -> bool,
        folded: impl Fn(&[u8], &[u8]) -> bool,
    ) -> bool {
        let name = name.to_lowercase();
        match self {
            Self::Everything => true,
            Self::Typed(wanted) => typed(&name, wanted),
            Self::Folded(wanted) => {
                let mut letters = String::with_capacity(name.len());
                fold(&mut letters, &name, false);
                folded(letters.as_bytes(), wanted.as_bytes())
            }
        }
    }
}

/// What is searched of a track, folded: `tags` and `path` are in lower
/// case, a line each, and stay so. The folders of the path are words
/// apart, as with a space.
pub(super) fn text_of(tags: &str, path: &str) -> String {
    let mut text = String::with_capacity(tags.len() + path.len());
    fold(&mut text, tags, false);
    fold(&mut text, path, true);
    text
}

/// Adds `text`, which is in lower case, to `folded`.
fn fold(folded: &mut String, text: &str, is_path: bool) {
    // Most text, and the same letters decomposed.
    if text.is_ascii() {
        return fold_letters(folded, text.chars(), is_path);
    }
    let mut letters = String::with_capacity(text.len());
    fold_letters(&mut letters, decomposed(text).chars(), is_path);
    // What kept its marks is one letter again: "и" does not find "й", nor
    // the beginning of a Korean syllable the whole of it.
    folded.extend(ComposingNormalizerBorrowed::new_nfc().normalize_iter(letters.chars()));
}

/// [`fold`], of decomposed letters.
fn fold_letters(folded: &mut String, letters: impl Iterator<Item = char>, is_path: bool) {
    // What parts the last letter from the next, when something does.
    let mut gap = None;
    // An accent here is taken off: the letter before is one that does
    // without, or there is none for it to be on.
    let mut bare = true;
    for letter in letters {
        match letter {
            '\n' => {
                folded.push('\n');
                (gap, bare) = (None, true);
            }
            '\u{0300}'..='\u{036f}' if bare => {}
            letter if is_unseen(letter) => {}
            letter if is_separator(letter) || letter == '\u{2bc}' => {
                let parts = letter.is_whitespace()
                    || letter.is_control()
                    || (is_path && matches!(letter, '/' | '\\'));
                if parts {
                    gap = Some(' ');
                } else {
                    gap.get_or_insert(JOINT);
                }
                bare = true;
            }
            letter => {
                if let Some(gap) = gap.take()
                    && !folded.is_empty()
                    && !folded.ends_with('\n')
                {
                    folded.push(gap);
                }
                match plain_letters(letter) {
                    Some(plain) => folded.push_str(plain),
                    None => folded.push(letter),
                }
                bare = takes_accents_off(letter);
            }
        }
    }
}

/// Whether `text` has `wanted` anywhere in it, both folded.
fn holds(text: &[u8], wanted: &[u8]) -> bool {
    let Some((first, rest)) = wanted.split_first() else {
        return true;
    };
    text.iter()
        .enumerate()
        .any(|(at, byte)| byte == first && goes_on(&text[at + 1..], rest))
}

/// Whether `text` goes on as `wanted` does, both folded: letter for
/// letter, with a [`JOINT`] of either matched by a space, a joint or
/// nothing in the other.
fn goes_on(mut text: &[u8], mut wanted: &[u8]) -> bool {
    const JOINT: u8 = self::JOINT as u8;
    while let Some((&want, wanted_after)) = wanted.split_first() {
        let Some((&have, text_after)) = text.split_first() else {
            return false;
        };
        match (have, want) {
            (JOINT, b' ') | (b' ', JOINT) => (text, wanted) = (text_after, wanted_after),
            _ if have == want => (text, wanted) = (text_after, wanted_after),
            (JOINT, _) => text = text_after,
            (_, JOINT) => wanted = wanted_after,
            _ => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::track::Metadata;
    use crate::library::track::tests::track_at;

    /// Whether a search for `typed` finds a track titled `title`.
    fn finds(typed: &str, title: &str) -> bool {
        let metadata = Metadata {
            title: title.into(),
            ..Metadata::default()
        };
        Words::of(typed).finds(&track_at(1, "1.flac", metadata))
    }

    #[test]
    fn a_search_passes_over_accents_and_punctuation() {
        for (typed, title) in [
            ("sigur ros", "Sigur Rós"),
            ("SIGUR ROS", "Sigur Ro\u{301}s"),
            ("agaetis", "Ágætis byrjun"),
            ("staralfur", "Starálfur"),
            ("strasse", "Straße"),
            ("smorrebrod", "Smørrebrød"),
            ("tieng viet", "Tiếng Việt"),
            ("елка", "Ёлка"),
            ("final", "Ｆｉｎａｌ"),
            ("acdc", "AC/DC"),
            ("ac dc", "AC/DC"),
            ("ac-dc", "AC/DC"),
            ("ac/dc", "ACDC"),
            ("ac/dc", "AC DC"),
            ("svefn g englar", "Svefn-g-englar"),
            ("svefngenglar", "Svefn-g-englar"),
            ("svefn-g englar", "Svefn-g-englar"),
            ("dont stop me now", "Don’t Stop-Me Now"),
            ("don't", "Dont"),
            ("rem", "R.E.M."),
            ("one two", "One - Two"),
            ("one - two", "One (Two)"),
            ("louden up", "!!! Louden Up"),
            ("!!! louden", "Louden"),
        ] {
            assert!(finds(typed, title), "{typed} finds {title}");
        }
    }

    #[test]
    fn words_stay_apart_and_letters_that_are_no_accented_ones_stay_themselves() {
        for (typed, title) in [
            ("therapist", "The Rapist"),
            ("the rapist", "Therapist"),
            ("onetwo", "One - Two"),
            ("acdb", "AC/DC"),
            ("dcac", "AC/DC"),
            ("мои", "Мой"),
            ("か", "が"),
            ("가", "각"),
        ] {
            assert!(!finds(typed, title), "{typed} does not find {title}");
        }
        for same in ["мой", "が", "각", "οδος"] {
            assert!(finds(same, same), "{same}");
        }
    }

    #[test]
    fn a_search_with_an_accent_finds_what_is_written_with_it_and_without() {
        for (typed, title) in [
            ("RÓS", "Sigur Rós"),
            ("rós", "Sigur Ros"),
            ("ro\u{301}s", "Sigur Rós"),
            ("Björk", "Bjork"),
            ("ágætis", "Ágætis byrjun"),
            ("ágætis", "Agaetis"),
            ("straße", "Straße"),
            ("straße", "STRASSE"),
            ("rós", "Ró-s"),
            ("ró-s", "Ros"),
        ] {
            assert!(finds(typed, title), "{typed} finds {title}");
        }
    }

    #[test]
    fn a_search_of_only_punctuation_finds_that_punctuation() {
        assert!(finds("!!!", "!!!"));
        assert!(finds(" ? ", "Who?"));
        assert!(!finds("!!!", "Who?"));
        assert!(!finds("!!!", "Wait!"));
        assert!(finds("", "!!!") && finds("  ", "Anything"));
    }

    #[test]
    fn a_search_does_not_run_from_one_tag_into_the_next_but_does_through_folders() {
        let track = track_at(
            1,
            "Band/Record/01 Song.flac",
            Metadata {
                title: "Ending.".into(),
                artist: Some("(Start)".into()),
                ..Metadata::default()
            },
        );
        let finds = |typed: &str| Words::of(typed).finds(&track);
        assert!(finds("ending") && finds("start"));
        assert!(!finds("ending start") && !finds("endingstart"));
        assert!(finds("band/record/01 song.flac"));
        assert!(finds("band\\record") && finds("band record"));
        assert!(!finds("bandrecord"));
    }

    #[test]
    fn a_name_is_what_was_typed_when_neither_has_more() {
        for (typed, name) in [
            ("acdc", "AC/DC"),
            ("AC/DC", "ACDC"),
            (" sigur ros ", "Sigur Rós"),
            ("!!!", "!!!"),
            ("", "Anything"),
        ] {
            assert!(Words::of(typed).is(name), "{typed} is {name}");
        }
        for (typed, name) in [("Sigur", "Sigur Rós"), ("Sigur Rós", "Sigur"), ("!!!", "!!!!")] {
            assert!(!Words::of(typed).is(name), "{typed} is not {name}");
        }
    }

    #[test]
    fn what_is_searched_follows_the_tags_and_the_path() {
        let mut track = track_at(
            1,
            "Old/1.flac",
            Metadata {
                title: "Jóga".into(),
                ..Metadata::default()
            },
        );
        track.apply(crate::library::test_update(1, "Bachelorette"));
        assert!(!Words::of("joga").finds(&track));
        assert!(Words::of("bachelorette").finds(&track));
        track.relocate("/music/Néw/1.flac".into(), "Néw/1.flac".into());
        assert!(Words::of("new").finds(&track));
        assert!(!Words::of("old").finds(&track));
    }
}
