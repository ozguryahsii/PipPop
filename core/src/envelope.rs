//! Mesh packets and the sealed envelope they carry.
//!
//! What a relay (a stranger's phone or computer) sees:
//!
//! ```text
//! Packet { id: 16 random-looking bytes, expires_at, hops_left, body }
//! body = version || HPKE encapsulated key || ciphertext   (padded size)
//! ```
//!
//! The body is sealed with HPKE (RFC 9180, X25519 + HKDF-SHA256 +
//! ChaCha20-Poly1305) to the recipient's *inbox key*, using a fresh ephemeral
//! key every time. There is **no recipient field and no sender field**: every
//! node simply tries to open every packet with its own inbox key. Only the
//! real recipient succeeds. Payloads are padded to a few fixed sizes so the
//! length does not reveal what is inside (a "yes" and a paragraph look the
//! same).

use hpke::aead::ChaCha20Poly1305;
use hpke::kdf::HkdfSha256;
use hpke::{Deserializable, OpModeR, OpModeS, Serializable};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::identity::{InboxKem, InboxPublicKey, InboxSecretKey};
use crate::util::sha256;

pub type PacketId = [u8; 16];

const ENVELOPE_VERSION: u8 = 1;
const HPKE_INFO: &[u8] = b"PipPop/envelope/v1";
const ENCAPPED_LEN: usize = 32;
const AEAD_TAG_LEN: usize = 16;

/// Padded plaintext sizes. Everything is rounded up to one of these.
const PAD_BUCKETS: [usize; 6] = [256, 1024, 4096, 16 * 1024, 32 * 1024, 64 * 1024];
pub const MAX_INNER_LEN: usize = 64 * 1024 - 4;
pub const MAX_BODY_LEN: usize = 1 + ENCAPPED_LEN + 64 * 1024 + AEAD_TAG_LEN;

/// How long relays keep a packet by default.
pub const DEFAULT_TTL_SECS: u64 = 3 * 24 * 3600;
/// Relays refuse packets that claim to live longer than this.
pub const MAX_TTL_SECS: u64 = 7 * 24 * 3600;
/// How many device-to-device hops a packet may take.
pub const DEFAULT_HOPS: u8 = 24;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Packet {
    pub id: PacketId,
    /// Unix seconds, rounded up to the hour so it does not fingerprint the
    /// moment of sending.
    pub expires_at: u64,
    pub hops_left: u8,
    pub body: Vec<u8>,
}

impl Packet {
    pub fn new(body: Vec<u8>, now: u64, ttl_secs: u64) -> Self {
        let ttl = ttl_secs.min(MAX_TTL_SECS);
        let expires_at = (now + ttl).div_ceil(3600) * 3600;
        let expires_at = expires_at.min(now + MAX_TTL_SECS);
        Self {
            id: Self::compute_id(&body),
            expires_at,
            hops_left: DEFAULT_HOPS,
            body,
        }
    }

    fn compute_id(body: &[u8]) -> PacketId {
        let digest = sha256(&[b"PipPop/packet-id/v1", body]);
        digest[..16].try_into().expect("16 bytes")
    }

    /// Cheap sanity checks a relay runs before storing or forwarding.
    pub fn is_acceptable(&self, now: u64) -> bool {
        self.body.len() <= MAX_BODY_LEN
            && self.body.len() > 1 + ENCAPPED_LEN + AEAD_TAG_LEN
            && self.expires_at > now
            && self.expires_at <= now + MAX_TTL_SECS + 3600
            && self.id == Self::compute_id(&self.body)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        postcard::to_stdvec(self).expect("packet serialises")
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_BODY_LEN + 64 {
            return Err(Error::TooLarge);
        }
        postcard::from_bytes(bytes).map_err(|_| Error::Malformed)
    }
}

fn pad(inner: &[u8]) -> Result<Vec<u8>> {
    if inner.len() > MAX_INNER_LEN {
        return Err(Error::TooLarge);
    }
    let needed = inner.len() + 4;
    let size = *PAD_BUCKETS
        .iter()
        .find(|&&b| b >= needed)
        .ok_or(Error::TooLarge)?;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(&(inner.len() as u32).to_le_bytes());
    out.extend_from_slice(inner);
    out.resize(size, 0);
    Ok(out)
}

