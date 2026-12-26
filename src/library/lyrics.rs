//! A track's lyrics: from an `.lrc` file of the same name beside it, else
//! from its tags. Timed lines (LRC) are kept with their times, so the
//! line being sung can be followed; plain text is kept as its lines.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::panic::catch_unwind;
use std::path::Path;

use lofty::config::ParseOptions;
use lofty::file::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::{ItemKey, Tag};

use super::scanner::supports_embedded_metadata;

/// The most lines of a track's lyrics that are read, and the most characters
/// of one: a line that is longer goes on in the next. Lyrics come from
/// strangers too, and a line that says when it is sung a thousand times is
/// a thousand lines. No song comes near it: "Rap God", whose 1,560 words are
/// Guinness' most of any hit, would fit with every word timed as a line of
/// its own.
pub(crate) const MOST_LINES: usize = 2_000;
pub(crate) const MOST_LINE: usize = 400;

/// The words of a track, a line each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lyrics {
    pub(crate) lines: Vec<Line>,
    /// Every line has its time: the current one can be told.
    pub(crate) synced: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Line {
    /// When it starts, in milliseconds; only for synced lyrics.
    pub(crate) at_ms: Option<u64>,
    pub(crate) text: String,
}

impl Lyrics {
    /// The line sung at `position_ms`: the last that has started.
    pub(crate) fn line_at(&self, position_ms: u64) -> Option<usize> {
        if !self.synced {
            return None;
        }
        let started = self
            .lines
            .partition_point(|line| line.at_ms.is_some_and(|at| at <= position_ms));
        started.checked_sub(1)
    }
}

/// The lyrics of the file at `path`, or none when it has none.
pub(crate) fn load(path: &Path) -> Result<Option<Lyrics>, String> {
    if let Some((_, lyrics)) = beside(path).ok().flatten() {
        return Ok(Some(lyrics));
    }
    Ok(in_tags(path)?.map(|(_, lyrics)| lyrics))
}

/// The lyrics in the tags of the file at `path`, as they are written and as
/// they read; none of a file whose tags no reader here takes. One its reader
/// gives up on (a panic) is a file that cannot be read.
pub(super) fn in_tags(path: &Path) -> Result<Option<(String, Lyrics)>, String> {
    if !supports_embedded_metadata(path) {
        return Ok(None);
    }
    let options = ParseOptions::new()
        .read_cover_art(false)
        .read_properties(false);
    let read = || Probe::open(path)?.options(options).read();
    let file = catch_unwind(read)
        .map_err(|_| "its tags cannot be read".to_owned())?
        .map_err(|error| error.to_string())?;
    Ok(tagged(file.tags(), usize::MAX).map(|(written, lyrics)| (written.to_owned(), lyrics)))
}

/// The lyrics `tags` hold, as they are written and as they read: the first
/// of them that reads as any, of those no longer than `most` bytes.
pub(super) fn tagged(tags: &[Tag], most: usize) -> Option<(&str, Lyrics)> {
    let keys = [
        ItemKey::Lyrics,
        ItemKey::Unknown("UNSYNCEDLYRICS".to_owned()),
        ItemKey::Unknown("UNSYNCED LYRICS".to_owned()),
    ];
    tags.iter()
        .flat_map(|tag| keys.iter().filter_map(|key| tag.get_string(key)))
        .filter(|written| written.len() <= most)
        .find_map(|written| Some((written, parse(written)?)))
}

