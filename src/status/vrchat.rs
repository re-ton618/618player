//! What VRChat's chatbox shows of what plays, over the user's head, as the
//! user chose; and the text that makes of a song. The parts, their styles
//! and their defaults are those of the media module of VRCOSC
//! (<https://github.com/VolcanicArts/VRCOSC>, GPL-3.0), which this is
//! ported from.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use super::{Credits, Paused, StoreResult, choices, take_up, yes_or_no};
use crate::library::values;
use crate::names;
use crate::settings::arranged;

const HEADER: &str = "618player-vrchat-v1";
const FILE: &str = "vrchat-v1.txt";
/// Where VRChat listens unless it was started to listen elsewhere.
const PORT: u16 = 9000;
/// What makes the chatbox small, behind its text.
const SMALL: &str = "\u{3}\u{1f}";

/// The most a chatbox takes, in UTF-16 units.
pub(crate) const MOST_TEXT: usize = 144;
/// The most lines it shows.
pub(crate) const MOST_LINES: usize = 9;
/// The most characters of the user's own words.
pub(crate) const MOST_WORDS: usize = 60;
/// The most characters of a name that are looked at: more than a chatbox
/// takes, and little however long a tag was made.
const MOST_NAME: usize = 256;

choice! {
    /// What the chatbox can say of what plays.
    Part {
        /// Where the song is, and how long it is ([`Time`]).
        Time: "Time", "time";
        Artist: "Artist", "artist";
        Title: "Title", "title";
        /// How far it is, drawn ([`Bar`]).
        Progress: "Progress", "progress";
        Album: "Album", "album";
        AlbumArtist: "Album artist", "album-artist";
        Genre: "Genre", "genre";
        TrackNumber: "Track number", "track-number";
        Volume: "Volume", "volume";
        /// The user's own words ([`Preferences::words`]).
        Words: "Your text", "words";
    }
}

impl Part {
    /// Whether it is written as a name is, and not as a sign.
    const fn is_name(self) -> bool {
        match self {
            Self::Artist | Self::Title | Self::Album | Self::AlbumArtist | Self::Genre | Self::Words => true,
            Self::Time | Self::Progress | Self::TrackNumber | Self::Volume => false,
        }
    }
}

/// A part that shows, and whether it starts a line of its own: else it
/// follows the one before it on its line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Placed {
    pub(crate) part: Part,
    pub(crate) new_line: bool,
}

choice! {
    /// What stands between two parts of one line.
    Between {
        Dash: "-", "dash";
        Dot: "\u{b7}", "dot";
        Bar: "|", "bar";
        Space: "Space", "space";
    }
}

impl Between {
    const fn text(self) -> &'static str {
        match self {
            Self::Dash => " - ",
            Self::Dot => " \u{b7} ",
            Self::Bar => " | ",
            Self::Space => " ",
        }
    }
}

choice! {
    /// How the time is written.
    Time {
        Both: "[0:42/3:10]", "both";
        Elapsed: "[0:42]", "elapsed";
        Left: "[-2:28]", "left";
    }
}

choice! {
    /// How the progress is drawn.
    Bar {
        /// VRCOSC's.
        Line: "┣━━━●━━━━━━┫", "line";
        Blocks: "▓▓▓▓░░░░░░", "blocks";
        Dots: "●●●●○○○○○○", "dots";
        Percent: "42%", "percent";
    }
}

choice! {
    Letters {
        AsWritten: "As written", "as-written";
        Upper: "Upper case", "upper";
        Lower: "Lower case", "lower";
    }
}

choice! {
    /// What becomes of a name (title, artist, album, ...) longer than
    /// [`LONG_NAME`] characters.
    Long {
        Whole: "Whole", "whole";
        /// Its beginning and an ellipsis.
        Cut: "Cut short", "cut";
        /// It goes by, a few characters on at each update.
        Scroll: "Scrolling", "scroll";
    }
}

pub(crate) const LONG_NAME: usize = 24;

choice! {
    /// How often the chatbox is told anew at most.
    Pace {
        /// VRCOSC's: no faster, or VRChat mutes the sender.
        Fast: "1.5 s", "fast";
        Normal: "3 s", "normal";
        Slow: "5 s", "slow";
        Slowest: "10 s", "slowest";
    }
}

