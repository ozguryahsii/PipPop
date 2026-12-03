//! Identity, token usernames and shareable contact cards.
//!
//! A PipPop identity is nothing but key material generated on the device:
//!
//! * an **Ed25519 signing key** – proves that a contact card is genuine,
//! * a **Curve25519 identity key** + **fallback pre-key** – used by Olm's
//!   triple Diffie-Hellman handshake to start Double Ratchet sessions,
//! * an **X25519 inbox key** – used to seal mesh envelopes (HPKE), so relays
//!   cannot see who a packet is from or who it is for.
//!
//! The *token* (e.g. `PIP-7KQ2-M9XA-...`) is a fingerprint of those keys. It
//! is not looked up anywhere – there is no server – it is what people read to
//! each other to confirm they have the right contact card.
//!
//! The *contact card* is what users actually share (QR code or copy-paste).
//! It contains the public keys and a signature, nothing else: no name, no
//! phone number, no device id.

use hpke::kem::X25519HkdfSha256;
use hpke::{Deserializable, Kem, Serializable};
use serde::{Deserialize, Serialize};
use vodozemac::olm::{Account, AccountPickle};
use vodozemac::{Curve25519PublicKey, Ed25519PublicKey, Ed25519Signature};
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::util::{b64_decode, b64_encode, crockford_base32, sha256};

pub type InboxKem = X25519HkdfSha256;
pub type InboxSecretKey = <InboxKem as Kem>::PrivateKey;
pub type InboxPublicKey = <InboxKem as Kem>::PublicKey;

const CARD_PREFIX: &str = "pippop1.";
const CARD_VERSION: u8 = 1;
const CARD_SIGNING_CONTEXT: &[u8] = b"PipPop/contact-card/v1";
const TOKEN_CONTEXT: &[u8] = b"PipPop/token/v1";
/// 15 bytes = 120 bits = 24 Crockford base32 characters.
const TOKEN_BYTES: usize = 15;

/// A human-readable fingerprint of somebody's long-term keys.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Token(String);

