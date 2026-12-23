//! # PipPop – Secure Messenger core
//!
//! Serverless, anonymous, end-to-end encrypted messaging that hops from
//! device to device.
//!
//! | Layer | Module | Cryptography |
//! |---|---|---|
//! | Identity & token username | [`identity`] | Ed25519, Curve25519, X25519 |
//! | 1:1 messages | [`engine`] | Olm: X3DH-style 3DH + Double Ratchet (vodozemac) |
//! | Group messages | [`engine`] | Megolm sender keys (vodozemac) |
//! | Mesh envelope | [`envelope`] | HPKE RFC 9180 (X25519, HKDF-SHA256, ChaCha20-Poly1305) |
//! | Photos & files | [`attachment`], [`media`] | XChaCha20-Poly1305, SHA-256; EXIF stripped |
//! | Device storage | [`vault`] | Argon2id + XChaCha20-Poly1305 |
//! | Routing | [`mesh`] | store-carry-forward epidemic routing |

pub mod attachment;
pub mod engine;
pub mod envelope;
pub mod error;
pub mod identity;
#[cfg(feature = "media")]
pub mod media;
pub mod mesh;
pub mod protocol;
pub mod util;
pub mod vault;
pub mod voice;
pub mod xeddsa;

pub use engine::{
    ContactStatus, Conversation, ConversationSummary, Engine, Event, MessageContent, MessageStatus,
    MyPresence, Outcome, PRESENCE_TTL_SECS, RemovedMessage, StoredMessage,
};
pub use envelope::Packet;
pub use error::{Error, Result};
pub use identity::{ContactCard, Token};
pub use mesh::{MeshMessage, PeerId, Router, RouterConfig};
pub use protocol::Presence;
