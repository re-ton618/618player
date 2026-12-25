//! How a player proves to another which install it is, over the connection
//! they have and no other.
//!
//! # What is signed
//!
//! The bytes, in this order and each as long as is said, so that no two
//! proofs are written alike:
//!
//! - [`DOMAIN`]: that it is a proof of this kind and version. The key signs
//!   nothing else, and a later version's proof is none of this one's.
//! - 1 byte, what it is for ([`Kind`]): being known again, or giving the key
//!   to be trusted. One is never taken for the other.
//! - 1 byte, which end signs ([`Role`]): what one end sent cannot be sent
//!   back to it as the other's.
//! - 32 bytes only the two ends of this one connection can reckon, exported
//!   from its TLS session (RFC 5705). They make it good for this connection
//!   alone: shown again later, or passed on by a host in the middle to
//!   another room, it is over other bytes and does not hold.
//! - 32 bytes that tell the place: the room, by its invite's secret, or a
//!   door. Along with the next two they say in plain words what the exported
//!   bytes imply, so that a proof holds nowhere else even where the TLS
//!   library is asked for them wrongly.
//! - 32 bytes and 32 bytes, the endpoints' keys, the host's first.
//! - 32 bytes, the key that signs; then 32 bytes, the key it is signed for,
//!   which are zeros in a card, as its giver may not have been told the
//!   other's yet. A proof made for one friend is none for another.
//! - 32 bytes, the giver's half of the secret the two will share, in a card,
//!   and zeros in what is no card.
//!
//! No clock is part of it: players whose clocks are years apart know each
//! other all the same.
//!
//! # What is said before a friend is known
//!
//! A signature shows whoever has a player's key that it was that player who
//! made it. A guest does not know yet whether its host is a friend, so it
//! signs nothing and tells no key: it says a tag for each of its friends
//! ([`tag`]), over the same bytes under the secret of the two, among as many
//! that mean nothing. A host that is no friend cannot tell one from the
//! other.

use iroh::endpoint::Connection;
use iroh::{EndpointId, PublicKey, SecretKey, Signature};
use sha2::{Digest, Sha256};

use super::super::super::pake::hmac_sha256;
use super::super::SECRET_LENGTH;
use super::book::FriendId;

const DOMAIN: &[u8; 26] = b"618player/friends/proof/1\0";
const TAG_DOMAIN: &[u8; 26] = b"618player/friends/known/1\0";
const PLACE_DOMAIN: &[u8; 26] = b"618player/friends/place/1\0";
/// What the bytes exported from a connection are for.
const EXPORT_LABEL: &[u8] = b"EXPORTER-618player-friends-1";
/// The bytes of a tag: more than can be guessed while a connection lasts.
pub(super) const TAG_LENGTH: usize = 16;

/// Which end of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Host,
    Guest,
}

impl Role {
    fn other(self) -> Self {
        match self {
            Self::Host => Self::Guest,
            Self::Guest => Self::Host,
        }
    }

    const fn byte(self) -> u8 {
        match self {
            Self::Host => 1,
            Self::Guest => 2,
        }
    }
}

/// What a connection is to.
#[derive(Clone, Copy)]
pub(crate) enum Place<'a> {
    /// The room with an invite of this secret.
    #[cfg_attr(not(test), allow(dead_code, reason = "a room knows no friend yet"))]
    Room(&'a [u8; SECRET_LENGTH]),
    /// The door of a host that lets its friends see its room.
    Door,
}

impl Place<'_> {
    fn bytes(self) -> [u8; 32] {
        let hash = Sha256::new().chain_update(PLACE_DOMAIN);
        let hash = match self {
            Self::Room(secret) => hash.chain_update([1]).chain_update(secret),
            Self::Door => hash.chain_update([2]),
        };
        hash.finalize().into()
    }
}

/// What a signature is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// To be known again by one who trusts the key already.
    Known,
    /// To give the key, with this half of the secret the two will share.
    Card([u8; 32]),
}

/// The one connection a proof is made over, seen from one of its ends.
#[derive(Clone)]
pub(crate) struct Line {
    exported: [u8; 32],
    place: [u8; 32],
    host: [u8; 32],
    guest: [u8; 32],
    ours: Role,
}