impl Pace {
    pub(crate) const fn every(self) -> Duration {
        Duration::from_millis(match self {
            Self::Fast => 1_500,
            Self::Normal => 3_000,
            Self::Slow => 5_000,
            Self::Slowest => 10_000,
        })
    }
}

/// What the queue does at its end, as the avatar's `Repeat` counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Repeat {
    Off = 0,
    One = 1,
    All = 2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Preferences {
    /// What plays shows in VRChat. Off, nothing of VRChat's runs at all,
    /// whatever else is chosen.
    pub(crate) shown: bool,
    /// The parts shown, in their order: never none, and none twice. The
    /// first starts a line, as there is none before it.
    pub(crate) parts: Vec<Placed>,
    pub(crate) words: String,
    pub(crate) between: Between,
    pub(crate) time: Time,
    pub(crate) bar: Bar,
    pub(crate) letters: Letters,
    pub(crate) long: Long,
    /// The chatbox is as small as VRChat draws one.
    pub(crate) small: bool,
    pub(crate) paused: Paused,
    /// A new song is announced as such for a few seconds.
    pub(crate) announce: bool,
    pub(crate) pace: Pace,
    /// Nothing shows in the worlds of the chatbox club list, which is
    /// fetched for it.
    pub(crate) quiet_in_clubs: bool,
    /// Paused music plays while VRChat goes from one world to another.
    pub(crate) between_worlds: bool,
    /// The avatar's `VRCOSC/Media/...` parameters show what plays and
    /// control it.
    pub(crate) avatar: bool,
    /// Where VRChat listens.
    pub(crate) address: SocketAddr,
}

impl Default for Preferences {
    fn default() -> Self {
        let placed = |part, new_line| Placed { part, new_line };
        Self {
            shown: false,
            parts: vec![
                placed(Part::Time, true),
                placed(Part::Artist, true),
                placed(Part::Title, false),
                placed(Part::Progress, true),
            ],
            words: String::new(),
            between: Between::Dash,
            time: Time::Both,
            bar: Bar::Line,
            letters: Letters::AsWritten,
            long: Long::Whole,
            small: false,
            paused: Paused::Briefly,
            announce: false,
            pace: Pace::Fast,
            quiet_in_clubs: false,
            between_worlds: false,
            avatar: false,
            address: SocketAddr::from((Ipv4Addr::LOCALHOST, PORT)),
        }
    }
}

impl Preferences {
    fn place(&self, part: Part) -> Option<usize> {
        self.parts.iter().position(|placed| placed.part == part)
    }

    pub(crate) fn shows(&self, part: Part) -> bool {
        self.place(part).is_some()
    }

    /// Whether two parts stand on one line, with [`Self::between`] there.
    pub(crate) fn shares_a_line(&self) -> bool {
        self.parts.iter().skip(1).any(|placed| !placed.new_line)
    }

    /// Whether a part is shown that [`Self::letters`] and [`Self::long`]
    /// are of.
    pub(crate) fn shows_a_name(&self) -> bool {
        self.parts.iter().any(|placed| placed.part.is_name())
    }

    /// Shows `part` after the others, on a line of its own, or hides it:
    /// the one after it then starts the line it started. The last one shown
    /// stays. True when that changed anything.
    pub(crate) fn toggle(&mut self, part: Part) -> bool {
        let Some(at) = self.place(part) else {
            return arranged::toggle(&mut self.parts, Placed { part, new_line: true });
        };
        let hidden = self.parts[at];
        let changed = arranged::toggle(&mut self.parts, hidden);
        if changed
            && hidden.new_line
            && let Some(next) = self.parts.get_mut(at)
        {
            next.new_line = true;
        }
        changed
    }

    /// Moves `part` a place earlier or later. The lines stay as long as
    /// they are: it trades places with its neighbour, and leaves it what
    /// starts a line. True when that changed anything.
    pub(crate) fn shift(&mut self, part: Part, earlier: bool) -> bool {
        let Some(at) = self.place(part) else {
            return false;
        };
        let moved = self.parts[at];
        if !arranged::shift(&mut self.parts, &moved, earlier) {
            return false;
        }
        let to = if earlier { at - 1 } else { at + 1 };
        self.parts[to].new_line = self.parts[at].new_line;
        self.parts[at].new_line = moved.new_line;
        true
    }

