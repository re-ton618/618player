//! The link to a room, which its host shares and a friend's system opens
//! the app with: `player618://join/1?room=<invite>&host=<name>`. The
//! README tells other apps how one is written, so what is here is a
//! promise: a link that is read today is read by every later version, and
//! whatever changes about how one is written raises its version.
//!
//! Anyone can write a link, and a web page can have the system open one. It
//! is read whole or not at all, its invite as strictly as a pasted one, and
//! what it calls the host is a claim: only the host's own player tells who
//! it is, once it is asked.

use std::fmt;

use super::super::room::{kept, MOST_NAME};
use crate::platform::room::Invite;

/// What a link starts with, up to what it is for: the scheme `nsh.json`
/// claims.
const START: &str = "player618://";
/// What a link to a room is for. One for anything else is a later
/// version's.
const JOIN: &str = "join";
/// The version of how a link to a room is written. It comes before all
/// that it tells how to read, so that a player from before a version never
/// takes a link of it for one it knows.
const VERSION: &str = "1";
/// The bytes of a link, at most: well over what the longest name takes,
/// each of its characters four bytes and each byte written as three.
const MOST_BYTES: usize = 1024;

/// A link to a room, read or to be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct JoinLink {
    pub(in crate::app) invite: Invite,
    /// What the link says the room's host is called, no longer than a
    /// player's name is and with nothing in it that one has not; none when
    /// it does not say.
    pub(in crate::app) host: Option<String>,
}

/// Why a link is not one to a room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Refusal {
    /// It is for something this version knows nothing of, or for nothing.
    Unknown,
    /// It is to a room, and written as a later version writes one.
    Newer,
    /// It is longer than any link to a room is.
    TooLong,
    /// It has a part no link to a room has.
    Extra,
    /// It says the same thing twice, which leaves open which is meant.
    Doubled,
    /// It has no invite, or what stands for it is none.
    Invite,
    /// The host's name is longer than one is, or is not written as text.
    Host,
}

/// As the user is told it.
impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unknown => "This version of 618player does not know what the link is for.",
            Self::Newer => "The link was made by a newer version of 618player. Update to open it.",
            Self::TooLong => "The link is too long to be one to a room.",
            Self::Extra => "The link has something in it that no link to a room has.",
            Self::Doubled => "The link says the same thing twice.",
            Self::Invite => "The join code in the link is missing or not whole.",
            Self::Host => "The name in the link is too long or damaged.",
        })
    }
}

impl JoinLink {
    /// The link to the room `invite` is to, whose host calls itself `host`
    /// (nothing, when it has no name).
    pub(in crate::app) fn new(invite: Invite, host: &str) -> Self {
        Self {
            invite,
            host: named(host),
        }
    }

    /// The link that was `written`, or why it is none.
    pub(in crate::app) fn read(written: &str) -> Result<Self, Refusal> {
        let rest = written
            .get(..START.len())
            .filter(|start| start.eq_ignore_ascii_case(START))
            .map(|_| &written[START.len()..])
            .ok_or(Refusal::Unknown)?;
        let (place, fields) = rest.split_at(rest.find(['?', '#']).unwrap_or(rest.len()));
        let (what, place) = place.split_once('/').unwrap_or((place, ""));
        let (version, more) = match place.split_once('/') {
            Some((version, more)) => (version, Some(more)),
            None => (place, None),
        };
        if what != JOIN || !is_version(version) {
            return Err(Refusal::Unknown);
        }
        // Before anything a later version may write otherwise.
        if version != VERSION {
            return Err(Refusal::Newer);
        }
        if written.len() > MOST_BYTES {
            return Err(Refusal::TooLong);
        }
        if more.is_some() || fields.contains('#') {
            return Err(Refusal::Extra);
        }

        let (mut room, mut host) = (None, None);
        let fields = fields.strip_prefix('?').ok_or(Refusal::Invite)?;
        for field in fields.split('&') {
            let (name, value) = field.split_once('=').ok_or(Refusal::Extra)?;
            let said = match name {
                "room" => &mut room,
                "host" => &mut host,
                _ => return Err(Refusal::Extra),
            };
            if said.replace(value).is_some() {
                return Err(Refusal::Doubled);
            }
        }
        let invite = room
            .and_then(unescaped)
            .and_then(|room| Invite::read(&room))
            .ok_or(Refusal::Invite)?;
        let host = unescaped(host.unwrap_or_default())
            .filter(|host| host.chars().count() <= MOST_NAME)
            .ok_or(Refusal::Host)?;
        Ok(Self {
            invite,
            host: named(&host),
        })
    }
}

/// The invite in what was pasted where a room is joined: a link to it or its
/// join code, alone or in a message, which may have broken the code over
/// lines. Why the link in it is none to a room, when it has one; no reason
/// when it has nothing of the kind.
pub(in crate::app) fn pasted(text: &str) -> Result<Invite, Option<Refusal>> {
    let start = text.char_indices().map(|(at, _)| at).find(|&at| {
        text.get(at..at + START.len()).is_some_and(|start| start.eq_ignore_ascii_case(START))
    });
    let link = start.map(|at| {
        let ends = |c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"');
        let link = text[at..].split(ends).next().unwrap_or_default();
        JoinLink::read(link)
    });
    let refusal = match link {
        Some(Ok(link)) => return Ok(link.invite),
        Some(Err(refusal)) => Some(refusal),
        None => None,
    };
    // The code itself is as good, however what is around it is written.
    Invite::find(text).ok_or(refusal)
}