impl Line {
    /// The line `connection` is to `place`, for its end that is `ours` under
    /// the endpoint key `me`; none when the connection gives no bytes of its
    /// own, and then nothing is proved over it.
    pub(crate) fn of(
        connection: &Connection,
        me: EndpointId,
        ours: Role,
        place: Place<'_>,
    ) -> Option<Self> {
        let mut exported = [0; 32];
        connection
            .export_keying_material(&mut exported, EXPORT_LABEL, b"")
            .ok()?;
        let (me, other) = (*me.as_bytes(), *connection.remote_id().as_bytes());
        let (host, guest) = match ours {
            Role::Host => (me, other),
            Role::Guest => (other, me),
        };
        Some(Self {
            exported,
            place: place.bytes(),
            host,
            guest,
            ours,
        })
    }

    pub(super) fn ours(&self) -> Role {
        self.ours
    }

    /// What names this line and its end `role`: the part every proof and
    /// every tag over it has.
    fn written(&self, role: Role) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(256);
        bytes.push(role.byte());
        for part in [&self.exported, &self.place, &self.host, &self.guest] {
            bytes.extend_from_slice(part);
        }
        bytes
    }

    fn message(&self, kind: Kind, role: Role, by: FriendId, to: Option<FriendId>) -> Vec<u8> {
        let (what, half) = match kind {
            Kind::Known => (1, [0; 32]),
            Kind::Card(half) => (2, half),
        };
        let mut message = DOMAIN.to_vec();
        message.push(what);
        message.extend(self.written(role));
        message.extend_from_slice(&by.0);
        message.extend_from_slice(&to.map_or([0; 32], |to| to.0));
        message.extend_from_slice(&half);
        message
    }

    /// This end's signature that it is `key`'s install, `to` the friend it
    /// is shown to.
    pub(super) fn sign(&self, key: &SecretKey, kind: Kind, to: Option<FriendId>) -> [u8; 64] {
        let by = FriendId(*key.public().as_bytes());
        key.sign(&self.message(kind, self.ours, by, to)).to_bytes()
    }

    /// Whether the other end is the install `by`, as `signature` says to
    /// `me`.
    pub(super) fn proves(
        &self,
        by: FriendId,
        kind: Kind,
        me: Option<FriendId>,
        signature: &[u8; 64],
    ) -> bool {
        let message = self.message(kind, self.ours.other(), by, me);
        PublicKey::from_bytes(&by.0)
            .is_ok_and(|key| key.verify(&message, &Signature::from_bytes(signature)).is_ok())
    }

    /// The tag by which the end `role`, the install `by`, is told apart by
    /// `to`: with their secret `pair` alone can it be reckoned or known.
    pub(super) fn tag(
        &self,
        role: Role,
        pair: &[u8; 32],
        by: FriendId,
        to: FriendId,
    ) -> [u8; TAG_LENGTH] {
        let mut message = TAG_DOMAIN.to_vec();
        message.extend(self.written(role));
        message.extend_from_slice(&by.0);
        message.extend_from_slice(&to.0);
        let whole = hmac_sha256(pair, &message);
        let mut tag = [0; TAG_LENGTH];
        tag.copy_from_slice(&whole[..TAG_LENGTH]);
        tag
    }

    /// The tag the other end shows when it is the friend `by`.
    pub(super) fn tag_of_other(&self, pair: &[u8; 32], by: FriendId, me: FriendId) -> [u8; TAG_LENGTH] {
        self.tag(self.ours.other(), pair, by, me)
    }
}

/// The bytes of the line stay out of what is logged.
impl std::fmt::Debug for Line {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Line({:?})", self.ours)
    }
}

#[cfg(test)]
impl Line {
    /// Both ends of a line no connection made: `line` tells it from others.
    pub(super) fn pair(line: u8, place: Place<'_>) -> (Self, Self) {
        let host = Self {
            exported: [line; 32],
            place: place.bytes(),
            host: [1; 32],
            guest: [2; 32],
            ours: Role::Host,
        };
        let guest = Self {
            ours: Role::Guest,
            ..host.clone()
        };
        (host, guest)
    }

    /// As this one between other endpoints.
    pub(super) fn between(mut self, host: [u8; 32], guest: [u8; 32]) -> Self {
        (self.host, self.guest) = (host, guest);
        self
    }
}