    /// Has `part` start a line of its own, or follow the one before it
    /// again; the first always starts one. True when that changed anything.
    pub(crate) fn break_line(&mut self, part: Part) -> bool {
        match self.place(part) {
            None | Some(0) => false,
            Some(at) => {
                self.parts[at].new_line = !self.parts[at].new_line;
                true
            }
        }
    }
}

/// What the user chose last, or the defaults.
pub(crate) fn saved() -> Preferences {
    super::saved("VRChat", FILE, parse)
}

/// Keeps `preferences` for the next launch.
pub(crate) fn save(preferences: &Preferences) {
    super::save("VRChat", FILE, &format(preferences));
}

fn parse(contents: &str) -> StoreResult<Preferences> {
    let mut read = Preferences::default();
    for (key, value) in choices(contents, HEADER)? {
        match key {
            "shown" => take_up(&mut read.shown, yes_or_no(value)),
            "parts" => take_up(&mut read.parts, read_parts(value)),
            "words" => read.words = one_line(value, MOST_WORDS),
            "between" => take_up(&mut read.between, Between::from_slug(value)),
            "time" => take_up(&mut read.time, Time::from_slug(value)),
            "bar" => take_up(&mut read.bar, Bar::from_slug(value)),
            "letters" => take_up(&mut read.letters, Letters::from_slug(value)),
            "long" => take_up(&mut read.long, Long::from_slug(value)),
            "small" => take_up(&mut read.small, yes_or_no(value)),
            "paused" => take_up(&mut read.paused, Paused::from_slug(value)),
            "announce" => take_up(&mut read.announce, yes_or_no(value)),
            "pace" => take_up(&mut read.pace, Pace::from_slug(value)),
            "quiet-in-clubs" => take_up(&mut read.quiet_in_clubs, yes_or_no(value)),
            "between-worlds" => take_up(&mut read.between_worlds, yes_or_no(value)),
            "avatar" => take_up(&mut read.avatar, yes_or_no(value)),
            "address" => take_up(&mut read.address, read_address(value)),
            _ => {}
        }
    }
    Ok(read)
}

/// The parts of a file: apart by commas, those that start a line behind a
/// plus. None when it names none.
fn read_parts(value: &str) -> Option<Vec<Placed>> {
    let named = value.split(',').filter_map(|word| {
        let (new_line, slug) = word.strip_prefix('+').map_or((false, word), |slug| (true, slug));
        Part::from_slug(slug).map(|part| Placed { part, new_line })
    });
    let mut parts = arranged::restored(named, |placed| placed.part)?;
    parts[0].new_line = true;
    Some(parts)
}

fn format(preferences: &Preferences) -> String {
    let Preferences {
        shown,
        parts,
        words,
        between,
        time,
        bar,
        letters,
        long,
        small,
        paused,
        announce,
        pace,
        quiet_in_clubs,
        between_worlds,
        avatar,
        address,
    } = preferences;
    let parts: Vec<_> = parts
        .iter()
        .map(|placed| format!("{}{}", if placed.new_line { "+" } else { "" }, placed.part.slug()))
        .collect();
    format!(
        "{HEADER}\n\
         shown={shown}\n\
         parts={parts}\n\
         words={words}\n\
         between={between}\n\
         time={time}\n\
         bar={bar}\n\
         letters={letters}\n\
         long={long}\n\
         small={small}\n\
         paused={paused}\n\
         announce={announce}\n\
         pace={pace}\n\
         quiet-in-clubs={quiet_in_clubs}\n\
         between-worlds={between_worlds}\n\
         avatar={avatar}\n\
         address={address}\n",
        parts = parts.join(","),
        words = one_line(words, MOST_WORDS),
        between = between.slug(),
        time = time.slug(),
        bar = bar.slug(),
        letters = letters.slug(),
        long = long.slug(),
        paused = paused.slug(),
        pace = pace.slug(),
        address = write_address(*address),
    )
}