/// What the `.lrc` beside the file at `path` says, as it is written and as
/// it reads. Its name is the file's own. None when there is none or it holds
/// no lyrics.
pub(super) fn beside(path: &Path) -> io::Result<Option<(String, Lyrics)>> {
    for extension in ["lrc", "LRC"] {
        let bytes = match std::fs::read(path.with_extension(extension)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let written = String::from_utf8_lossy(&bytes).into_owned();
        if let Some(lyrics) = parse(&written) {
            return Ok(Some((written, lyrics)));
        }
    }
    Ok(None)
}

/// Writes `words` in an `.lrc` beside the song at `path`, and tells whether
/// lyrics are there now: these, or ones that came meanwhile. No file that
/// is there is written over, whatever it holds.
pub(super) fn put_beside(path: &Path, words: &str) -> bool {
    if beside(path).is_ok_and(|beside| beside.is_some()) {
        return true;
    }
    // A song that is gone has no file its words belong to.
    if !path.is_file() {
        return false;
    }
    let to = path.with_extension("lrc");
    let Ok(mut file) = OpenOptions::new().write(true).create_new(true).open(&to) else {
        return false;
    };
    let written = file
        .write_all(words.as_bytes())
        .and_then(|()| file.sync_all());
    if written.is_err() {
        // Half a file is no file.
        drop(file);
        let _ = std::fs::remove_file(&to);
    }
    written.is_ok()
}

/// LRC when any line is timed, else plain lines; none when it is blank. At
/// most [`MOST_LINES`] of them, whatever `source` is.
pub(crate) fn parse(source: &str) -> Option<Lyrics> {
    let source = source.trim_start_matches('\u{feff}');
    let mut offset_ms: i64 = 0;
    let mut timed = Vec::new();
    let mut plain = Vec::new();
    for raw in source.lines() {
        let line = raw.trim();
        let (times, rest) = timestamps(line);
        if times.is_empty() {
            if let Some(value) = tag_value(line, "offset") {
                offset_ms = value.trim().parse().unwrap_or(0);
            } else if !(is_id_tag(line) || plain.is_empty() && line.is_empty()) {
                let room = MOST_LINES - plain.len();
                plain.extend(pieces(line).take(room).map(str::to_owned));
            }
            continue;
        }
        let text = strip_word_times(rest);
        let text = text.trim();
        let room = MOST_LINES - timed.len();
        timed.extend(
            times
                .into_iter()
                .flat_map(|at| pieces(text).map(move |piece| (at, piece)))
                .take(room)
                .map(|(at, piece)| (at, piece.to_owned())),
        );
    }

    if !timed.is_empty() {
        // A positive offset shows the lines sooner.
        timed.sort_by_key(|(at, _)| *at);
        let lines = timed
            .into_iter()
            .map(|(at, text)| Line {
                at_ms: Some(at.saturating_add_signed(offset_ms.saturating_neg())),
                text,
            })
            .collect();
        return Some(Lyrics {
            lines,
            synced: true,
        });
    }

    // Blank lines before the first were passed over above.
    let last = plain.iter().rposition(|line| !line.is_empty())?;
    plain.truncate(last + 1);
    Some(Lyrics {
        lines: plain
            .into_iter()
            .map(|text| Line { at_ms: None, text })
            .collect(),
        synced: false,
    })
}

/// `text` in pieces of at most [`MOST_LINE`] characters, parted between two
/// words where there are any; a blank text is one blank piece.
fn pieces(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let whole = rest.take()?;
        let Some((end, _)) = whole.char_indices().nth(MOST_LINE) else {
            return Some(whole);
        };
        let end = whole[..end].rfind(char::is_whitespace).unwrap_or(end);
        let (piece, after) = whole.split_at(end);
        rest = Some(after.trim_start()).filter(|after| !after.is_empty());
        Some(piece.trim_end())
    })
}

/// The `[mm:ss.xx]` stamps that lead `line`, and what follows them.
fn timestamps(line: &str) -> (Vec<u64>, &str) {
    let mut times = Vec::new();
    let mut rest = line;
    while let Some(inner) = rest.strip_prefix('[') {
        let Some(end) = inner.find(']') else { break };
        let Some(at) = time(&inner[..end]) else { break };
        times.push(at);
        rest = inner[end + 1..].trim_start();
    }
    (times, rest)
}

