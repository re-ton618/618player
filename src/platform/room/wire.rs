//! What the players of a room tell each other: frames on the one stream of
//! a guest's connection, each a length (four bytes, the big end first) and
//! that many bytes of JSON. A guest starts with [`Frame::Ask`]; the host
//! answers [`Frame::Accepted`] or [`Frame::Declined`] once its user has,
//! and after it has accepted, [`Frame::Told`] whenever what plays or who
//! is in the room changes, and [`Frame::Cover`] with the cover of what
//! plays.
//!
//! A room with sound says more. Who asks and who accepts each say they
//! speak of it (`"sound"`), which a player from before it neither says nor
//! minds; between two that do, the host offers the file of what plays and
//! of what follows ([`Frame::Offer`], then its hash, [`Frame::Sum`]),
//! says where what plays is by its own clock ([`Frame::State`]) and
//! answers a guest's [`Frame::Ping`] with that clock, and a guest says
//! which bytes of a file it wants next ([`Frame::Want`]). The files
//! themselves go on streams of their own, never in a frame ([`record`]).
//!
//! A guest its host lets ([`Frame::Lets`]) asks for tracks of its own to be
//! queued ([`Frame::Request`], and [`Frame::More`] for what one frame has
//! no room for). The host says what it makes of the request
//! ([`Frame::Reply`]) and, having taken it, wants its files one at a time
//! ([`Frame::Fetch`]): the guest sends each as a host sends an offered one,
//! its hash ([`Frame::Sum`]) with it, or says it has it no more
//! ([`Frame::Gone`]).
//!
//! A guest that says so as it asks (`"own"`, which a player from before
//! it neither says nor minds) is told what song an offered file is
//! ([`Frame::Named`], right before its [`Frame::Offer`]), and is sent no
//! byte of that file unasked: having the song itself, it says so
//! ([`Frame::Own`]) and plays its own copy; having it not, or no more, it
//! wants the file's bytes as it does those of any other.
//!
//! Who is in the room and each time a track plays there have a number
//! ([`Member`], [`Programme::play`]), which what is said of either is said
//! by. Who asks and who accepts each say they speak of them (`"plays"`),
//! which a player from before them neither says nor minds, and an accepted
//! guest is told its own. They are told beside the names, which stay as
//! they always were: a player from before reads those, and one with a
//! host from before knows of no numbers.
//!
//! Two players that both say so as they ask and accept (`"reacts"`) tell
//! each other what is made of what plays: a guest what it makes of a play
//! ([`Frame::React`]), and the host what everybody does
//! ([`Frame::Reactions`]), each time all of it. A reaction is a number, and
//! one that is none a player knows is passed over.
//!
//! A guest whose player votes says so as it asks (`"votes"`), and then
//! whether it wants a play skipped ([`Frame::Vote`]). The host counts, and
//! tells with what plays how many do and how many it takes.
//!
//! Two players that know of trusted friends both say so as they ask and
//! accept (`"friends"`), and then pass letters between them
//! ([`Frame::Friend`]), a guest while it waits to be let in too. What is in
//! them is for [`super::friends`] alone, and so is what a guest says of it
//! as it asks, which is the same to look at whoever it knows.
//!
//! Two players that both say so (`"hands"`) keep the room together when its
//! host goes: they pass words about who hosts ([`Frame::Hand`], in the room's
//! connection and on lines of their own), and the host tells its guests what
//! the next one takes over ([`Frame::Estate`]).
//!
//! What comes in is another player's word: a frame is no longer than
//! [`MOST_FRAME`], and one that does not read as a frame is none.

mod hand;

use std::fmt;
use std::io::Cursor;

use image::{ImageFormat, ImageReader};
use serde_json::{json, Value};

use super::succession::{Roster, Word};
use super::{
    hex, unhex, unhex_all, Estate, Invite, Member, Programme, Reacted, Reactions, Recording, Reply, Requested, Song, Tally,
    HASH_LENGTH, MOST_COVER, MOST_LISTED, MOST_REACTED, SECRET_LENGTH,
};
use crate::library::{Gain, Gains, TrackIdentity};

/// The bytes of a frame's JSON, at most: several times a programme of
/// names as long as the app tells them, and more than a cover's, which is
/// written two digits a byte.
pub(super) const MOST_FRAME: usize = 256 * 1024;
/// The people of a programme that are read.
const MOST_PEOPLE: usize = 64;
/// The pixels a side of a cover that is read, at most: one that says it is
/// larger is none, however few its bytes.
pub(super) const MOST_COVER_SIDE: u32 = 1024;
/// The version of how a room's sound is spoken of.
const SOUND: u64 = 1;
/// The version of how a guest's own copies are spoken of.
const OWN: u64 = 1;
/// The version of how a room's members and plays are spoken of by number.
const PLAYS: u64 = 1;
/// The version of how a guest votes on what plays.
const VOTES: u64 = 1;
/// The version of how reactions to what plays are spoken of.
const REACTS: u64 = 1;
/// The version of how trusted friends are spoken of.
const FRIENDS: u64 = 1;
/// The version of how a room goes to another host.
const HANDS: u64 = 1;
/// The bytes of what a guest greets with as it asks, and of a letter
/// between friends, at most: neither is ever longer.
const MOST_GREETING: usize = 2048;
const MOST_LETTER: usize = 512;
/// The bytes of a name a song is told by, at most: its title, its artist
/// or its album. A song told by a longer one is not told.
const MOST_NAMED: usize = 1024;
/// The bytes of what is told as an ISRC or as a recording's id, at most:
/// either is far shorter, as the library writes it.
const MOST_CODE: usize = 64;
/// The bytes of a file one record of its stream carries, at most.
pub(super) const MOST_RECORD: usize = 64 * 1024;
/// The bytes before a record's own: where in the file they go (eight, the
/// big end first) and how many they are (four).
pub(super) const RECORD_HEAD: usize = 12;
/// The bytes a file's stream starts with: the track it is of, and the
/// request it answers (four each, the big end first).
pub(super) const STREAM_HEAD: usize = 8;

/// Where what plays in a room is, by its host's clock: `position` of the
/// track is heard at `at`, both in microseconds, the clock's since the
/// room was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stand {
    pub(super) track: u32,
    pub(super) playing: bool,
    pub(super) position: u64,
    pub(super) at: u64,
}

/// What is between two friends: the link passes it on, and no log says it.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Sealed(pub(super) String);

impl fmt::Debug for Sealed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Sealed({} bytes)", self.0.len())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Frame {
    Ask {
        secret: [u8; SECRET_LENGTH],
        name: String,
        /// The guest's player plays a room's sound.
        sound: bool,
        /// The guest's player plays its own copy of what the room plays,
        /// when it has one: it is told what song a file is, and sent the
        /// file only once it wants it.
        own: bool,
        /// The guest's player knows members and plays by their numbers.
        plays: bool,
        /// The guest's player shows reactions, and has its user react.
        reacts: bool,
        /// The guest's player has its user vote to skip what plays.
        votes: bool,
        /// The guest's player knows of trusted friends: what it greets the
        /// host with, should that be one.
        friends: Option<Sealed>,
        /// The guest's player knows how a room goes to another host.
        hands: bool,
        /// It is a member of the room, whose key it asks under, and was away
        /// or follows the room to this host: the secret is none then.
        back: bool,
        /// It was given this by the host of a room, to come into the one that
        /// host opened in its place unasked.
        pass: Option<[u8; SECRET_LENGTH]>,
    },
    Accepted {
        host: String,
        /// The host's player sends a room's sound.
        sound: bool,
        /// The host lets its guests keep what plays.
        keeping: bool,
        /// The guest's own number, by a host that tells members and plays
        /// by theirs.
        me: Option<u64>,
        /// The host takes reactions, and tells everybody's.
        reacts: bool,
        /// The host's player knows of trusted friends.
        friends: bool,
        /// Who is in the room and the host's own number in it, by a host that
        /// knows how a room goes to another.
        roster: Option<(Roster, u64)>,
    },
    /// The first thing said on a line between two members, by whoever made it.
    Hello,
    /// What a member says about who hosts the room.
    Hand(Word),
    /// What a guest that hosts next takes over.
    Estate(Estate),
    /// The host put this guest out, whose goodbye is waited for.
    TurnedOut,
    /// The host opened another room in place of this one, which stands still:
    /// the way into it, and what lets this guest in there unasked.
    Moved {
        invite: Invite,
        pass: [u8; SECRET_LENGTH],
    },
    /// A letter from one end to the other about their being friends.
    Friend(Sealed),
    Declined {
        /// Not the host's user's word: the room stands still.
        still: bool,
    },
    Told(Programme),
    /// The cover of what plays, a JPEG, or that it has none.
    Cover(Option<Vec<u8>>),
    /// The host has the file of a track for its guest: the one that plays
    /// or, `next`, the one that follows. `track` names it from here on.
    Offer {
        track: u32,
        size: u64,
        next: bool,
    },
    /// How loud a track is, by its host's word: said before its file is
    /// offered when it is known by then, and again when more is.
    Gains {
        track: u32,
        gains: Gains,
    },
    /// What song the file of a track is, which the host offers next: for
    /// a guest that may have it. No byte of that file is sent unasked.
    Named {
        track: u32,
        song: TrackIdentity,
    },
    /// A guest has the song of an offered track itself, and plays that:
    /// it is sent nothing of the file until it wants some.
    Own {
        track: u32,
    },
    /// The SHA-256 of an offered file.
    Sum {
        track: u32,
        hash: [u8; HASH_LENGTH],
    },
    /// The host has the file of a track no more.
    Gone {
        track: u32,
    },
    /// Where what plays is, or that nothing plays.
    State(Option<Stand>),
    /// The host lets its guests keep what plays, or no longer does.
    Keeping(bool),
    /// Whether a guest wants the play of this number skipped.
    Vote {
        play: u64,
        skip: bool,
    },
    /// What a guest makes of the play of this number: all of it.
    React {
        play: u64,
        reactions: Reactions,
    },
    /// What everybody made of the play of this number: all of it.
    Reactions {
        play: u64,
        by: Vec<Reacted>,
    },
    /// A guest's clock, in microseconds, as it asks for the host's.
    Ping {
        sent: u64,
    },
    /// The host's clock, as it read the ping that was `sent`.
    Pong {
        sent: u64,
        at: u64,
    },
    /// A guest wants the bytes `from` up to `to` of a track's file, on a
    /// stream that says it answers `stream`, in place of what it was
    /// being sent of the file.
    Want {
        track: u32,
        stream: u32,
        from: u64,
        to: u64,
    },
    /// A guest has this many bytes of a track's file.
    Have {
        track: u32,
        bytes: u64,
    },
    /// The host lets this guest ask for tracks of its own to be queued, or
    /// no longer does.
    Lets(bool),
    /// A guest asks its host to queue tracks of its own: one, or the
    /// playlist `list` names, `of` tracks in all. `tracks` are its first,
    /// as many as the frame has room for; the rest follow
    /// ([`Frame::More`]).
    Request {
        request: u32,
        list: Option<String>,
        of: u32,
        tracks: Vec<Requested>,
    },
    /// The tracks of a request after those told so far.
    More {
        request: u32,
        tracks: Vec<Requested>,
    },
    /// The host's word on a guest's request.
    Reply {
        request: u32,
        reply: Reply,
    },
    /// The host wants the file of track `index` of a request it took: its
    /// guest sends it on streams that say they are of `track`, which names
    /// the file from here on.
    Fetch {
        request: u32,
        index: u32,
        track: u32,
    },
}