/// The address the user typed: an IPv4 one, whose port is VRChat's usual
/// one when left out. None of what no VRChat could be at.
pub(crate) fn read_address(typed: &str) -> Option<SocketAddr> {
    let typed = typed.trim();
    let address = typed
        .parse::<SocketAddrV4>()
        .or_else(|_| typed.parse().map(|ip: Ipv4Addr| SocketAddrV4::new(ip, PORT)))
        .ok()?;
    let ip = address.ip();
    let nowhere = ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() || address.port() == 0;
    (!nowhere).then_some(SocketAddr::V4(address))
}

/// `address` as the user types it.
pub(crate) fn write_address(address: SocketAddr) -> String {
    if address.port() == PORT {
        address.ip().to_string()
    } else {
        address.to_string()
    }
}

/// A song at one moment, to be written of.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Moment<'a> {
    pub(crate) title: &'a str,
    pub(crate) artist: Option<&'a str>,
    pub(crate) album: Option<&'a str>,
    pub(crate) credits: &'a Credits,
    pub(crate) duration_ms: Option<u64>,
    pub(crate) position_ms: u64,
    pub(crate) playing: bool,
    /// In percent.
    pub(crate) volume: u8,
    /// It has just begun, and is announced.
    pub(crate) announced: bool,
    /// How many updates the song was shown for before this one: how far a
    /// long name has gone by.
    pub(crate) turn: u32,
}

/// What a part says.
struct Said {
    text: String,
    /// It is a name, which is shortened when the whole is too long; the
    /// time and the signs never are.
    name: bool,
}

/// The chatbox's text for `moment`: lines parted by `\n`, within
/// [`MOST_TEXT`] and [`MOST_LINES`]. Empty when nothing is to be said.
pub(crate) fn compose(preferences: &Preferences, moment: &Moment<'_>) -> String {
    let announced = moment.announced && moment.playing;
    let head = |text: &str| vec![Said { text: text.to_owned(), name: false }];
    let mut lines: Vec<Vec<Said>> = Vec::new();
    if announced {
        lines.push(head("Now Playing"));
    } else if !moment.playing && !preferences.shows(Part::Time) {
        lines.push(head("[Paused]"));
    }
    // The first part starts a line, under what heads the text.
    let mut starts = true;
    for placed in &preferences.parts {
        starts |= placed.new_line;
        let Some(text) = say(placed.part, preferences, moment, announced) else {
            continue;
        };
        let said = Said { text, name: placed.part.is_name() };
        // What is one line too many goes on along the last.
        let full = lines.len() == MOST_LINES;
        match lines.last_mut() {
            Some(line) if !starts || full => line.push(said),
            _ => lines.push(vec![said]),
        }
        starts = false;
    }
    let most = if preferences.small { MOST_TEXT - SMALL.len() } else { MOST_TEXT };
    let between = preferences.between.text();
    shorten_names(&mut lines, between, most);
    let lines: Vec<String> = lines
        .iter()
        .map(|line| line.iter().map(|said| said.text.as_str()).collect::<Vec<_>>().join(between))
        .collect();
    lines.join("\n")
}

/// What `part` says of `moment`; none when that is nothing.
fn say(part: Part, preferences: &Preferences, moment: &Moment<'_>, announced: bool) -> Option<String> {
    let name = |written: &str| Some(name(written, preferences, moment.turn)).filter(|name| !name.is_empty());
    let duration = moment.duration_ms.filter(|&duration| duration > 0);
    let position = moment.position_ms.min(duration.unwrap_or(u64::MAX));
    match part {
        Part::Time if announced => None,
        Part::Time if !moment.playing => Some("[Paused]".to_owned()),
        Part::Time => time(preferences.time, position, duration),
        Part::Progress if announced || !moment.playing => None,
        Part::Progress => {
            duration.map(|duration| bar(preferences.bar, position as f64 / duration as f64))
        }
        Part::Title => name(moment.title),
        Part::Artist => name(moment.artist?),
        Part::Album => name(moment.album?),
        Part::AlbumArtist => name(moment.credits.album_artist.as_deref()?),
        Part::Genre => {
            let genres = moment.credits.genre.as_deref()?;
            name(&values::split(genres).collect::<Vec<_>>().join(", "))
        }
        Part::TrackNumber => moment.credits.track_number.map(|number| format!("#{number}")),
        Part::Volume => Some(format!("Vol {}%", moment.volume)),
        Part::Words => name(&preferences.words),
    }
}

