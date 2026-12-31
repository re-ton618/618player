//! What Discord shows of what plays ("Listening to"), as the user chose.
//! Kept as a few lines of text: the second says whether anything shows at
//! all, which is all that older versions of the app read of it. A line this
//! version does not know is passed over, and one that is missing is the
//! default.

use super::{Paused, StoreResult, choices, take_up, yes_or_no};
use crate::settings::arranged;

const HEADER: &str = "618player-discord-v1";
const FILE: &str = "discord-v1.txt";

choice! {
    /// What a line of the activity says. Discord has three: the first is
    /// large, and the third shows beside the cover.
    Line {
        Title: "Title", "title";
        Artist: "Artist", "artist";
        Album: "Album", "album";
    }
}

choice! {
    /// What Discord's member list says after "Listening to".
    Member {
        /// The activity's first line.
        First: "First line", "first";
        Second: "Second line", "second";
        /// The app's name.
        App: "618 Player", "app";
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Preferences {
    /// What plays shows on Discord at all.
    pub(crate) shown: bool,
    /// The lines shown, in their order: never none, and none twice.
    pub(crate) lines: Vec<Line>,
    /// The album's cover, looked up on iTunes; else the app's icon, and
    /// nothing is looked up.
    pub(crate) cover: bool,
    /// How far the song is.
    pub(crate) progress: bool,
    pub(crate) paused: Paused,
    pub(crate) member: Member,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            shown: true,
            lines: Line::ALL.to_vec(),
            cover: true,
            progress: true,
            paused: Paused::Briefly,
            member: Member::First,
        }
    }
}

/// What the user chose last, or the defaults.
pub(crate) fn saved() -> Preferences {
    super::saved("Discord", FILE, parse)
}

/// Keeps `preferences` for the next launch.
pub(crate) fn save(preferences: &Preferences) {
    super::save("Discord", FILE, &format(preferences));
}

fn parse(contents: &str) -> StoreResult<Preferences> {
    let mut read = Preferences::default();
    for (key, value) in choices(contents, HEADER)? {
        match key {
            "shown" => take_up(&mut read.shown, yes_or_no(value)),
            "lines" => {
                let lines = value.split(',').filter_map(Line::from_slug);
                take_up(&mut read.lines, arranged::restored(lines, |line| *line));
            }
            "cover" => take_up(&mut read.cover, yes_or_no(value)),
            "progress" => take_up(&mut read.progress, yes_or_no(value)),
            "paused" => take_up(&mut read.paused, Paused::from_slug(value)),
            "member" => take_up(&mut read.member, Member::from_slug(value)),
            _ => {}
        }
    }
    Ok(read)
}

fn format(preferences: &Preferences) -> String {
    let Preferences { shown, lines, cover, progress, paused, member } = preferences;
    let lines: Vec<_> = lines.iter().map(|line| line.slug()).collect();
    format!(
        "{HEADER}\nshown={shown}\nlines={}\ncover={cover}\nprogress={progress}\npaused={}\nmember={}\n",
        lines.join(","),
        paused.slug(),
        member.slug(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_of_an_older_version_is_read_and_an_older_version_reads_this_ones() {
        for shown in [true, false] {
            let old = format!("{HEADER}\nshown={shown}\n");
            let read = parse(&old).unwrap();
            assert_eq!(read, Preferences { shown, ..Preferences::default() });
            assert!(format(&read).starts_with(&old));
        }
        assert!(parse("618player-discord-v9\nshown=false\n").is_err());
    }

    #[test]
    fn every_choice_comes_back_as_it_was_kept() {
        for (paused, member) in Paused::ALL.into_iter().zip(Member::ALL) {
            let chosen = Preferences {
                shown: false,
                lines: vec![Line::Album, Line::Title],
                cover: false,
                progress: false,
                paused,
                member,
            };
            assert_eq!(parse(&format(&chosen)).unwrap(), chosen);
        }
    }

    #[test]
    fn a_bad_value_or_an_unknown_line_loses_nothing_else() {
        let read = |lines: &str| parse(&format!("{HEADER}\n{lines}")).unwrap();
        let tampered = read("shown=maybe\nsparkle=yes\n\nlines=album,album,lyrics,title\ncover=false\nmember=7\n");
        let expected = Preferences {
            lines: vec![Line::Album, Line::Title],
            cover: false,
            ..Preferences::default()
        };
        assert_eq!(tampered, expected);
        assert_eq!(read("lines=\n").lines, Line::ALL);
    }
}
