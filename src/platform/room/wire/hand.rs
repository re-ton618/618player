//! How the words of a room's members about who hosts it next are written
//! ([`succession`](super::super::succession)), and what the next host takes
//! over ([`Estate`]). All that comes in is another player's word: a roster is
//! no longer than a room has members, and whether it can be one is seen where
//! it is taken.

use serde_json::{json, Value};

use super::super::friends::{PutOut, MOST_MARKS};
use super::super::succession::{Member, Roster, Stamp, Stand, Standby, Term, Word};
use super::super::{hex, unhex, Due, Estate, Member as Named, MOST_DUE};
use super::{identity, read_identity, tellable, MOST_PEOPLE};

/// The members of a roster that are read, at most, and the bytes of what the
/// next host takes over that are written: with the longest names there may
/// be, fewer songs than otherwise.
const MOST_MEMBERS: usize = 32;
const MOST_ESTATE: usize = 96 * 1024;

fn term(term: Term) -> Value {
    json!([term.round, term.host])
}

fn stamp(stamp: Stamp) -> Value {
    json!([stamp.term.round, stamp.term.host, stamp.number])
}

/// The members in the order they are asked in to host, and nothing of why:
/// those who go first, and then the others, each by their numbers.
pub(super) fn roster(roster: &Roster) -> Value {
    let member = |member: &Member| json!([member.id, hex(&member.standby.0), u8::from(member.able)]);
    let of = |first: bool| roster.members.iter().filter(move |member| member.trusted == first);
    json!({
        "stamp": stamp(roster.stamp),
        "members": of(true).chain(of(false)).map(member).collect::<Vec<_>>(),
    })
}

pub(super) fn word(word: &Word) -> Value {
    match word {
        Word::Pulse {
            number,
            term: of,
            hosts,
            base,
            roster: told,
            offer,
        } => json!({
            "is": "pulse",
            "number": number,
            "term": term(*of),
            "hosts": hosts,
            "base": stamp(*base),
            "roster": told.as_ref().map(roster),
            "offer": offer,
        }),
        Word::Heard {
            number,
            term: of,
            has,
            takes,
        } => json!({
            "is": "heard",
            "number": number,
            "term": term(*of),
            "has": stamp(*has),
            "takes": takes.map(|(offer, yes)| json!([offer, yes])),
        }),
        Word::Free { term: of, next } => json!({ "is": "free", "term": term(*of), "next": next }),
        Word::With {
            term: of,
            how,
            refused,
            roster: told,
        } => json!({
            "is": "with",
            "term": term(*of),
            "how": match how {
                Stand::Looks => "looks",
                Stand::Asked => "asked",
                Stand::Refuses => "refuses",
                Stand::Over => "over",
            },
            "refused": refused,
            "roster": roster(told),
        }),
        Word::Later { term: of, roster: told } => {
            json!({ "is": "later", "term": term(*of), "roster": roster(told) })
        }
        Word::Closed { term: of } => json!({ "is": "closed", "term": term(*of) }),
    }
}

fn read_term(said: &Value) -> Option<Term> {
    let [round, host] = said.as_array()?.as_slice() else { return None };
    Some(Term {
        round: round.as_u64()?,
        host: host.as_u64()?,
    })
}

fn read_stamp(said: &Value) -> Option<Stamp> {
    let [round, host, number] = said.as_array()?.as_slice() else { return None };
    Some(Stamp {
        term: Term {
            round: round.as_u64()?,
            host: host.as_u64()?,
        },
        number: number.as_u64()?,
    })
}

pub(super) fn read_roster(said: &Value) -> Option<Roster> {
    let member = |said: &Value| {
        let [id, standby, able] = said.as_array()?.as_slice() else { return None };
        Some(Member {
            id: id.as_u64()?,
            standby: Standby(unhex(standby.as_str()?)?),
            trusted: false,
            able: able.as_u64()? != 0,
        })
    };
    let members = said.get("members")?.as_array()?;
    if members.len() > MOST_MEMBERS {
        return None;
    }
    let mut members: Vec<Member> = members.iter().map(member).collect::<Option<_>>()?;
    // Where the numbers begin anew the others do. Where they never do, those
    // who go first are the first anyway.
    let first = members.windows(2).position(|two| two[1].id < two[0].id).map_or(0, |last| last + 1);
    for member in &mut members[..first] {
        member.trusted = true;
    }
    members.sort_by_key(|member| member.id);
    Some(Roster {
        stamp: read_stamp(said.get("stamp")?)?,
        members,
    })
}