/// The time at `position` of `duration`, in milliseconds; none of what is
/// left while there is no knowing.
fn time(style: Time, position: u64, duration: Option<u64>) -> Option<String> {
    let position = position / 1000;
    let duration = duration.map(|duration| duration / 1000);
    match (style, duration) {
        (Time::Both, Some(duration)) => Some(format!("[{}/{}]", clock(position), clock(duration))),
        (Time::Both, None) | (Time::Elapsed, _) => Some(format!("[{}]", clock(position))),
        (Time::Left, Some(duration)) => Some(format!("[-{}]", clock(duration - position))),
        (Time::Left, None) => None,
    }
}

/// "3:10", or "1:02:03" from an hour on.
fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// `progress`, 0 to 1, drawn.
fn bar(style: Bar, progress: f64) -> String {
    /// How many signs a bar is long.
    const LONG: usize = 10;
    let of = |most: usize| (most as f64 * progress).round() as usize;
    let filled = |full: &str, empty: &str| full.repeat(of(LONG)) + &empty.repeat(LONG - of(LONG));
    match style {
        Bar::Line => {
            let dot = of(LONG - 1);
            format!("┣{}●{}┫", "━".repeat(dot), "━".repeat(LONG - 1 - dot))
        }
        Bar::Blocks => filled("▓", "░"),
        Bar::Dots => filled("●", "○"),
        Bar::Percent => format!("{}%", of(100)),
    }
}

/// A name as `preferences` have it shown at the `turn`th update.
fn name(written: &str, preferences: &Preferences, turn: u32) -> String {
    /// How many characters a name goes by at each update.
    const STEP: usize = 3;
    /// What is between its end and its beginning, which comes after.
    const GAP: &str = "   ";
    let name = one_line(written.trim(), MOST_NAME);
    let name = match preferences.letters {
        Letters::AsWritten => name,
        Letters::Upper => name.to_uppercase(),
        Letters::Lower => name.to_lowercase(),
    };
    let length = name.chars().count();
    if length <= LONG_NAME {
        return name.trim().to_owned();
    }
    match preferences.long {
        Long::Whole => name.trim().to_owned(),
        Long::Cut => cut(&name, LONG_NAME, |_| 1),
        Long::Scroll => {
            let round = length + GAP.len();
            let gone = turn as usize % round * STEP % round;
            name.chars().chain(GAP.chars()).cycle().skip(gone).take(LONG_NAME).collect()
        }
    }
}

/// `written` on one line, with nothing in it that is not seen, and no
/// longer than `most` characters.
fn one_line(written: &str, most: usize) -> String {
    let spaced: String = written
        .chars()
        .take(MOST_NAME)
        .map(|c| if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { ' ' } else { c })
        .collect();
    names::shown(&spaced, most)
}

