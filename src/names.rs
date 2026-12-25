//! What another device calls something, made fit to be shown and to name a
//! file with. A name that comes in is another player's word: it may hold
//! what no line shows, what turns the way it is read, or what would make a
//! path of it.

/// The bytes of a file's name before its kind, at most: under what any file
/// system takes, with room for a number behind it.
const MOST_FILE_NAME: usize = 120;
/// What Windows takes for a device whatever follows the name.
const DEVICES: [&str; 28] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    "COM\u{b9}", "COM\u{b2}", "COM\u{b3}", "LPT\u{b9}", "LPT\u{b2}", "LPT\u{b3}",
];

/// Whether `c` is a mark that turns the way the text around it is read
/// (those that embed, override, isolate or set a direction): a name with
/// one reads as another than the one that was written.
fn steers(c: char) -> bool {
    matches!(
        c,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{61c}'
    )
}

/// Whether `c` starts a line of its own without being a control.
fn parts_lines(c: char) -> bool {
    matches!(c, '\u{2028}' | '\u{2029}')
}

/// Whether `c` is there without being seen, and changes nothing around it.
fn hides(c: char) -> bool {
    matches!(
        c,
        '\u{200b}' | '\u{2060}'..='\u{2064}' | '\u{206a}'..='\u{206f}' | '\u{feff}' | '\u{ad}'
            | '\u{180e}' | '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

/// Whether `c` joins two letters or keeps them apart: part of how some
/// scripts and many an emoji are written, and unseen between any others.
fn joins(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}')
}

/// What another device wrote, as this one shows it: on one line, read the
/// way it is written, with nothing in it that is not seen but what its
/// letters need, and no longer than `most` characters.
pub(crate) fn shown(written: &str, most: usize) -> String {
    written
        .chars()
        .filter(|c| !c.is_control() && !steers(*c) && !parts_lines(*c) && !hides(*c))
        .take(most)
        .collect()
}

/// What another device calls itself, as this one shows it: as [`shown`],
/// but with nothing unseen left in it at all: two names that differ only by
/// that would be told apart by nobody.
pub(crate) fn called(written: &str, most: usize) -> String {
    let seen: String = written.chars().filter(|c| !joins(*c)).collect();
    shown(seen.trim(), most)
}

/// What a name looks like to whoever reads it in passing: the same for two
/// that differ by their case, their spaces and their punctuation at most.
pub(crate) fn look(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// `part` on one line, without what parts a path or is no part of a name
/// on some system, without what turns the way a name is read (a kind
/// written backwards before the real one), and without the words that are
/// only dots: what is left of a path that climbs.
pub(crate) fn clean(part: &str) -> String {
    let kept = part.chars().map(|c| match c {
        '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
        c if c.is_control() || steers(c) || parts_lines(c) => ' ',
        c => c,
    });
    let kept: String = kept.collect();
    let words = kept.split_whitespace();
    let words = words.filter(|word| !word.chars().all(|c| c == '.'));
    words.collect::<Vec<_>>().join(" ")
}

/// What a file, before its kind, or a folder is named for the `cleaned`
/// name ([`clean`]), on whatever system: empty when nothing is left of it.
pub(crate) fn file_name(cleaned: &str) -> String {
    // Whole characters, as many as fit.
    let mut end = cleaned.len().min(MOST_FILE_NAME);
    while !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    // Windows drops the dots and spaces a name ends with, and no system
    // shows a file whose name starts with a dot.
    let name = cleaned[..end]
        .trim_end_matches(['.', ' '])
        .trim_start_matches(['.', ' ']);
    let device = name.split('.').next().unwrap_or_default().trim_end();
    if DEVICES.iter().any(|reserved| reserved.eq_ignore_ascii_case(device)) {
        format!("_{name}")
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_has_nothing_in_it_that_is_not_seen() {
        for hidden in [
            "\u{200b}", "\u{200e}", "\u{200f}", "\u{202e}", "\u{2028}", "\u{2029}", "\u{2060}", "\u{feff}",
            "\u{ad}", "\u{61c}", "\u{3164}", "\n", "\u{e0041}",
        ] {
            let written = format!("Ph{hidden}one{hidden}");
            assert_eq!(shown(&written, 40), "Phone", "{hidden:?}");
            assert_eq!(called(&written, 40), "Phone", "{hidden:?}");
            assert_eq!(called(hidden, 40), "", "{hidden:?}");
        }
        // What joins letters is part of a text, and of no name.
        assert_eq!(shown("Ph\u{200d}one", 40), "Ph\u{200d}one");
        assert_eq!(called(" Ph\u{200d}\u{200c}one ", 40), "Phone");
        assert_eq!(called("Phone", 2), "Ph");
        // Nor is a file named over two lines.
        assert_eq!(clean("a\u{2028}b\u{200f}c"), "a b c");
    }

    #[test]
    fn names_that_read_the_same_look_alike() {
        assert_eq!(look("My Phone"), look("my-phone"));
        assert_ne!(look("Phone"), look("Phone 2"));
    }
}