/// As [`JoinLink::read`] reads it.
impl fmt::Display for JoinLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{START}{JOIN}/{VERSION}?room={}", self.invite)?;
        if let Some(host) = &self.host {
            formatter.write_str("&host=")?;
            escape(host, formatter)?;
        }
        Ok(())
    }
}

/// What a host that calls itself `host` is called in a link, cleaned as a
/// name in a room is: none when that leaves nothing of it.
fn named(host: &str) -> Option<String> {
    let host = kept(host, MOST_NAME);
    let host = host.trim();
    (!host.is_empty()).then(|| host.to_owned())
}

/// Whether `written` is a version of a link: a whole number, written the
/// one way it is.
fn is_version(written: &str) -> bool {
    !written.is_empty()
        && !written.starts_with('0')
        && written.bytes().all(|byte| byte.is_ascii_digit())
}

/// Writes `text` as a link has it: letters and digits of ASCII and the
/// four marks no link gives a meaning as they are, every other byte as `%`
/// and two digits.
fn escape(text: &str, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            write!(formatter, "{}", char::from(byte))?;
        } else {
            write!(formatter, "%{byte:02X}")?;
        }
    }
    Ok(())
}

/// The text `written` in a link: [`escape`]'s, and that of what writes a
/// space as `+`, as forms on the web do. None when an escape is not whole
/// or what they make is no text.
fn unescaped(written: &str) -> Option<String> {
    let digit = |digit: u8| char::from(digit).to_digit(16);
    let mut text = Vec::with_capacity(written.len());
    let mut bytes = written.bytes();
    while let Some(byte) = bytes.next() {
        text.push(match byte {
            b'%' => {
                let (high, low) = (digit(bytes.next()?)?, digit(bytes.next()?)?);
                u8::try_from(high << 4 | low).ok()?
            }
            b'+' => b' ',
            byte => byte,
        });
    }
    String::from_utf8(text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::room::test_invite as invite;

    /// The link of the first version with these fields.
    fn link(fields: &str) -> String {
        format!("player618://join/1?{fields}")
    }

    fn read(fields: &str) -> Result<JoinLink, Refusal> {
        JoinLink::read(&link(fields))
    }

    #[test]
    fn a_link_is_written_as_the_readme_says_and_read_back() {
        let written = JoinLink::new(invite(), "Alex").to_string();
        assert_eq!(written, format!("player618://join/1?room={}&host=Alex", invite()));

        for name in ["Alex", "Ada & Eve = 100% #1?", "Zoë", "名前", "a+b", "🎧".repeat(40).as_str()] {
            let link = JoinLink::new(invite(), name);
            assert_eq!(link.host.as_deref(), Some(name));
            let written = link.to_string();
            assert!(written.is_ascii() && written.len() <= MOST_BYTES, "{written}");
            assert_eq!(JoinLink::read(&written), Ok(link));
        }
    }

    #[test]
    fn a_host_without_a_name_has_a_link_that_says_none() {
        let link = JoinLink::new(invite(), " \u{202e} ");
        assert_eq!(link.host, None);
        assert_eq!(link.to_string(), format!("player618://join/1?room={}", invite()));
        assert_eq!(JoinLink::read(&link.to_string()), Ok(link.clone()));
        assert_eq!(read(&format!("room={}&host=", invite())), Ok(link));
    }

    #[test]
    fn a_link_another_app_wrote_is_read_however_that_writes_the_same() {
        let link = JoinLink::new(invite(), "Ada Lovelace");
        let room = invite().to_string();
        for written in [
            format!("player618://join/1?host=Ada%20Lovelace&room={room}"),
            format!("player618://join/1?room={room}&host=Ada+Lovelace"),
            format!("PLAYER618://join/1?room={}&host=%41da%20Lovelace", room.to_uppercase()),
        ] {
            assert_eq!(JoinLink::read(&written).as_ref(), Ok(&link), "{written}");
        }
    }

    #[test]
    fn the_name_in_a_link_is_cleaned_as_a_name_in_a_room_is_and_no_longer() {
        let host = |host: &str| read(&format!("room={}&host={host}", invite())).map(|link| link.host);
        // Marks that turn how it is read, and ends of lines.
        assert_eq!(host("%E2%80%AEAlex%0D%0A%00"), Ok(Some("Alex".to_owned())));
        assert_eq!(host("%0A%20"), Ok(None));

        assert_eq!(host(&"a".repeat(MOST_NAME)), Ok(Some("a".repeat(MOST_NAME))));
        assert_eq!(host(&"a".repeat(MOST_NAME + 1)), Err(Refusal::Host));
        // Escapes that are cut off, are none or make no text.
        for name in ["%", "%4", "Alex%", "%zz", "%+1", "%FF", "%C3", "%ED%A0%80"] {
            assert_eq!(host(name), Err(Refusal::Host), "{name}");
        }
    }

    #[test]
    fn a_link_of_a_later_version_is_told_apart_whatever_it_has() {
        for later in [
            "player618://join/2".to_owned(),
            format!("player618://join/2?room={}&host=Alex", invite()),
            "player618://join/10/more?anything#at-all".to_owned(),
            format!("player618://join/99999999999999999999?{}", "a".repeat(2 * MOST_BYTES)),
        ] {
            assert_eq!(JoinLink::read(&later), Err(Refusal::Newer), "{later}");
        }
    }

    #[test]
    fn what_is_no_link_to_a_room_is_not_read() {
        let fields = format!("room={}&host=Alex", invite());
        for other in [
            String::new(),
            "é".repeat(20),
            invite().to_string(),
            "player618:".to_owned(),
            "player618://".to_owned(),
            format!("player618:join/1?{fields}"),
            format!("https://join/1?{fields}"),
            format!(" player618://join/1?{fields}"),
            format!("player618://join?{fields}"),
            format!("player618://join/?{fields}"),
            format!("player618://join/0?{fields}"),
            format!("player618://join/01?{fields}"),
            format!("player618://join/+1?{fields}"),
            format!("player618://join/one?{fields}"),
            format!("player618://JOIN/1?{fields}"),
            format!("player618://leave/1?{fields}"),
            format!("player618://eve@join/1?{fields}"),
            format!("player618://join:1/1?{fields}"),
            format!("player618:///join/1?{fields}"),
        ] {
            assert_eq!(JoinLink::read(&other), Err(Refusal::Unknown), "{other}");
        }
    }

    #[test]
    fn a_link_with_more_in_it_than_a_link_has_is_refused_whole() {
        let fields = format!("room={}&host=Alex", invite());
        for extra in [
            format!("player618://join/1/?{fields}"),
            format!("player618://join/1/now?{fields}"),
            link(&format!("{fields}#now")),
            link(&format!("{fields}&approve=yes")),
            link(&format!("{fields}&")),
            link(&format!("&{fields}")),
            link(&format!("{fields}&host")),
            link(&format!("Room={}&{fields}", invite())),
            link(""),
        ] {
            assert_eq!(JoinLink::read(&extra), Err(Refusal::Extra), "{extra}");
        }
        for doubled in ["host=Eve", "host=Alex", "host=", &format!("room={}", invite())] {
            assert_eq!(read(&format!("{fields}&{doubled}")), Err(Refusal::Doubled), "{doubled}");
        }
        let long = format!("{fields}{}", "%20".repeat(MOST_BYTES / 3));
        assert_eq!(read(&long), Err(Refusal::TooLong));
    }

    #[test]
    fn the_invite_in_a_link_is_read_as_strictly_as_a_pasted_one() {
        let room = invite().to_string();
        assert_eq!(JoinLink::read("player618://join/1"), Err(Refusal::Invite));
        for broken in [
            "host=Alex".to_owned(),
            "room=".to_owned(),
            format!("room={}", &room[..room.len() - 2]),
            format!("room={room}00"),
            format!("room={room}="),
            format!("room={}", room.replace("room1-", "room2-")),
            format!("room=%{room}"),
        ] {
            assert_eq!(read(&broken), Err(Refusal::Invite), "{broken}");
        }
    }

    #[test]
    fn what_is_logged_of_a_link_never_has_its_secret() {
        let link = JoinLink::new(invite(), "Alex");
        assert_eq!(format!("{link:?}"), r#"JoinLink { invite: Invite(..), host: Some("Alex") }"#);
    }

    #[test]
    fn a_link_or_a_code_is_found_in_what_was_pasted() {
        let invite = crate::platform::room::test_invite();
        let (code, link) = (invite.to_string(), JoinLink::new(invite.clone(), "Ada B").to_string());
        let (one, two) = code.split_at(70);
        for text in [
            code.clone(),
            link.clone(),
            format!("  {code}\n"),
            format!("\n{link}  "),
            format!("{one}\n  {two}"),
            format!("Join me: {link} see you there"),
            format!("Join me: <{link}>, or paste {code}."),
            format!("here ({code})!"),
            format!("Ünï \u{1f525} {}", code.to_uppercase()),
            // A link that was cut or broken has its code all the same.
            format!("player618://join/1?host=Ada&room={one}\n{two}"),
            format!("({}).", link.split('&').next().unwrap()),
        ] {
            assert_eq!(pasted(&text), Ok(invite.clone()), "{text}");
        }
        assert_eq!(pasted("see you there"), Err(None));
        assert_eq!(pasted(""), Err(None));
        assert_eq!(pasted(&code[..code.len() - 1]), Err(None));
        // One digit too many is no code, and not one cut short either.
        assert_eq!(pasted(&format!("{code}0")), Err(None));
        assert_eq!(pasted("player618://join/9?x=1"), Err(Some(Refusal::Newer)));
        assert_eq!(pasted("player618://join/1?room=618room1-12"), Err(Some(Refusal::Invite)));
    }
}