impl Frame {
    /// The frame as it is sent: its length, then its JSON.
    pub(super) fn written(&self) -> Vec<u8> {
        let said = match self {
            Self::Ask {
                secret,
                name,
                sound,
                own,
                plays,
                reacts,
                votes,
                friends,
                hands,
                back,
                pass,
            } => json!({
                "is": "ask",
                "secret": hex(secret),
                "name": name,
                "sound": sound.then_some(SOUND),
                "own": own.then_some(OWN),
                "plays": plays.then_some(PLAYS),
                "reacts": reacts.then_some(REACTS),
                "votes": votes.then_some(VOTES),
                "friends": friends.as_ref().map(|greeting| &greeting.0),
                "hands": hands.then_some(HANDS),
                "back": back.then_some(true),
                "pass": pass.as_ref().map(|pass| hex(pass)),
            }),
            Self::Accepted {
                host,
                sound,
                keeping,
                me,
                reacts,
                friends,
                roster,
            } => json!({
                "is": "accepted",
                "host": host,
                "sound": sound.then_some(SOUND),
                "keeping": keeping,
                "plays": me.map(|_| PLAYS),
                "you": me,
                "reacts": reacts.then_some(REACTS),
                "friends": friends.then_some(FRIENDS),
                "hands": roster.as_ref().map(|_| HANDS),
                "roster": roster.as_ref().map(|(roster, _)| hand::roster(roster)),
                "number": roster.as_ref().map(|(_, host)| host),
            }),
            Self::Hello => json!({ "is": "hello" }),
            Self::Hand(word) => json!({ "is": "hand", "word": hand::word(word) }),
            Self::Estate(estate) => hand::estate(estate),
            Self::TurnedOut => json!({ "is": "out" }),
            Self::Moved { invite, pass } => {
                json!({ "is": "moved", "invite": invite.to_string(), "pass": hex(pass) })
            }
            Self::Friend(letter) => json!({ "is": "friend", "say": letter.0 }),
            Self::Vote { play, skip } => json!({ "is": "vote", "play": play, "skip": skip }),
            Self::React { play, reactions } => json!({
                "is": "react",
                "play": play,
                "reactions": reactions.numbers().collect::<Vec<_>>(),
            }),
            Self::Reactions { play, by } => json!({
                "is": "reactions",
                "play": play,
                "by": by.iter().map(reacted).collect::<Vec<_>>(),
            }),
            Self::Offer { track, size, next } => {
                json!({ "is": "offer", "track": track, "size": size, "next": next })
            }
            Self::Gains { track, gains } => {
                let told = |gain: Option<Gain>| gain.map(|Gain { gain, peak }| json!([gain, peak]));
                json!({
                    "is": "gains",
                    "track": track,
                    "song": told(gains.track),
                    "album": told(gains.album),
                })
            }
            Self::Named { track, song } => {
                let mut told = identity(song);
                (told["is"], told["track"]) = ("named".into(), (*track).into());
                told
            }
            Self::Own { track } => json!({ "is": "own", "track": track }),
            Self::Sum { track, hash } => {
                json!({ "is": "sum", "track": track, "sha256": hex(hash) })
            }
            Self::Gone { track } => json!({ "is": "gone", "track": track }),
            Self::State(None) => json!({ "is": "state", "track": null }),
            Self::State(Some(stand)) => json!({
                "is": "state",
                "track": stand.track,
                "playing": stand.playing,
                "position": stand.position,
                "at": stand.at,
            }),
            Self::Keeping(keeping) => json!({ "is": "keeping", "keeping": keeping }),
            Self::Ping { sent } => json!({ "is": "ping", "sent": sent }),
            Self::Pong { sent, at } => json!({ "is": "pong", "sent": sent, "at": at }),
            Self::Want {
                track,
                stream,
                from,
                to,
            } => json!({ "is": "want", "track": track, "stream": stream, "from": from, "to": to }),
            Self::Have { track, bytes } => json!({ "is": "have", "track": track, "bytes": bytes }),
            Self::Lets(requests) => json!({ "is": "lets", "requests": requests }),
            Self::Request {
                request,
                list,
                of,
                tracks,
            } => json!({
                "is": "request",
                "request": request,
                "list": list,
                "of": of,
                "tracks": tracks.iter().map(requested).collect::<Vec<_>>(),
            }),
            Self::More { request, tracks } => json!({
                "is": "more",
                "request": request,
                "tracks": tracks.iter().map(requested).collect::<Vec<_>>(),
            }),
            Self::Reply { request, reply } => json!({
                "is": "reply",
                "request": request,
                "reply": match reply {
                    Reply::Denied => "denied",
                    Reply::Accepted => "accepted",
                    Reply::Queued => "queued",
                    Reply::Failed => "failed",
                },
            }),
            Self::Fetch {
                request,
                index,
                track,
            } => json!({ "is": "fetch", "request": request, "index": index, "track": track }),
            Self::Declined { still } => json!({ "is": "declined", "still": still.then_some(true) }),
            Self::Told(programme) => json!({
                "is": "told",
                "playing": programme.playing.as_ref().map(song),
                "play": programme.play,
                "by": programme.by.as_ref().map(|by| json!({ "id": by.id, "name": by.name })),
                // A player from before members had a number reads no
                // people that are not all names: the numbers go beside
                // them, in their order.
                "people": programme.people.iter().map(|member| &member.name).collect::<Vec<_>>(),
                "members": programme.people.iter().map(|member| member.id).collect::<Vec<_>>(),
                "votes": programme.votes.map(|votes| json!({ "has": votes.has, "needs": votes.needs })),
            }),
            Self::Cover(cover) => json!({
                "is": "cover",
                "jpeg": cover.as_deref().map(hex),
            }),
        };
        let body = said.to_string().into_bytes();
        // A frame this app writes is far under four bytes' worth.
        let length = u32::try_from(body.len()).unwrap_or(u32::MAX);
        let mut written = Vec::with_capacity(4 + body.len());
        written.extend_from_slice(&length.to_be_bytes());
        written.extend_from_slice(&body);
        written
    }

