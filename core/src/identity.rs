//! Identity, token usernames and shareable contact cards.
//!
//! A PipPop identity is nothing but key material generated on the device:
//!
//! * an **Ed25519 signing key** – proves that a contact card is genuine,
//! * a **Curve25519 identity key** + **fallback pre-key** – used by Olm's
//!   triple Diffie-Hellman handshake to start Double Ratchet sessions,
//! * an **X-Wing inbox key** (ML-KEM-768 + X25519, post-quantum hybrid) –
//!   used to seal mesh envelopes (HPKE), so relays cannot see who a packet is
//!   from or who it is for, and recorded traffic stays sealed even against a
//!   future quantum computer,
//! * optionally a **Tor onion address**, so contacts can reach us over the
//!   internet without either side revealing its IP address.
//!
//! The *token* (e.g. `PIP-7KQ2-M9XA-...`) is a fingerprint of those keys. It
//! is not looked up anywhere – there is no server – it is what people read to
//! each other to confirm they have the right contact card.
//!
//! The *contact card* is what users actually share (QR code or copy-paste).
//! It contains the public keys and a signature, nothing else: no name, no
//! phone number, no device id.

use hkdf::Hkdf;
use hpke::kem::XWing;
use hpke::{Deserializable, Kem, Serializable};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use vodozemac::olm::{Account, AccountPickle};
use vodozemac::{Curve25519PublicKey, Ed25519PublicKey, Ed25519Signature};
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::util::{b64_decode, b64_encode, crockford_base32, random_array, sha256};

/// Number of recovery words (BIP-39, 256-bit seed).
pub const RECOVERY_WORDS: usize = 24;
const SEED_SALT: &[u8] = b"PipPop/identity-seed/v1";

pub type InboxKem = XWing;
pub type InboxSecretKey = <InboxKem as Kem>::PrivateKey;
pub type InboxPublicKey = <InboxKem as Kem>::PublicKey;

const CARD_PREFIX: &str = "pippop2.";
/// Version 3 cards carry a second signature, made with the Olm identity key
/// itself (XEdDSA), so nobody can put someone else's identity key into a
/// card of their own. Version 2 cards (before 0.7.1-b2) are still read for
/// contacts we already have, never for new ones.
const CARD_VERSION: u8 = 3;
const LEGACY_CARD_VERSION: u8 = 2;
const CARD_SIGNING_CONTEXT: &[u8] = b"PipPop/contact-card/v2";
const TOKEN_CONTEXT: &[u8] = b"PipPop/token/v2";
/// 15 bytes = 120 bits = 24 Crockford base32 characters.
const TOKEN_BYTES: usize = 15;

/// A human-readable fingerprint of somebody's long-term keys.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Token(String);