/// The beginning of `name` and an ellipsis, `most` long as `length` counts
/// a character.
fn cut(name: &str, most: usize, length: impl Fn(char) -> usize) -> String {
    let mut left = most - 1;
    let mut end = 0;
    for (at, c) in name.char_indices() {
        let Some(rest) = left.checked_sub(length(c)) else {
            break;
        };
        left = rest;
        end = at + c.len_utf8();
    }
    // Nor a space, nor what would have joined it to the next, before it.
    let kept = name[..end].trim_end_matches([' ', '\u{200d}']);
    format!("{kept}\u{2026}")
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Shortens the longest names of `lines` to one length, so that the whole
/// is within `most` UTF-16 units; the shorter ones stay whole.
fn shorten_names(lines: &mut [Vec<Said>], between: &str, most: usize) {
    let mut signs = lines.len().saturating_sub(1);
    let mut lengths = Vec::new();
    for line in &*lines {
        signs += (line.len() - 1) * units(between);
        for said in line {
            if said.name {
                lengths.push(units(&said.text));
            } else {
                signs += units(&said.text);
            }
        }
    }
    // All the signs there are at once leave each name a few characters.
    let mut room = most - signs;
    lengths.sort_unstable();
    let mut names = lengths.len();
    for length in lengths {
        let share = room / names;
        if length > share {
            for said in lines.iter_mut().flatten().filter(|said| said.name && units(&said.text) > share) {
                said.text = cut(&said.text, share, char::len_utf16);
            }
            return;
        }
        room -= length;
        names -= 1;
    }
}

/// `text`, as [`compose`] makes it, the way VRChat takes it: its lines
/// parted as VRChat parts them and, for a `small` chatbox, what makes it
/// small behind it, for which that left room. Nothing stays nothing, which
/// clears it.
pub(crate) fn on_the_wire(text: &str, small: bool) -> String {
    let mut wire = text.replace('\n', "\u{b}");
    if small && !wire.is_empty() {
        wire.push_str(SMALL);
    }
    wire
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_CREDITS: Credits = Credits { album_artist: None, genre: None, track_number: None };

    fn moment(credits: &Credits) -> Moment<'_> {
        Moment {
            title: "Title",
            artist: Some("Artist"),
            album: Some("Album"),
            credits,
            duration_ms: Some(190_000),
            position_ms: 42_000,
            playing: true,
            volume: 80,
            announced: false,
            turn: 0,
        }
    }

    /// The parts a file calls `parts`, and the defaults.
    fn of(parts: &str) -> Preferences {
        Preferences { parts: read_parts(parts).unwrap(), ..Preferences::default() }
    }

    #[test]
    fn the_default_text_is_vrcoscs() {
        let text = compose(&Preferences::default(), &moment(&NO_CREDITS));
        assert_eq!(text, "[0:42/3:10]\nArtist - Title\n┣━━●━━━━━━━┫");
    }

    #[test]
    fn a_pause_and_a_new_song_say_so_in_place_of_the_time() {
        let paused = Moment { playing: false, ..moment(&NO_CREDITS) };
        let announced = Moment { announced: true, ..moment(&NO_CREDITS) };
        let default = Preferences::default();
        assert_eq!(compose(&default, &paused), "[Paused]\nArtist - Title");
        assert_eq!(compose(&default, &announced), "Now Playing\nArtist - Title");
        // Also where no time shows.
        let title = of("+title,progress");
        assert_eq!(compose(&title, &paused), "[Paused]\nTitle");
        assert_eq!(compose(&title, &announced), "Now Playing\nTitle");
        // A song that was paused as it began is paused.
        assert_eq!(compose(&title, &Moment { announced: true, ..paused }), "[Paused]\nTitle");
    }

    #[test]
    fn a_part_with_nothing_to_say_leaves_no_trace_but_its_line() {
        let unknown = Moment { artist: None, album: None, duration_ms: None, ..moment(&NO_CREDITS) };
        assert_eq!(compose(&Preferences::default(), &unknown), "[0:42]\nTitle");
        assert_eq!(compose(&of("+title,album,volume,+genre,words"), &unknown), "Title - Vol 80%");
        assert_eq!(compose(&of("+album,+track-number"), &unknown), "");
        let blank = Preferences { words: " \n ".to_owned(), ..of("+words,title") };
        assert_eq!(compose(&blank, &unknown), "Title");
        let left = Preferences { time: Time::Left, ..Preferences::default() };
        assert_eq!(compose(&left, &unknown), "Title");
    }

    #[test]
    fn the_credits_are_written_out() {
        let credits = Credits {
            album_artist: Some("Various".to_owned()),
            genre: Some("Rock; Pop".to_owned()),
            track_number: Some(4),
        };
        let preferences = Preferences { between: Between::Bar, ..of("+album-artist,genre,+track-number") };
        assert_eq!(compose(&preferences, &moment(&credits)), "Various | Rock, Pop\n#4");
    }

    #[test]
    fn the_time_never_passes_the_end_and_has_hours_when_it_needs_them() {
        let hour = Some(3_723_000);
        assert_eq!(time(Time::Both, 42_900, hour).as_deref(), Some("[0:42/1:02:03]"));
        assert_eq!(time(Time::Left, 42_000, Some(190_000)).as_deref(), Some("[-2:28]"));
        let past = Moment { position_ms: 500_000, ..moment(&NO_CREDITS) };
        assert_eq!(compose(&of("+time,+progress"), &past), "[3:10/3:10]\n┣━━━━━━━━━●┫");
        let left = Preferences { time: Time::Left, bar: Bar::Percent, ..of("+time,progress") };
        assert_eq!(compose(&left, &past), "[-0:00] - 100%");
    }

    #[test]
    fn a_bar_is_as_long_at_any_time() {
        for (style, start, end) in [
            (Bar::Line, "┣●━━━━━━━━━┫", "┣━━━━━━━━━●┫"),
            (Bar::Blocks, "░░░░░░░░░░", "▓▓▓▓▓▓▓▓▓▓"),
            (Bar::Dots, "○○○○○○○○○○", "●●●●●●●●●●"),
        ] {
            assert_eq!((bar(style, 0.0).as_str(), bar(style, 1.0).as_str()), (start, end));
        }
        assert_eq!(bar(Bar::Blocks, 0.42), "▓▓▓▓░░░░░░");
    }

    #[test]
    fn names_too_long_for_a_chatbox_are_shortened_and_nothing_else_is() {
        for long in ["x".repeat(300), "\u{1f3b5}".repeat(300)] {
            for small in [false, true] {
                let preferences = Preferences { small, ..Preferences::default() };
                let text = compose(&preferences, &Moment { title: &long, ..moment(&NO_CREDITS) });
                let wire = on_the_wire(&text, small);
                assert!((MOST_TEXT - 2..=MOST_TEXT).contains(&units(&wire)), "{wire}");
                assert!(text.starts_with("[0:42/3:10]\nArtist - "));
                assert!(text.ends_with("\u{2026}\n┣━━●━━━━━━━┫"));
                assert!(wire.contains(&text.replace('\n', "\u{b}")));
            }
        }
        // Two long ones have as much each.
        let (artist, title) = ("a".repeat(300), "t".repeat(300));
        let both = Moment { artist: Some(&artist), title: &title, ..moment(&NO_CREDITS) };
        let text = compose(&Preferences::default(), &both);
        assert_eq!(text.matches('a').count(), text.matches('t').count());
        assert!(units(&text) <= MOST_TEXT && text.matches('a').count() > 50);
    }

    #[test]
    fn everything_at_once_still_fits() {
        let long = "\u{1f3b5}".repeat(300);
        let credits = Credits {
            album_artist: Some(long.clone()),
            genre: Some(long.clone()),
            track_number: Some(u32::MAX),
        };
        let mut preferences = Preferences { words: long.clone(), small: true, ..Preferences::default() };
        preferences.parts = Part::ALL.map(|part| Placed { part, new_line: true }).to_vec();
        let moment = Moment {
            title: &long,
            artist: Some(&long),
            album: Some(&long),
            duration_ms: Some(u64::MAX),
            position_ms: u64::MAX,
            volume: 100,
            ..moment(&credits)
        };
        for announced in [false, true] {
            let text = compose(&preferences, &Moment { announced, ..moment });
            assert!(units(&text) <= MOST_TEXT - SMALL.len(), "{text}");
            assert_eq!(text.lines().count(), MOST_LINES);
            assert_eq!(text.matches('\u{2026}').count(), 6);
        }
    }

    #[test]
    fn a_tag_breaks_no_line_and_hides_nothing() {
        let tag = Moment { title: "One\nTwo\u{b}\u{3}\u{1f}\u{202e}", ..moment(&NO_CREDITS) };
        assert_eq!(compose(&of("+title"), &tag), "One Two");
    }

    #[test]
    fn a_long_name_is_cut_or_goes_by_and_comes_around() {
        let title = "abcdefghijklmnopqrstuvwxyz";
        let at = |long, turn| {
            let preferences = Preferences { long, letters: Letters::Upper, ..of("+title") };
            compose(&preferences, &Moment { title, turn, ..moment(&NO_CREDITS) })
        };
        assert_eq!(at(Long::Whole, 0), "ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        assert_eq!(at(Long::Cut, 5), "ABCDEFGHIJKLMNOPQRSTUVW\u{2026}");
        assert_eq!(at(Long::Scroll, 0), "ABCDEFGHIJKLMNOPQRSTUVWX");
        assert_eq!(at(Long::Scroll, 1), "DEFGHIJKLMNOPQRSTUVWXYZ ");
        assert_eq!(at(Long::Scroll, 3), "JKLMNOPQRSTUVWXYZ   ABCD");
        assert_eq!(at(Long::Scroll, u32::MAX).chars().count(), LONG_NAME);
        // One that fits stays where it is.
        let short = Preferences { long: Long::Scroll, ..of("+title") };
        assert_eq!(compose(&short, &Moment { turn: 7, ..moment(&NO_CREDITS) }), "Title");
    }

    #[test]
    fn a_small_chatbox_has_its_mark_behind_the_text_and_an_empty_one_none() {
        assert_eq!(on_the_wire("a\nb", false), "a\u{b}b");
        assert_eq!(on_the_wire("a\nb", true), "a\u{b}b\u{3}\u{1f}");
        assert_eq!(on_the_wire("", true), "");
    }

    #[test]
    fn an_address_is_read_as_it_is_written() {
        for (typed, address, written) in [
            ("192.168.1.20", "192.168.1.20:9000", "192.168.1.20"),
            (" 127.0.0.1:9000 ", "127.0.0.1:9000", "127.0.0.1"),
            ("10.0.0.2:9010", "10.0.0.2:9010", "10.0.0.2:9010"),
        ] {
            let read = read_address(typed).unwrap();
            assert_eq!(read, address.parse().unwrap());
            assert_eq!(write_address(read), written);
        }
        for bad in [
            "", "localhost", "192.168.1", "192.168.1.256", "1.2.3.4:", "1.2.3.4:0", "1.2.3.4:70000", "::1",
            "[::1]:9000", "0.0.0.0", "255.255.255.255",
        ] {
            assert_eq!(read_address(bad), None, "{bad}");
        }
    }

    #[test]
    fn every_choice_comes_back_as_it_was_kept() {
        let chosen = Preferences {
            shown: true,
            words: "a=b, +c ".to_owned(),
            between: Between::Space,
            time: Time::Left,
            bar: Bar::Dots,
            letters: Letters::Lower,
            long: Long::Scroll,
            small: true,
            paused: Paused::Kept,
            announce: true,
            pace: Pace::Slowest,
            quiet_in_clubs: true,
            between_worlds: true,
            avatar: true,
            address: "192.168.1.20:9001".parse().unwrap(),
            ..of("+words,album-artist,+track-number")
        };
        assert_eq!(parse(&format(&chosen)).unwrap(), chosen);
        let default = Preferences::default();
        assert_eq!(parse(&format(&default)).unwrap(), default);
    }

    #[test]
    fn a_tampered_file_loses_only_what_is_wrong_in_it() {
        let read = |lines: &str| parse(&format!("{HEADER}\n{lines}")).unwrap();
        let tampered =
            read("shown=true\nbar=wavy\nsparkle=yes\naddress=nowhere\nparts=title,lyrics,+title,+artist,title\npace=slow\n");
        let expected = Preferences { shown: true, pace: Pace::Slow, ..of("+title,+artist") };
        assert_eq!(tampered, expected);
        for none in ["parts=\n", "parts=lyrics,+\n"] {
            assert_eq!(read(none), Preferences::default());
        }
        assert!(parse("618player-vrchat-v9\nshown=true\n").is_err());
    }

    #[test]
    fn parts_change_places_and_the_lines_stay() {
        let mut chosen = Preferences::default();
        assert!(chosen.shift(Part::Title, true));
        assert_eq!(chosen.parts, of("+time,+title,artist,+progress").parts);
        assert!(chosen.shift(Part::Time, false));
        assert_eq!(chosen.parts, of("+title,+time,artist,+progress").parts);
        assert!(!chosen.shift(Part::Title, true));
        assert!(!chosen.shift(Part::Album, true));

        // What followed a part that started a line starts it now.
        assert!(chosen.toggle(Part::Time));
        assert_eq!(chosen.parts, of("+title,+artist,+progress").parts);
        assert!(chosen.break_line(Part::Artist));
        assert!(!chosen.break_line(Part::Title));
        assert_eq!(chosen.parts, of("+title,artist,+progress").parts);

        assert!(chosen.toggle(Part::Title) && chosen.toggle(Part::Artist));
        assert!(!chosen.toggle(Part::Progress));
        assert!(chosen.toggle(Part::Volume));
        assert_eq!(chosen.parts, of("+progress,+volume").parts);
    }
}