    /// The frame `body` is, the JSON of one; none for anything else.
    pub(super) fn read(body: &[u8]) -> Option<Self> {
        let said: Value = serde_json::from_slice(body).ok()?;
        let text = |key: &str| said.get(key)?.as_str().map(str::to_owned);
        let number = |key: &str| said.get(key)?.as_u64();
        let small = |key: &str| u32::try_from(number(key)?).ok();
        let track = || small("track");
        let flag = |key: &str| said.get(key)?.as_bool();
        // A player from before a room had sound says nothing of it, and
        // one from after this one speaks of it some other way.
        let sound = number("sound") == Some(SOUND);
        match said.get("is")?.as_str()? {
            "ask" => Some(Self::Ask {
                secret: unhex(said.get("secret")?.as_str()?)?,
                name: text("name")?,
                sound,
                // As of sound: said this way, or not at all.
                own: number("own") == Some(OWN),
                plays: number("plays") == Some(PLAYS),
                reacts: number("reacts") == Some(REACTS),
                votes: number("votes") == Some(VOTES),
                friends: text("friends")
                    .filter(|greeting| greeting.len() <= MOST_GREETING)
                    .map(Sealed),
                hands: number("hands") == Some(HANDS),
                back: flag("back").unwrap_or(false),
                pass: text("pass").and_then(|pass| unhex(&pass)),
            }),
            "accepted" => Some(Self::Accepted {
                host: text("host")?,
                sound,
                keeping: flag("keeping").unwrap_or(false),
                me: number("you").filter(|_| number("plays") == Some(PLAYS)),
                reacts: number("reacts") == Some(REACTS),
                friends: number("friends") == Some(FRIENDS),
                roster: match number("hands") == Some(HANDS) {
                    true => said.get("roster").and_then(hand::read_roster).zip(number("number")),
                    false => None,
                },
            }),
            "hello" => Some(Self::Hello),
            "hand" => Some(Self::Hand(hand::read_word(said.get("word")?)?)),
            "estate" => Some(Self::Estate(hand::read_estate(&said)?)),
            "out" => Some(Self::TurnedOut),
            "moved" => Some(Self::Moved {
                invite: Invite::read(said.get("invite")?.as_str()?)?,
                pass: unhex(said.get("pass")?.as_str()?)?,
            }),
            "friend" => text("say")
                .filter(|letter| letter.len() <= MOST_LETTER)
                .map(|letter| Self::Friend(Sealed(letter))),
            "vote" => Some(Self::Vote {
                play: number("play")?,
                skip: flag("skip")?,
            }),
            "react" => Some(Self::React {
                play: number("play")?,
                reactions: read_reactions(&said)?,
            }),
            "reactions" => {
                let by = said.get("by")?.as_array()?.iter();
                Some(Self::Reactions {
                    play: number("play")?,
                    // One that does not read costs the others nothing.
                    by: by.filter_map(read_reacted).take(MOST_REACTED).collect(),
                })
            }
            "offer" => Some(Self::Offer {
                track: track()?,
                size: number("size")?,
                next: flag("next")?,
            }),
            "gains" => Some(Self::Gains {
                track: track()?,
                gains: Gains {
                    track: said.get("song").and_then(read_gain),
                    album: said.get("album").and_then(read_gain),
                },
            }),
            "named" => Some(Self::Named {
                track: track()?,
                song: read_identity(&said)?,
            }),
            "own" => Some(Self::Own { track: track()? }),
            "sum" => Some(Self::Sum {
                track: track()?,
                hash: unhex(said.get("sha256")?.as_str()?)?,
            }),
            "gone" => Some(Self::Gone { track: track()? }),
            "state" => match said.get("track")? {
                Value::Null => Some(Self::State(None)),
                _ => Some(Self::State(Some(Stand {
                    track: track()?,
                    playing: flag("playing")?,
                    position: number("position")?,
                    at: number("at")?,
                }))),
            },
            "keeping" => Some(Self::Keeping(flag("keeping")?)),
            "ping" => Some(Self::Ping {
                sent: number("sent")?,
            }),
            "pong" => Some(Self::Pong {
                sent: number("sent")?,
                at: number("at")?,
            }),
            "want" => Some(Self::Want {
                track: track()?,
                stream: u32::try_from(number("stream")?).ok()?,
                from: number("from")?,
                to: number("to")?,
            }),
            "have" => Some(Self::Have {
                track: track()?,
                bytes: number("bytes")?,
            }),
            "lets" => Some(Self::Lets(flag("requests")?)),
            "request" => Some(Self::Request {
                request: small("request")?,
                list: match said.get("list") {
                    None | Some(Value::Null) => None,
                    Some(name) => Some(name.as_str()?.to_owned()),
                },
                of: small("of")?,
                tracks: read_requested(said.get("tracks")?)?,
            }),
            "more" => Some(Self::More {
                request: small("request")?,
                tracks: read_requested(said.get("tracks")?)?,
            }),
            "reply" => Some(Self::Reply {
                request: small("request")?,
                reply: match said.get("reply")?.as_str()? {
                    "denied" => Reply::Denied,
                    "accepted" => Reply::Accepted,
                    "queued" => Reply::Queued,
                    "failed" => Reply::Failed,
                    _ => return None,
                },
            }),
            "fetch" => Some(Self::Fetch {
                request: small("request")?,
                index: small("index")?,
                track: track()?,
            }),
            "declined" => Some(Self::Declined {
                still: flag("still").unwrap_or(false),
            }),
            "told" => {
                let playing = match said.get("playing")? {
                    Value::Null => None,
                    playing => Some(read_song(playing)?),
                };
                let people = said.get("people")?.as_array()?;
                // Numbers that are not one a name are nobody's.
                let ids = said.get("members").and_then(Value::as_array);
                let ids = ids.filter(|ids| ids.len() == people.len());
                let member = |(index, name): (usize, &Value)| {
                    Some(Member {
                        id: ids.and_then(|ids| ids[index].as_u64()),
                        name: name.as_str()?.to_owned(),
                    })
                };
                // Who is not told by a name is not told.
                let by = said.get("by").and_then(|by| {
                    Some(Member {
                        id: by.get("id").and_then(Value::as_u64),
                        name: by.get("name")?.as_str()?.to_owned(),
                    })
                });
                Some(Self::Told(Programme {
                    by: by.filter(|_| playing.is_some()),
                    play: number("play").filter(|_| playing.is_some()),
                    votes: said.get("votes").and_then(read_tally).filter(|_| playing.is_some()),
                    playing,
                    people: people
                        .iter()
                        .take(MOST_PEOPLE)
                        .enumerate()
                        .map(member)
                        .collect::<Option<_>>()?,
                }))
            }
            "cover" => match said.get("jpeg")? {
                Value::Null => Some(Self::Cover(None)),
                jpeg => {
                    let jpeg = unhex_all(jpeg.as_str()?)?;
                    is_cover(&jpeg).then_some(Self::Cover(Some(jpeg)))
                }
            },
            _ => None,
        }
    }
}

/// How loud a host says a song or its album is: a gain and, when it is
/// known, a peak.
fn read_gain(said: &Value) -> Option<Gain> {
    let number = |index| i32::try_from(said.get(index)?.as_i64()?).ok();
    Some(Gain {
        gain: number(0)?,
        peak: number(1),
    })
}

/// The votes a host tells of: none that make no sense.
fn read_tally(said: &Value) -> Option<Tally> {
    let count = |key| u32::try_from(said.get(key)?.as_u64()?).ok();
    let tally = Tally {
        has: count("has")?,
        needs: count("needs")?,
    };
    (tally.needs > 0 && tally.has <= tally.needs).then_some(tally)
}

fn reacted(reacted: &Reacted) -> Value {
    json!({
        "id": reacted.member.id,
        "name": reacted.member.name,
        "reactions": reacted.reactions.numbers().collect::<Vec<_>>(),
    })
}

/// Who reacted, and how. None for who has no number or no name, and for no
/// reaction this player knows.
fn read_reacted(said: &Value) -> Option<Reacted> {
    let reacted = Reacted {
        member: Member {
            id: Some(said.get("id")?.as_u64()?),
            name: said.get("name")?.as_str()?.to_owned(),
        },
        reactions: read_reactions(said)?,
    };
    (!reacted.reactions.is_empty()).then_some(reacted)
}

/// The reactions `said` tells that this player knows; what is no number is
/// none.
fn read_reactions(said: &Value) -> Option<Reactions> {
    let numbers = said.get("reactions")?.as_array()?;
    Some(Reactions::of(numbers.iter().filter_map(Value::as_u64)))
}

/// A name a song is told by, under `key`: none when it has none (the
/// inner one), and nothing at all (the outer one) for what is no text,
/// or is longer than a name may be ([`MOST_NAMED`]).
fn named(said: &Value, key: &str) -> Option<Option<String>> {
    match said.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(name) => {
            let name = name.as_str().filter(|name| name.len() <= MOST_NAMED)?;
            Some(Some(name.to_owned()))
        }
    }
}

/// Whether `song` is told as it is: none of its names or codes is longer
/// than one is read ([`MOST_NAMED`]). One that is not is not told at all,
/// and its file is sent as any other.
pub(super) fn tellable(song: &TrackIdentity) -> bool {
    let name = |name: &Option<String>| name.as_ref().is_none_or(|name| name.len() <= MOST_NAMED);
    let code = |code: &Option<String>| code.as_ref().is_none_or(|code| code.len() <= MOST_CODE);
    song.title.len() <= MOST_NAMED
        && name(&song.artist)
        && name(&song.album)
        && code(&song.isrc)
        && code(&song.recording_id)
}

/// What tells a song from others, as it is told.
fn identity(song: &TrackIdentity) -> Value {
    json!({
        "title": song.title,
        "artist": song.artist,
        "album": song.album,
        "isrc": song.isrc,
        "recording": song.recording_id,
        "duration": song.duration_ms,
    })
}

fn read_identity(said: &Value) -> Option<TrackIdentity> {
    Some(TrackIdentity {
        title: named(said, "title")??,
        artist: named(said, "artist")?,
        album: named(said, "album")?,
        isrc: code(said, "isrc"),
        recording_id: code(said, "recording"),
        duration_ms: said.get("duration").and_then(Value::as_u64),
    })
}

/// What is told as an ISRC or as a recording's id, under `key`: none for
/// what is no text, or longer than either is. A song is told without it
/// then, by its names.
fn code(said: &Value, key: &str) -> Option<String> {
    let code = said.get(key)?.as_str()?;
    (code.len() <= MOST_CODE).then(|| code.to_owned())
}