impl Token {
    fn derive(signing_key: &[u8; 32], identity_key: &[u8; 32], inbox_key: &[u8]) -> Self {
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
    /// X-Wing public key (1216 bytes).
    pub inbox_key: Vec<u8>,
    /// `<56 chars>.onion`, once Tor has been set up. Not part of the token, so
    /// adding it later does not change who you are.
    pub onion: Option<String>,
    pub signature: Vec<u8>,
}

/// Loose syntactic check of a v3 onion address (the transport parses it
/// properly before connecting).
pub fn is_valid_onion(addr: &str) -> bool {
    addr.len() == 62
        && addr.ends_with(".onion")
        && addr[..56]
            .bytes()
            .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

impl ContactCard {
    fn signed_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(CARD_SIGNING_CONTEXT.len() + 1400);
        out.extend_from_slice(CARD_SIGNING_CONTEXT);
        out.push(self.version);
        out.extend_from_slice(&self.signing_key);
        out.extend_from_slice(&self.identity_key);
        out.extend_from_slice(&self.prekey);
        out.extend_from_slice(&(self.inbox_key.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.inbox_key);
        match &self.onion {
            Some(o) => {
                out.push(1);
                out.extend_from_slice(o.as_bytes());
            }
            None => out.push(0),
        }
        out
    }

    /// Check the signatures and that every key is well-formed.
    pub fn verify(&self) -> Result<()> {
        let ed_len = match self.version {
            CARD_VERSION if self.signature.len() == 128 => 64,
            LEGACY_CARD_VERSION if self.signature.len() == 64 => 64,
            _ => return Err(Error::InvalidCard),
        };
        let signing =
            Ed25519PublicKey::from_slice(&self.signing_key).map_err(|_| Error::InvalidCard)?;
        let signature = Ed25519Signature::from_slice(&self.signature[..ed_len])
            .map_err(|_| Error::InvalidCard)?;
        let signed = self.signed_bytes();
        signing
            .verify(&signed, &signature)
            .map_err(|_| Error::BadSignature)?;
        if self.is_bound()
            && !crate::xeddsa::verify(&self.identity_key, &signed, &self.signature[ed_len..])
        {
            return Err(Error::BadSignature);
        }
        self.inbox_public_key()?;
        if self.onion.as_deref().is_some_and(|o| !is_valid_onion(o)) {
            return Err(Error::InvalidCard);
        }
        Ok(())
    }

    pub fn token(&self) -> Token {
        Token::derive(&self.signing_key, &self.identity_key, &self.inbox_key)
    }

    /// Signed by the identity key too (version 3); see [`CARD_VERSION`].
    pub fn is_bound(&self) -> bool {
        self.version == CARD_VERSION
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

    /// Same person (same keys), possibly with a different onion address.
    pub fn same_keys(&self, other: &ContactCard) -> bool {
        self.signing_key == other.signing_key
            && self.identity_key == other.identity_key
            && self.prekey == other.prekey
            && self.inbox_key == other.inbox_key
    }

    /// Text form for QR codes and copy-paste: `pippop2.<base64url>`.
    pub fn encode(&self) -> String {
        let bytes = postcard::to_stdvec(self).expect("card serialises");
        format!("{CARD_PREFIX}{}", b64_encode(&bytes))
    }

    /// Parse and verify a card that somebody shared.
    pub fn decode(text: &str) -> Result<Self> {
        let cleaned: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        if cleaned.len() > 4096 {
            return Err(Error::InvalidCard);
        }
        let body = cleaned
            .strip_prefix(CARD_PREFIX)
            .ok_or(Error::InvalidCard)?;
        let bytes = b64_decode(body).map_err(|_| Error::InvalidCard)?;
        let card: ContactCard = postcard::from_bytes(&bytes).map_err(|_| Error::InvalidCard)?;
        card.verify()?;
        if !card.is_bound() {
            return Err(Error::OldCard);
        }
        Ok(card)
    }
}

/// The private half: lives only on this device, inside the encrypted vault.
pub struct Identity {
    /// Every key below is derived from this seed, so the 24 recovery words
    /// bring back the same token (and Tor address) on a new installation.
    /// `None` only for accounts created before recovery words existed.
    seed: Option<Zeroizing<[u8; 32]>>,
    pub(crate) account: Account,
    inbox_secret: InboxSecretKey,
    inbox_public: InboxPublicKey,
    onion: Option<String>,
    card: ContactCard,
}

/// Serialised form of [`Identity`]; only ever stored inside the vault.
#[derive(Serialize, Deserialize)]
pub struct IdentityState {
    account: AccountPickle,
    inbox_secret: Zeroizing<Vec<u8>>,
    #[serde(default)]
    onion: Option<String>,
    #[serde(default)]
    seed: Option<Zeroizing<Vec<u8>>>,
}

/// Expands the identity seed into an independent 32-byte key for `purpose`.
fn derive(seed: &[u8; 32], purpose: &str) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(Some(SEED_SALT), seed)
        .expand(purpose.as_bytes(), out.as_mut_slice())
        .expect("32 bytes is a valid HKDF output length");
    out
}

/// Builds a vodozemac account whose keys are fixed by `seed`.
///
/// vodozemac only creates random accounts, but restores any account from its
/// pickle; so we write the pickle ourselves. The format is pinned by a test
/// (`seed_account_matches_vodozemac_format`), which fails loudly if a future
/// vodozemac version changes it.
fn account_from_seed(seed: &[u8; 32]) -> Account {
    let signing = derive(seed, "olm-ed25519");
    let identity = derive(seed, "olm-curve25519");
    let fallback = derive(seed, "olm-fallback");
    let pickle = Zeroizing::new(
        serde_json::json!({
            "signing_key": { "Normal": signing.as_slice() },
            "diffie_hellman_key": identity.as_slice(),
            "one_time_keys": { "next_key_id": 0, "public_keys": {}, "private_keys": {} },
            "fallback_keys": {
                "key_id": 1,
                "fallback_key": { "key_id": 0, "key": fallback.as_slice(), "published": false },
                "previous_fallback_key": null
            }
        })
        .to_string(),
    );
    let pickle: AccountPickle =
        serde_json::from_str(&pickle).expect("account pickle format matches vodozemac");
    Account::from_pickle(pickle)
}

/// The private Curve25519 identity key, read from the account's saved form
/// (vodozemac offers no other way to get at it).
fn identity_secret(account: &Account) -> Zeroizing<[u8; 32]> {
    #[derive(Deserialize)]
    struct Secret {
        diffie_hellman_key: Zeroizing<[u8; 32]>,
    }
    let json = Zeroizing::new(serde_json::to_string(&account.pickle()).expect("pickle serialises"));
    let s: Secret = serde_json::from_str(&json).expect("account pickle has the identity key");
    s.diffie_hellman_key
}

/// Turns 24 recovery words back into the identity seed.
pub fn seed_from_words(words: &str) -> Result<Zeroizing<[u8; 32]>> {
    let normalized = words
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ");
    let mnemonic =
        bip39::Mnemonic::parse_normalized(&normalized).map_err(|_| Error::InvalidWords)?;
    let entropy = Zeroizing::new(mnemonic.to_entropy());
    let seed: [u8; 32] = entropy
        .as_slice()
        .try_into()
        .map_err(|_| Error::InvalidWords)?;
    Ok(Zeroizing::new(seed))
}

impl Identity {
    /// Create a brand-new anonymous identity. Asks for no information at all.
    pub fn generate() -> Self {
        let seed = Zeroizing::new(random_array::<32>().expect("operating system RNG"));
        Self::from_seed(&seed)
    }

    /// Recreate the identity belonging to `seed` (from recovery words).
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        // The fallback key is never marked as "published": that flag only
        // matters for Matrix-style key servers, and `fallback_key()` only
        // returns unpublished keys.
        let account = account_from_seed(seed);
        let (inbox_secret, inbox_public) =
            InboxKem::derive_keypair(derive(seed, "inbox-xwing").as_slice());
        let mut id = Self::assemble(account, inbox_secret, inbox_public, None);
        id.seed = Some(Zeroizing::new(*seed));
        id
    }

    /// The 24 recovery words, if this identity has a seed.
    pub fn recovery_words(&self) -> Option<Zeroizing<String>> {
        let seed = self.seed.as_ref()?;
        let mnemonic = bip39::Mnemonic::from_entropy(seed.as_slice()).ok()?;
        Some(Zeroizing::new(mnemonic.to_string()))
    }

    /// Secret key for our Tor onion service, derived from the seed so the
    /// address survives a restore.
    pub fn onion_secret(&self) -> Option<Zeroizing<[u8; 32]>> {
        self.seed.as_ref().map(|s| derive(s, "tor-onion-ed25519"))
    }

    fn assemble(
        account: Account,
        inbox_secret: InboxSecretKey,
        inbox_public: InboxPublicKey,
        onion: Option<String>,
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
            inbox_key: inbox_public.to_bytes().to_vec(),
            onion: onion.clone(),
            signature: Vec::new(),
        };
        let signed = card.signed_bytes();
        let mut signature = account.sign(&signed).to_bytes().to_vec();
        signature.extend_from_slice(&crate::xeddsa::sign(&identity_secret(&account), &signed));
        card.signature = signature;
        Self {
            seed: None,
            account,
            inbox_secret,
            inbox_public,
            onion,
            card,
        }
    }