/// A number that need not be there, `None` for one that is none.
fn some_number(said: &Value, key: &str) -> Option<Option<u64>> {
    match said.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(number) => number.as_u64().map(Some),
    }
}

pub(super) fn read_word(said: &Value) -> Option<Word> {
    let term = read_term(said.get("term")?)?;
    let told = || read_roster(said.get("roster")?);
    let stamp = |key: &str| read_stamp(said.get(key)?);
    Some(match said.get("is")?.as_str()? {
        "pulse" => Word::Pulse {
            number: said.get("number")?.as_u64()?,
            term,
            hosts: said.get("hosts")?.as_bool()?,
            base: stamp("base")?,
            roster: match said.get("roster") {
                None | Some(Value::Null) => None,
                Some(_) => Some(told()?),
            },
            offer: some_number(said, "offer")?,
        },
        "heard" => Word::Heard {
            number: said.get("number")?.as_u64()?,
            term,
            has: stamp("has")?,
            takes: match said.get("takes") {
                None | Some(Value::Null) => None,
                Some(takes) => {
                    let [offer, yes] = takes.as_array()?.as_slice() else { return None };
                    Some((offer.as_u64()?, yes.as_bool()?))
                }
            },
        },
        "free" => Word::Free {
            term,
            next: some_number(said, "next")?,
        },
        "with" => Word::With {
            term,
            how: match said.get("how")?.as_str()? {
                "looks" => Stand::Looks,
                "asked" => Stand::Asked,
                "refuses" => Stand::Refuses,
                "over" => Stand::Over,
                _ => return None,
            },
            refused: {
                let refused = said.get("refused")?.as_array()?;
                if refused.len() > MOST_MEMBERS {
                    return None;
                }
                refused.iter().map(Value::as_u64).collect::<Option<_>>()?
            },
            roster: told()?,
        },
        "later" => Word::Later {
            term,
            roster: told()?,
        },
        "closed" => Word::Closed { term },
        _ => return None,
    })
}

/// As many of the songs as there is room for, those that come first.
pub(super) fn estate(estate: &Estate) -> Value {
    let mut bytes = 0;
    let due = |due: &Due| {
        let mut told = identity(&due.song);
        if let Some(by) = &due.by {
            told["by"] = json!([by.id, by.name]);
        }
        told
    };
    let songs = estate.songs.iter().filter(|due| tellable(&due.song)).map(due);
    let songs = songs.take(MOST_DUE).take_while(|told| {
        bytes += told.to_string().len();
        bytes <= MOST_ESTATE
    });
    json!({
        "is": "estate",
        "songs": songs.collect::<Vec<_>>(),
        "playing": estate.playing,
        "play": estate.play,
        "rights": estate.rights,
        "votes": estate.threshold,
        "keeping": estate.keeping,
        "out": estate.out.tells().map(|(salt, marks)| json!({
            "salt": hex(salt),
            "marks": marks.iter().map(|mark| hex(mark)).collect::<Vec<_>>(),
        })),
        "given": estate.given,
    })
}

fn read_out(said: &Value) -> Option<PutOut> {
    let marks = said.get("marks")?.as_array()?.iter().take(MOST_MARKS);
    let marks = marks.map(|mark| unhex(mark.as_str()?)).collect::<Option<_>>()?;
    Some(PutOut::told(unhex(said.get("salt")?.as_str()?)?, marks))
}