/// Whether `bytes` are a cover as a room takes one: a JPEG, by its head,
/// of no more bytes and no more pixels a side than one may have. Its
/// pixels are not read here.
fn is_cover(bytes: &[u8]) -> bool {
    let sides = 1..=MOST_COVER_SIDE;
    bytes.len() <= MOST_COVER
        && ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg)
            .into_dimensions()
            .is_ok_and(|(width, height)| sides.contains(&width) && sides.contains(&height))
}

/// What a file's stream starts with: the track it is of, and the request
/// of the guest's it answers (none: what the host sends unasked).
pub(super) fn stream_head(track: u32, stream: u32) -> [u8; STREAM_HEAD] {
    let mut head = [0; STREAM_HEAD];
    head[..4].copy_from_slice(&track.to_be_bytes());
    head[4..].copy_from_slice(&stream.to_be_bytes());
    head
}

/// The track a file's stream is of and the request it answers, as its
/// first bytes tell them.
pub(super) fn read_stream_head(head: [u8; STREAM_HEAD]) -> (u32, u32) {
    let (track, stream) = head.split_at(4);
    (
        u32::from_be_bytes(track.try_into().unwrap_or_default()),
        u32::from_be_bytes(stream.try_into().unwrap_or_default()),
    )
}

/// What comes before the bytes of a file's stream that go at `offset` of
/// the file: where they go, and how many they are.
pub(super) fn record(offset: u64, length: usize) -> [u8; RECORD_HEAD] {
    let mut head = [0; RECORD_HEAD];
    head[..8].copy_from_slice(&offset.to_be_bytes());
    // A record this app writes is no longer than one may be.
    let length = u32::try_from(length).unwrap_or(u32::MAX);
    head[8..].copy_from_slice(&length.to_be_bytes());
    head
}

/// Where in a file of `size` bytes the bytes after a record's head go and
/// how many they are, when a record may be that long and they lie within
/// the file.
pub(super) fn read_record(head: [u8; RECORD_HEAD], size: u64) -> Option<(u64, usize)> {
    let (offset, length) = head.split_at(8);
    let offset = u64::from_be_bytes(offset.try_into().ok()?);
    let length = usize::try_from(u32::from_be_bytes(length.try_into().ok()?)).ok()?;
    let end = offset.checked_add(length as u64)?;
    (length > 0 && length <= MOST_RECORD && end <= size).then_some((offset, length))
}

/// The length the four bytes before a frame's JSON tell, when a frame may
/// be that long.
pub(super) fn length(head: [u8; 4]) -> Option<usize> {
    let length = usize::try_from(u32::from_be_bytes(head)).ok()?;
    (length <= MOST_FRAME).then_some(length)
}

fn song(song: &Song) -> Value {
    json!({
        "title": song.title,
        "artist": song.artist,
        "album": song.album,
        "year": song.year,
    })
}

/// A track as it was told: its name, and the tags it came with. A year
/// that is no year is none.
fn read_song(said: &Value) -> Option<Song> {
    let tag = |key: &str| match said.get(key) {
        Some(tag) => tag.as_str().map(str::to_owned),
        None => Some(String::new()),
    };
    let year = said.get("year").and_then(Value::as_u64);
    Some(Song {
        title: said.get("title")?.as_str()?.to_owned(),
        artist: tag("artist")?,
        album: tag("album")?,
        year: year.and_then(|year| u32::try_from(year).ok()),
    })
}

/// A track a guest asks for, as it is told: a track's names, what tells
/// its recording, and the
/// bytes of its file.
fn requested(track: &Requested) -> Value {
    let mut told = json!({
        "title": track.song.title,
        "artist": track.song.artist,
        "album": track.song.album,
        "year": track.song.year,
        "size": track.size,
    });
    // What tells the recording, where the track has any of it: a host
    // from before it was told reads the rest as it always did.
    let Recording {
        isrc,
        recording_id,
        duration_ms,
        artist,
    } = &track.recording;
    if let Some(isrc) = isrc {
        told["isrc"] = json!(isrc);
    }
    if let Some(recording) = recording_id {
        told["recording"] = json!(recording);
    }
    if let Some(duration) = duration_ms {
        told["duration"] = json!(duration);
    }
    if let Some(artist) = artist {
        told["credited"] = json!(artist);
    }
    told
}

/// The tracks a guest asks for, as they were told: no more of them than a
/// playlist has ([`MOST_LISTED`]).
fn read_requested(said: &Value) -> Option<Vec<Requested>> {
    let track = |said: &Value| {
        Some(Requested {
            song: read_song(said)?,
            size: said.get("size")?.as_u64()?,
            recording: Recording {
                isrc: code(said, "isrc"),
                recording_id: code(said, "recording"),
                duration_ms: said.get("duration").and_then(Value::as_u64),
                // One that is no name is none: the track is told by
                // the names it shows.
                artist: named(said, "credited").flatten(),
            },
        })
    };
    said.as_array()?
        .iter()
        .take(MOST_LISTED)
        .map(track)
        .collect()
}

