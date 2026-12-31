//! OSC 1.0 messages, as far as VRChat speaks it: an address, the types of
//! the arguments and the arguments, each filled up to four bytes, numbers
//! big endian.

/// An argument of a message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Arg<'a> {
    Text(&'a str),
    Bool(bool),
    Int(i32),
    Float(f32),
}

/// The message to `address` with `args`, as it goes in a datagram.
pub(super) fn message(address: &str, args: &[Arg<'_>]) -> Vec<u8> {
    let mut datagram = Vec::with_capacity(256);
    push_text(&mut datagram, address);
    datagram.push(b',');
    datagram.extend(args.iter().map(|arg| match arg {
        Arg::Text(_) => b's',
        Arg::Bool(true) => b'T',
        Arg::Bool(false) => b'F',
        Arg::Int(_) => b'i',
        Arg::Float(_) => b'f',
    }));
    end_text(&mut datagram);
    for arg in args {
        match arg {
            Arg::Text(text) => push_text(&mut datagram, text),
            Arg::Bool(_) => {}
            Arg::Int(value) => datagram.extend(value.to_be_bytes()),
            Arg::Float(value) => datagram.extend(value.to_be_bytes()),
        }
    }
    datagram
}

/// The address and the first argument of the message `datagram` holds;
/// none of a bundle, or of anything malformed.
pub(super) fn read(datagram: &[u8]) -> Option<(&str, Option<Arg<'_>>)> {
    let (address, rest) = split_text(datagram)?;
    let (types, mut rest) = split_text(rest)?;
    if !address.starts_with('/') {
        return None;
    }
    let mut first = None;
    for kind in types.strip_prefix(',')?.bytes() {
        let arg;
        (arg, rest) = match kind {
            b's' => {
                let (text, rest) = split_text(rest)?;
                (Arg::Text(text), rest)
            }
            b'T' => (Arg::Bool(true), rest),
            b'F' => (Arg::Bool(false), rest),
            b'i' => {
                let (value, rest) = rest.split_first_chunk()?;
                (Arg::Int(i32::from_be_bytes(*value)), rest)
            }
            b'f' => {
                let (value, rest) = rest.split_first_chunk()?;
                (Arg::Float(f32::from_be_bytes(*value)), rest)
            }
            _ => return None,
        };
        first = first.or(Some(arg));
    }
    rest.is_empty().then_some((address, first))
}

/// A null would end the text early, and what follows be read as arguments:
/// a song's tags may hold one, and it is left out.
fn push_text(datagram: &mut Vec<u8>, text: &str) {
    datagram.extend(text.bytes().filter(|&byte| byte != 0));
    end_text(datagram);
}

/// One to four nulls: all before it is filled up to four bytes already.
fn end_text(datagram: &mut Vec<u8>) {
    datagram.resize((datagram.len() / 4 + 1) * 4, 0);
}

/// The text `bytes` begin with, and what follows its filling.
fn split_text(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let end = bytes.iter().position(|&byte| byte == 0)?;
    let (text, rest) = bytes.split_at_checked((end / 4 + 1) * 4)?;
    let (text, filling) = text.split_at(end);
    if filling.iter().any(|&byte| byte != 0) {
        return None;
    }
    Some((std::str::from_utf8(text).ok()?, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_written_and_read_as_osc_has_them() {
        for (address, args, datagram) in [
            (
                "/chatbox/input",
                &[Arg::Text("Song"), Arg::Bool(true), Arg::Bool(false)][..],
                &b"/chatbox/input\0\0,sTF\0\0\0\0Song\0\0\0\0"[..],
            ),
            ("/abc", &[Arg::Float(0.5)], b"/abc\0\0\0\0,f\0\0\x3f\0\0\0"),
            ("/ab", &[Arg::Int(-2)], b"/ab\0,i\0\0\xff\xff\xff\xfe"),
            ("/ab", &[], b"/ab\0,\0\0\0"),
        ] {
            assert_eq!(message(address, args), datagram);
            assert_eq!(read(datagram), Some((address, args.first().copied())));
        }
    }

    #[test]
    fn a_null_in_a_title_does_not_break_the_message() {
        let datagram = message("/a", &[Arg::Text("So\0ng"), Arg::Bool(true)]);
        assert_eq!(read(&datagram), Some(("/a", Some(Arg::Text("Song")))));
    }

    #[test]
    fn what_is_malformed_is_not_read() {
        for datagram in [
            &b""[..],
            b"/abc",
            b"/ab\0",
            b"/ab\0,i\0",
            b"/ab\0,i\0\0\0\0\0",
            b"/ab\0,s\0\0Song",
            b"/ab\0,x\0\0",
            b"/ab\0i\0\0\0\0\0\0\0",
            b"/ab\0,T\0\0\0\0\0\0",
            b"/a\0x,T\0\0",
            b"/\xff\0\0,T\0\0",
            b"abc\0,T\0\0",
            b"#bundle\0\0\0\0\0\0\0\0\x01",
        ] {
            assert_eq!(read(datagram), None, "{datagram:?}");
        }
        // Cut anywhere, it is no message, and nothing panics.
        let whole = message("/chatbox/input", &[Arg::Text("Song"), Arg::Int(1)]);
        for length in 0..whole.len() {
            assert_eq!(read(&whole[..length]), None);
        }
    }
}
