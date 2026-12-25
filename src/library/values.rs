//! A tag of several values: a song of two artists, or of three genres.
//!
//! A track keeps the values of a field as one text, a [`BETWEEN`] between
//! them, which is also how they are shown and typed. A song of one value
//! keeps nothing more for that, and the text is the list: a `;` always
//! parts two values, in a tag that has them in one as in one that has them
//! apart. Nothing else does: "AC/DC" is one artist, and "Rock, Pop" one
//! genre.

use std::collections::HashSet;

/// What is between two values as they are shown.
pub(crate) const BETWEEN: &str = "; ";
/// How many values of a field the library takes, and how much text they
/// come to at most, in bytes: far more than any song has, and little
/// enough that a file made to have more slows nothing down.
const MOST_VALUES: usize = 64;
const MOST_TEXT: usize = 4 * 1024;

/// The values of `text`, in their order: trimmed, and none empty. A null
/// parts them too, as it does in the tags that have a place for several.
pub(crate) fn split(text: &str) -> impl Iterator<Item = &str> {
    text.split([';', '\0'])
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// The values of all of `texts`, in their order, each once whatever its
/// case: as the first of them spells it.
pub(crate) fn distinct<'t>(texts: impl IntoIterator<Item = &'t str>) -> Vec<&'t str> {
    each_once(texts).collect()
}

fn each_once<'t>(texts: impl IntoIterator<Item = &'t str>) -> impl Iterator<Item = &'t str> {
    let mut seen = HashSet::new();
    texts
        .into_iter()
        .flat_map(split)
        .filter(move |value| seen.insert(value.to_lowercase()))
}

/// The values of all of `texts` as one text; none without any.
pub(super) fn joined<'t>(texts: impl IntoIterator<Item = &'t str>) -> Option<String> {
    let values = distinct(texts);
    (!values.is_empty()).then(|| values.join(BETWEEN))
}

/// The values of all of `texts` as a track keeps them, what is over the
/// most that is taken left out: `texts` are a file's word, which may be
/// anyone's. None without any. Only for what the library shows of a file:
/// what is written back into one is all of it.
pub(super) fn taken<'t>(texts: impl IntoIterator<Item = &'t str>) -> Option<String> {
    let mut taken = String::new();
    for value in each_once(texts).take(MOST_VALUES) {
        if taken.is_empty() {
            taken.push_str(&value[..value.floor_char_boundary(MOST_TEXT)]);
        } else if taken.len() + BETWEEN.len() + value.len() <= MOST_TEXT {
            taken.push_str(BETWEEN);
            taken.push_str(value);
        } else {
            break;
        }
    }
    (!taken.is_empty()).then_some(taken)
}

/// Whether two values are one, whatever their case.
pub(crate) fn same(left: &str, right: &str) -> bool {
    left == right || left.to_lowercase() == right.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_semicolon_or_a_null_parts_values_and_each_is_kept_once_in_order() {
        let of = |texts: &[&'static str]| joined(texts.iter().copied());
        assert_eq!(of(&["Björk", "Sigur Rós"]).as_deref(), Some("Björk; Sigur Rós"));
        assert_eq!(of(&["Björk;Sigur Rós ; "]).as_deref(), Some("Björk; Sigur Rós"));
        assert_eq!(of(&["A\0B", "C"]).as_deref(), Some("A; B; C"));
        assert_eq!(of(&["Rock", "Pop; rock", "ROCK"]).as_deref(), Some("Rock; Pop"));
        for one in ["AC/DC", "Rock, Pop", "Simon & Garfunkel", "A feat. B"] {
            assert_eq!(of(&[one]).as_deref(), Some(one));
        }
        assert_eq!(of(&["", " ; ", "\0"]), None);
        assert_eq!(taken(["Björk;Sigur Rós ; ", "björk"]).as_deref(), Some("Björk; Sigur Rós"));
        assert_eq!(taken([" ; "]), None);
        // What is kept is read as the values it was made of.
        assert_eq!(split("Björk; Sigur Rós").collect::<Vec<_>>(), ["Björk", "Sigur Rós"]);
    }

    #[test]
    fn a_field_made_to_hold_too_much_is_taken_in_part_and_written_back_whole() {
        // Compared each with each, these would take hours.
        let many: Vec<String> = (0..300_000).map(|at| format!("Genre {at}")).collect();
        let many = many.join(";");
        let few = taken([many.as_str()]).unwrap();
        assert_eq!(split(&few).count(), MOST_VALUES);
        assert!(few.starts_with("Genre 0; Genre 1; ") && few.len() <= MOST_TEXT);
        assert_eq!(distinct([many.as_str()]).len(), 300_000);
        assert_eq!(joined([many.as_str()]).unwrap().len(), many.len() + 299_999);

        // One value of too much text is cut between two letters.
        let long = "ö".repeat(MOST_TEXT);
        assert_eq!(taken([long.as_str(), "next"]).unwrap(), "ö".repeat(MOST_TEXT / 2));
    }
}
