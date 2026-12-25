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

/// Whether `c` is a mark that turns the way the text after it is read
/// (those that embed, override or isolate a direction): a name with one
/// reads as another than the one that was written.
fn steers(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// What another device wrote, as this one shows it: on one line, read the
/// way it is written, and no longer than `most` characters.
pub(crate) fn shown(written: &str, most: usize) -> String {
    written
        .chars()
        .filter(|c| !c.is_control() && !steers(*c))
        .take(most)
        .collect()
}

/// `part` on one line, without what parts a path or is no part of a name
/// on some system, without what turns the way a name is read (a kind
/// written backwards before the real one), and without the words that are
/// only dots: what is left of a path that climbs.
pub(crate) fn clean(part: &str) -> String {
    let kept = part.chars().map(|c| match c {
        '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
        c if c.is_control() || steers(c) => ' ',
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
