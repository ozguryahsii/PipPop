//! Encrypted attachments (photos, files).
//!
//! A file is encrypted with a fresh random 256-bit key using XChaCha20-Poly1305
//! in fixed-size chunks so it can travel over slow links (Bluetooth) piece by
//! piece and be resumed. The key, the file hash and the chunk count travel in
//! a small *manifest* inside an ordinary end-to-end encrypted message; the
//! chunks themselves travel as separate sealed mesh packets.
//!
//! Every chunk's nonce encodes its index and whether it is the last one, and
//! the total count is authenticated, so chunks cannot be reordered, dropped,
//! duplicated or truncated without detection. The SHA-256 of the whole file is
//! checked again after reassembly.

use std::collections::BTreeMap;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::error::{Error, Result};
use crate::util::{random_array, sha256};

/// Plaintext bytes per chunk. Chosen so one chunk fits in a 32 KiB envelope.
pub const CHUNK_SIZE: usize = 30 * 1024;
/// Largest attachment accepted (sent or received).
pub const MAX_ATTACHMENT_SIZE: usize = 25 * 1024 * 1024;
const AAD_CONTEXT: &[u8] = b"PipPop/attachment/v1";

pub type AttachmentId = [u8; 16];

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttachmentManifest {
    pub id: AttachmentId,
    pub key: [u8; 32],
    pub size: u64,
    pub sha256: [u8; 32],
    pub chunk_count: u32,
    pub mime: String,
    pub name: String,
    /// Small preview shown before the full file arrives (already stripped of
    /// metadata). Travels inside the encrypted manifest.
    pub thumbnail: Option<Vec<u8>>,
    /// A short hash of every encrypted chunk, in order. Chunks carry no
    /// sender, and everyone in a group holds the file key: without these a
    /// member could slip in a fake chunk first and spoil the download.
    /// Empty in manifests saved by older versions.
    #[serde(default)]
    pub chunk_hashes: Vec<[u8; 16]>,
}

/// The short hash of one encrypted chunk (see `chunk_hashes`).
fn chunk_hash(data: &[u8]) -> [u8; 16] {
    sha256(&[b"PipPop/chunk/v1", data])[..16]
        .try_into()
        .expect("16 bytes")
}

impl std::fmt::Debug for AttachmentManifest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttachmentManifest")
            .field("id", &crate::util::hex(&self.id))
            .field("size", &self.size)
            .field("chunk_count", &self.chunk_count)
            .field("mime", &self.mime)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Drop for AttachmentManifest {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct EncryptedChunk {
    pub attachment_id: AttachmentId,
    pub index: u32,
    pub data: Vec<u8>,
}

fn nonce(id: &AttachmentId, index: u32, last: bool) -> XNonce {
    let mut n = [0u8; 24];
    n[..16].copy_from_slice(id);
    n[16..20].copy_from_slice(&index.to_be_bytes());
    n[20] = last as u8;
    XNonce::from(n)
}

fn aad(id: &AttachmentId, chunk_count: u32) -> Vec<u8> {
    let mut a = Vec::with_capacity(AAD_CONTEXT.len() + 20);
    a.extend_from_slice(AAD_CONTEXT);
    a.extend_from_slice(id);
    a.extend_from_slice(&chunk_count.to_be_bytes());
    a
}

fn cipher(key: &[u8; 32]) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new_from_slice(key).expect("32-byte key")
}

/// Encrypt a file. Returns the manifest (send it inside an E2EE message) and
/// the encrypted chunks (send each as its own sealed packet).
pub fn encrypt(
    data: &[u8],
    mime: &str,
    name: &str,
    thumbnail: Option<Vec<u8>>,
) -> Result<(AttachmentManifest, Vec<EncryptedChunk>)> {
    if data.is_empty() || data.len() > MAX_ATTACHMENT_SIZE {
        return Err(Error::TooLarge);
    }
    let id: AttachmentId = random_array()?;
    let key: [u8; 32] = random_array()?;
    let chunk_count = data.len().div_ceil(CHUNK_SIZE) as u32;
    let c = cipher(&key);
    let aad = aad(&id, chunk_count);
    let mut chunks = Vec::with_capacity(chunk_count as usize);
    for (i, piece) in data.chunks(CHUNK_SIZE).enumerate() {
        let index = i as u32;
        let last = index + 1 == chunk_count;
        let ct = c
            .encrypt(
                &nonce(&id, index, last),
                Payload {
                    msg: piece,
                    aad: &aad,
                },
            )
            .map_err(|_| Error::Encrypt)?;
        chunks.push(EncryptedChunk {
            attachment_id: id,
            index,
            data: ct,
        });
    }
    let manifest = AttachmentManifest {
        id,
        key,
        size: data.len() as u64,
        sha256: sha256(&[data]),
        chunk_count,
        mime: mime.chars().take(100).collect(),
        name: name.chars().take(200).collect(),
        thumbnail,
        chunk_hashes: chunks.iter().map(|c| chunk_hash(&c.data)).collect(),
    };
    Ok((manifest, chunks))
}

/// Collects chunks as they trickle in over the mesh.
#[derive(Clone, Serialize, Deserialize)]
pub struct Assembler {
    pub manifest: AttachmentManifest,
    received: BTreeMap<u32, Vec<u8>>,
}

