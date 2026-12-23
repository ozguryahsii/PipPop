//! Wire formats inside the sealed envelope.
//!
//! ```text
//! Packet.body ──HPKE open──▶ Inner
//!   Inner::Direct  ──Olm (Double Ratchet)──▶ DirectPayload
//!   Inner::Group   ──Megolm──────────────▶ GroupPayload
//!   Inner::Chunk   (already encrypted with the attachment key)
//! ```

use serde::{Deserialize, Serialize};
use vodozemac::{Ed25519PublicKey, Ed25519Signature};

use crate::attachment::{AttachmentManifest, EncryptedChunk};
use crate::error::{Error, Result};
use crate::identity::ContactCard;

pub type MessageId = [u8; 16];
pub type GroupId = [u8; 16];

pub const MAX_TEXT_CHARS: usize = 8000;
/// Bounded by the envelope size: a group state carries every member's card
/// (about 1.5 KB each with the post-quantum inbox key).
pub const MAX_GROUP_MEMBERS: usize = 32;
pub const MAX_GROUP_NAME_CHARS: usize = 80;
/// Longest disappearing-message timer: four weeks.
pub const MAX_TIMER_SECS: u32 = 28 * 24 * 3600;

/// The plaintext of a sealed envelope. Only the recipient ever sees this.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Inner {
    /// One-to-one message, encrypted with the Olm Double Ratchet.
    Direct {
        sender: [u8; 32],
        message_type: u8,
        ciphertext: Vec<u8>,
    },
    /// Group message, encrypted once with the sender's Megolm session and
    /// sealed separately to each member.
    Group {
        sender: [u8; 32],
        group_id: GroupId,
        session_id: String,
        ciphertext: Vec<u8>,
    },
    /// A piece of an attachment.
    Chunk(EncryptedChunk),
}

impl Inner {
    pub fn to_bytes(&self) -> Vec<u8> {
        postcard::to_stdvec(self).expect("inner serialises")
    }