    /// Publish (or change) our Tor onion address on our card.
    pub fn set_onion(&mut self, onion: Option<String>) -> Result<()> {
        if onion.as_deref().is_some_and(|o| !is_valid_onion(o)) {
            return Err(Error::InvalidCard);
        }
        let account = std::mem::replace(&mut self.account, Account::new());
        let mut rebuilt = Self::assemble(
            account,
            self.inbox_secret.clone(),
            self.inbox_public.clone(),
            onion,
        );
        rebuilt.seed = self.seed.take();
        *self = rebuilt;
        Ok(())
    }

    pub fn onion(&self) -> Option<&str> {
        self.onion.as_deref()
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
            onion: self.onion.clone(),
            seed: self.seed.as_ref().map(|s| Zeroizing::new(s.to_vec())),
        }
    }

    pub fn from_state(state: IdentityState) -> Result<Self> {
        let account = Account::from_pickle(state.account);
        let inbox_secret =
            InboxSecretKey::from_bytes(&state.inbox_secret).map_err(|_| Error::Vault)?;
        let inbox_public = InboxKem::sk_to_pk(&inbox_secret);
        let mut id = Self::assemble(account, inbox_secret, inbox_public, state.onion);
        id.seed = match state.seed {
            Some(bytes) => Some(Zeroizing::new(
                bytes.as_slice().try_into().map_err(|_| Error::Vault)?,
            )),
            None => None,
        };
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_roundtrip_and_token() {
        let id = Identity::generate();
        let text = id.card().encode();
        assert!(text.starts_with("pippop2."));
        assert!(
            text.len() < 2100,
            "card must fit in a QR code: {}",
            text.len()
        );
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
        card.inbox_key = Identity::generate().card().inbox_key.clone();
        assert!(matches!(card.verify(), Err(Error::BadSignature)));
        assert!(ContactCard::decode("pippop2.AAAA").is_err());
        assert!(ContactCard::decode("hello").is_err());
    }

    #[test]
    fn a_card_cannot_borrow_someone_elses_identity_key() {
        // Mallory signs a card naming Bob's identity key with her own
        // signing key: the identity-key signature cannot be made.
        let bob = Identity::generate();
        let mallory = Identity::generate();
        let mut forged = mallory.card().clone();
        forged.identity_key = bob.card().identity_key;
        forged.signature = mallory
            .account
            .sign(forged.signed_bytes())
            .to_bytes()
            .to_vec();
        forged
            .signature
            .extend_from_slice(&mallory.card().signature[64..]);
        assert!(forged.verify().is_err());
        // An old (version 2) card is not taken for a new contact.
        let mut old = mallory.card().clone();
        old.version = 2;
        old.signature = mallory.account.sign(old.signed_bytes()).to_bytes().to_vec();
        assert!(old.verify().is_ok());
        assert!(matches!(
            ContactCard::decode(&old.encode()),
            Err(Error::OldCard)
        ));
    }

    #[test]
    fn onion_address_is_signed_and_keeps_token() {
        let mut id = Identity::generate();
        let token = id.token();
        let onion = format!("{}.onion", "a".repeat(56));
        id.set_onion(Some(onion.clone())).unwrap();
        assert_eq!(id.token(), token);
        let card = ContactCard::decode(&id.card().encode()).unwrap();
        assert_eq!(card.onion.as_deref(), Some(onion.as_str()));
        let mut forged = card.clone();
        forged.onion = Some(format!("{}.onion", "b".repeat(56)));
        assert!(forged.verify().is_err());
        assert!(id.set_onion(Some("evil.example.com".into())).is_err());
    }

    #[test]
    fn state_roundtrip_keeps_keys() {
        let id = Identity::generate();
        let json = serde_json::to_vec(&id.to_state()).unwrap();
        let restored = Identity::from_state(serde_json::from_slice(&json).unwrap()).unwrap();
        assert_eq!(restored.card(), id.card());
    }

    #[test]
    fn seed_account_matches_vodozemac_format() {
        // If vodozemac ever changes its pickle layout, this catches it: the
        // keys we put in must be the keys the account reports.
        let seed = [7u8; 32];
        let account = account_from_seed(&seed);
        let expected_dh =
            vodozemac::Curve25519SecretKey::from_slice(&derive(&seed, "olm-curve25519"));
        assert_eq!(
            account.curve25519_key(),
            vodozemac::Curve25519PublicKey::from(&expected_dh)
        );
        let fallback = account.fallback_key();
        assert_eq!(fallback.len(), 1, "an unpublished fallback key is present");
        let expected_fb =
            vodozemac::Curve25519SecretKey::from_slice(&derive(&seed, "olm-fallback"));
        assert_eq!(
            *fallback.values().next().unwrap(),
            vodozemac::Curve25519PublicKey::from(&expected_fb)
        );
    }

    #[test]
    fn recovery_words_restore_the_same_identity() {
        let id = Identity::generate();
        let words = id.recovery_words().expect("new identities have words");
        assert_eq!(words.split_whitespace().count(), RECOVERY_WORDS);

        // Users may type extra spaces or capital letters.
        let typed = format!("  {}  ", words.to_uppercase().replace(' ', "   "));
        let seed = seed_from_words(&typed).unwrap();
        let restored = Identity::from_seed(&seed);
        assert_eq!(restored.token(), id.token());
        assert_eq!(restored.card(), id.card());
        assert_eq!(
            *restored.onion_secret().unwrap(),
            *id.onion_secret().unwrap()
        );

        // A different seed is a different person.
        assert_ne!(Identity::generate().token(), id.token());
    }

    #[test]
    fn bad_recovery_words_are_rejected() {
        assert!(seed_from_words("merhaba dünya").is_err());
        // Right words, wrong checksum (a typo in the last word).
        let all_abandon = vec!["abandon"; 24].join(" ");
        assert!(seed_from_words(&all_abandon).is_err());
        // The valid all-zero phrase ends in "art".
        let valid = format!("{} art", vec!["abandon"; 23].join(" "));
        assert_eq!(*seed_from_words(&valid).unwrap(), [0u8; 32]);
        // Too few words.
        assert!(seed_from_words(&["abandon"; 12].join(" ")).is_err());
    }

    #[test]
    fn seed_survives_vault_state_and_onion_change() {
        let mut id = Identity::generate();
        let words = id.recovery_words().unwrap();
        id.set_onion(Some("a".repeat(56) + ".onion")).ok();
        let back = Identity::from_state(id.to_state()).unwrap();
        assert_eq!(back.recovery_words().unwrap(), words);
    }
}
