//! Encrypted on-device storage.
//!
//! Everything PipPop keeps (keys, contacts, sessions, messages) is serialised
//! and encrypted with XChaCha20-Poly1305 under a key derived from the user's
//! passphrase with Argon2id, a memory-hard function that makes guessing the
//! passphrase on a stolen device slow and expensive.
//!
//! File layout (all integers little-endian):
//!
//! ```text
//! "PIPVAULT" | version u8 | m_cost u32 | t_cost u32 | p_cost u32 | salt[16] | nonce[24] | ciphertext
//! ```
//!
//! The header is authenticated as associated data, so parameters cannot be
//! downgraded by tampering with the file.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::{Zeroize, Zeroizing};

use crate::error::{Error, Result};
use crate::util::random_array;

const MAGIC: &[u8; 8] = b"PIPVAULT";
const VERSION: u8 = 1;
const HEADER_LEN: usize = 8 + 1 + 12 + 16;
const NONCE_LEN: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KdfParams {
    /// Memory in KiB.
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl KdfParams {
    /// 64 MiB, 3 passes: about half a second on a laptop, more on a phone.
    pub const DEFAULT: KdfParams = KdfParams {
        m_cost: 64 * 1024,
        t_cost: 3,
        p_cost: 1,
    };
    /// Only for tests and the simulator.
    pub const INSECURE_FAST: KdfParams = KdfParams {
        m_cost: 1024,
        t_cost: 1,
        p_cost: 1,
    };

    fn is_sane(&self) -> bool {
        // Refuse absurd values read from a (possibly tampered) file before
        // spending memory on them.
        (8..=4 * 1024 * 1024).contains(&self.m_cost)
            && (1..=64).contains(&self.t_cost)
            && (1..=16).contains(&self.p_cost)
    }
}

/// A key unlocked from a passphrase. Keep it in memory while the app is
/// unlocked so saving does not re-run Argon2 every time.
pub struct VaultKey {
    key: Zeroizing<[u8; 32]>,
    header: [u8; HEADER_LEN],
}

impl Drop for VaultKey {
    fn drop(&mut self) {
        self.header.zeroize();
    }
}

fn derive(passphrase: &str, salt: &[u8; 16], params: KdfParams) -> Result<Zeroizing<[u8; 32]>> {
    let p = Params::new(params.m_cost, params.t_cost, params.p_cost, Some(32))
        .map_err(|_| Error::Vault)?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, p);
    let mut key = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(passphrase.as_bytes(), salt, key.as_mut())
        .map_err(|_| Error::Vault)?;
    Ok(key)
}

fn header(params: KdfParams, salt: &[u8; 16]) -> [u8; HEADER_LEN] {
    let mut h = [0u8; HEADER_LEN];
    h[..8].copy_from_slice(MAGIC);
    h[8] = VERSION;
    h[9..13].copy_from_slice(&params.m_cost.to_le_bytes());
    h[13..17].copy_from_slice(&params.t_cost.to_le_bytes());
    h[17..21].copy_from_slice(&params.p_cost.to_le_bytes());
    h[21..37].copy_from_slice(salt);
    h
}

fn parse_header(data: &[u8]) -> Result<(KdfParams, [u8; 16])> {
    if data.len() < HEADER_LEN + NONCE_LEN + 16 || &data[..8] != MAGIC || data[8] != VERSION {
        return Err(Error::Vault);
    }
    let u = |r: std::ops::Range<usize>| u32::from_le_bytes(data[r].try_into().unwrap());
    let params = KdfParams {
        m_cost: u(9..13),
        t_cost: u(13..17),
        p_cost: u(17..21),
    };
    if !params.is_sane() {
        return Err(Error::Vault);
    }
    Ok((params, data[21..37].try_into().unwrap()))
}

