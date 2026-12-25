//! A tag of several values: a song of two artists, or of three genres.
//!
//! A track keeps the values of a field as one text, a [`BETWEEN`] between
//! them, which is also how they are shown and typed. A song of one value
//! keeps nothing more for that, and the text is the list: a `;` always
//! parts two values, in a tag that has them in one as in one that has them
//! apart. Nothing else does: "AC/DC" is one artist, and "Rock, Pop" one
//! genre.

/// What is between two values as they are shown.
pub(crate) const BETWEEN: &str = "; ";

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
    let mut values: Vec<&str> = Vec::new();
    for value in texts.into_iter().flat_map(split) {
        if !values.iter().any(|other| same(other, value)) {
            values.push(value);
        }
    }
    values
}

/// The values of all of `texts` as a track keeps them; none without any.
pub(super) fn joined<'t>(texts: impl IntoIterator<Item = &'t str>) -> Option<String> {
    let values = distinct(texts);
    (!values.is_empty()).then(|| values.join(BETWEEN))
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
        // What is kept is read as the values it was made of.
        assert_eq!(split("Björk; Sigur Rós").collect::<Vec<_>>(), ["Björk", "Sigur Rós"]);
    }
}