fn unpad(padded: &[u8]) -> Result<Vec<u8>> {
    let len_bytes: [u8; 4] = padded.get(..4).ok_or(Error::Malformed)?.try_into().unwrap();
    let len = u32::from_le_bytes(len_bytes) as usize;
    padded
        .get(4..4 + len)
        .map(<[u8]>::to_vec)
        .ok_or(Error::Malformed)
}

/// Seal `inner` so that only the owner of `recipient` can read it.
pub fn seal(recipient: &InboxPublicKey, inner: &[u8]) -> Result<Vec<u8>> {
    let padded = pad(inner)?;
    let (encapped, ciphertext) = hpke::single_shot_seal::<ChaCha20Poly1305, HkdfSha256, InboxKem>(
        &OpModeS::Base,
        recipient,
        HPKE_INFO,
        &padded,
        &[ENVELOPE_VERSION],
    )
    .map_err(|_| Error::Encrypt)?;
    let mut body = Vec::with_capacity(1 + ENCAPPED_LEN + ciphertext.len());
    body.push(ENVELOPE_VERSION);
    body.extend_from_slice(&encapped.to_bytes());
    body.extend_from_slice(&ciphertext);
    Ok(body)
}

/// Try to open a packet body with our inbox key. `None` means "not for us",
/// which is the normal case for a relay.
pub fn open(secret: &InboxSecretKey, body: &[u8]) -> Option<Vec<u8>> {
    if body.len() < 1 + ENCAPPED_LEN + AEAD_TAG_LEN || body[0] != ENVELOPE_VERSION {
        return None;
    }
    let encapped =
        <InboxKem as hpke::Kem>::EncappedKey::from_bytes(&body[1..1 + ENCAPPED_LEN]).ok()?;
    let padded = hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, InboxKem>(
        &OpModeR::Base,
        secret,
        &encapped,
        HPKE_INFO,
        &body[1 + ENCAPPED_LEN..],
        &[ENVELOPE_VERSION],
    )
    .ok()?;
    unpad(&padded).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Identity;

    #[test]
    fn only_recipient_can_open() {
        let bob = Identity::generate();
        let eve = Identity::generate();
        let body = seal(bob.inbox_public(), b"hi bob").unwrap();
        assert_eq!(open(bob.inbox_secret(), &body).unwrap(), b"hi bob");
        assert!(open(eve.inbox_secret(), &body).is_none());
    }

    #[test]
    fn sizes_are_bucketed() {
        let bob = Identity::generate();
        let a = seal(bob.inbox_public(), b"ok").unwrap();
        let b = seal(bob.inbox_public(), &[7u8; 200]).unwrap();
        assert_eq!(
            a.len(),
            b.len(),
            "short messages must be indistinguishable by size"
        );
        let c = seal(bob.inbox_public(), &[7u8; 300]).unwrap();
        assert!(c.len() > a.len());
    }

    #[test]
    fn same_plaintext_never_looks_the_same() {
        let bob = Identity::generate();
        let a = seal(bob.inbox_public(), b"same").unwrap();
        let b = seal(bob.inbox_public(), b"same").unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn tampering_is_detected() {
        let bob = Identity::generate();
        let mut body = seal(bob.inbox_public(), b"hi").unwrap();
        let last = body.len() - 1;
        body[last] ^= 1;
        assert!(open(bob.inbox_secret(), &body).is_none());
    }

    #[test]
    fn packet_validation() {
        let bob = Identity::generate();
        let body = seal(bob.inbox_public(), b"x").unwrap();
        let now = 1_800_000_000;
        let mut p = Packet::new(body, now, DEFAULT_TTL_SECS);
        assert!(p.is_acceptable(now));
        assert!(!p.is_acceptable(p.expires_at));
        let decoded = Packet::from_bytes(&p.to_bytes()).unwrap();
        assert_eq!(decoded, p);
        p.body[5] ^= 1;
        assert!(!p.is_acceptable(now), "id must match body");
        assert!(seal(bob.inbox_public(), &vec![0u8; MAX_INNER_LEN + 1]).is_err());
    }
}