/// The frames that ask a host to queue `tracks`, as the playlist `list`
/// when one is named: a [`Frame::Request`] and, for the tracks it has no
/// room for, [`Frame::More`]s, none of more than `most` bytes of JSON.
/// None when there is no track, or one that no frame has room for.
pub(super) fn requests(
    request: u32,
    list: Option<&str>,
    tracks: &[Requested],
    most: usize,
) -> Option<Vec<Frame>> {
    let of = u32::try_from(tracks.len()).ok().filter(|&of| of > 0)?;
    let frame = |first: bool, tracks: Vec<Requested>| {
        if first {
            Frame::Request {
                request,
                list: list.map(str::to_owned),
                of,
                tracks,
            }
        } else {
            Frame::More { request, tracks }
        }
    };
    // What a frame without a track takes of the bytes it may have; each
    // track then takes its own and the comma before it.
    let room = |first: bool| most.checked_sub(frame(first, Vec::new()).written().len() - 4);
    let mut frames = Vec::new();
    let mut held = Vec::new();
    let mut left = room(true)?;
    for track in tracks {
        let bytes = requested(track).to_string().len() + 1;
        if bytes > left && !held.is_empty() {
            frames.push(frame(frames.is_empty(), std::mem::take(&mut held)));
            left = room(false)?;
        }
        left = left.checked_sub(bytes)?;
        held.push(track.clone());
    }
    frames.push(frame(frames.is_empty(), held));
    Some(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str) -> Song {
        Song {
            title: title.to_owned(),
            artist: "Someone \"S\" Else\n".to_owned(),
            album: String::new(),
            year: Some(1997),
        }
    }

    fn asked_for(title: &str, size: u64) -> Requested {
        Requested {
            song: song(title),
            size,
            recording: Recording::default(),
        }
    }

    /// A song with all there is to tell of one.
    fn named() -> TrackIdentity {
        TrackIdentity {
            isrc: Some("USRC17607839".to_owned()),
            recording_id: Some("b1a9c0e9-d987-4042-ae91-78d6a3267d69".to_owned()),
            title: "One".to_owned(),
            artist: Some("Someone".to_owned()),
            album: Some("Songs".to_owned()),
            duration_ms: Some(215_000),
        }
    }

    fn member(id: u64, name: &str) -> Member {
        Member {
            id: Some(id),
            name: name.to_owned(),
        }
    }

    /// The JSON of a written frame, its length checked.
    fn body(written: &[u8]) -> &[u8] {
        let (head, body) = written.split_at(4);
        assert_eq!(length(head.try_into().unwrap()), Some(body.len()));
        body
    }

    #[test]
    fn every_frame_is_read_as_it_was_written() {
        let frames = [
            Frame::Ask {
                secret: [0xa5; SECRET_LENGTH],
                name: "Ada".to_owned(),
                sound: true,
                own: true,
                plays: true,
                reacts: true,
                votes: true,
                friends: Some(Sealed("5e".repeat(1024))),
                hands: true,
                back: false,
                pass: None,
            },
            Frame::Ask {
                secret: [0xa5; SECRET_LENGTH],
                name: "Ada".to_owned(),
                sound: true,
                own: false,
                plays: false,
                reacts: false,
                votes: false,
                friends: None,
                hands: false,
                back: false,
                pass: None,
            },
            Frame::Named {
                track: 3,
                song: named(),
            },
            Frame::Named {
                track: 4,
                song: TrackIdentity {
                    title: "One".to_owned(),
                    ..TrackIdentity::default()
                },
            },
            Frame::Own { track: 3 },
            Frame::Accepted {
                host: "Studio".to_owned(),
                sound: true,
                keeping: true,
                me: Some(3),
                reacts: true,
                friends: true,
                roster: None,
            },
            Frame::Accepted {
                host: "Studio".to_owned(),
                sound: false,
                keeping: false,
                me: None,
                reacts: false,
                friends: false,
                roster: None,
            },
            Frame::Friend(Sealed("wish".to_owned())),
            Frame::Declined { still: false },
            Frame::Offer {
                track: 7,
                size: 31_457_280,
                next: true,
            },
            Frame::Gains {
                track: 7,
                gains: Gains {
                    track: Some(Gain {
                        gain: -750,
                        peak: Some(-11),
                    }),
                    album: Some(Gain {
                        gain: i32::MIN,
                        peak: None,
                    }),
                },
            },
            Frame::Gains {
                track: 8,
                gains: Gains::default(),
            },
            Frame::Sum {
                track: 7,
                hash: [0x3c; HASH_LENGTH],
            },
            Frame::Gone { track: 7 },
            Frame::State(None),
            Frame::State(Some(Stand {
                track: 7,
                playing: true,
                position: 61_250_000,
                at: 3_600_000_000,
            })),
            Frame::Keeping(false),
            Frame::Vote { play: 12, skip: true },
            Frame::Vote { play: 12, skip: false },
            Frame::React {
                play: 12,
                reactions: Reactions::of([1, 3, 6].into_iter()),
            },
            Frame::React {
                play: 12,
                reactions: Reactions::default(),
            },
            Frame::Reactions {
                play: 12,
                by: vec![
                    Reacted {
                        member: member(Member::FIRST, "Studio"),
                        reactions: Reactions::of([2].into_iter()),
                    },
                    Reacted {
                        member: member(4, "B\u{f6}"),
                        reactions: Reactions::of(1..=6),
                    },
                ],
            },
            Frame::Ping { sent: 12 },
            Frame::Pong { sent: 12, at: 99 },
            Frame::Want {
                track: 7,
                stream: 3,
                from: 65_536,
                to: 131_072,
            },
            Frame::Have {
                track: 7,
                bytes: 131_072,
            },
            Frame::Lets(true),
            Frame::Request {
                request: 4,
                list: None,
                of: 1,
                tracks: vec![asked_for("One", 31_457_280)],
            },
            Frame::Request {
                request: 5,
                list: Some("Thr\u{e9}e \"mixes\"".to_owned()),
                of: 3,
                tracks: vec![asked_for("One", 9), asked_for("Two", 10)],
            },
            Frame::More {
                request: 5,
                tracks: vec![asked_for("Three", 11)],
            },
            Frame::Reply {
                request: 5,
                reply: Reply::Denied,
            },
            Frame::Reply {
                request: 5,
                reply: Reply::Accepted,
            },
            Frame::Reply {
                request: 5,
                reply: Reply::Queued,
            },
            Frame::Reply {
                request: 5,
                reply: Reply::Failed,
            },
            Frame::Fetch {
                request: 5,
                index: 2,
                track: 9,
            },
            Frame::Told(Programme::default()),
            Frame::Told(Programme {
                playing: Some(song("Thr\u{e9}e")),
                play: Some(12),
                by: Some(member(4, "B\u{f6}")),
                people: vec![member(1, "Ada"), member(4, "B\u{f6}")],
                votes: Some(Tally { has: 1, needs: 2 }),
            }),
            Frame::Told(Programme {
                playing: Some(Song {
                    album: "Songs".to_owned(),
                    year: None,
                    ..song("One")
                }),
                play: None,
                by: Some(Member::unnumbered("Cy")),
                people: vec![Member::unnumbered("Ada")],
                votes: None,
            }),
        ];
        for frame in frames {
            assert_eq!(Frame::read(body(&frame.written())), Some(frame));
        }
    }

    #[test]
    fn what_does_not_read_as_a_frame_is_none() {
        for said in [
            "",
            "{",
            "[]",
            "{}",
            r#"{"is":"sing"}"#,
            r#"{"is":"ask","secret":"a5","name":"Ada"}"#,
            r#"{"is":"ask","secret":7,"name":"Ada"}"#,
            r#"{"is":"accepted"}"#,
            r#"{"is":"told","playing":null}"#,
            r#"{"is":"told","playing":{"artist":"Someone"},"people":[]}"#,
            r#"{"is":"told","playing":{"title":"One","album":7},"people":[]}"#,
            r#"{"is":"told","playing":null,"people":["Ada",7]}"#,
            r#"{"is":"offer","track":-1,"size":9,"next":false}"#,
            r#"{"is":"offer","track":4294967296,"size":9,"next":false}"#,
            r#"{"is":"offer","track":1,"size":"9","next":false}"#,
            r#"{"is":"sum","track":1,"sha256":"3c"}"#,
            r#"{"is":"state","track":1,"playing":true,"position":-5,"at":0}"#,
            r#"{"is":"state"}"#,
            r#"{"is":"want","track":1,"stream":1,"from":0}"#,
            r#"{"is":"ping","sent":1.5}"#,
            r#"{"is":"lets"}"#,
            r#"{"is":"request","request":1,"of":1}"#,
            r#"{"is":"request","request":1,"list":7,"of":1,"tracks":[]}"#,
            r#"{"is":"request","request":1,"of":1,"tracks":[{"title":"One"}]}"#,
            r#"{"is":"request","request":1,"of":1,"tracks":[{"size":9}]}"#,
            r#"{"is":"more","request":-1,"tracks":[]}"#,
            r#"{"is":"reply","request":1,"reply":"maybe"}"#,
            r#"{"is":"fetch","request":1,"index":0}"#,
            r#"{"is":"named","track":1}"#,
            r#"{"is":"named","title":"One"}"#,
            r#"{"is":"named","track":1,"title":7}"#,
            r#"{"is":"named","track":1,"title":"One","artist":7}"#,
            r#"{"is":"named","track":1,"title":"One","album":["Songs"]}"#,
            r#"{"is":"own"}"#,
            r#"{"is":"own","track":-1}"#,
            r#"{"is":"react","play":1}"#,
            r#"{"is":"vote","play":1}"#,
            r#"{"is":"gains","song":[1,2]}"#,
            r#"{"is":"gains","track":-1,"song":[1,2]}"#,
            r#"{"is":"vote","skip":true}"#,
            r#"{"is":"vote","play":1,"skip":1}"#,
            r#"{"is":"react","reactions":[1]}"#,
            r#"{"is":"react","play":-1,"reactions":[1]}"#,
            r#"{"is":"react","play":1,"reactions":"1"}"#,
            r#"{"is":"reactions","play":1}"#,
        ] {
            assert_eq!(Frame::read(said.as_bytes()), None, "{said}");
        }
    }

    /// As deep as a frame's bytes go: brackets in brackets, and layer in
    /// layer of the text a reader built with raw values reads again
    /// (RUSTSEC-2026-0650). Reading either goes no deeper than the reader
    /// lets it, on a thread like the ones the link reads on.
    #[test]
    fn a_frame_that_goes_deep_is_none_and_takes_nothing_with_it() {
        let open = "[".repeat(MOST_FRAME);
        assert_eq!(Frame::read(open.as_bytes()), None);
        let half = MOST_FRAME / 2;
        let closed = format!("{}{}", "[".repeat(half), "]".repeat(half));
        assert_eq!(Frame::read(closed.as_bytes()), None);

        let mut layers = "1".to_owned();
        loop {
            let text = format!("{}{layers}{}", "[".repeat(120), "]".repeat(120))
                .replace('\\', "\\u005c")
                .replace('"', "\\u0022");
            let layer = format!(r#"{{"$serde_json::private::RawValue":"{text}"}}"#);
            if layer.len() > MOST_FRAME {
                break;
            }
            layers = layer;
        }
        assert!(layers.len() > half);
        assert_eq!(Frame::read(layers.as_bytes()), None);
    }

    /// A JPEG of a square `side` pixels a side.
    fn jpeg(side: u32) -> Vec<u8> {
        let picture = image::RgbImage::from_pixel(side, side, image::Rgb([40, 90, 200]));
        let mut written = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut written)
            .encode_image(&picture)
            .unwrap();
        written
    }

    #[test]
    fn a_cover_is_read_as_it_was_written_when_it_is_one_a_room_takes() {
        for cover in [None, Some(jpeg(1)), Some(jpeg(64))] {
            let frame = Frame::Cover(cover);
            assert_eq!(Frame::read(body(&frame.written())), Some(frame));
        }

        // What is no JPEG, what says it is larger than a cover may be, and
        // what is more bytes than one.
        let png = {
            let mut written = Cursor::new(Vec::new());
            image::RgbImage::new(4, 4)
                .write_to(&mut written, ImageFormat::Png)
                .unwrap();
            written.into_inner()
        };
        let mut long = jpeg(8);
        long.resize(MOST_COVER + 1, 0);
        for cover in [
            Vec::new(),
            b"cover".to_vec(),
            png,
            jpeg(MOST_COVER_SIDE + 1),
            long,
        ] {
            let frame = Frame::Cover(Some(cover));
            assert_eq!(Frame::read(body(&frame.written())), None);
        }
        for said in [
            r#"{"is":"cover"}"#,
            r#"{"is":"cover","jpeg":7}"#,
            r#"{"is":"cover","jpeg":"ffd8f"}"#,
        ] {
            assert_eq!(Frame::read(said.as_bytes()), None, "{said}");
        }
        // The largest a room shows is under what a frame may hold.
        let largest = Frame::Cover(Some(vec![0xff; MOST_COVER]));
        assert!(largest.written().len() - 4 <= MOST_FRAME);
    }

    #[test]
    fn a_player_from_before_sound_is_read_and_reads_what_one_with_it_says() {
        // What 0.1.11 asks and accepts with says nothing of sound.
        let asked = format!(
            r#"{{"is":"ask","secret":"{}","name":"Ada"}}"#,
            hex(&[0xa5; SECRET_LENGTH])
        );
        assert!(matches!(
            Frame::read(asked.as_bytes()),
            Some(Frame::Ask { sound: false, .. })
        ));
        let accepted = Frame::Accepted {
            host: "Studio".to_owned(),
            sound: false,
            keeping: false,
            me: None,
            reacts: false,
            friends: false,
            roster: None,
        };
        assert_eq!(
            Frame::read(br#"{"is":"accepted","host":"Studio"}"#),
            Some(accepted)
        );
        // A later way of speaking of sound is not this one.
        let later = br#"{"is":"accepted","host":"Studio","sound":2,"keeping":true}"#;
        assert!(matches!(
            Frame::read(later),
            Some(Frame::Accepted { sound: false, .. })
        ));
        // And what this one asks with has all that 0.1.11 reads of it.
        let ask = Frame::Ask {
            secret: [0xa5; SECRET_LENGTH],
            name: "Ada".to_owned(),
            sound: true,
            own: true,
            plays: true,
            reacts: true,
            votes: true,
            friends: Some(Sealed("5e".repeat(1024))),
            hands: true,
            back: false,
            pass: None,
        };
        let said: Value = serde_json::from_slice(body(&ask.written())).unwrap();
        assert_eq!(said["is"], "ask");
        assert_eq!(said["name"], "Ada");
        assert_eq!(said["secret"], hex(&[0xa5; SECRET_LENGTH]));
    }

    #[test]
    fn a_record_is_read_as_it_was_written_when_it_lies_within_its_file() {
        assert_eq!(read_stream_head(stream_head(7, 3)), (7, 3));
        let size = 3 * MOST_RECORD as u64;
        assert_eq!(read_record(record(65_536, 1), size), Some((65_536, 1)));
        assert_eq!(
            read_record(record(size - MOST_RECORD as u64, MOST_RECORD), size),
            Some((size - MOST_RECORD as u64, MOST_RECORD))
        );
        // Empty, longer than one may be, past the file's end, or so far
        // that its end cannot be told.
        assert_eq!(read_record(record(0, 0), size), None);
        assert_eq!(read_record(record(0, MOST_RECORD + 1), size), None);
        assert_eq!(read_record(record(size - 1, 2), size), None);
        assert_eq!(read_record(record(u64::MAX, 2), u64::MAX), None);
    }

    #[test]
    fn a_track_is_read_with_the_tags_it_came_with() {
        let said = br#"{"is":"told","playing":{"title":"One","year":"1997"},"people":[]}"#;
        let Some(Frame::Told(read)) = Frame::read(said) else {
            panic!("not a programme");
        };
        let bare = Song {
            title: "One".to_owned(),
            artist: String::new(),
            album: String::new(),
            year: None,
        };
        assert_eq!(read.playing, Some(bare));
    }

    #[test]
    fn a_frame_and_a_programme_are_no_longer_than_they_may_be() {
        assert_eq!(length([0, 0, 0, 9]), Some(9));
        assert_eq!(length([0, 4, 0, 0]), Some(MOST_FRAME));
        assert_eq!(length([0, 4, 0, 1]), None);
        assert_eq!(length([0xff; 4]), None);

        let long = Frame::Told(Programme {
            people: vec![member(1, "Ada"); MOST_PEOPLE + 5],
            ..Programme::default()
        });
        let Some(Frame::Told(read)) = Frame::read(body(&long.written())) else {
            panic!("not a programme");
        };
        assert_eq!(read.people, vec![member(1, "Ada"); MOST_PEOPLE]);
    }

    /// Frames as 0.1.14 wrote them, one at least of each kind it knows,
    /// each beside the frame it is: the JSON is what its writer made of
    /// them when it was run (`git show v0.1.14:src/platform/room/wire.rs`),
    /// none of it typed here.
    fn wrote_0_1_14() -> Vec<(&'static str, Frame)> {
        let ask = |sound| Frame::Ask {
            secret: [0xa5; SECRET_LENGTH],
            name: "Ada".to_owned(),
            sound,
            own: false,
            plays: false,
            reacts: false,
            votes: false,
            friends: None,
            hands: false,
            back: false,
            pass: None,
        };
        let accepted = |sound| Frame::Accepted {
            host: "Studio".to_owned(),
            sound,
            keeping: sound,
            me: None,
            reacts: false,
            friends: false,
            roster: None,
        };
        let reply = |reply| Frame::Reply { request: 5, reply };
        let two = Requested {
            song: Song {
                title: "Two".to_owned(),
                artist: String::new(),
                album: "Songs".to_owned(),
                year: None,
            },
            size: 10,
            recording: Recording::default(),
        };
        vec![
            (
                r#"{"is":"ask","name":"Ada","secret":"a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5","sound":1}"#,
                ask(true),
            ),
            (
                r#"{"is":"ask","name":"Ada","secret":"a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5","sound":null}"#,
                ask(false),
            ),
            (r#"{"host":"Studio","is":"accepted","keeping":true,"sound":1}"#, accepted(true)),
            (r#"{"host":"Studio","is":"accepted","keeping":false,"sound":null}"#, accepted(false)),
            (r#"{"is":"declined"}"#, Frame::Declined { still: false }),
            (r#"{"is":"told","people":[],"playing":null}"#, Frame::Told(Programme::default())),
            (
                r#"{"is":"told","people":["Ada","Bö"],"playing":{"album":"Songs","artist":"Someone \"S\" Else\n","title":"Thrée","year":null}}"#,
                Frame::Told(Programme {
                    playing: Some(Song {
                        album: "Songs".to_owned(),
                        year: None,
                        ..song("Thr\u{e9}e")
                    }),
                    play: None,
                    by: None,
                    people: vec![Member::unnumbered("Ada"), Member::unnumbered("B\u{f6}")],
                    votes: None,
                }),
            ),
            (r#"{"is":"cover","jpeg":null}"#, Frame::Cover(None)),
            (
                r#"{"is":"offer","next":true,"size":31457280,"track":7}"#,
                Frame::Offer {
                    track: 7,
                    size: 31_457_280,
                    next: true,
                },
            ),
            (
                r#"{"is":"sum","sha256":"3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c","track":7}"#,
                Frame::Sum {
                    track: 7,
                    hash: [0x3c; HASH_LENGTH],
                },
            ),
            (r#"{"is":"gone","track":7}"#, Frame::Gone { track: 7 }),
            (r#"{"is":"state","track":null}"#, Frame::State(None)),
            (
                r#"{"at":3600000000,"is":"state","playing":true,"position":61250000,"track":7}"#,
                Frame::State(Some(Stand {
                    track: 7,
                    playing: true,
                    position: 61_250_000,
                    at: 3_600_000_000,
                })),
            ),
            (r#"{"is":"keeping","keeping":false}"#, Frame::Keeping(false)),
            (r#"{"is":"ping","sent":12}"#, Frame::Ping { sent: 12 }),
            (r#"{"at":99,"is":"pong","sent":12}"#, Frame::Pong { sent: 12, at: 99 }),
            (
                r#"{"from":65536,"is":"want","stream":3,"to":131072,"track":7}"#,
                Frame::Want {
                    track: 7,
                    stream: 3,
                    from: 65_536,
                    to: 131_072,
                },
            ),
            (
                r#"{"bytes":131072,"is":"have","track":7}"#,
                Frame::Have {
                    track: 7,
                    bytes: 131_072,
                },
            ),
            (r#"{"is":"lets","requests":true}"#, Frame::Lets(true)),
            (
                r#"{"is":"request","list":null,"of":1,"request":4,"tracks":[{"album":"","artist":"Someone \"S\" Else\n","size":31457280,"title":"One","year":1997}]}"#,
                Frame::Request {
                    request: 4,
                    list: None,
                    of: 1,
                    tracks: vec![asked_for("One", 31_457_280)],
                },
            ),
            (
                r#"{"is":"request","list":"Thrée \"mixes\"","of":3,"request":5,"tracks":[{"album":"","artist":"Someone \"S\" Else\n","size":9,"title":"One","year":1997},{"album":"Songs","artist":"","size":10,"title":"Two","year":null}]}"#,
                Frame::Request {
                    request: 5,
                    list: Some("Thr\u{e9}e \"mixes\"".to_owned()),
                    of: 3,
                    tracks: vec![asked_for("One", 9), two],
                },
            ),
            (
                r#"{"is":"more","request":5,"tracks":[{"album":"","artist":"Someone \"S\" Else\n","size":11,"title":"Three","year":1997}]}"#,
                Frame::More {
                    request: 5,
                    tracks: vec![asked_for("Three", 11)],
                },
            ),
            (r#"{"is":"reply","reply":"denied","request":5}"#, reply(Reply::Denied)),
            (r#"{"is":"reply","reply":"accepted","request":5}"#, reply(Reply::Accepted)),
            (r#"{"is":"reply","reply":"queued","request":5}"#, reply(Reply::Queued)),
            (r#"{"is":"reply","reply":"failed","request":5}"#, reply(Reply::Failed)),
            (
                r#"{"index":2,"is":"fetch","request":5,"track":9}"#,
                Frame::Fetch {
                    request: 5,
                    index: 2,
                    track: 9,
                },
            ),
        ]
    }

    /// What this player says with `frame`.
    fn said(frame: &Frame) -> Value {
        serde_json::from_slice(body(&frame.written())).unwrap()
    }

    /// What is `said` without what is said under the keys `beyond`.
    fn without(mut said: Value, beyond: &[&str]) -> Value {
        if let Some(said) = said.as_object_mut() {
            said.retain(|key, _| !beyond.contains(&key.as_str()));
        }
        said
    }

    #[test]
    fn what_a_player_from_before_own_copies_wrote_is_read_as_it_said_it() {
        // It says nothing of own copies as it asks: it is told no song,
        // and sent every file. What it asks to have queued tells no
        // recording.
        for (wrote, frame) in wrote_0_1_14() {
            assert_eq!(Frame::read(wrote.as_bytes()), Some(frame), "{wrote}");
        }
        // A later way of speaking of own copies is not this one.
        let later = format!(
            r#"{{"is":"ask","secret":"{}","name":"Ada","sound":1,"own":2}}"#,
            hex(&[0xa5; SECRET_LENGTH])
        );
        let read = Frame::read(later.as_bytes());
        assert!(matches!(read, Some(Frame::Ask { sound: true, own: false, .. })));
        // An artist to match a track by that is no name is none, and
        // the track is asked for all the same.
        let odd = br#"{"is":"more","request":5,"tracks":[{"title":"One","size":9,"credited":7}]}"#;
        let Some(Frame::More { tracks, .. }) = Frame::read(odd) else {
            panic!("a track with an odd artist is not read");
        };
        assert_eq!((tracks[0].size, &tracks[0].recording), (9, &Recording::default()));
    }

    /// The reader of 0.1.14 looks up the keys it knows, of a frame and of
    /// a track that is asked for, and passes over any other, as it does
    /// over a frame of a kind it does not know: what this player writes
    /// is read by it as the frame it wrote itself, when the two differ
    /// only by keys it never looks up.
    #[test]
    fn a_player_from_before_own_copies_reads_what_this_one_writes_and_passes_over_the_rest() {
        let wrote = |wrote: &str| -> Value { serde_json::from_str(wrote).unwrap() };
        // What says nothing new is what 0.1.14 wrote, but for whether
        // own copies are played, which is said to be not, and for the
        // numbers of members and plays, for who asked for what plays and
        // for reactions, of which there are none.
        const BEYOND: [&str; 15] = [
            "own", "plays", "you", "play", "members", "by", "reacts", "votes", "friends", "hands", "back", "pass",
            "roster", "number", "still",
        ];
        let released = wrote_0_1_14();
        let (mut asked, mut requested) = (None, None);
        for (released, frame) in &released {
            assert_eq!(without(said(frame), &BEYOND), wrote(released), "{released}");
            match frame {
                Frame::Ask { sound: true, .. } => asked = Some(wrote(released)),
                Frame::Request { list: None, .. } => requested = Some((wrote(released), frame.clone())),
                _ => {}
            }
        }
        let (asked, (requested, request)) = (asked.unwrap(), requested.unwrap());

        // A guest that plays its own copies says so, and only then.
        let ask = |own| Frame::Ask {
            secret: [0xa5; SECRET_LENGTH],
            name: "Ada".to_owned(),
            sound: true,
            own,
            plays: true,
            reacts: true,
            votes: true,
            friends: Some(Sealed("5e".repeat(1024))),
            hands: true,
            back: false,
            pass: None,
        };
        for own in [false, true] {
            let said = said(&ask(own));
            assert_eq!(said["own"] == 1, own);
            assert_eq!(without(said, &BEYOND), asked);
        }

        // It is told who is in and what plays as ever, beside the numbers.
        let told = Frame::Told(Programme {
            playing: Some(song("One")),
            play: Some(7),
            by: Some(member(4, "Bo")),
            people: vec![member(1, "Ada"), member(4, "Bo")],
            votes: Some(Tally { has: 0, needs: 1 }),
        });
        let told = said(&told);
        assert_eq!((&told["play"], &told["members"]), (&json!(7), &json!([1, 4])));
        assert_eq!(told["by"], json!({"id": 4, "name": "Bo"}));
        let names = json!({
            "is": "told",
            "playing": {"title": "One", "artist": song("One").artist, "album": "", "year": 1997},
            "people": ["Ada", "Bo"],
        });
        assert_eq!(without(told, &BEYOND), names);

        // The frames that tell of own copies are of no kind it knows.
        let kinds: Vec<Value> = released.iter().map(|(released, _)| wrote(released)["is"].clone()).collect();
        let song = named();
        let reacted = [
            Frame::React {
                play: 3,
                reactions: Reactions::default(),
            },
            Frame::Reactions {
                play: 3,
                by: Vec::new(),
            },
        ];
        for frame in [Frame::Named { track: 3, song }, Frame::Own { track: 3 }].into_iter().chain(reacted) {
            assert!(!kinds.contains(&said(&frame)["is"]), "{frame:?}");
        }

        // A request tells its recording beside what 0.1.14 reads of a
        // track: all of it that the track has, and none it has not.
        let Frame::Request { request, list, of, mut tracks } = request else {
            panic!("not a request");
        };
        tracks[0].recording = Recording {
            isrc: Some("USRC17607839".to_owned()),
            recording_id: None,
            duration_ms: Some(215_000),
            artist: Some("Someone".to_owned()),
        };
        let request = Frame::Request {
            request,
            list,
            of,
            tracks,
        };
        let mut told = said(&request);
        let track = told["tracks"][0].take();
        assert_eq!(track["isrc"], "USRC17607839");
        assert_eq!(track["duration"], 215_000);
        assert_eq!(track["credited"], "Someone");
        assert_eq!(track.get("recording"), None);
        told["tracks"][0] = without(track, &["isrc", "duration", "credited"]);
        assert_eq!(told, requested);
        assert_eq!(Frame::read(body(&request.written())), Some(request));
    }

    #[test]
    fn a_number_that_is_none_costs_a_room_no_name_and_no_track() {
        let told = |more: &str| {
            let said = format!(
                r#"{{"is":"told","playing":{{"title":"One"}},"people":["Ada","Bo"]{more}}}"#
            );
            let Some(Frame::Told(told)) = Frame::read(said.as_bytes()) else {
                panic!("not a programme: {said}");
            };
            assert!(told.playing.is_some());
            let names: Vec<&str> = told.people.iter().map(|member| member.name.as_str()).collect();
            assert_eq!(names, ["Ada", "Bo"]);
            let ids: Vec<Option<u64>> = told.people.iter().map(|member| member.id).collect();
            (told.play, ids)
        };
        assert_eq!(told(r#","play":7,"members":[1,4]"#), (Some(7), vec![Some(1), Some(4)]));
        assert_eq!(told(r#","play":-7,"members":[1,"4"]"#), (None, vec![Some(1), None]));
        // One too few, and whose is which is not known.
        assert_eq!(told(r#","play":"7","members":[1]"#), (None, vec![None, None]));
        assert_eq!(told(r#","members":7"#), (None, vec![None, None]));

        // Who asked for what plays is told by a name, or is not told.
        let by = |playing: &str, by: &str| {
            let said = format!(r#"{{"is":"told","playing":{playing},"people":[],"by":{by}}}"#);
            match Frame::read(said.as_bytes()) {
                Some(Frame::Told(told)) => told.by,
                other => panic!("not a programme: {other:?}"),
            }
        };
        let one = r#"{"title":"One"}"#;
        assert_eq!(by(one, r#"{"id":4,"name":"Bo"}"#), Some(member(4, "Bo")));
        assert_eq!(by(one, r#"{"id":"4","name":"Bo"}"#), Some(Member::unnumbered("Bo")));
        for odd in ["null", "7", "\"Bo\"", r#"{"id":4}"#, r#"{"id":4,"name":7}"#] {
            assert_eq!(by(one, odd), None, "{odd}");
        }
        assert_eq!(by("null", r#"{"id":4,"name":"Bo"}"#), None);

        // A later way of speaking of them is not this one.
        let accepted = |more: &str| {
            let said = format!(r#"{{"is":"accepted","host":"Studio","sound":1{more}}}"#);
            match Frame::read(said.as_bytes()) {
                Some(Frame::Accepted { sound: true, me, .. }) => me,
                other => panic!("not accepted: {other:?}"),
            }
        };
        assert_eq!(accepted(r#","plays":1,"you":3"#), Some(3));
        assert_eq!(accepted(r#","plays":2,"you":3"#), None);
        assert_eq!(accepted(r#","you":3"#), None);
        assert_eq!(accepted(r#","plays":1,"you":"3""#), None);
    }

    #[test]
    fn a_reaction_that_is_not_known_is_passed_over_and_costs_the_others_nothing() {
        use super::super::Reaction;

        // Of a later version, no number at all, or said twice: what is
        // known of them counts, once.
        let said = br#"{"is":"react","play":7,"reactions":[0,3,7,99,-1,"1",1.5,3,18446744073709551615]}"#;
        let Some(Frame::React { play: 7, reactions }) = Frame::read(said) else {
            panic!("not a reaction");
        };
        let known: Vec<Reaction> = Reaction::ALL.into_iter().filter(|&one| reactions.has(one)).collect();
        assert_eq!(known, [Reaction::Fire]);
        assert_eq!(reactions.numbers().collect::<Vec<_>>(), [3]);

        // Who has no number, no name or no reaction that is known is left
        // out, and no more people are read than react.
        let said = br#"{"is":"reactions","play":7,"by":[
            {"id":1,"name":"Ada","reactions":[1]},
            {"name":"Bo","reactions":[1]},
            {"id":2,"reactions":[1]},
            {"id":3,"name":"Cy","reactions":[7]},
            {"id":4,"name":"Di"},
            7,
            {"id":5,"name":"Ed","reactions":[7,2]}
        ]}"#;
        let Some(Frame::Reactions { play: 7, by }) = Frame::read(said) else {
            panic!("not reactions");
        };
        let names: Vec<&str> = by.iter().map(|reacted| reacted.member.name.as_str()).collect();
        assert_eq!(names, ["Ada", "Ed"]);

        // As many as there may be, under names as long as the app tells
        // them, are well within a frame.
        let reacted = |id| Reacted {
            member: member(id, &"\u{1f525}".repeat(40)),
            reactions: Reactions::of(1..=6),
        };
        let many = Frame::Reactions {
            play: u64::MAX,
            by: (0..MOST_REACTED as u64 + 5).map(reacted).collect(),
        };
        let written = many.written();
        assert!(body(&written).len() < MOST_FRAME / 8);
        let Some(Frame::Reactions { by, .. }) = Frame::read(body(&written)) else {
            panic!("not reactions");
        };
        assert_eq!(by.len(), MOST_REACTED);
    }

    #[test]
    fn a_gain_that_is_no_number_is_none_and_costs_the_other_nothing() {
        let gains = |said: &str| {
            let said = format!(r#"{{"is":"gains","track":1,{said}}}"#);
            match Frame::read(said.as_bytes()) {
                Some(Frame::Gains { track: 1, gains }) => gains,
                other => panic!("not gains: {other:?}"),
            }
        };
        let quiet = Some(Gain {
            gain: -300,
            peak: None,
        });
        for song in ["null", "[]", "3", "[1.5,0]", "[\"1\",0]", "[4294967296,0]"] {
            let read = gains(&format!(r#""song":{song},"album":[-300,null]"#));
            assert_eq!((read.track, read.album), (None, quiet), "{song}");
        }
        assert_eq!(gains(r#""song":[-300,"loud"]"#).track, quiet);
    }

    #[test]
    fn votes_that_make_no_sense_are_none_and_cost_what_plays_nothing() {
        let told = |votes: &str| {
            let song = r#"{"title":"One","artist":"","album":"","year":null}"#;
            let said = format!(r#"{{"is":"told","playing":{song},"people":[],"votes":{votes}}}"#);
            match Frame::read(said.as_bytes()) {
                Some(Frame::Told(programme)) => {
                    assert!(programme.playing.is_some());
                    programme.votes
                }
                other => panic!("not what plays: {other:?}"),
            }
        };
        assert_eq!(told(r#"{"has":1,"needs":3}"#), Some(Tally { has: 1, needs: 3 }));
        for votes in [
            "null",
            "3",
            r#"{"has":1}"#,
            r#"{"has":0,"needs":0}"#,
            r#"{"has":4,"needs":3}"#,
            r#"{"has":-1,"needs":3}"#,
            r#"{"has":1,"needs":4294967296}"#,
        ] {
            assert_eq!(told(votes), None, "{votes}");
        }
        let nothing = br#"{"is":"told","playing":null,"people":[],"votes":{"has":1,"needs":2}}"#;
        assert_eq!(Frame::read(nothing), Some(Frame::Told(Programme::default())));
    }

    #[test]
    fn a_song_is_told_by_no_more_than_a_name_and_a_code_are_long() {
        let long = "n".repeat(MOST_NAMED + 1);
        let fits = "n".repeat(MOST_NAMED);
        let named = |key: &str, value: &str| {
            let mut said = json!({"is": "named", "track": 1, "title": "One"});
            said[key] = json!(value);
            Frame::read(said.to_string().as_bytes())
        };
        // A name that is too long is no song at all: its file is sent.
        for key in ["title", "artist", "album"] {
            assert_eq!(named(key, &long), None, "{key}");
            assert!(named(key, &fits).is_some(), "{key}");
        }
        // A code that is too long, or is no text, is no code: the song
        // is told by its names.
        let code = "c".repeat(MOST_CODE + 1);
        for key in ["isrc", "recording"] {
            let Some(Frame::Named { song, .. }) = named(key, &code) else {
                panic!("a song with a long {key} is not read");
            };
            assert_eq!((song.isrc, song.recording_id), (None, None));
        }
        let odd = br#"{"is":"named","track":1,"title":"One","isrc":7,"duration":"long"}"#;
        let Some(Frame::Named { song, .. }) = Frame::read(odd) else {
            panic!("a song with an odd code is not read");
        };
        assert_eq!(song, TrackIdentity { title: "One".to_owned(), ..TrackIdentity::default() });

        // And none that would not be read is told.
        let mut song = self::named();
        assert!(tellable(&song));
        song.album = Some(long.clone());
        assert!(!tellable(&song));
        song.album = None;
        song.isrc = Some(code);
        assert!(!tellable(&song));

        // As long as it gets, a song fits the frame a guest reads.
        let song = TrackIdentity {
            isrc: Some("c".repeat(MOST_CODE)),
            recording_id: Some("c".repeat(MOST_CODE)),
            title: "\u{1}".repeat(MOST_NAMED),
            artist: Some("\u{1}".repeat(MOST_NAMED)),
            album: Some("\u{1}".repeat(MOST_NAMED)),
            duration_ms: Some(u64::MAX),
        };
        assert!(tellable(&song));
        let frame = Frame::Named { track: u32::MAX, song };
        let written = frame.written();
        assert!(body(&written).len() <= MOST_FRAME);
        assert_eq!(Frame::read(body(&written)), Some(frame));
    }

    #[test]
    fn a_request_is_told_in_as_many_frames_as_its_tracks_need() {
        const MOST: usize = 4096;
        let long = "\u{e9}".repeat(200);
        let tracks: Vec<Requested> = (0..40)
            .map(|index| Requested {
                song: Song {
                    title: format!("{index} {long}"),
                    artist: long.clone(),
                    album: long.clone(),
                    year: Some(1997),
                },
                size: index + 1,
                // As long as what tells a recording gets.
                recording: Recording {
                    isrc: Some("USRC17607839".to_owned()),
                    recording_id: Some("b1a9c0e9-d987-4042-ae91-78d6a3267d69".to_owned()),
                    duration_ms: Some(u64::MAX),
                    artist: Some(long.clone()),
                },
            })
            .collect();

        // A track is one frame, which names no playlist.
        let single = requests(3, None, &tracks[..1], MOST).unwrap();
        let [Frame::Request {
            request: 3,
            list: None,
            of: 1,
            tracks: told,
        }] = single.as_slice()
        else {
            panic!("not a track's request: {single:?}");
        };
        assert_eq!(told.as_slice(), &tracks[..1]);

        // A playlist's tracks come in their order, over frames none of
        // which is longer than a guest's may be, and are read as written.
        let frames = requests(4, Some("Mix"), &tracks, MOST).unwrap();
        assert!(frames.len() > 1);
        let mut read = Vec::new();
        for (index, frame) in frames.iter().enumerate() {
            let written = frame.written();
            assert!(written.len() - 4 <= MOST, "{}", written.len());
            match Frame::read(body(&written)) {
                Some(Frame::Request {
                    request: 4,
                    list,
                    of: 40,
                    tracks,
                }) if index == 0 => {
                    assert_eq!(list.as_deref(), Some("Mix"));
                    read.extend(tracks);
                }
                Some(Frame::More { request: 4, tracks }) if index > 0 => read.extend(tracks),
                other => panic!("not a frame of the request: {other:?}"),
            }
        }
        assert_eq!(read, tracks);

        // Nothing is no request, and a track no frame holds is not told.
        assert_eq!(requests(5, None, &[], MOST), None);
        assert_eq!(requests(5, None, &tracks[..1], 64), None);
        // More tracks than a playlist has are not read.
        let many = Frame::More {
            request: 6,
            tracks: vec![asked_for("One", 1); MOST_LISTED + 5],
        };
        let Some(Frame::More { tracks, .. }) = Frame::read(body(&many.written())) else {
            panic!("not more of a request");
        };
        assert_eq!(tracks.len(), MOST_LISTED);
    }

    #[test]
    fn what_friends_say_is_no_longer_than_it_is_and_in_no_log() {
        let sealed = |length: usize| Sealed("5".repeat(length));
        let ask = |friends| Frame::Ask {
            secret: [0xa5; SECRET_LENGTH],
            // Forty characters, each as long as one is written.
            name: "\u{10ffff}".repeat(40),
            sound: true,
            own: true,
            plays: true,
            reacts: true,
            votes: true,
            friends,
            hands: true,
            back: false,
            pass: None,
        };
        // A host of any version reads this much as it is asked.
        assert!(ask(Some(sealed(MOST_GREETING))).written().len() < 3072);
        assert_eq!(said(&ask(None))["friends"], Value::Null);
        // Nobody's is longer: a guest that says more is one like any other.
        let long = ask(Some(sealed(MOST_GREETING + 1))).written();
        let read = Frame::read(body(&long));
        assert!(matches!(read, Some(Frame::Ask { friends: None, .. })), "{read:?}");
        assert_eq!(Frame::read(body(&Frame::Friend(sealed(MOST_LETTER + 1)).written())), None);
        let letter = Frame::Friend(sealed(MOST_LETTER));
        assert_eq!(Frame::read(body(&letter.written())), Some(letter.clone()));

        assert_eq!(format!("{letter:?}"), "Friend(Sealed(512 bytes))");
    }
}
