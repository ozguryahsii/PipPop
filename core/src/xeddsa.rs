//! XEdDSA signatures (Signal's specification): a signature made with a
//! Curve25519 (X25519) key, checked against its public key.
//!
//! A contact card names an Olm identity key. Without this, anyone could put
//! someone else's identity key into a card signed by their own signing key;
//! with it, the identity key's owner signs the card too.

use curve25519_dalek::edwards::EdwardsPoint;
use curve25519_dalek::montgomery::MontgomeryPoint;
use curve25519_dalek::scalar::Scalar;
use sha2::{Digest, Sha512};
use zeroize::Zeroizing;

fn hash_to_scalar(parts: &[&[u8]]) -> Scalar {
    let mut h = Sha512::new();
    for p in parts {
        h.update(p);
    }
    let out: [u8; 64] = h.finalize().into();
    Scalar::from_bytes_mod_order_wide(&out)
}

/// Sign `message` with the X25519 private key `secret`.
pub fn sign(secret: &[u8; 32], message: &[u8]) -> [u8; 64] {
    let mut k = Zeroizing::new(*secret);
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
    let k = Scalar::from_bytes_mod_order(*k);
    let big_a = EdwardsPoint::mul_base(&k).compress();
    // The Edwards form with the sign bit cleared, as the verifier rebuilds it.
    let (a, big_a) = if big_a.as_bytes()[31] & 0x80 != 0 {
        let a = -k;
        (a, EdwardsPoint::mul_base(&a).compress())
    } else {
        (k, big_a)
    };
    // Deterministic, like Ed25519: the same card always gets the same
    // signature (a card that changed on every start would look edited).
    let mut zh = Sha512::new();
    zh.update(b"PipPop/xeddsa-nonce/v1");
    zh.update(secret);
    zh.update(message);
    let z = Zeroizing::new(<[u8; 64]>::from(zh.finalize()));
    let mut prefix = [0xFFu8; 32];
    prefix[0] = 0xFE;
    let r = hash_to_scalar(&[&prefix, a.as_bytes(), message, z.as_slice()]);
    let big_r = EdwardsPoint::mul_base(&r).compress();
    let h = hash_to_scalar(&[big_r.as_bytes(), big_a.as_bytes(), message]);
    let s = r + h * a;
    let mut sig = [0u8; 64];
    sig[..32].copy_from_slice(big_r.as_bytes());
    sig[32..].copy_from_slice(s.as_bytes());
    sig
}

/// Check a signature made by [`sign`] against the X25519 public key.
pub fn verify(public: &[u8; 32], message: &[u8], signature: &[u8]) -> bool {
    let Ok(sig) = <[u8; 64]>::try_from(signature) else {
        return false;
    };
    let Some(big_a) = MontgomeryPoint(*public).to_edwards(0) else {
        return false;
    };
    let r_bytes: [u8; 32] = sig[..32].try_into().expect("32 bytes");
    let s_bytes: [u8; 32] = sig[32..].try_into().expect("32 bytes");
    let Some(s) = Option::<Scalar>::from(Scalar::from_canonical_bytes(s_bytes)) else {
        return false;
    };
    let h = hash_to_scalar(&[&r_bytes, big_a.compress().as_bytes(), message]);
    let check = EdwardsPoint::vartime_double_scalar_mul_basepoint(&(-h), &big_a, &s).compress();
    check.as_bytes() == &r_bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_with_an_x25519_key() {
        for i in 0..20u8 {
            let secret = [i.wrapping_mul(37).wrapping_add(1); 32];
            let public = vodozemac::Curve25519PublicKey::from(
                &vodozemac::Curve25519SecretKey::from_slice(&secret),
            )
            .to_bytes();
            let sig = sign(&secret, b"card");
            assert!(verify(&public, b"card", &sig));
            assert!(!verify(&public, b"cart", &sig));
            let other = vodozemac::Curve25519PublicKey::from(
                &vodozemac::Curve25519SecretKey::from_slice(&[200; 32]),
            )
            .to_bytes();
            assert!(!verify(&other, b"card", &sig));
        }
    }
}