/// Random bytes shaped exactly like a vault that holds `plain_len` bytes
/// (valid header, random salt, nonce and ciphertext). Used where even the
/// existence of a real vault must not show, e.g. the panic-password file:
/// with no panic password set it holds one of these instead.
pub fn decoy(plain_len: usize, params: KdfParams) -> Result<Vec<u8>> {
    let salt: [u8; 16] = random_array()?;
    let mut out = header(params, &salt).to_vec();
    let mut rest = vec![0u8; NONCE_LEN + plain_len + 16];
    getrandom::fill(&mut rest).map_err(|_| Error::Rng)?;
    out.extend_from_slice(&rest);
    Ok(out)
}

impl VaultKey {
    /// Create a key for a new vault (fresh random salt).
    pub fn create(passphrase: &str, params: KdfParams) -> Result<Self> {
        let salt: [u8; 16] = random_array()?;
        Ok(Self {
            key: derive(passphrase, &salt, params)?,
            header: header(params, &salt),
        })
    }

    /// Unlock an existing vault file. Fails with [`Error::Vault`] on a wrong
    /// passphrase.
    pub fn unlock(passphrase: &str, vault: &[u8]) -> Result<(Self, Zeroizing<Vec<u8>>)> {
        let (params, salt) = parse_header(vault)?;
        let key = Self {
            key: derive(passphrase, &salt, params)?,
            header: header(params, &salt),
        };
        let plain = key.open(vault)?;
        Ok((key, plain))
    }

    pub fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        let nonce: [u8; NONCE_LEN] = random_array()?;
        let cipher = XChaCha20Poly1305::new_from_slice(self.key.as_ref()).expect("32-byte key");
        let ct = cipher
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: plaintext,
                    aad: &self.header,
                },
            )
            .map_err(|_| Error::Encrypt)?;
        let mut out = Vec::with_capacity(HEADER_LEN + NONCE_LEN + ct.len());
        out.extend_from_slice(&self.header);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    pub fn open(&self, vault: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if vault.len() < HEADER_LEN + NONCE_LEN + 16 || vault[..HEADER_LEN] != self.header {
            return Err(Error::Vault);
        }
        let nonce: [u8; NONCE_LEN] = vault[HEADER_LEN..HEADER_LEN + NONCE_LEN]
            .try_into()
            .unwrap();
        let cipher = XChaCha20Poly1305::new_from_slice(self.key.as_ref()).expect("32-byte key");
        cipher
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &vault[HEADER_LEN + NONCE_LEN..],
                    aad: &self.header,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| Error::Vault)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_wrong_passphrase() {
        let key = VaultKey::create("correct horse", KdfParams::INSECURE_FAST).unwrap();
        let file = key.seal(b"secret state").unwrap();
        let (_, plain) = VaultKey::unlock("correct horse", &file).unwrap();
        assert_eq!(plain.as_slice(), b"secret state");
        assert!(matches!(
            VaultKey::unlock("wrong", &file),
            Err(Error::Vault)
        ));
    }

    #[test]
    fn tampering_and_downgrade_detected() {
        let key = VaultKey::create("pw", KdfParams::INSECURE_FAST).unwrap();
        let file = key.seal(b"data").unwrap();
        let mut flipped = file.clone();
        *flipped.last_mut().unwrap() ^= 1;
        assert!(VaultKey::unlock("pw", &flipped).is_err());
        let mut downgraded = file.clone();
        downgraded[13] = 2; // change t_cost
        assert!(VaultKey::unlock("pw", &downgraded).is_err());
        let mut absurd = file;
        absurd[9..13].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(VaultKey::unlock("pw", &absurd).is_err());
    }

    #[test]
    fn decoy_looks_like_a_vault_but_opens_with_nothing() {
        let real = VaultKey::create("panik", KdfParams::INSECURE_FAST)
            .unwrap()
            .seal(b"0123456789")
            .unwrap();
        let fake = decoy(10, KdfParams::INSECURE_FAST).unwrap();
        assert_eq!(real.len(), fake.len());
        assert_eq!(real[..21], fake[..21], "same magic, version and parameters");
        assert!(VaultKey::unlock("panik", &real).is_ok());
        assert!(VaultKey::unlock("panik", &fake).is_err());
        assert!(VaultKey::unlock("", &fake).is_err());
    }
}
