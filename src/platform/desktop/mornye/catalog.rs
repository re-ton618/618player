//! The catalog a search for Mornye looks in: Deezer's public one, which
//! needs no account and names every track by an ISRC, the code Mornye's
//! services find the same recording by. Only what a track is called is
//! read here; fetching it is Mornye's. Asked with `curl`, which Windows 10,
//! macOS and Linux all have (as the cover Discord shows is).

use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::platform::mornye::Found;

const SEARCH: &str = "https://api.deezer.com/search/track";
const TRACK: &str = "https://api.deezer.com/track";
/// The tracks a search shows.
const MOST_FOUND: usize = 25;
/// How long the catalog has to answer, in seconds.
const ANSWER: &str = "8";

/// The tracks the catalog has for `query`, the likeliest first.
pub(super) fn search(query: &str) -> Result<Vec<Found>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let answer = get(SEARCH, &[("q", query), ("limit", &MOST_FOUND.to_string())])
        .ok_or("The catalog did not answer. Is this computer online?")?;
    found_in(&answer)
}

/// What Mornye is told of `found`, as its own tracks are written: with the
/// ISRC and where it stands on its album when the catalog tells them, and
/// without when it does not (Mornye then looks for it by its names).
pub(super) fn track(found: &Found) -> Value {
    let details = found
        .id
        .bytes()
        .all(|digit| digit.is_ascii_digit())
        .then(|| get(&format!("{TRACK}/{}", found.id), &[]))
        .flatten()
        .unwrap_or(Value::Null);
    track_of(found, &details)
}

fn track_of(found: &Found, details: &Value) -> Value {
    let Found {
        id,
        title,
        artist,
        album,
        seconds,
        cover,
        thumb: _,
    } = found;
    let mut track = json!({
        "id": format!("deezer:{id}"),
        "deezerId": id,
        "name": title,
        "artistName": artist,
        "albumName": album,
        "duration": seconds,
    });
    if let Some(cover) = cover {
        track["coverUrl"] = json!(cover);
    }
    let text = |name: &str| {
        details
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|told| !told.is_empty())
    };
    let number = |name: &str| details.get(name).and_then(Value::as_u64).filter(|&n| n > 0);
    for (name, told) in [
        ("isrc", text("isrc")),
        ("releaseDate", text("release_date")),
    ] {
        if let Some(told) = told {
            track[name] = json!(told);
        }
    }
    for (name, told) in [
        ("trackNumber", number("track_position")),
        ("discNumber", number("disk_number")),
    ] {
        if let Some(told) = told {
            track[name] = json!(told);
        }
    }
    track
}

/// The tracks of a search's answer, or what the catalog said was wrong
/// (it says so in an answer like any other).
fn found_in(answer: &Value) -> Result<Vec<Found>, String> {
    if let Some(error) = answer.get("error") {
        let said = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("it refused");
        return Err(format!("The catalog: {said}."));
    }
    let text = |value: &Value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|told| !told.is_empty())
            .map(str::to_owned)
    };
    let tracks = answer.get("data").and_then(Value::as_array);
    Ok(tracks
        .into_iter()
        .flatten()
        .filter_map(|track| {
            Some(Found {
                id: track.get("id")?.as_u64()?.to_string(),
                title: text(track.get("title")?)?,
                artist: text(track.get("artist")?.get("name")?)?,
                album: track
                    .get("album")
                    .and_then(|album| album.get("title"))
                    .and_then(text)
                    .unwrap_or_default(),
                seconds: track
                    .get("duration")
                    .and_then(Value::as_u64)
                    .map_or(0, |seconds| u32::try_from(seconds).unwrap_or(u32::MAX)),
                cover: track
                    .get("album")
                    .and_then(|album| album.get("cover_xl").or_else(|| album.get("cover_big")))
                    .and_then(text),
                thumb: track
                    .get("album")
                    .and_then(|album| album.get("cover_medium"))
                    .and_then(text),
            })
        })
        .take(MOST_FOUND)
        .collect())
}

/// The JSON at `url` asked with `parameters`, when there is any.
fn get(url: &str, parameters: &[(&str, &str)]) -> Option<Value> {
    let mut curl = Command::new("curl");
    curl.args([
        "--silent",
        "--fail",
        "--location",
        "--max-time",
        ANSWER,
        "--get",
    ])
    .arg(url);
    for (name, value) in parameters {
        curl.arg("--data-urlencode").arg(format!("{name}={value}"));
    }
    curl.stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// No console flashes up for it.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        curl.creation_flags(CREATE_NO_WINDOW);
    }
    let output = curl
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    serde_json::from_slice(&output.stdout).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer() -> Value {
        json!({
            "data": [
                {
                    "id": 3135556,
                    "title": " Harder, Better, Faster, Stronger ",
                    "duration": 224,
                    "artist": { "name": "Daft Punk" },
                    "album": {
                        "title": "Discovery",
                        "cover_medium": "https://covers.example/250.jpg",
                        "cover_big": "https://covers.example/500.jpg",
                        "cover_xl": "https://covers.example/1000.jpg",
                    },
                },
                // Nothing to call it by: left out.
                { "id": 7, "title": "", "artist": { "name": "Nobody" } },
                { "id": 8, "title": "Untitled", "artist": { "name": "Somebody" } },
            ],
            "total": 3,
        })
    }

    #[test]
    fn a_search_reads_what_each_track_is_called_and_leaves_out_the_nameless() {
        let found = found_in(&answer()).unwrap();
        assert_eq!(
            found,
            [
                Found {
                    id: "3135556".to_owned(),
                    title: "Harder, Better, Faster, Stronger".to_owned(),
                    artist: "Daft Punk".to_owned(),
                    album: "Discovery".to_owned(),
                    seconds: 224,
                    cover: Some("https://covers.example/1000.jpg".to_owned()),
                    thumb: Some("https://covers.example/250.jpg".to_owned()),
                },
                Found {
                    id: "8".to_owned(),
                    title: "Untitled".to_owned(),
                    artist: "Somebody".to_owned(),
                    album: String::new(),
                    seconds: 0,
                    cover: None,
                    thumb: None,
                },
            ]
        );
        assert_eq!(found_in(&json!({ "data": [] })), Ok(Vec::new()));
        assert_eq!(found_in(&json!({})), Ok(Vec::new()));
        assert_eq!(
            found_in(&json!({ "error": { "message": "Quota limit exceeded", "code": 4 } })),
            Err("The catalog: Quota limit exceeded.".to_owned())
        );
    }

    #[test]
    fn mornye_is_told_a_track_as_it_writes_its_own_with_the_isrc_when_there_is_one() {
        let found = found_in(&answer()).unwrap().remove(0);
        let details = json!({
            "isrc": "GBDUW0000059",
            "track_position": 4,
            "disk_number": 1,
            "release_date": "2001-03-07",
        });
        assert_eq!(
            track_of(&found, &details),
            json!({
                "id": "deezer:3135556",
                "deezerId": "3135556",
                "name": "Harder, Better, Faster, Stronger",
                "artistName": "Daft Punk",
                "albumName": "Discovery",
                "duration": 224,
                "coverUrl": "https://covers.example/1000.jpg",
                "isrc": "GBDUW0000059",
                "releaseDate": "2001-03-07",
                "trackNumber": 4,
                "discNumber": 1,
            })
        );
        // The catalog told nothing more: Mornye goes by the names.
        let bare = track_of(&found, &Value::Null);
        assert_eq!(bare.get("isrc"), None);
        assert_eq!(bare["name"], "Harder, Better, Faster, Stronger");
        assert_eq!(bare["duration"], 224);
    }
}