/// `mm:ss`, `mm:ss.x`, `mm:ss.xx`, `mm:ss.xxx` or `mm:ss:xx`, in ms.
fn time(stamp: &str) -> Option<u64> {
    let (minutes, rest) = stamp.split_once(':')?;
    let (seconds, fraction) = match rest.split_once(['.', ':']) {
        Some((seconds, fraction)) => (seconds, fraction),
        None => (rest, ""),
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if !digits(minutes) || !digits(seconds) || !(fraction.is_empty() || digits(fraction)) {
        return None;
    }
    let minutes: u64 = minutes.parse().ok()?;
    let seconds: u64 = seconds.parse().ok()?;
    let fraction_ms = match fraction.len() {
        0 => 0,
        1 => fraction.parse::<u64>().ok()? * 100,
        2 => fraction.parse::<u64>().ok()? * 10,
        _ => fraction[..3].parse::<u64>().ok()?,
    };
    // A time no clock tells is none.
    let seconds = minutes.checked_mul(60)?.checked_add(seconds)?;
    seconds.checked_mul(1_000)?.checked_add(fraction_ms)
}

/// The value of an `[name:value]` line.
fn tag_value<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let inner = line.strip_prefix('[')?.strip_suffix(']')?;
    let (key, value) = inner.split_once(':')?;
    key.trim().eq_ignore_ascii_case(name).then_some(value)
}

/// `[ar:…]`, `[ti:…]` and the like: about the lyrics, not of them.
fn is_id_tag(line: &str) -> bool {
    line.strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .and_then(|inner| inner.split_once(':'))
        .is_some_and(|(key, _)| !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphabetic()))
}