impl Assembler {
    pub fn new(manifest: AttachmentManifest) -> Result<Self> {
        let expected = (manifest.size as usize).div_ceil(CHUNK_SIZE) as u32;
        if manifest.size == 0
            || manifest.size as usize > MAX_ATTACHMENT_SIZE
            || manifest.chunk_count != expected
            || (!manifest.chunk_hashes.is_empty()
                && manifest.chunk_hashes.len() != manifest.chunk_count as usize)
        {
            return Err(Error::Attachment);
        }
        Ok(Self {
            manifest,
            received: BTreeMap::new(),
        })
    }

    /// Verify and store one chunk. Returns `true` once every chunk is in.
    pub fn add(&mut self, chunk: &EncryptedChunk) -> Result<bool> {
        let m = &self.manifest;
        if chunk.attachment_id != m.id || chunk.index >= m.chunk_count {
            return Err(Error::Attachment);
        }
        // A fake chunk is turned away, so the real one still fits later.
        if let Some(h) = m.chunk_hashes.get(chunk.index as usize)
            && *h != chunk_hash(&chunk.data)
        {
            return Err(Error::Attachment);
        }
        if let std::collections::btree_map::Entry::Vacant(e) = self.received.entry(chunk.index) {
            let last = chunk.index + 1 == m.chunk_count;
            let plain = cipher(&m.key)
                .decrypt(
                    &nonce(&m.id, chunk.index, last),
                    Payload {
                        msg: &chunk.data,
                        aad: &aad(&m.id, m.chunk_count),
                    },
                )
                .map_err(|_| Error::Attachment)?;
            let expected_len = if last {
                m.size as usize - (m.chunk_count as usize - 1) * CHUNK_SIZE
            } else {
                CHUNK_SIZE
            };
            if plain.len() != expected_len {
                return Err(Error::Attachment);
            }
            e.insert(plain);
        }
        Ok(self.is_complete())
    }

    pub fn is_complete(&self) -> bool {
        self.received.len() as u32 == self.manifest.chunk_count
    }

    pub fn progress(&self) -> (u32, u32) {
        (self.received.len() as u32, self.manifest.chunk_count)
    }

    pub fn missing(&self) -> Vec<u32> {
        (0..self.manifest.chunk_count)
            .filter(|i| !self.received.contains_key(i))
            .collect()
    }

    /// Reassemble and verify the whole file.
    pub fn finish(&self) -> Result<Vec<u8>> {
        if !self.is_complete() {
            return Err(Error::Attachment);
        }
        let mut out = Vec::with_capacity(self.manifest.size as usize);
        for piece in self.received.values() {
            out.extend_from_slice(piece);
        }
        if sha256(&[&out]) != self.manifest.sha256 {
            return Err(Error::Attachment);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 31 % 251) as u8).collect()
    }

    #[test]
    fn roundtrip_out_of_order() {
        let data = sample(CHUNK_SIZE * 3 + 17);
        let (manifest, mut chunks) = encrypt(&data, "image/jpeg", "a.jpg", None).unwrap();
        assert_eq!(chunks.len(), 4);
        chunks.reverse();
        let mut asm = Assembler::new(manifest).unwrap();
        for (i, c) in chunks.iter().enumerate() {
            assert_eq!(asm.add(c).unwrap(), i == 3);
        }
        assert!(asm.add(&chunks[0]).unwrap(), "duplicates are harmless");
        assert_eq!(asm.finish().unwrap(), data);
    }

    #[test]
    fn tampered_or_foreign_chunks_rejected() {
        let data = sample(CHUNK_SIZE + 5);
        let (manifest, chunks) = encrypt(&data, "a", "b", None).unwrap();
        let (_, other) = encrypt(&data, "a", "b", None).unwrap();
        let mut asm = Assembler::new(manifest).unwrap();
        let mut bad = chunks[0].clone();
        bad.data[0] ^= 1;
        assert!(asm.add(&bad).is_err());
        assert!(asm.add(&other[0]).is_err());
        // Swapping indices must fail too.
        let mut swapped = chunks[1].clone();
        swapped.index = 0;
        assert!(asm.add(&swapped).is_err());
        assert!(asm.finish().is_err());
        assert_eq!(asm.missing(), vec![0, 1]);
    }

    #[test]
    fn limits() {
        assert!(encrypt(&[], "a", "b", None).is_err());
    }
}

#[cfg(test)]
mod chunk_hash_tests {
    use super::*;

    #[test]
    fn a_fake_chunk_cannot_spoil_the_download() {
        let data = vec![5u8; CHUNK_SIZE + 10];
        let (manifest, chunks) = encrypt(&data, "application/octet-stream", "f", None).unwrap();
        let mut a = Assembler::new(manifest.clone()).unwrap();
        // Someone who holds the key makes a chunk of their own for slot 0.
        let c = cipher(&manifest.key);
        let fake = EncryptedChunk {
            attachment_id: manifest.id,
            index: 0,
            data: c
                .encrypt(
                    &nonce(&manifest.id, 0, false),
                    Payload {
                        msg: &vec![6u8; CHUNK_SIZE],
                        aad: &aad(&manifest.id, manifest.chunk_count),
                    },
                )
                .unwrap(),
        };
        assert!(a.add(&fake).is_err());
        assert!(!a.add(&chunks[0]).unwrap());
        assert!(a.add(&chunks[1]).unwrap());
        assert_eq!(a.finish().unwrap(), data);
    }
}