    pub fn from_bytes(b: &[u8]) -> Result<Self> {
        postcard::from_bytes(b).map_err(|_| Error::Malformed)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DirectPayload {
    /// The sender's own card, attached until they hear back from us, so the
    /// first message works even if only one side scanned the other's QR code.
    pub intro: Option<ContactCard>,
    pub body: DirectBody,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DirectBody {
    /// `timer`: seconds until the message disappears (0 = never).
    Text {
        id: MessageId,
        sent_at: u64,
        text: String,
        timer: u32,
    },
    Attachment {
        id: MessageId,
        sent_at: u64,
        manifest: AttachmentManifest,
        caption: String,
        timer: u32,
    },
    /// Disappearing-message timer for this conversation changed.
    SetTimer {
        id: MessageId,
        secs: u32,
    },
    /// Our card changed (e.g. a new onion address). Same keys only.
    CardUpdate(ContactCard),
    /// "These messages arrived."
    Receipt {
        ids: Vec<MessageId>,
    },
    /// Group creation or membership change, signed by the group admin.
    GroupState(GroupState),
    /// The sender's Megolm key for a group, shared over the 1:1 channel.
    GroupKey {
        group_id: GroupId,
        session_key: Vec<u8>,
    },
    GroupLeave {
        group_id: GroupId,
    },
    /// The sender restored their account from a backup. This message itself
    /// starts a fresh Olm session; the receiver also rotates its group keys so
    /// the sender can read new group messages.
    SessionReset,
    /// Online status shown to contacts (sent only to accepted contacts, with a
    /// short lifetime).
    Presence(Presence),
    /// A photo that may be looked at once (no caption, no preview). Added in
    /// 0.7.0; new variants go at the end so older ones keep their numbers.
    AttachmentOnce {
        id: MessageId,
        sent_at: u64,
        manifest: AttachmentManifest,
        timer: u32,
    },
    /// "I opened these view-once photos": the sender marks them as opened.
    Viewed {
        ids: Vec<MessageId>,
    },
}

/// What a contact's status dot shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    Online,
    Busy,
    #[default]
    Offline,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GroupPayload {
    /// Repeated inside the encryption so a message cannot be replayed into a
    /// different group.
    pub group_id: GroupId,
    pub body: GroupBody,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum GroupBody {
    Text {
        id: MessageId,
        sent_at: u64,
        text: String,
        timer: u32,
    },
    Attachment {
        id: MessageId,
        sent_at: u64,
        manifest: AttachmentManifest,
        caption: String,
        timer: u32,
    },
    SetTimer {
        id: MessageId,
        secs: u32,
    },
    /// See [`DirectBody::AttachmentOnce`].
    AttachmentOnce {
        id: MessageId,
        sent_at: u64,
        manifest: AttachmentManifest,
        timer: u32,
    },
}

/// Group membership, signed by the admin who created the group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupState {
    pub id: GroupId,
    pub name: String,
    /// Ed25519 signing key of the admin.
    pub admin: [u8; 32],
    pub members: Vec<ContactCard>,
    /// Increases with every change; older states are ignored.
    pub revision: u64,
    pub signature: Vec<u8>,
}

#[derive(Serialize)]
struct GroupStateSigned<'a> {
    context: &'static str,
    id: &'a GroupId,
    name: &'a str,
    admin: &'a [u8; 32],
    members: &'a [ContactCard],
    revision: u64,
}

/// A group id that only its admin could have made: 6 random bytes, then 10
/// bytes of a hash over the admin's key and those 6. Another member cannot
/// claim the same id for a group of their own.
pub fn group_id_for(admin: &[u8; 32], salt: [u8; 6]) -> GroupId {
    let d = crate::util::sha256(&[b"PipPop/group-id/v1", admin, &salt]);
    let mut id = [0u8; 16];
    id[..6].copy_from_slice(&salt);
    id[6..].copy_from_slice(&d[..10]);
    id
}

impl GroupState {
    /// Was the id made by this state's admin (see [`group_id_for`])?
    /// Groups created before 0.7.1-b2 have random ids and are only
    /// accepted when we already know them.
    pub fn id_belongs_to_admin(&self) -> bool {
        let salt: [u8; 6] = self.id[..6].try_into().expect("6 bytes");
        group_id_for(&self.admin, salt) == self.id
    }

    pub fn signed_bytes(&self) -> Vec<u8> {
        postcard::to_stdvec(&GroupStateSigned {
            context: "PipPop/group-state/v1",
            id: &self.id,
            name: &self.name,
            admin: &self.admin,
            members: &self.members,
            revision: self.revision,
        })
        .expect("group state serialises")
    }

    pub fn verify(&self) -> Result<()> {
        if self.members.is_empty()
            || self.members.len() > MAX_GROUP_MEMBERS
            || self.name.chars().count() > MAX_GROUP_NAME_CHARS
        {
            return Err(Error::Malformed);
        }
        let key = Ed25519PublicKey::from_slice(&self.admin).map_err(|_| Error::Malformed)?;
        let sig = Ed25519Signature::from_slice(&self.signature).map_err(|_| Error::Malformed)?;
        key.verify(&self.signed_bytes(), &sig)
            .map_err(|_| Error::BadSignature)?;
        let mut seen = std::collections::HashSet::new();
        for m in &self.members {
            m.verify()?;
            if !seen.insert(m.identity_key) {
                return Err(Error::Malformed);
            }
        }
        if !self.members.iter().any(|m| m.signing_key == self.admin) {
            return Err(Error::Malformed);
        }
        Ok(())
    }

    pub fn is_member(&self, identity_key: &[u8; 32]) -> bool {
        self.members.iter().any(|m| &m.identity_key == identity_key)
    }
}

#[cfg(test)]
mod group_id_tests {
    use super::group_id_for;

    #[test]
    fn a_group_id_belongs_to_one_admin() {
        let (alice, mallory) = ([1u8; 32], [2u8; 32]);
        let id = group_id_for(&alice, [9; 6]);
        assert_eq!(group_id_for(&alice, [9; 6]), id);
        assert_ne!(
            group_id_for(&mallory, [9; 6]),
            id,
            "another admin cannot make it"
        );
        assert_ne!(group_id_for(&alice, [8; 6]), id);
    }
}