pub(super) fn read_estate(said: &Value) -> Option<Estate> {
    let due = |said: &Value| {
        Some(Due {
            song: read_identity(said)?,
            by: said.get("by").and_then(|by| {
                let [id, name] = by.as_array()?.as_slice() else { return None };
                Some(Named {
                    id: id.as_u64(),
                    name: name.as_str()?.to_owned(),
                })
            }),
        })
    };
    let right = |said: &Value| {
        let [member, right] = said.as_array()?.as_slice() else { return None };
        Some((member.as_u64()?, u8::try_from(right.as_u64()?).ok()?))
    };
    let list = |key: &str| said.get(key).and_then(Value::as_array);
    let small = |key: &str| u8::try_from(said.get(key)?.as_u64()?).ok();
    Some(Estate {
        // One that does not read is a song the next host has not.
        songs: list("songs")?.iter().take(MOST_DUE).filter_map(due).collect(),
        playing: said.get("playing")?.as_bool()?,
        play: said.get("play")?.as_u64()?,
        rights: list("rights")?.iter().take(MOST_PEOPLE).filter_map(right).collect(),
        threshold: small("votes")?,
        keeping: said.get("keeping")?.as_bool()?,
        out: said.get("out").and_then(read_out).unwrap_or_default(),
        given: said.get("given")?.as_u64()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::TrackIdentity;

    fn of(members: u64) -> Roster {
        let member = |id| Member {
            id,
            standby: Standby([id as u8; 32]),
            trusted: id % 2 == 1,
            able: id != 3,
        };
        Roster {
            stamp: Stamp {
                term: Term { round: 7, host: 2 },
                number: 9,
            },
            members: (0..members).map(member).collect(),
        }
    }

    #[test]
    fn every_word_about_the_host_is_read_as_it_was_written() {
        let last = Term { round: 8, host: 4 };
        let base = of(1).stamp;
        let words = [
            Word::Pulse {
                number: 3,
                term: last,
                hosts: true,
                base,
                roster: Some(of(5)),
                offer: Some(2),
            },
            Word::Pulse {
                number: 4,
                term: last,
                hosts: false,
                base,
                roster: None,
                offer: None,
            },
            Word::Heard {
                number: 4,
                term: last,
                has: base,
                takes: Some((2, false)),
            },
            Word::Heard {
                number: 4,
                term: last,
                has: base,
                takes: None,
            },
            Word::Free { term: last, next: Some(5) },
            Word::Free { term: last, next: None },
            Word::With {
                term: last,
                how: Stand::Refuses,
                refused: vec![1, 5],
                roster: of(17),
            },
            Word::Later { term: last, roster: of(2) },
            Word::Closed { term: last },
        ];
        for said in words {
            assert_eq!(read_word(&word(&said)), Some(said));
        }
        // The fullest there may be is a frame anybody reads.
        let full = Word::With {
            term: last,
            how: Stand::Looks,
            refused: (0..32).collect(),
            roster: of(32),
        };
        assert!(super::super::Frame::Hand(full).written().len() < 4096);
        let more = Word::Later { term: last, roster: of(33) };
        assert_eq!(read_word(&word(&more)), None);
    }

    #[test]
    fn a_roster_says_who_goes_first_and_not_why() {
        for first in [vec![], vec![1], vec![0, 1], vec![2, 4], vec![0, 1, 2, 3, 4, 5], vec![5]] {
            let mut told = of(6);
            for member in &mut told.members {
                member.trusted = first.contains(&member.id);
            }
            let written = roster(&told);
            let read = read_roster(&written).unwrap();
            assert_eq!(read.line(), told.line(), "{first:?}");
            // Whoever tells it on tells the same.
            assert_eq!(roster(&read), written);
        }
    }

    #[test]
    fn what_the_next_host_takes_over_is_read_as_it_was_written_as_far_as_there_is_room() {
        let due = |title: String, by: Option<u64>| Due {
            song: TrackIdentity {
                title,
                artist: Some("Someone".to_owned()),
                isrc: Some("X".to_owned()),
                duration_ms: Some(5),
                ..TrackIdentity::default()
            },
            by: by.map(|id| Named {
                id: Some(id),
                name: "Ada".to_owned(),
            }),
        };
        let mut told = Estate {
            songs: vec![due("One".to_owned(), None), due("Two".to_owned(), Some(4))],
            playing: true,
            play: 12,
            rights: vec![(1, 0), (4, 3)],
            threshold: 2,
            keeping: true,
            out: PutOut::default(),
            given: 6,
        };
        told.out.add(crate::platform::room::friends::test_friend(1, "Ada").id);
        assert_eq!(read_estate(&estate(&told)), Some(told.clone()));
        told.songs = (0..300).map(|_| due("n".repeat(1000), None)).collect();
        let written = estate(&told);
        assert!(written.to_string().len() < 2 * MOST_ESTATE);
        assert!(read_estate(&written).unwrap().songs.len() > 80);
    }
}
