//! What the user shows of a few things, and in what order: the ones shown,
//! each once, and never none.

/// Shows `one` after the others, or hides it; the last one shown stays.
/// True when that changed anything.
pub(crate) fn toggle<T: PartialEq>(shown: &mut Vec<T>, one: T) -> bool {
    match shown.iter().position(|other| *other == one) {
        Some(_) if shown.len() == 1 => false,
        Some(at) => {
            shown.remove(at);
            true
        }
        None => {
            shown.push(one);
            true
        }
    }
}

/// Moves `one` a place earlier or later among those shown. True when that
/// changed anything.
pub(crate) fn shift<T: PartialEq>(shown: &mut [T], one: &T, earlier: bool) -> bool {
    let Some(at) = shown.iter().position(|other| other == one) else {
        return false;
    };
    let to = if earlier { at.checked_sub(1) } else { Some(at + 1).filter(|&to| to < shown.len()) };
    let Some(to) = to else {
        return false;
    };
    shown.swap(at, to);
    true
}

/// What a file says is shown, each once by its `key`; none when that is
/// nothing.
pub(crate) fn restored<T, K: PartialEq>(
    named: impl IntoIterator<Item = T>,
    key: impl Fn(&T) -> K,
) -> Option<Vec<T>> {
    let mut shown: Vec<T> = Vec::new();
    for one in named {
        if !shown.iter().any(|other| key(other) == key(&one)) {
            shown.push(one);
        }
    }
    (!shown.is_empty()).then_some(shown)
}