/// Enhanced LRC times each word, `<mm:ss.xx>`: only the words are kept.
fn strip_word_times(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        let Some(end) = rest[start..].find('>') else {
            break;
        };
        kept.push_str(&rest[..start]);
        let inner = &rest[start + 1..start + end];
        if time(inner).is_none() {
            kept.push_str(&rest[start..=start + end]);
        }
        rest = &rest[start + end + 1..];
    }
    kept.push_str(rest);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lyrics: &Lyrics) -> Vec<(Option<u64>, &str)> {
        lyrics
            .lines
            .iter()
            .map(|line| (line.at_ms, line.text.as_str()))
            .collect()
    }

    #[test]
    fn timed_lines_are_sorted_repeated_and_offset() {
        let lyrics = parse(
            "\u{feff}[ar:Someone]\n[ti:Song]\n[offset:500]\n\
             [00:12.50][01:02.00]Chorus\n[00:05.1]First\n[00:30:25] <00:30.25>Word <00:31.00>by word\n[00:40.00]",
        )
        .unwrap();
        assert!(lyrics.synced);
        assert_eq!(
            texts(&lyrics),
            [
                (Some(4_600), "First"),
                (Some(12_000), "Chorus"),
                (Some(29_750), "Word by word"),
                (Some(39_500), ""),
                (Some(61_500), "Chorus"),
            ]
        );
    }

    #[test]
    fn plain_text_keeps_its_lines_and_drops_blank_edges() {
        let lyrics = parse("\n\nOne\n\nTwo\n\n").unwrap();
        assert!(!lyrics.synced);
        assert_eq!(texts(&lyrics), [(None, "One"), (None, ""), (None, "Two")]);
        assert!(parse("  \n\n").is_none());
        assert!(parse("[ar:Only tags]").is_none());
    }

    #[test]
    fn a_long_line_sung_many_times_stays_within_the_most_that_is_read() {
        // What fits in an answer of LRCLIB's: written out it is 50 GB.
        let source = format!("{}{}", "[0:0]".repeat(100_000), "word ".repeat(100_000));
        let bounded = |source: &str| {
            let lyrics = parse(source).unwrap();
            assert_eq!(lyrics.lines.len(), MOST_LINES);
            let longest = lyrics.lines.iter().map(|line| line.text.chars().count()).max();
            assert!(longest.is_some_and(|longest| longest <= MOST_LINE));
        };
        bounded(&source);
        // The same over many lines, timed and plain.
        bounded(&format!("{}\u{e9}\n", "[0:1]".repeat(30)).repeat(1_000));
        bounded(&"\u{e9}".repeat(1_000_000));
        bounded(&"line\n".repeat(10_000));
    }

    #[test]
    fn no_word_is_lost_of_a_song_with_a_line_a_word_or_with_all_of_them_on_one() {
        let words: Vec<String> = (0..1_560).map(|n| format!("word{n}")).collect();
        let stamp = |n: usize| format!("[{:02}:{:02}.{:02}]", n / 240, n / 4 % 60, n % 4 * 25);
        let timed: Vec<String> = (words.iter().enumerate())
            .map(|(n, word)| format!("{}{word}", stamp(n)))
            .collect();
        let sung = |source: &str| -> Vec<String> {
            let lines = parse(source).unwrap().lines;
            let words = lines.iter().flat_map(|line| line.text.split_whitespace());
            words.map(str::to_owned).collect()
        };
        assert_eq!(sung(&timed.join("\n")), words);
        assert_eq!(sung(&words.join(" ")), words);
        assert_eq!(sung(&format!("[00:05.00]{}", words.join(" "))), words);
        // Blank lines before them take no word's place.
        assert_eq!(sung(&format!("{}{}", "\n".repeat(3_000), words.join("\n"))), words);
    }

    #[test]
    fn times_and_offsets_out_of_all_measure_do_not_overflow() {
        // A time no clock tells is none: the line is words.
        for stamp in ["99999999999999999:00", "0:18446744073709551615", "307445734561825860:59.999"] {
            assert!(!parse(&format!("[{stamp}]Words")).unwrap().synced, "{stamp}");
        }
        let at = |offset: i64| {
            let lyrics = parse(&format!("[offset:{offset}]\n[00:01.00]Words")).unwrap();
            lyrics.lines[0].at_ms.unwrap()
        };
        assert_eq!(at(i64::MAX), 0);
        assert_eq!(at(i64::MIN), 1_000 + i64::MAX as u64);
        assert_eq!(at(-500), 1_500);
        let latest = parse("[offset:-9000]\n[307445734561825:00]Words").unwrap();
        assert!(latest.lines[0].at_ms.is_some_and(|at| at >= 307_445_734_561_825 * 60_000));
    }

    #[test]
    fn the_current_line_is_the_last_started() {
        let lyrics = parse("[00:01.00]a\n[00:02.00]b\n[00:03.00]c").unwrap();
        assert_eq!(lyrics.line_at(0), None);
        assert_eq!(lyrics.line_at(1_000), Some(0));
        assert_eq!(lyrics.line_at(2_500), Some(1));
        assert_eq!(lyrics.line_at(99_000), Some(2));
        assert_eq!(parse("plain").unwrap().line_at(5_000), None);
    }

    #[test]
    fn a_sidecar_lrc_is_read_before_the_tags() {
        let dir = tempfile::tempdir().unwrap();
        let track = dir.path().join("song.flac");
        std::fs::write(&track, b"not audio").unwrap();
        std::fs::write(dir.path().join("song.lrc"), "[00:01.00]Hello").unwrap();
        let lyrics = load(&track).unwrap().unwrap();
        assert_eq!(texts(&lyrics), [(Some(1_000), "Hello")]);
    }

    #[test]
    fn words_are_put_beside_a_song_that_is_there_and_over_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let (track, lrc) = (dir.path().join("a.b.flac"), dir.path().join("a.b.lrc"));
        assert!(!put_beside(&track, "New"), "the song is gone");
        assert!(!lrc.exists());

        std::fs::write(&track, b"not audio").unwrap();
        assert!(put_beside(&track, "New"));
        assert_eq!(std::fs::read_to_string(&lrc).unwrap(), "New");
        // Lyrics that are there are the song's.
        assert!(put_beside(&track, "Newer"));
        assert_eq!(std::fs::read_to_string(&lrc).unwrap(), "New");
        // A file that holds none is somebody's all the same.
        std::fs::write(&lrc, "[ar:Only tags]").unwrap();
        assert!(!put_beside(&track, "Newer"));
        assert_eq!(std::fs::read_to_string(&lrc).unwrap(), "[ar:Only tags]");
    }
}
