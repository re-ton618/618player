//! The key exchange behind a pairing code: two devices that know the same few
//! digits agree on a key over a line anyone may read or change, and each
//! proves to the other that it has it (SPAKE2, then one confirmation from
//! each side). What crosses gives nothing to try codes against, and as each
//! side puts the certificate it sees itself into the exchange, one in the
//! middle is found out even when the code is right.
//!
//! The rules are Mornye's (`rust_backend/crates/link/src/pake.rs` at
//! v5.6.0): every byte here is as it has it. Its two sides are the device
//! the code is typed into ([`Exchange`]) and the computer that shows it
//! ([`answer`]). With Mornye this app is always the first; two of its own
//! that pair to sync ([`super::sync`]) are one each, whatever they are.

use data_encoding::BASE64URL_NOPAD;
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use subtle::ConstantTimeEq;

/// Where the secret of the exchange comes from: digits a person typed.
pub(crate) const METHOD: &str = "pin";

/// Who pairs with whom, as this side sees it. The two sides' keys differ
/// when any of it does.
#[derive(Clone, Copy)]
pub(crate) struct Parties<'a> {
    /// The name and the version of the exchange, so what is said in one
    /// means nothing in another.
    pub(crate) protocol: &'static str,
    /// The device the code is typed into.
    pub(crate) device: &'a str,
    /// The computer that shows it.
    pub(crate) computer: &'a str,
    /// What each side sees of the line between the two that nobody else's
    /// line has: with a Mornye, lowercase hex SHA-256 of the certificate
    /// the computer was seen behind.
    pub(crate) fingerprint: &'a str,
}

impl Parties<'_> {
    /// What both sides take for granted, hashed: the start of the
    /// transcript.
    fn granted(&self) -> Sha256 {
        let mut hash = Sha256::new();
        for field in [
            self.protocol,
            METHOD,
            self.device,
            self.computer,
            self.fingerprint,
        ] {
            write_field(&mut hash, field.as_bytes());
        }
        hash
    }

    /// The code as the exchange takes it, and who the two sides are.
    fn secrets(&self, code: &str) -> (Password, Identity, Identity) {
        let Self {
            protocol,
            device,
            computer,
            fingerprint,
        } = self;
        (
            Password::new(format!("{METHOD}:{code}")),
            Identity::new(format!("{protocol}:phone:{device}").as_bytes()),
            Identity::new(format!("{protocol}:computer:{computer}:{fingerprint}").as_bytes()),
        )
    }
}

/// Each field comes after its length, so none can lend its end to the next.
fn write_field(hash: &mut Sha256, field: &[u8]) {
    hash.update((field.len() as u64).to_be_bytes());
    hash.update(field);
}

/// The hash of everything both sides said and took for granted.
fn transcript(mut granted: Sha256, device_message: &[u8], computer_message: &[u8]) -> [u8; 32] {
    write_field(&mut granted, device_message);
    write_field(&mut granted, computer_message);
    granted.finalize().into()
}

/// The device's side, between its message and the computer's.
pub(crate) struct Exchange {
    protocol: &'static str,
    granted: Sha256,
    secret: Spake2<Ed25519Group>,
    message: Vec<u8>,
}

impl Exchange {
    /// Starts an exchange over `code`: this side of it, and the message for
    /// the computer.
    pub(crate) fn start(parties: Parties<'_>, code: &str) -> (Self, String) {
        let (password, device, computer) = parties.secrets(code);
        let (secret, message) = Spake2::<Ed25519Group>::start_a(&password, &device, &computer);
        let said = BASE64URL_NOPAD.encode(&message);
        let exchange = Self {
            protocol: parties.protocol,
            granted: parties.granted(),
            secret,
            message,
        };
        (exchange, said)
    }

    /// Takes the computer's message; `None` when it is not one. Whether the
    /// two agree is not known before [`Confirmations::proves`].
    pub(crate) fn finish(self, message: &str) -> Option<Confirmations> {
        let message = BASE64URL_NOPAD.decode(message.as_bytes()).ok()?;
        let key = self.secret.finish(&message).ok()?;
        let transcript = transcript(self.granted, &self.message, &message);
        Some(Confirmations::new(self.protocol, &key, &transcript))
    }
}

/// The computer's side, which is whole at once: it shows `code` and answers
/// the device's `message` with its own; `None` when that is not one. The
/// answer gives nothing away, and whether the two agree is not known before
/// [`Confirmations::proves_device`]: until then this side sends nothing
/// that a wrong code could be tried against.
pub(crate) fn answer(
    parties: Parties<'_>,
    code: &str,
    message: &str,
) -> Option<(Confirmations, String)> {
    let message = BASE64URL_NOPAD.decode(message.as_bytes()).ok()?;
    let (password, device, computer) = parties.secrets(code);
    let (secret, said) = Spake2::<Ed25519Group>::start_b(&password, &device, &computer);
    let key = secret.finish(&message).ok()?;
    let transcript = transcript(parties.granted(), &message, &said);
    let confirmations = Confirmations::new(parties.protocol, &key, &transcript);
    Some((confirmations, BASE64URL_NOPAD.encode(&said)))
}

/// What each side sends to prove it has the key. Neither gives away the key
/// or the code.
pub(crate) struct Confirmations {
    device: [u8; 32],
    computer: [u8; 32],
}

