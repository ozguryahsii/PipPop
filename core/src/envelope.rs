//! Mesh packets and the sealed envelope they carry.
//!
//! What a relay (a stranger's phone or computer) sees:
//!
//! ```text
//! Packet { id: 16 random-looking bytes, expires_at, hops_left, pow, body }
//! body = version || HPKE encapsulated key || ciphertext   (padded size)
//! ```
//!
//! The body is sealed with HPKE (RFC 9180) using the **X-Wing** KEM
//! (ML-KEM-768 + X25519 hybrid, post-quantum), HKDF-SHA256 and
//! ChaCha20-Poly1305 to the recipient's *inbox key*, with fresh randomness
//! every time. Someone recording mesh traffic today cannot open it later
//! even with a quantum computer, unless *both* ML-KEM and X25519 fall.
//!
//! Every packet also carries a small **proof of work**: finding `pow` costs
//! the sender a few milliseconds, checking it costs relays one hash. Flooding
//! the mesh with thousands of junk packets therefore costs real CPU time. There is **no recipient field and no sender field**: every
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

const ENVELOPE_VERSION: u8 = 2;
const HPKE_INFO: &[u8] = b"PipPop/envelope/v2";
/// X-Wing ciphertext size.
const ENCAPPED_LEN: usize = 1120;
const AEAD_TAG_LEN: usize = 16;

/// Padded plaintext sizes. Everything is rounded up to one of these.
const PAD_BUCKETS: [usize; 6] = [256, 1024, 4096, 16 * 1024, 32 * 1024, 64 * 1024];
pub const MAX_INNER_LEN: usize = 64 * 1024 - 4;
pub const MAX_BODY_LEN: usize = 1 + ENCAPPED_LEN + 64 * 1024 + AEAD_TAG_LEN;

/// How long relays keep a packet by default. (The sender's own device keeps
/// its messages longer: until they are delivered, see `Router::set_pinned`.)
pub const DEFAULT_TTL_SECS: u64 = 30 * 24 * 3600;
/// Relays refuse packets that claim to live longer than this.
pub const MAX_TTL_SECS: u64 = 30 * 24 * 3600;
/// How many device-to-device hops a packet may take.
pub const DEFAULT_HOPS: u8 = 64;

const POW_CONTEXT: &[u8] = b"PipPop/pow/v1";

/// Leading zero bits required, growing with packet size so bulk junk costs
/// more: bigger packets cost close to as much per byte as small ones.
/// About 65 k hashes for a short message, 524 k for a file chunk (32 KiB)
/// and 1 M for the largest packet.
pub fn pow_difficulty(body_len: usize) -> u32 {
    match body_len.saturating_sub(1 + ENCAPPED_LEN + AEAD_TAG_LEN) {
        0..=1024 => 16,
        1025..=4096 => 17,
        4097..=16_384 => 18,
        16_385..=32_768 => 19,
        _ => 20,
    }
}

fn pow_hash(id: &PacketId, expires_at: u64, nonce: u64) -> [u8; 32] {
    sha256(&[
        POW_CONTEXT,
        id,
        &expires_at.to_le_bytes(),
        &nonce.to_le_bytes(),
    ])
}

fn leading_zero_bits(h: &[u8; 32]) -> u32 {
    let mut n = 0;
    for b in h {
        if *b == 0 {
            n += 8;
        } else {
            n += b.leading_zeros();
            break;
        }
    }
    n
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Packet {
    pub id: PacketId,
    /// Unix seconds, rounded up to the hour so it does not fingerprint the
    /// moment of sending.
    pub expires_at: u64,
    pub hops_left: u8,
    /// Proof-of-work nonce, see [`pow_difficulty`].
    pub pow: u64,
    pub body: Vec<u8>,
}

impl Packet {
    pub fn new(body: Vec<u8>, now: u64, ttl_secs: u64) -> Self {
        let ttl = ttl_secs.min(MAX_TTL_SECS);
        // Always on a whole hour, so it does not reveal the second of
        // sending: rounded down, unless that would already be the past.
        let mut expires_at = (now + ttl) / 3600 * 3600;
        if expires_at <= now {
            expires_at = (now + ttl).div_ceil(3600) * 3600;
        }
        let id = Self::compute_id(&body);
        let bits = pow_difficulty(body.len());
        let start = u64::from_le_bytes(crate::util::random_array().unwrap_or([0; 8]));
        let mut pow = start;
        while leading_zero_bits(&pow_hash(&id, expires_at, pow)) < bits {
            pow = pow.wrapping_add(1);
        }
        // A random start, so a neighbour cannot tell the packets we wrote
        // (one hop used) from the ones we only pass on.
        let jitter = crate::util::random_array::<1>()
            .map(|b| b[0] % 16)
            .unwrap_or(0);
        Self {
            id,
            expires_at,
            hops_left: DEFAULT_HOPS - jitter,
            pow,
            body,
        }
    }

    pub fn has_valid_pow(&self) -> bool {
        leading_zero_bits(&pow_hash(&self.id, self.expires_at, self.pow))
            >= pow_difficulty(self.body.len())
    }

    fn compute_id(body: &[u8]) -> PacketId {
        let digest = sha256(&[b"PipPop/packet-id/v1", body]);
        digest[..16].try_into().expect("16 bytes")
    }

    /// Cheap sanity checks a relay runs before storing or forwarding.
    pub fn is_acceptable(&self, now: u64) -> bool {
        // Every honest body is one of the padded sizes.
        PAD_BUCKETS
            .iter()
            .any(|b| self.body.len() == 1 + ENCAPPED_LEN + b + AEAD_TAG_LEN)
            && self.expires_at > now
            && self.expires_at <= now + MAX_TTL_SECS + 3600
            && self.has_valid_pow()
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
    fn xwing_ciphertext_size() {
        use hpke::{Kem, Serializable};
        assert_eq!(
            <<InboxKem as Kem>::EncappedKey as Serializable>::size(),
            ENCAPPED_LEN
        );
    }

    #[test]
    fn expiry_is_on_the_hour_and_hops_vary() {
        let bob = Identity::generate();
        let now = 1_800_000_123;
        let mut hops = std::collections::HashSet::new();
        for _ in 0..40 {
            let p = Packet::new(
                seal(bob.inbox_public(), b"x").unwrap(),
                now,
                DEFAULT_TTL_SECS,
            );
            assert!(p.expires_at.is_multiple_of(3600));
            assert!(p.is_acceptable(now));
            assert!(p.hops_left <= DEFAULT_HOPS && p.hops_left > DEFAULT_HOPS - 16);
            hops.insert(p.hops_left);
        }
        assert!(hops.len() > 1);
        // A short lifetime still ends in the future.
        let p = Packet::new(seal(bob.inbox_public(), b"x").unwrap(), now, 60);
        assert!(p.expires_at > now && p.expires_at.is_multiple_of(3600));
    }

    #[test]
    fn only_padded_sizes_are_relayed() {
        let bob = Identity::generate();
        let now = 1_800_000_000;
        let mut body = seal(bob.inbox_public(), b"x").unwrap();
        body.push(0);
        assert!(!Packet::new(body, now, DEFAULT_TTL_SECS).is_acceptable(now));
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
        let mut q = Packet::new(
            seal(bob.inbox_public(), b"y").unwrap(),
            now,
            DEFAULT_TTL_SECS,
        );
        assert!(q.has_valid_pow());
        q.expires_at += 3600;
        assert!(
            !q.is_acceptable(now),
            "extending lifetime must redo the work"
        );
        assert!(seal(bob.inbox_public(), &vec![0u8; MAX_INNER_LEN + 1]).is_err());
    }
}