impl Token {
    fn derive(signing_key: &[u8; 32], identity_key: &[u8; 32], inbox_key: &[u8; 32]) -> Self {
        let digest = sha256(&[TOKEN_CONTEXT, signing_key, identity_key, inbox_key]);
        let encoded = crockford_base32(&digest[..TOKEN_BYTES]);
        let groups: Vec<&str> = encoded
            .as_bytes()
            .chunks(4)
            .map(|c| std::str::from_utf8(c).expect("ascii"))
            .collect();
        Token(format!("PIP-{}", groups.join("-")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The public, shareable half of an identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactCard {
    pub version: u8,
    pub signing_key: [u8; 32],
    pub identity_key: [u8; 32],
    pub prekey: [u8; 32],
    pub inbox_key: [u8; 32],
    pub signature: Vec<u8>,
}

impl ContactCard {
    fn signed_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(CARD_SIGNING_CONTEXT.len() + 1 + 32 * 4);
        out.extend_from_slice(CARD_SIGNING_CONTEXT);
        out.push(self.version);
        out.extend_from_slice(&self.signing_key);
        out.extend_from_slice(&self.identity_key);
        out.extend_from_slice(&self.prekey);
        out.extend_from_slice(&self.inbox_key);
        out
    }

    /// Check the self-signature and that every key is well-formed.
    pub fn verify(&self) -> Result<()> {
        if self.version != CARD_VERSION {
            return Err(Error::InvalidCard);
        }
        let signing =
            Ed25519PublicKey::from_slice(&self.signing_key).map_err(|_| Error::InvalidCard)?;
        let signature =
            Ed25519Signature::from_slice(&self.signature).map_err(|_| Error::InvalidCard)?;
        signing
            .verify(&self.signed_bytes(), &signature)
            .map_err(|_| Error::BadSignature)?;
        self.inbox_public_key()?;
        Ok(())
    }

    pub fn token(&self) -> Token {
        Token::derive(&self.signing_key, &self.identity_key, &self.inbox_key)
    }

    pub fn identity_key(&self) -> Curve25519PublicKey {
        Curve25519PublicKey::from_bytes(self.identity_key)
    }

    pub fn prekey(&self) -> Curve25519PublicKey {
        Curve25519PublicKey::from_bytes(self.prekey)
    }

    pub fn inbox_public_key(&self) -> Result<InboxPublicKey> {
        InboxPublicKey::from_bytes(&self.inbox_key).map_err(|_| Error::InvalidCard)
    }

    /// Text form for QR codes and copy-paste: `pippop1.<base64url>`.
    pub fn encode(&self) -> String {
        let bytes = postcard::to_stdvec(self).expect("card serialises");
        format!("{CARD_PREFIX}{}", b64_encode(&bytes))
    }

    /// Parse and verify a card that somebody shared.
    pub fn decode(text: &str) -> Result<Self> {
        let cleaned: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let body = cleaned
            .strip_prefix(CARD_PREFIX)
            .ok_or(Error::InvalidCard)?;
        let bytes = b64_decode(body).map_err(|_| Error::InvalidCard)?;
        let card: ContactCard = postcard::from_bytes(&bytes).map_err(|_| Error::InvalidCard)?;
        card.verify()?;
        Ok(card)
    }
}

/// The private half: lives only on this device, inside the encrypted vault.
pub struct Identity {
    pub(crate) account: Account,
    inbox_secret: InboxSecretKey,
    inbox_public: InboxPublicKey,
    card: ContactCard,
}

/// Serialised form of [`Identity`]; only ever stored inside the vault.
#[derive(Serialize, Deserialize)]
pub struct IdentityState {
    account: AccountPickle,
    inbox_secret: Zeroizing<Vec<u8>>,
}

impl Identity {
    /// Create a brand-new anonymous identity. Asks for no information at all.
    pub fn generate() -> Self {
        let mut account = Account::new();
        // Never marked as "published": that flag only matters for Matrix-style
        // key servers, and `fallback_key()` only returns unpublished keys.
        account.generate_fallback_key();
        let (inbox_secret, inbox_public) = InboxKem::gen_keypair();
        Self::assemble(account, inbox_secret, inbox_public)
    }

    fn assemble(
        account: Account,
        inbox_secret: InboxSecretKey,
        inbox_public: InboxPublicKey,
    ) -> Self {
        // The fallback pre-key is never rotated: it is printed on the card that
        // people share offline, and a rotated key would break old cards. Olm's
        // ratchet still gives every later message forward secrecy.
        let prekey = account
            .fallback_key()
            .values()
            .next()
            .copied()
            .expect("fallback key generated at creation");
        let mut card = ContactCard {
            version: CARD_VERSION,
            signing_key: *account.ed25519_key().as_bytes(),
            identity_key: account.curve25519_key().to_bytes(),
            prekey: prekey.to_bytes(),
            inbox_key: inbox_public.to_bytes().into(),
            signature: Vec::new(),
        };
        card.signature = account.sign(card.signed_bytes()).to_bytes().to_vec();
        Self {
            account,
            inbox_secret,
            inbox_public,
            card,
        }
    }

    pub fn card(&self) -> &ContactCard {
        &self.card
    }

    pub fn token(&self) -> Token {
        self.card.token()
    }

    pub fn inbox_secret(&self) -> &InboxSecretKey {
        &self.inbox_secret
    }

    pub fn inbox_public(&self) -> &InboxPublicKey {
        &self.inbox_public
    }

    pub fn to_state(&self) -> IdentityState {
        IdentityState {
            account: self.account.pickle(),
            inbox_secret: Zeroizing::new(self.inbox_secret.to_bytes().to_vec()),
        }
    }

    pub fn from_state(state: IdentityState) -> Result<Self> {
        let account = Account::from_pickle(state.account);
        let inbox_secret =
            InboxSecretKey::from_bytes(&state.inbox_secret).map_err(|_| Error::Vault)?;
        let inbox_public = InboxKem::sk_to_pk(&inbox_secret);
        Ok(Self::assemble(account, inbox_secret, inbox_public))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_roundtrip_and_token() {
        let id = Identity::generate();
        let text = id.card().encode();
        assert!(text.starts_with("pippop1."));
        assert!(text.len() < 400, "card must fit comfortably in a QR code");
        let parsed = ContactCard::decode(&text).unwrap();
        assert_eq!(&parsed, id.card());
        let token = parsed.token();
        assert!(token.as_str().starts_with("PIP-"));
        assert_eq!(token.as_str().len(), 4 + 24 + 5);
    }

    #[test]
    fn tampered_card_is_rejected() {
        let id = Identity::generate();
        let mut card = id.card().clone();
        card.inbox_key = Identity::generate().card().inbox_key;
        assert!(matches!(card.verify(), Err(Error::BadSignature)));
        assert!(ContactCard::decode("pippop1.AAAA").is_err());
        assert!(ContactCard::decode("hello").is_err());
    }

    #[test]
    fn state_roundtrip_keeps_keys() {
        let id = Identity::generate();
        let json = serde_json::to_vec(&id.to_state()).unwrap();
        let restored = Identity::from_state(serde_json::from_slice(&json).unwrap()).unwrap();
        assert_eq!(restored.card(), id.card());
    }
}
