//! What played in the rooms this player was a guest of, kept beside the
//! workspace for the next launch: a line a track, the last first, its name,
//! who it is by, its album and its year between tabs.

use std::fs;
use std::path::{Path, PathBuf};

use super::{kept, Song, MOST_PLAYED, MOST_TITLE};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-room-played-v1";

/// What had played when the last run kept it; nothing at first.
pub(super) fn saved() -> Vec<Song> {
    match load_from(&played_path()) {
        Ok(played) => played.unwrap_or_default(),
        Err(error) => {
            eprintln!("Room history restore failed: {error}");
            Vec::new()
        }
    }
}

/// Keeps `played` for the next launch.
pub(super) fn save(played: &[Song]) {
    if let Err(error) = save_to(&played_path(), played) {
        eprintln!("Room history save failed: {error}");
    }
}

fn played_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/room-played-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<Vec<Song>>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

/// The tracks `contents` write, no more of them and none longer than is
/// kept. A line that writes no track is passed over: the rest still played.
fn parse(contents: &str) -> StoreResult<Vec<Song>> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown room history header".into());
    }
    Ok(lines.filter_map(song).take(MOST_PLAYED).collect())
}

fn song(line: &str) -> Option<Song> {
    let mut fields = line.split('\t');
    let mut field = || fields.next().map(|field| kept(field, MOST_TITLE));
    let (title, artist, album) = (field()?, field()?, field()?);
    // No year is an empty field, and one that is no year is none.
    let year = fields.next()?.parse().ok();
    Some(Song {
        title,
        artist,
        album,
        year,
    })
}

fn save_to(path: &Path, played: &[Song]) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // What is kept of a field has no tab and no line end in it.
    let field = |field: &str| kept(field, MOST_TITLE);
    let mut contents = format!("{HEADER}\n");
    for song in played.iter().take(MOST_PLAYED) {
        let year = song.year.map(|year| year.to_string()).unwrap_or_default();
        let (title, artist, album) = (field(&song.title), field(&song.artist), field(&song.album));
        contents.push_str(&format!("{title}\t{artist}\t{album}\t{year}\n"));
    }
    fs::write(path, contents)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    fn song(title: &str, year: Option<u32>) -> Song {
        Song {
            title: title.to_owned(),
            artist: "Someone = \"S\"".to_owned(),
            album: String::new(),
            year,
        }
    }

    #[test]
    fn what_played_round_trips_a_line_a_track() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/played.txt");
        assert_eq!(load_from(&path).unwrap(), None);

        save_to(&path, &[]).unwrap();
        assert_eq!(load_from(&path).unwrap(), Some(Vec::new()));
        let played = [song("Two", None), song("", Some(1997)), song("One", Some(2004))];
        save_to(&path, &played).unwrap();
        assert_eq!(load_from(&path).unwrap().as_deref(), Some(played.as_slice()));

        // A tab or a line end in a name would break its line: neither is kept.
        save_to(&path, &[song("A\tB\nC", None)]).unwrap();
        assert_eq!(load_from(&path).unwrap().unwrap()[0].title, "ABC");
    }

    #[test]
    fn what_is_read_is_no_more_than_is_kept_and_only_what_is_a_track() {
        let line = |title: &str| format!("{title}\tSomeone\tSongs\t1997\n");
        let long = format!("{HEADER}\n{}", line(&"x".repeat(MOST_TITLE + 9)));
        assert_eq!(parse(&long).unwrap()[0].title.len(), MOST_TITLE);
        let many = format!("{HEADER}\n{}", line("One").repeat(MOST_PLAYED + 9));
        assert_eq!(parse(&many).unwrap().len(), MOST_PLAYED);

        let odd = format!("{HEADER}\nno track\n{}One\t\t\tlong ago\n", line("Two"));
        let read = parse(&odd).unwrap();
        assert_eq!(read.len(), 2);
        assert_eq!((read[0].title.as_str(), read[0].year), ("Two", Some(1997)));
        assert_eq!((read[1].title.as_str(), read[1].year), ("One", None));

        assert!(parse("618player-room-played-v9\n").is_err());
        assert!(parse("").is_err());
    }
}