impl Confirmations {
    fn new(protocol: &str, key: &[u8], transcript: &[u8; 32]) -> Self {
        // HKDF-SHA256 (RFC 5869) with the transcript as its salt: a key for
        // each direction, which fits in its first block.
        let extracted = hmac_sha256(transcript, key);
        let confirmation = |side: &str| {
            let info = format!("{protocol} {side} confirms\u{1}");
            hmac_sha256(&hmac_sha256(&extracted, info.as_bytes()), transcript)
        };
        Self {
            device: confirmation("phone"),
            computer: confirmation("computer"),
        }
    }

    /// The device's, for the computer.
    pub(crate) fn device(&self) -> String {
        BASE64URL_NOPAD.encode(&self.device)
    }

    /// The computer's, for the device: sent only to one that proved itself.
    pub(crate) fn computer(&self) -> String {
        BASE64URL_NOPAD.encode(&self.computer)
    }

    /// Whether `said` is the computer's: it knows the code, and showed this
    /// side its own certificate. Takes as long however much of it is right.
    pub(crate) fn proves(&self, said: &str) -> bool {
        is_same(said, &self.computer)
    }

    /// Whether `said` is the device's: the code was typed into it, and the
    /// line it came by is the one this side sees.
    pub(crate) fn proves_device(&self, said: &str) -> bool {
        is_same(said, &self.device)
    }
}

fn is_same(said: &str, proof: &[u8; 32]) -> bool {
    BASE64URL_NOPAD
        .decode(said.as_bytes())
        .is_ok_and(|said| said.ct_eq(proof).into())
}

/// HMAC-SHA256 (RFC 2104), which sha2 alone does not make.
pub(crate) fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner = Sha256::new()
        .chain_update(block.map(|byte| byte ^ 0x36))
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(block.map(|byte| byte ^ 0x5c))
        .chain_update(inner)
        .finalize()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hex;

    fn parties(fingerprint: &str) -> Parties<'_> {
        Parties {
            protocol: "mornye-link-pair-v2",
            device: "618player-1",
            computer: "server-1",
            fingerprint,
        }
    }

    #[test]
    fn a_mac_is_as_its_standard_has_it() {
        // RFC 4231's second case.
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // A key longer than a block is hashed first (its sixth case).
        assert_eq!(
            hex(&hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn the_confirmations_are_the_ones_mornyes_rules_make_of_a_key() {
        // Made apart from this code, with Python's hashlib and hmac.
        let key: Vec<u8> = (0..32).collect();
        let device = [&b"A"[..], &[1; 32]].concat();
        let computer = [&b"B"[..], &[2; 32]].concat();
        let fingerprint = "ab".repeat(32);
        let transcript = transcript(parties(&fingerprint).granted(), &device, &computer);
        assert_eq!(
            hex(&transcript),
            "7ad81ddf806f4230d7da37ed7725fa570fc8dd4efbad93748cacfc38db0c4bb8"
        );

        let confirmations = Confirmations::new("mornye-link-pair-v2", &key, &transcript);
        assert_eq!(
            confirmations.device(),
            "to4mZ5ghz3sf5WcIRouwHouQyR1srq9Y0m2xYqwRl_I"
        );
        let proof = "wV0gPz7HhRMGhZ_6GO0cBCe5wqr2_RgAnv5QmkfOIrI";
        assert!(confirmations.proves(proof));
        // Its own sent back, a part of the right one, and what is none.
        for said in [
            confirmations.device().as_str(),
            &proof[..42],
            &proof[..40],
            "",
            "not base64!",
        ] {
            assert!(!confirmations.proves(said), "{said:?}");
        }
    }

    #[test]
    fn only_a_message_of_the_computers_side_is_taken() {
        let start = || Exchange::start(parties("ab"), "428113");
        let (exchange, message) = start();
        assert_eq!(BASE64URL_NOPAD.decode(message.as_bytes()).unwrap().len(), 33);
        // Its own message sent back is not the computer's.
        assert!(exchange.finish(&message).is_none());
        for said in ["", "AAAA", "not base64!"] {
            assert!(start().0.finish(said).is_none(), "{said:?}");
        }
        // No two exchanges say the same.
        assert_ne!(start().1, message);
    }

    #[test]
    fn both_sides_prove_themselves_only_with_the_same_code_and_the_same_parties() {
        // What came of it for the side that shows 428113 as `shows`, and
        // for the one `typed` is typed into as `types`.
        let pair = |typed: &str, types: Parties<'static>, shows: Parties<'static>| {
            let (exchange, message) = Exchange::start(types, typed);
            let (computer, said) = answer(shows, "428113", &message).expect("a message");
            let device = exchange.finish(&said).expect("an answer");
            (computer.proves_device(&device.device()), device.proves(&computer.computer()))
        };
        let same = parties("ab");
        assert_eq!(pair("428113", same, same), (true, true));
        assert_eq!(pair("428114", same, same), (false, false));
        for other in [
            Parties { protocol: "another", ..same },
            Parties { device: "618player-2", ..same },
            Parties { computer: "server-2", ..same },
            Parties { fingerprint: "cd", ..same },
        ] {
            assert_eq!(pair("428113", other, same), (false, false));
        }

        // A side's own proof is not the other's, and a message of the
        // showing side's kind is none to answer.
        let (exchange, message) = Exchange::start(same, "428113");
        let (computer, said) = answer(same, "428113", &message).unwrap();
        assert!(!computer.proves_device(&computer.computer()));
        assert!(!exchange.finish(&said).unwrap().proves(&computer.device()));
        for said in [said.as_str(), "", "AAAA", "not base64!"] {
            assert!(answer(same, "428113", said).is_none(), "{said:?}");
        }
    }
}
