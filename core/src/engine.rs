//! The PipPop engine: contacts, sessions, groups, history.
//!
//! The engine never touches the network. Every operation takes the current
//! time and returns [`Packet`]s; the app hands those to the mesh
//! [`Router`](crate::mesh::Router) (and later to Bluetooth, Wi-Fi or Tor). Every
//! packet the router sees for the first time is offered to
//! [`Engine::receive`], which silently ignores packets that are not ours.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};
use vodozemac::Curve25519PublicKey;
use vodozemac::megolm::{
    GroupSession, GroupSessionPickle, InboundGroupSession, InboundGroupSessionPickle,
    MegolmMessage, SessionConfig as MegolmConfig, SessionKey,
};
use vodozemac::olm::{OlmMessage, Session, SessionConfig, SessionPickle};
use zeroize::Zeroizing;

use crate::attachment::{self, Assembler, AttachmentId, AttachmentManifest, EncryptedChunk};
use crate::envelope::{self, DEFAULT_TTL_SECS, MAX_TTL_SECS, Packet, PacketId};
use crate::error::{Error, Result};
use crate::identity::{ContactCard, Identity, IdentityState, Token};
use crate::protocol::*;
use crate::util::{from_hex, hex, random_array, sha256};

/// Sessions kept per contact (more than one exists briefly when both sides
/// start a conversation at the same moment).
const MAX_SESSIONS_PER_CONTACT: usize = 3;
const GROUP_ROTATE_AFTER_MESSAGES: u32 = 100;
const GROUP_ROTATE_AFTER_SECS: u64 = 7 * 24 * 3600;
const MAX_PENDING: usize = 1000;
/// About 12 MB of chunks that arrived before their manifest.
const MAX_ORPHAN_CHUNKS: usize = 400;
/// Chunks waiting for their manifest are dropped after this long.
const ORPHAN_TTL_SECS: u64 = 6 * 3600;
/// Deferred packets for groups we do not know, and decrypted messages
/// waiting for a group, per sender: enough for honest reordering on the
/// mesh, too few to push other deferred messages out.
const MAX_PENDING_UNKNOWN_GROUP: usize = 200;
const MAX_PENDING_PER_SENDER: usize = 50;
/// Groups and contacts that come only from groups: limits on what other
/// people's group states can make us store.
const MAX_GROUPS: usize = 200;
const MAX_GROUP_ONLY_CONTACTS: usize = 2000;
/// Group keys kept per member and group (older ones are dropped).
const MAX_INBOUND_SESSIONS_PER_MEMBER: usize = 4;
/// Group invitations from people we have not accepted wait for an answer;
/// at most this many (the oldest goes).
const MAX_GROUP_INVITES: usize = 20;
/// New encrypted sessions others may open with us per day: per contact,
/// and from strangers all together. Each one takes a place in the replay
/// memory; these limits keep anyone from flushing it quickly.
const MAX_NEW_SESSIONS_PER_CONTACT_PER_DAY: u32 = 10;
const MAX_NEW_STRANGER_SESSIONS_PER_DAY: u32 = 300;
const STATE_VERSION: u32 = 1;
/// Contact requests kept at once; the oldest goes when a new one arrives.
const MAX_REQUESTS: usize = 50;
/// Messages kept from someone we have not accepted.
const MAX_STRANGER_MESSAGES: usize = 20;
/// Unanswered contact requests disappear after this long.
const REQUEST_TTL_SECS: u64 = 30 * 24 * 3600;
/// Pre-key sessions we have opened, remembered so a recorded first message
/// cannot be played back to us again (its key never changes).
const MAX_USED_PREKEYS: usize = 50_000;
/// Deleted and expired messages, remembered so a copy re-sent later does
/// not bring them back.
const MAX_BURIED: usize = 20_000;
/// A contact may move their onion address at most this often.
const CARD_CHANGE_INTERVAL_SECS: u64 = 10 * 60;
/// How long a contact counts as online after their last presence message.
pub const PRESENCE_TTL_SECS: u64 = 10 * 60;

// ───────────────────────────── public types ─────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Conversation {
    Direct(Token),
    Group(String),
}

impl Conversation {
    fn key(&self) -> String {
        match self {
            Conversation::Direct(t) => format!("d:{t}"),
            Conversation::Group(g) => format!("g:{g}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContactStatus {
    /// Added by us (scanned/pasted their card) or accepted.
    Accepted,
    /// They messaged us first; waiting for the user to accept or block.
    Request,
    /// Known only because we share a group.
    GroupOnly,
    Blocked,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContactInfo {
    pub token: Token,
    pub nickname: String,
    pub status: ContactStatus,
    pub card: String,
    /// Their status dot (only accepted contacts share it).
    pub presence: Presence,
    /// We compared their token face to face (or by phone) and marked it.
    pub verified: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GroupInfo {
    pub id: String,
    pub name: String,
    pub admin: Token,
    pub members: Vec<Token>,
    pub i_am_admin: bool,
}

/// A group invitation waiting for our answer.
#[derive(Clone, Debug, Serialize)]
pub struct GroupInviteInfo {
    pub group_id: String,
    pub name: String,
    /// Who invited us (the group's admin).
    pub from: Token,
    pub members: usize,
    pub at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct GroupInvite {
    state: GroupState,
    from: Token,
    at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageStatus {
    /// Handed to the mesh.
    Sent,
    /// The recipient's device confirmed it.
    Delivered,
    /// A message we received.
    Received,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageContent {
    Text(String),
    Attachment {
        attachment_id: String,
        mime: String,
        name: String,
        size: u64,
        caption: String,
        thumbnail: Option<Vec<u8>>,
        complete: bool,
        /// A photo that may be looked at once: no preview, no saving.
        #[serde(default)]
        view_once: bool,
        /// The view-once photo was opened (and its file deleted). On the
        /// sender's side: the recipient opened it.
        #[serde(default)]
        opened: bool,
    },
    /// "The disappearing-message timer was set to `secs` (0 = off)."
    TimerChanged {
        secs: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMessage {
    pub id: String,
    pub conversation: Conversation,
    /// `None` for our own messages.
    pub from: Option<Token>,
    pub sent_at: u64,
    pub received_at: u64,
    pub content: MessageContent,
    pub status: MessageStatus,
    /// When the message disappears (unix seconds), if a timer was set.
    #[serde(default)]
    pub expires_at: Option<u64>,
}

/// A message removed because its timer ran out (or deleted by the user).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedMessage {
    pub conversation: Conversation,
    pub id: String,
    /// Delete the stored file too, if the app kept one.
    pub attachment_id: Option<String>,
    /// It was our own message (only then can it still be on its way).
    #[serde(default)]
    pub mine: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConversationSummary {
    pub conversation: Conversation,
    pub title: String,
    pub last: Option<StoredMessage>,
    pub timer: u32,
    /// Moved out of the list (Settings → Privacy → Archived chats). New
    /// messages keep arriving but never notify.
    pub archived: bool,
    /// No notifications for this conversation.
    pub muted: bool,
    /// Messages from others since the conversation was last opened; at
    /// least 1 when marked unread by hand.
    pub unread: u32,
}

/// What the user chose for one conversation. Kept in the encrypted vault:
/// it says who they talk to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ConvMeta {
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    muted: bool,
    /// "Mark as unread".
    #[serde(default)]
    marked_unread: bool,
    /// Messages received after this (unix seconds) count as unread.
    #[serde(default)]
    read_at: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    ContactRequest {
        token: Token,
    },
    /// A contact's card changed (new onion address).
    ContactUpdated {
        token: Token,
    },
    /// A contact's status dot changed.
    PresenceChanged {
        token: Token,
        presence: Presence,
    },
    Message(StoredMessage),
    Delivered {
        conversation: Conversation,
        ids: Vec<String>,
    },
    GroupJoined(GroupInfo),
    GroupUpdated(GroupInfo),
    /// Someone we have not accepted wants to add us to a group: it waits
    /// for [`Engine::accept_group_invite`] or [`Engine::decline_group_invite`].
    GroupInvite(GroupInviteInfo),
    /// The admin removed us.
    GroupRemoved {
        group_id: String,
    },
    MemberLeft {
        group_id: String,
        token: Token,
    },
    AttachmentProgress {
        conversation: Conversation,
        message_id: String,
        received: u32,
        total: u32,
    },
    /// The recipient opened our view-once photos.
    Viewed {
        conversation: Conversation,
        ids: Vec<String>,
    },
    AttachmentComplete {
        conversation: Conversation,
        message_id: String,
        attachment_id: String,
        mime: String,
        name: String,
        #[serde(skip)]
        data: Vec<u8>,
    },
}

/// Result of an operation: things to show, packets to hand to the mesh.
#[derive(Debug, Default)]
pub struct Outcome {
    pub events: Vec<Event>,
    pub outgoing: Vec<Packet>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Settings {
    /// Tell contacts when their messages arrive.
    pub send_receipts: bool,
    /// What our contacts see as our status.
    #[serde(default)]
    pub presence: MyPresence,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            send_receipts: true,
            presence: MyPresence::Online,
        }
    }
}

/// Our own status choice, like in a team chat app.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MyPresence {
    #[default]
    Online,
    Busy,
    /// Contacts see us as offline and get no delivery receipts.
    Invisible,
}

// ──────────────────────────── internal state ────────────────────────────

struct Contact {
    card: ContactCard,
    nickname: String,
    status: ContactStatus,
    sessions: Vec<Session>,
    /// We have decrypted at least one message from them, so they know our
    /// card and we can stop attaching it.
    confirmed: bool,
    added_at: u64,
    /// Their last announced status and until when it is valid. Not saved.
    presence: Option<(Presence, u64)>,
    verified: bool,
    /// Known only from a group, but wrote to us directly: shown as a request.
    direct_request: bool,
    /// When their card last changed (not saved).
    card_changed_at: u64,
}

/// A set that remembers the newest `cap` items and forgets the oldest.
struct Memory<T: Eq + std::hash::Hash + Clone> {
    order: VecDeque<T>,
    set: HashSet<T>,
    cap: usize,
}

impl<T: Eq + std::hash::Hash + Clone> Memory<T> {
    fn new(cap: usize) -> Self {
        Self {
            order: VecDeque::new(),
            set: HashSet::new(),
            cap,
        }
    }

    fn from_vec(items: Vec<T>, cap: usize) -> Self {
        let mut m = Self::new(cap);
        for i in items {
            m.insert(i);
        }
        m
    }

    fn contains(&self, item: &T) -> bool {
        self.set.contains(item)
    }

    fn insert(&mut self, item: T) {
        if self.set.insert(item.clone()) {
            self.order.push_back(item);
            while self.order.len() > self.cap {
                if let Some(old) = self.order.pop_front() {
                    self.set.remove(&old);
                }
            }
        }
    }

    fn to_vec(&self) -> Vec<T> {
        self.order.iter().cloned().collect()
    }
}

fn buried_key(conversation: &Conversation, id: &str) -> String {
    format!("{}|{id}", conversation.key())
}

fn prekey_key(pre: &vodozemac::olm::PreKeyMessage) -> [u8; 32] {
    sha256(&[b"PipPop/prekey-session/v1", pre.session_id().as_bytes()])
}

struct OutboundGroup {
    session: GroupSession,
    created_at: u64,
    messages: u32,
    members_fingerprint: [u8; 32],
}

struct Group {
    state: GroupState,
    outbound: Option<OutboundGroup>,
    /// Keyed by "<sender identity hex>:<session id>".
    inbound: HashMap<String, InboundGroupSession>,
    /// The order in which inbound keys arrived (oldest first; not saved).
    inbound_order: Vec<String>,
    /// Members who announced they left (until the admin publishes a new state).
    left: HashSet<[u8; 32]>,
}

impl Group {
    fn active_members(&self) -> impl Iterator<Item = &ContactCard> {
        self.state
            .members
            .iter()
            .filter(|m| !self.left.contains(&m.identity_key))
    }

    fn members_fingerprint(&self) -> [u8; 32] {
        let mut keys: Vec<[u8; 32]> = self.active_members().map(|m| m.identity_key).collect();
        keys.sort_unstable();
        let parts: Vec<&[u8]> = keys.iter().map(|k| k.as_slice()).collect();
        sha256(&parts)
    }
}

#[derive(Clone, Serialize, Deserialize)]
enum Pending {
    /// Could not be decrypted yet (missing session or group key).
    Inner { inner: Inner, at: u64 },
    /// Decrypted, but refers to a group we do not know yet.
    Payload {
        from: [u8; 32],
        body: DirectBody,
        at: u64,
    },
}

impl Pending {
    fn at(&self) -> u64 {
        match self {
            Pending::Inner { at, .. } | Pending::Payload { at, .. } => *at,
        }
    }
}

struct AssemblyEntry {
    assembler: Assembler,
    conversation: Conversation,
    message_id: String,
}

enum Handled {
    Done,
    Defer,
}

// ─────────────────────────────── engine ───────────────────────────────

pub struct Engine {
    identity: Identity,
    contacts: BTreeMap<Token, Contact>,
    by_identity_key: HashMap<[u8; 32], Token>,
    groups: BTreeMap<GroupId, Group>,
    messages: BTreeMap<String, Vec<StoredMessage>>,
    /// Disappearing-message timer per conversation key, in seconds.
    timers: BTreeMap<String, u32>,
    /// Archived / muted / read state per conversation key.
    meta: BTreeMap<String, ConvMeta>,
    assemblies: HashMap<AttachmentId, AssemblyEntry>,
    /// Chunks that came before their manifest, with when they came.
    orphan_chunks: Vec<(EncryptedChunk, u64)>,
    pending: Vec<Pending>,
    pub settings: Settings,
    /// Our messages not yet confirmed by their recipients, with the packets
    /// that carry them. The device keeps (and keeps re-offering) those
    /// packets until the recipient's receipt arrives.
    outbox: Vec<Outgoing>,
    /// While sending a message: which packets went to whom.
    tracking: Option<Vec<(Token, PacketId)>>,
    /// The packet being opened right now, and the receipts we sent for
    /// earlier packets, so a re-sent copy can be answered once more.
    current_packet: Option<PacketId>,
    acks: HashMap<PacketId, (Token, MessageId)>,
    ack_order: VecDeque<PacketId>,
    used_prekeys: Memory<[u8; 32]>,
    buried: Memory<String>,
    /// Identity keys of contact requests that newer requests pushed out
    /// (not saved): their next first message makes a request again.
    evicted_requests: HashSet<[u8; 32]>,
    /// New sessions opened with us today: per identity key, and the total
    /// from strangers (not saved).
    session_budget: HashMap<[u8; 32], (u64, u32)>,
    stranger_budget: (u64, u32),
    /// Invitations from people we have not accepted, by group.
    group_invites: BTreeMap<GroupId, GroupInvite>,
}

/// One message on its way to one recipient.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Outgoing {
    msg: String,
    to: Token,
    packets: Vec<PacketId>,
}

const MAX_ACKS: usize = 20_000;

impl Engine {
    /// A brand-new anonymous account. No questions asked.
    pub fn new() -> Self {
        Self::with_identity(Identity::generate())
    }

    /// The account belonging to 24 recovery words: same token, same keys,
    /// but no contacts, groups or history (those come from a backup file).
    pub fn from_recovery_words(words: &str) -> Result<Self> {
        let seed = crate::identity::seed_from_words(words)?;
        Ok(Self::with_identity(Identity::from_seed(&seed)))
    }

    /// The 24 recovery words (`None` for accounts made before they existed).
    pub fn recovery_words(&self) -> Option<Zeroizing<String>> {
        self.identity.recovery_words()
    }

    /// Secret key of our Tor onion service, derived from the recovery seed.
    pub fn onion_secret(&self) -> Option<Zeroizing<[u8; 32]>> {
        self.identity.onion_secret()
    }

    fn with_identity(identity: Identity) -> Self {
        Self {
            identity,
            contacts: BTreeMap::new(),
            by_identity_key: HashMap::new(),
            groups: BTreeMap::new(),
            messages: BTreeMap::new(),
            timers: BTreeMap::new(),
            meta: BTreeMap::new(),
            assemblies: HashMap::new(),
            orphan_chunks: Vec::new(),
            pending: Vec::new(),
            settings: Settings::default(),
            outbox: Vec::new(),
            tracking: None,
            current_packet: None,
            acks: HashMap::new(),
            ack_order: VecDeque::new(),
            used_prekeys: Memory::new(MAX_USED_PREKEYS),
            buried: Memory::new(MAX_BURIED),
            evicted_requests: HashSet::new(),
            session_budget: HashMap::new(),
            stranger_budget: (0, 0),
            group_invites: BTreeMap::new(),
        }
    }

    pub fn my_token(&self) -> Token {
        self.identity.token()
    }

    /// Text to put in a QR code or share by copy-paste.
    pub fn my_card(&self) -> String {
        self.identity.card().encode()
    }

    fn my_identity_key(&self) -> [u8; 32] {
        self.identity.card().identity_key
    }

    // ───────────────────────────── contacts ─────────────────────────────

    /// Add somebody from the card they shared with us.
    pub fn add_contact(&mut self, card_text: &str, nickname: &str, now: u64) -> Result<Token> {
        let card = ContactCard::decode(card_text)?;
        if card.identity_key == self.my_identity_key() {
            return Err(Error::SelfContact);
        }
        let token = self.upsert_contact(card, ContactStatus::Accepted, now);
        let c = self.contacts.get_mut(&token).expect("just inserted");
        c.status = ContactStatus::Accepted;
        if !nickname.trim().is_empty() {
            c.nickname = nickname.trim().chars().take(64).collect();
        }
        Ok(token)
    }

    /// "I added you": a packet with our card and nothing else, sent right
    /// after [`Engine::add_contact`] so the other side sees a contact request
    /// without waiting for our first message. It is an empty receipt, which
    /// every version understands and none shows. Nothing is sent while we
    /// are invisible (the first message carries the card then), or once
    /// the contact has written to us.
    pub fn hello_packet(&mut self, token: &Token, now: u64) -> Result<Option<Packet>> {
        let c = self.contacts.get(token).ok_or(Error::UnknownContact)?;
        if self.settings.presence == MyPresence::Invisible
            || c.confirmed
            || c.status != ContactStatus::Accepted
        {
            return Ok(None);
        }
        self.direct_packet_ttl(
            token,
            DirectBody::Receipt { ids: Vec::new() },
            now,
            MAX_TTL_SECS,
        )
        .map(Some)
    }

    fn upsert_contact(&mut self, card: ContactCard, status: ContactStatus, now: u64) -> Token {
        let token = card.token();
        // One identity key belongs to one contact. A second card claiming a
        // known identity key (copied from someone's public card) must never
        // take over that contact's messages.
        if let Some(existing) = self.by_identity_key.get(&card.identity_key)
            && *existing != token
        {
            return existing.clone();
        }
        if !self.contacts.contains_key(&token) {
            self.by_identity_key
                .insert(card.identity_key, token.clone());
            self.contacts.insert(
                token.clone(),
                Contact {
                    card,
                    nickname: String::new(),
                    status,
                    sessions: Vec::new(),
                    confirmed: false,
                    added_at: now,
                    presence: None,
                    verified: false,
                    direct_request: false,
                    card_changed_at: 0,
                },
            );
        }
        token
    }

    /// Accept a contact request. Returns the receipts for the messages
    /// they sent before (strangers get none), so their device can stop
    /// carrying them.
    pub fn accept_contact(&mut self, token: &Token, now: u64) -> Result<Vec<Packet>> {
        self.contacts
            .get_mut(token)
            .ok_or(Error::UnknownContact)?
            .status = ContactStatus::Accepted;
        let ids: Vec<MessageId> = self
            .messages(&Conversation::Direct(token.clone()))
            .iter()
            .filter(|m| m.from.as_ref() == Some(token))
            .rev()
            .take(500)
            .filter_map(|m| from_hex::<16>(&m.id).ok())
            .collect();
        if ids.is_empty()
            || !self.settings.send_receipts
            || self.settings.presence == MyPresence::Invisible
        {
            return Ok(Vec::new());
        }
        Ok(self
            .direct_packet(token, DirectBody::Receipt { ids }, now)
            .into_iter()
            .collect())
    }

    /// Mark that the user compared this contact's token in person.
    pub fn set_verified(&mut self, token: &Token, verified: bool) -> Result<()> {
        self.contacts
            .get_mut(token)
            .ok_or(Error::UnknownContact)?
            .verified = verified;
        Ok(())
    }

    pub fn block_contact(&mut self, token: &Token) -> Result<()> {
        self.outbox.retain(|o| &o.to != token);
        self.contacts
            .get_mut(token)
            .ok_or(Error::UnknownContact)?
            .status = ContactStatus::Blocked;
        Ok(())
    }

    pub fn rename_contact(&mut self, token: &Token, nickname: &str) -> Result<()> {
        self.contacts
            .get_mut(token)
            .ok_or(Error::UnknownContact)?
            .nickname = nickname.trim().chars().take(64).collect();
        Ok(())
    }

    /// Forget a contact, its sessions and its conversation.
    pub fn remove_contact(&mut self, token: &Token) -> Result<()> {
        let c = self.contacts.remove(token).ok_or(Error::UnknownContact)?;
        self.by_identity_key.remove(&c.card.identity_key);
        self.outbox.retain(|o| &o.to != token);
        let conversation = Conversation::Direct(token.clone());
        self.meta.remove(&conversation.key());
        let removed: Vec<RemovedMessage> = self
            .messages
            .remove(&conversation.key())
            .unwrap_or_default()
            .iter()
            .map(removed_of)
            .collect();
        self.bury(&removed);
        Ok(())
    }

    /// Remember removed messages so a re-sent copy cannot bring them back.
    fn bury(&mut self, removed: &[RemovedMessage]) {
        for r in removed {
            self.buried.insert(buried_key(&r.conversation, &r.id));
        }
    }

    pub fn contacts(&self, now: u64) -> Vec<ContactInfo> {
        self.contacts
            .iter()
            .map(|(t, c)| ContactInfo {
                token: t.clone(),
                nickname: c.nickname.clone(),
                status: if c.status == ContactStatus::GroupOnly && c.direct_request {
                    ContactStatus::Request
                } else {
                    c.status
                },
                card: c.card.encode(),
                presence: match c.presence {
                    Some((p, until)) if now < until => p,
                    _ => Presence::Offline,
                },
                verified: c.verified,
            })
            .collect()
    }

    pub fn messages(&self, conversation: &Conversation) -> &[StoredMessage] {
        self.messages
            .get(&conversation.key())
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn groups(&self) -> Vec<GroupInfo> {
        self.groups.values().map(|g| self.group_info(g)).collect()
    }

    fn group_info(&self, g: &Group) -> GroupInfo {
        let admin = g
            .state
            .members
            .iter()
            .find(|m| m.signing_key == g.state.admin)
            .map(|m| m.token());
        GroupInfo {
            id: hex(&g.state.id),
            name: g.state.name.clone(),
            admin: admin.expect("verified state contains admin"),
            members: g.active_members().map(ContactCard::token).collect(),
            i_am_admin: g.state.admin == self.identity.card().signing_key,
        }
    }

    // ──────────────────────────── sending: 1:1 ────────────────────────────

    fn direct_packet(&mut self, token: &Token, body: DirectBody, now: u64) -> Result<Packet> {
        self.direct_packet_ttl(token, body, now, DEFAULT_TTL_SECS)
    }

    fn direct_packet_ttl(
        &mut self,
        token: &Token,
        body: DirectBody,
        now: u64,
        ttl: u64,
    ) -> Result<Packet> {
        let my_card = self.identity.card().clone();
        let contact = self.contacts.get_mut(token).ok_or(Error::UnknownContact)?;
        if contact.status == ContactStatus::Blocked {
            return Err(Error::UnknownContact);
        }
        if contact.sessions.is_empty() {
            let session = self
                .identity
                .account
                .create_outbound_session(
                    SessionConfig::version_1(),
                    contact.card.identity_key(),
                    contact.card.prekey(),
                )
                .map_err(|_| Error::Encrypt)?;
            contact.sessions.push(session);
        }
        let payload = DirectPayload {
            intro: (!contact.confirmed).then_some(my_card.clone()),
            body,
        };
        let plain = Zeroizing::new(postcard::to_stdvec(&payload).map_err(|_| Error::Encrypt)?);
        let message = contact.sessions[0]
            .encrypt(plain.as_slice())
            .map_err(|_| Error::Encrypt)?;
        let (message_type, ciphertext) = message.to_parts();
        let inner = Inner::Direct {
            sender: my_card.identity_key,
            message_type: message_type as u8,
            ciphertext,
        };
        let body = envelope::seal(&contact.card.inbox_public_key()?, &inner.to_bytes())?;
        let packet = Packet::new(body, now, ttl);
        if let Some(t) = self.tracking.as_mut() {
            t.push((token.clone(), packet.id));
        }
        Ok(packet)
    }

    fn seal_to(&mut self, card: &ContactCard, inner: &Inner, now: u64) -> Result<Packet> {
        let body = envelope::seal(&card.inbox_public_key()?, &inner.to_bytes())?;
        let packet = Packet::new(body, now, DEFAULT_TTL_SECS);
        if let Some(t) = self.tracking.as_mut() {
            t.push((card.token(), packet.id));
        }
        Ok(packet)
    }

    // ─────────────────────────── delivery ───────────────────────────

    /// Run `f` (which creates the packets of message `msg`) and remember
    /// those packets until each recipient confirms the message.
    fn tracked<T>(&mut self, msg: &str, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.tracking = Some(Vec::new());
        let result = f(self);
        let sent = self.tracking.take().unwrap_or_default();
        if result.is_ok() {
            let mut by_recipient: BTreeMap<Token, Vec<PacketId>> = BTreeMap::new();
            for (to, id) in sent {
                by_recipient.entry(to).or_default().push(id);
            }
            let me = self.my_token();
            for (to, packets) in by_recipient {
                if to != me {
                    self.outbox.push(Outgoing {
                        msg: msg.to_owned(),
                        to,
                        packets,
                    });
                }
            }
        }
        result
    }

    /// Packets of our messages that have not been confirmed yet. The router
    /// keeps these (and renews them before they expire) instead of
    /// dropping them after the usual lifetime.
    pub fn undelivered_packets(&self) -> HashSet<PacketId> {
        self.outbox
            .iter()
            .flat_map(|o| o.packets.iter().copied())
            .collect()
    }

    fn forget_outbox(&mut self, removed: &[RemovedMessage]) {
        // Ids are chosen by the sender: someone else's message with the
        // same id as one of ours must not stop ours from being delivered.
        let ids: HashSet<&str> = removed
            .iter()
            .filter(|r| r.mine)
            .map(|r| r.id.as_str())
            .collect();
        self.outbox.retain(|o| !ids.contains(o.msg.as_str()));
    }

    // ──────────────────────────── presence ────────────────────────────

    /// Change our status. Returns the announcements for our contacts.
    pub fn set_presence(&mut self, presence: MyPresence, now: u64) -> Vec<Packet> {
        self.settings.presence = presence;
        self.presence_packets(now)
    }

    /// Our status for every accepted contact. Call on start-up and then
    /// regularly (well within [`PRESENCE_TTL_SECS`]). While invisible we
    /// send nothing at all, exactly like a closed app: even an "offline"
    /// message would show that the app is running. Our dot goes grey on
    /// their side once the last status expires.
    pub fn presence_packets(&mut self, now: u64) -> Vec<Packet> {
        let presence = match self.settings.presence {
            MyPresence::Online => Presence::Online,
            MyPresence::Busy => Presence::Busy,
            MyPresence::Invisible => return Vec::new(),
        };
        let tokens: Vec<Token> = self
            .contacts
            .iter()
            .filter(|(_, c)| c.status == ContactStatus::Accepted)
            .map(|(t, _)| t.clone())
            .collect();
        tokens
            .iter()
            .filter_map(|t| {
                self.direct_packet_ttl(t, DirectBody::Presence(presence), now, PRESENCE_TTL_SECS)
                    .ok()
            })
            .collect()
    }

    // ──────────────────────────── restore ────────────────────────────

    /// Call once after loading a backup. The backup's encryption sessions
    /// are older than our contacts' copies, and continuing them could reuse
    /// message keys; so we start a fresh session with every contact and a
    /// fresh key for every group. Returns the packets that announce it.
    pub fn restore_reset(&mut self, now: u64) -> Vec<Packet> {
        for g in self.groups.values_mut() {
            g.outbound = None;
        }
        let tokens: Vec<Token> = self
            .contacts
            .iter()
            .filter(|(_, c)| matches!(c.status, ContactStatus::Accepted | ContactStatus::GroupOnly))
            .map(|(t, _)| t.clone())
            .collect();
        let mut packets = Vec::new();
        for token in tokens {
            let contact = self.contacts.get_mut(&token).expect("listed");
            let Ok(session) = self.identity.account.create_outbound_session(
                SessionConfig::version_1(),
                contact.card.identity_key(),
                contact.card.prekey(),
            ) else {
                continue;
            };
            // Old sessions stay for decrypting late messages, but we only
            // ever send on the new one (index 0).
            contact.sessions.insert(0, session);
            contact.sessions.truncate(MAX_SESSIONS_PER_CONTACT);
            if let Ok(p) = self.direct_packet(&token, DirectBody::SessionReset, now) {
                packets.push(p);
            }
        }
        // Anything waiting for keys from before the backup will not arrive,
        // and our unconfirmed packets from back then are gone with the old
        // device.
        self.pending.clear();
        self.outbox.clear();
        packets
    }

    fn push_message(&mut self, m: StoredMessage) {
        if m.from.is_none() {
            // Writing in a conversation means having read it.
            self.mark_read(&m.conversation, m.received_at);
        }
        self.messages
            .entry(m.conversation.key())
            .or_default()
            .push(m);
    }

    fn has_message(&self, conversation: &Conversation, id: &str) -> bool {
        self.buried.contains(&buried_key(conversation, id))
            || self
                .messages
                .get(&conversation.key())
                .is_some_and(|v| v.iter().any(|m| m.id == id))
    }

    /// Where a group message from `sender` is kept. Every member picks the
    /// ids of their own messages, so another member could send ours or
    /// someone else's id first to push the real message out: a message
    /// only counts as a copy when the same sender sent it, and a clash
    /// with someone else's message is kept under an id of its own.
    /// `None`: we already have it (or deleted it).
    fn group_local_id(
        &self,
        conversation: &Conversation,
        sender: &Token,
        id: &MessageId,
    ) -> Option<MessageId> {
        let list = self.messages.get(&conversation.key());
        let taken_by = |mid: &MessageId| {
            list.and_then(|v| v.iter().find(|m| m.id == hex(mid)))
                .map(|m| m.from.as_ref() == Some(sender))
        };
        let buried = |mid: &MessageId| self.buried.contains(&buried_key(conversation, &hex(mid)));
        match taken_by(id) {
            None if !buried(id) => return Some(*id),
            Some(true) => return None,
            None => return None,
            Some(false) => {}
        }
        let d = sha256(&[b"PipPop/group-message/v1", sender.as_str().as_bytes(), id]);
        let alt: MessageId = d[..16].try_into().expect("16 bytes");
        match taken_by(&alt) {
            None if !buried(&alt) => Some(alt),
            _ => None,
        }
    }

    pub fn send_text(
        &mut self,
        token: &Token,
        text: &str,
        now: u64,
    ) -> Result<(StoredMessage, Vec<Packet>)> {
        let text = validate_text(text)?;
        let id: MessageId = random_array()?;
        let conversation = Conversation::Direct(token.clone());
        let timer = self.timer(&conversation);
        let body = DirectBody::Text {
            id,
            sent_at: now,
            text: text.clone(),
            timer,
        };
        let packet = self.tracked(&hex(&id), |e| e.direct_packet(token, body, now))?;
        let msg = StoredMessage {
            id: hex(&id),
            conversation,
            from: None,
            sent_at: now,
            received_at: now,
            content: MessageContent::Text(text),
            status: MessageStatus::Sent,
            expires_at: expiry(now, timer),
        };
        self.push_message(msg.clone());
        Ok((msg, vec![packet]))
    }

    // ─────────────────────────── sending: files ───────────────────────────

    /// Send a file or photo to a contact or a group.
    #[allow(clippy::too_many_arguments)]
    pub fn send_attachment(
        &mut self,
        conversation: &Conversation,
        data: &[u8],
        mime: &str,
        name: &str,
        caption: &str,
        thumbnail: Option<Vec<u8>>,
        now: u64,
    ) -> Result<(StoredMessage, Vec<Packet>)> {
        self.send_file(
            conversation,
            data,
            mime,
            name,
            caption,
            thumbnail,
            false,
            now,
        )
    }

    /// Send a photo that the recipient may look at once. There is no
    /// caption and no preview; our own copy is not kept (the app does not
    /// store the file), so we cannot open it either.
    pub fn send_view_once(
        &mut self,
        conversation: &Conversation,
        data: &[u8],
        mime: &str,
        now: u64,
    ) -> Result<(StoredMessage, Vec<Packet>)> {
        if !mime.starts_with("image/") {
            return Err(Error::Image);
        }
        self.send_file(conversation, data, mime, "photo.jpg", "", None, true, now)
    }

    #[allow(clippy::too_many_arguments)]
    fn send_file(
        &mut self,
        conversation: &Conversation,
        data: &[u8],
        mime: &str,
        name: &str,
        caption: &str,
        thumbnail: Option<Vec<u8>>,
        view_once: bool,
        now: u64,
    ) -> Result<(StoredMessage, Vec<Packet>)> {
        let caption = if caption.is_empty() {
            String::new()
        } else {
            validate_text(caption)?
        };
        let (manifest, chunks) = attachment::encrypt(data, mime, name, thumbnail)?;
        let id: MessageId = random_array()?;
        let timer = self.timer(conversation);
        let msg = StoredMessage {
            id: hex(&id),
            conversation: conversation.clone(),
            from: None,
            sent_at: now,
            received_at: now,
            content: MessageContent::Attachment {
                attachment_id: hex(&manifest.id),
                mime: manifest.mime.clone(),
                name: manifest.name.clone(),
                size: manifest.size,
                caption: caption.clone(),
                thumbnail: manifest.thumbnail.clone(),
                complete: true,
                view_once,
                opened: false,
            },
            status: MessageStatus::Sent,
            expires_at: expiry_once(now, timer, view_once),
        };
        let packets = self.tracked(&hex(&id), |e| {
            e.attachment_packets(
                conversation,
                id,
                now,
                manifest,
                chunks,
                caption,
                timer,
                view_once,
            )
        })?;
        self.push_message(msg.clone());
        Ok((msg, packets))
    }

    #[allow(clippy::too_many_arguments)]
    fn attachment_packets(
        &mut self,
        conversation: &Conversation,
        id: MessageId,
        now: u64,
        manifest: attachment::AttachmentManifest,
        chunks: Vec<EncryptedChunk>,
        caption: String,
        timer: u32,
        view_once: bool,
    ) -> Result<Vec<Packet>> {
        let mut packets = Vec::new();
        match conversation {
            Conversation::Direct(token) => {
                let body = if view_once {
                    DirectBody::AttachmentOnce {
                        id,
                        sent_at: now,
                        manifest,
                        timer,
                    }
                } else {
                    DirectBody::Attachment {
                        id,
                        sent_at: now,
                        manifest,
                        caption,
                        timer,
                    }
                };
                packets.push(self.direct_packet(token, body, now)?);
                let card = self.contacts[token].card.clone();
                for c in chunks {
                    packets.push(self.seal_to(&card, &Inner::Chunk(c), now)?);
                }
            }
            Conversation::Group(gid) => {
                let gid = from_hex::<16>(gid)?;
                let body = if view_once {
                    GroupBody::AttachmentOnce {
                        id,
                        sent_at: now,
                        manifest,
                        timer,
                    }
                } else {
                    GroupBody::Attachment {
                        id,
                        sent_at: now,
                        manifest,
                        caption,
                        timer,
                    }
                };
                packets.extend(self.group_packets(&gid, body, now)?);
                let recipients = self.group_recipients(&gid)?;
                for c in chunks {
                    let inner = Inner::Chunk(c);
                    for card in &recipients {
                        packets.push(self.seal_to(card, &inner, now)?);
                    }
                }
            }
        }
        Ok(packets)
    }

    /// Strip metadata from a photo, downscale it and send it.
    #[cfg(feature = "media")]
    pub fn send_photo(
        &mut self,
        conversation: &Conversation,
        image_bytes: &[u8],
        caption: &str,
        now: u64,
    ) -> Result<(StoredMessage, Vec<Packet>)> {
        let photo = crate::media::prepare_photo(image_bytes)?;
        self.send_attachment(
            conversation,
            &photo.jpeg,
            "image/jpeg",
            "photo.jpg",
            caption,
            Some(photo.thumbnail),
            now,
        )
    }

    // ─────────────────────────── sending: groups ───────────────────────────

    /// Create a group with some of our accepted contacts. We become its admin.
    pub fn create_group(
        &mut self,
        name: &str,
        members: &[Token],
        now: u64,
    ) -> Result<(GroupInfo, Vec<Packet>)> {
        let name: String = name.trim().chars().take(MAX_GROUP_NAME_CHARS).collect();
        let mut cards = vec![self.identity.card().clone()];
        for t in members {
            let c = self.contacts.get(t).ok_or(Error::UnknownContact)?;
            if c.status != ContactStatus::Accepted {
                return Err(Error::UnknownContact);
            }
            if !cards.iter().any(|x| x.identity_key == c.card.identity_key) {
                cards.push(c.card.clone());
            }
        }
        let id = crate::protocol::group_id_for(&self.identity.card().signing_key, random_array()?);
        let state = self.sign_group_state(id, name, cards, 1)?;
        self.groups.insert(
            id,
            Group {
                state: state.clone(),
                outbound: None,
                inbound: HashMap::new(),
                inbound_order: Vec::new(),
                left: HashSet::new(),
            },
        );
        let packets = self.broadcast_group_state(&state, &[], now)?;
        Ok((self.group_info(&self.groups[&id]), packets))
    }

    fn sign_group_state(
        &self,
        id: GroupId,
        name: String,
        members: Vec<ContactCard>,
        revision: u64,
    ) -> Result<GroupState> {
        let mut state = GroupState {
            id,
            name,
            admin: self.identity.card().signing_key,
            members,
            revision,
            signature: Vec::new(),
        };
        state.signature = self
            .identity
            .account
            .sign(state.signed_bytes())
            .to_bytes()
            .to_vec();
        state.verify()?;
        Ok(state)
    }

    fn broadcast_group_state(
        &mut self,
        state: &GroupState,
        also: &[ContactCard],
        now: u64,
    ) -> Result<Vec<Packet>> {
        let me = self.my_identity_key();
        let mut packets = Vec::new();
        for card in state.members.iter().chain(also) {
            if card.identity_key == me {
                continue;
            }
            let token = self.upsert_contact(card.clone(), ContactStatus::GroupOnly, now);
            // A blocked (or otherwise unreachable) member must not stop the
            // others from learning about the change.
            if let Ok(p) = self.direct_packet(&token, DirectBody::GroupState(state.clone()), now) {
                packets.push(p);
            }
        }
        Ok(packets)
    }

    /// Admin only: add and/or remove members.
    pub fn update_group_members(
        &mut self,
        group_id: &str,
        add: &[Token],
        remove: &[Token],
        now: u64,
    ) -> Result<(GroupInfo, Vec<Packet>)> {
        let gid = from_hex::<16>(group_id)?;
        let group = self.groups.get(&gid).ok_or(Error::UnknownGroup)?;
        if group.state.admin != self.identity.card().signing_key {
            return Err(Error::NotGroupAdmin);
        }
        let mut members: Vec<ContactCard> = group
            .active_members()
            .filter(|m| !remove.contains(&m.token()) || m.identity_key == self.my_identity_key())
            .cloned()
            .collect();
        let removed: Vec<ContactCard> = group
            .state
            .members
            .iter()
            .filter(|m| !members.iter().any(|x| x.identity_key == m.identity_key))
            .cloned()
            .collect();
        for t in add {
            let c = self.contacts.get(t).ok_or(Error::UnknownContact)?;
            if c.status != ContactStatus::Accepted {
                return Err(Error::UnknownContact);
            }
            if !members
                .iter()
                .any(|m| m.identity_key == c.card.identity_key)
            {
                members.push(c.card.clone());
            }
        }
        let state = self.sign_group_state(
            gid,
            group.state.name.clone(),
            members,
            group.state.revision + 1,
        )?;
        let group = self.groups.get_mut(&gid).expect("checked");
        group.state = state.clone();
        group.left.clear();
        let packets = self.broadcast_group_state(&state, &removed, now)?;
        Ok((self.group_info(&self.groups[&gid]), packets))
    }

    /// Leave a group and forget it.
    pub fn leave_group(&mut self, group_id: &str, now: u64) -> Result<Vec<Packet>> {
        let gid = from_hex::<16>(group_id)?;
        let recipients = self.group_recipients(&gid)?;
        let mut packets = Vec::new();
        for card in recipients {
            let token = card.token();
            if let Ok(p) = self.direct_packet(&token, DirectBody::GroupLeave { group_id: gid }, now)
            {
                packets.push(p);
            }
        }
        self.groups.remove(&gid);
        self.meta.remove(&Conversation::Group(hex(&gid)).key());
        self.forget_unused_group_contacts();
        Ok(packets)
    }

    /// Contacts we only knew from groups we are no longer in.
    fn forget_unused_group_contacts(&mut self) {
        let unused: Vec<Token> = self
            .contacts
            .iter()
            .filter(|(_, c)| {
                c.status == ContactStatus::GroupOnly
                    && !self
                        .groups
                        .values()
                        .any(|g| g.state.is_member(&c.card.identity_key))
                    && self
                        .messages
                        .get(&Conversation::Direct(c.card.token()).key())
                        .is_none_or(|v| v.is_empty())
            })
            .map(|(t, _)| t.clone())
            .collect();
        for t in unused {
            let _ = self.remove_contact(&t);
        }
    }

    fn group_recipients(&self, gid: &GroupId) -> Result<Vec<ContactCard>> {
        let me = self.my_identity_key();
        let g = self.groups.get(gid).ok_or(Error::UnknownGroup)?;
        Ok(g.active_members()
            .filter(|m| m.identity_key != me)
            .cloned()
            .collect())
    }

    /// Make sure we have a fresh Megolm session for the group, distributing
    /// its key to every member over 1:1 channels when it is new.
    fn ensure_outbound(&mut self, gid: &GroupId, now: u64) -> Result<Vec<Packet>> {
        let group = self.groups.get(gid).ok_or(Error::UnknownGroup)?;
        let fingerprint = group.members_fingerprint();
        let fresh = group.outbound.as_ref().is_some_and(|o| {
            o.members_fingerprint == fingerprint
                && o.messages < GROUP_ROTATE_AFTER_MESSAGES
                && now.saturating_sub(o.created_at) < GROUP_ROTATE_AFTER_SECS
        });
        if fresh {
            return Ok(Vec::new());
        }
        let session = GroupSession::new(MegolmConfig::version_1());
        let key = Zeroizing::new(session.session_key().to_bytes());
        let mut packets = Vec::new();
        for card in self.group_recipients(gid)? {
            let token = self.upsert_contact(card, ContactStatus::GroupOnly, now);
            packets.push(self.direct_packet(
                &token,
                DirectBody::GroupKey {
                    group_id: *gid,
                    session_key: key.to_vec(),
                },
                now,
            )?);
        }
        self.groups.get_mut(gid).expect("checked").outbound = Some(OutboundGroup {
            session,
            created_at: now,
            messages: 0,
            members_fingerprint: fingerprint,
        });
        Ok(packets)
    }

    fn group_packets(&mut self, gid: &GroupId, body: GroupBody, now: u64) -> Result<Vec<Packet>> {
        let mut packets = self.ensure_outbound(gid, now)?;
        let me = self.my_identity_key();
        let recipients = self.group_recipients(gid)?;
        let group = self.groups.get_mut(gid).expect("ensured");
        let outbound = group.outbound.as_mut().expect("ensured");
        let plain = Zeroizing::new(
            postcard::to_stdvec(&GroupPayload {
                group_id: *gid,
                body,
            })
            .map_err(|_| Error::Encrypt)?,
        );
        let ciphertext = outbound.session.encrypt(plain.as_slice()).to_bytes();
        outbound.messages += 1;
        let inner = Inner::Group {
            sender: me,
            group_id: *gid,
            session_id: outbound.session.session_id(),
            ciphertext,
        };
        for card in &recipients {
            packets.push(self.seal_to(card, &inner, now)?);
        }
        Ok(packets)
    }

    pub fn send_group_text(
        &mut self,
        group_id: &str,
        text: &str,
        now: u64,
    ) -> Result<(StoredMessage, Vec<Packet>)> {
        let text = validate_text(text)?;
        let gid = from_hex::<16>(group_id)?;
        let id: MessageId = random_array()?;
        let conversation = Conversation::Group(group_id.to_owned());
        let timer = self.timer(&conversation);
        let body = GroupBody::Text {
            id,
            sent_at: now,
            text: text.clone(),
            timer,
        };
        let packets = self.tracked(&hex(&id), |e| e.group_packets(&gid, body, now))?;
        let msg = StoredMessage {
            id: hex(&id),
            conversation,
            from: None,
            sent_at: now,
            received_at: now,
            content: MessageContent::Text(text),
            status: MessageStatus::Sent,
            expires_at: expiry(now, timer),
        };
        self.push_message(msg.clone());
        Ok((msg, packets))
    }

    // ───────────────────────── disappearing messages ─────────────────────────

    /// Current disappearing-message timer of a conversation (0 = off).
    pub fn timer(&self, conversation: &Conversation) -> u32 {
        self.timers.get(&conversation.key()).copied().unwrap_or(0)
    }

    /// Set the disappearing-message timer for a conversation. Either side can
    /// change it; the other side(s) are told and follow the new setting.
    pub fn set_timer(
        &mut self,
        conversation: &Conversation,
        secs: u32,
        now: u64,
    ) -> Result<(StoredMessage, Vec<Packet>)> {
        let secs = secs.min(MAX_TIMER_SECS);
        let id: MessageId = random_array()?;
        let packets = match conversation {
            Conversation::Direct(token) => {
                vec![self.direct_packet(token, DirectBody::SetTimer { id, secs }, now)?]
            }
            Conversation::Group(gid) => {
                let gid = from_hex::<16>(gid)?;
                self.group_packets(&gid, GroupBody::SetTimer { id, secs }, now)?
            }
        };
        let msg = self.apply_timer(conversation.clone(), None, id, secs, now);
        Ok((msg, packets))
    }

    fn apply_timer(
        &mut self,
        conversation: Conversation,
        from: Option<Token>,
        id: MessageId,
        secs: u32,
        now: u64,
    ) -> StoredMessage {
        let secs = secs.min(MAX_TIMER_SECS);
        if secs == 0 {
            self.timers.remove(&conversation.key());
        } else {
            self.timers.insert(conversation.key(), secs);
        }
        let status = if from.is_none() {
            MessageStatus::Sent
        } else {
            MessageStatus::Received
        };
        let msg = StoredMessage {
            id: hex(&id),
            conversation,
            from,
            sent_at: now,
            received_at: now,
            content: MessageContent::TimerChanged { secs },
            status,
            expires_at: None,
        };
        self.push_message(msg.clone());
        msg
    }

    /// Remove every message whose timer has run out. Call this regularly
    /// (e.g. every few seconds) and delete the returned attachments' files.
    pub fn purge_expired(&mut self, now: u64) -> Vec<RemovedMessage> {
        let mut removed = Vec::new();
        for list in self.messages.values_mut() {
            list.retain(|m| {
                let keep = m.expires_at.is_none_or(|t| t > now);
                if !keep {
                    removed.push(removed_of(m));
                }
                keep
            });
        }
        self.messages.retain(|_, v| !v.is_empty());
        // Contact requests nobody answered.
        let stale: Vec<Token> = self
            .contacts
            .iter()
            .filter(|(_, c)| {
                c.status == ContactStatus::Request && c.added_at + REQUEST_TTL_SECS <= now
            })
            .map(|(t, _)| t.clone())
            .collect();
        for t in stale {
            removed.extend(self.drop_request(&t));
        }
        self.forget_assemblies(&removed);
        self.forget_outbox(&removed);
        self.bury(&removed);
        removed
    }

    /// Forget a contact request and what they sent.
    fn drop_request(&mut self, token: &Token) -> Vec<RemovedMessage> {
        let removed: Vec<RemovedMessage> = self
            .messages(&Conversation::Direct(token.clone()))
            .iter()
            .map(removed_of)
            .collect();
        let _ = self.remove_contact(token);
        removed
    }

    /// Open a received view-once photo. It counts as opened from this
    /// moment on (the caller reads the file once and then deletes it); in a
    /// one-to-one chat the sender is told. Returns the attachment id.
    pub fn open_view_once(
        &mut self,
        conversation: &Conversation,
        id: &str,
        now: u64,
    ) -> Result<(String, Vec<Packet>)> {
        let m = self
            .messages
            .get_mut(&conversation.key())
            .and_then(|l| l.iter_mut().find(|m| m.id == id))
            .ok_or(Error::Malformed)?;
        let MessageContent::Attachment {
            attachment_id,
            view_once: true,
            opened,
            complete: true,
            thumbnail,
            ..
        } = &mut m.content
        else {
            return Err(Error::Malformed);
        };
        if *opened || m.from.is_none() {
            return Err(Error::Malformed);
        }
        *opened = true;
        *thumbnail = None;
        let attachment_id = attachment_id.clone();
        let mut packets = Vec::new();
        if let Conversation::Direct(token) = conversation
            && let Ok(mid) = from_hex::<16>(id)
            && let Ok(p) = self.direct_packet(token, DirectBody::Viewed { ids: vec![mid] }, now)
        {
            packets.push(p);
        }
        Ok((attachment_id, packets))
    }

    /// True when the file belongs to a view-once photo: it is never shown
    /// as a normal picture, saved or put into a backup.
    pub fn is_view_once_file(&self, attachment_id: &str) -> bool {
        self.messages.values().flatten().any(|m| {
            matches!(&m.content, MessageContent::Attachment { attachment_id: a, view_once: true, .. } if a == attachment_id)
        })
    }

    /// Delete one message from this device.
    pub fn delete_message(
        &mut self,
        conversation: &Conversation,
        id: &str,
    ) -> Option<RemovedMessage> {
        let list = self.messages.get_mut(&conversation.key())?;
        let pos = list.iter().position(|m| m.id == id)?;
        let m = list.remove(pos);
        let r = removed_of(&m);
        self.forget_assemblies(std::slice::from_ref(&r));
        self.forget_outbox(std::slice::from_ref(&r));
        self.bury(std::slice::from_ref(&r));
        Some(r)
    }

    /// Delete a whole conversation history from this device.
    pub fn clear_conversation(&mut self, conversation: &Conversation) -> Vec<RemovedMessage> {
        let removed: Vec<RemovedMessage> = self
            .messages
            .remove(&conversation.key())
            .unwrap_or_default()
            .iter()
            .map(removed_of)
            .collect();
        self.forget_assemblies(&removed);
        self.forget_outbox(&removed);
        self.bury(&removed);
        removed
    }

    fn forget_assemblies(&mut self, removed: &[RemovedMessage]) {
        let ids: HashSet<(String, &str)> = removed
            .iter()
            .map(|r| (r.conversation.key(), r.id.as_str()))
            .collect();
        self.assemblies
            .retain(|_, a| !ids.contains(&(a.conversation.key(), a.message_id.as_str())));
    }

    /// An attachment id (chosen by its sender) already used by a stored
    /// message or a download in progress. Files are kept under this id, so a
    /// second message with it could replace, hide or delete the first one's
    /// file.
    fn attachment_id_in_use(&self, id: &[u8; 16]) -> bool {
        let id_hex = hex(id);
        self.assemblies.contains_key(id)
            || self.messages.values().flatten().any(|m| {
                matches!(&m.content, MessageContent::Attachment { attachment_id, .. } if *attachment_id == id_hex)
            })
    }

    // ──────────────────────────── tor / summaries ────────────────────────────

    /// Publish our onion address on our card and tell our contacts.
    pub fn set_onion(&mut self, onion: Option<String>, now: u64) -> Result<Vec<Packet>> {
        if self.identity.onion() == onion.as_deref() {
            return Ok(Vec::new());
        }
        self.identity.set_onion(onion)?;
        let card = self.identity.card().clone();
        let targets: Vec<Token> = self
            .contacts
            .iter()
            .filter(|(_, c)| matches!(c.status, ContactStatus::Accepted | ContactStatus::GroupOnly))
            .map(|(t, _)| t.clone())
            .collect();
        let mut packets = Vec::new();
        for t in targets {
            if let Ok(p) = self.direct_packet(&t, DirectBody::CardUpdate(card.clone()), now) {
                packets.push(p);
            }
        }
        Ok(packets)
    }

    pub fn my_onion(&self) -> Option<&str> {
        self.identity.onion()
    }

    /// Contacts we may connect to over Tor (accepted contacts and fellow
    /// group members).
    pub fn reachable_onions(&self) -> Vec<(Token, String)> {
        self.contacts
            .iter()
            .filter(|(_, c)| matches!(c.status, ContactStatus::Accepted | ContactStatus::GroupOnly))
            .filter_map(|(t, c)| c.card.onion.clone().map(|o| (t.clone(), o)))
            .collect()
    }

    /// Conversations for the sidebar, most recent first.
    pub fn conversations(&self) -> Vec<ConversationSummary> {
        let mut out: Vec<ConversationSummary> = Vec::new();
        for (t, c) in &self.contacts {
            if c.status == ContactStatus::Blocked {
                continue;
            }
            let conversation = Conversation::Direct(t.clone());
            let last = self.messages(&conversation).last().cloned();
            if c.status == ContactStatus::GroupOnly && last.is_none() {
                continue;
            }
            let (archived, muted, unread) = self.meta_summary(&conversation);
            out.push(ConversationSummary {
                title: if c.nickname.is_empty() {
                    t.to_string()
                } else {
                    c.nickname.clone()
                },
                timer: self.timer(&conversation),
                last,
                conversation,
                archived,
                muted,
                unread,
            });
        }
        for g in self.groups.values() {
            let conversation = Conversation::Group(hex(&g.state.id));
            let (archived, muted, unread) = self.meta_summary(&conversation);
            out.push(ConversationSummary {
                title: g.state.name.clone(),
                timer: self.timer(&conversation),
                last: self.messages(&conversation).last().cloned(),
                conversation,
                archived,
                muted,
                unread,
            });
        }
        out.sort_by_key(|c| std::cmp::Reverse(c.last.as_ref().map(|m| m.received_at).unwrap_or(0)));
        out
    }

    fn meta_summary(&self, conversation: &Conversation) -> (bool, bool, u32) {
        let m = self
            .meta
            .get(&conversation.key())
            .cloned()
            .unwrap_or_default();
        let new = self
            .messages(conversation)
            .iter()
            .filter(|x| {
                x.from.is_some()
                    && x.received_at > m.read_at
                    && !matches!(x.content, MessageContent::TimerChanged { .. })
            })
            .count() as u32;
        let unread = if m.marked_unread { new.max(1) } else { new };
        (m.archived, m.muted, unread)
    }

    fn meta_mut(&mut self, conversation: &Conversation) -> &mut ConvMeta {
        self.meta.entry(conversation.key()).or_default()
    }

    /// Archive or bring back a conversation.
    pub fn set_archived(&mut self, conversation: &Conversation, on: bool) {
        self.meta_mut(conversation).archived = on;
        self.tidy_meta(conversation);
    }

    /// Turn notifications for a conversation off or on.
    pub fn set_muted(&mut self, conversation: &Conversation, on: bool) {
        self.meta_mut(conversation).muted = on;
        self.tidy_meta(conversation);
    }

    /// "Mark as unread".
    pub fn mark_unread(&mut self, conversation: &Conversation) {
        self.meta_mut(conversation).marked_unread = true;
    }

    /// The conversation was opened (or we wrote in it): everything up to
    /// `now` counts as read.
    pub fn mark_read(&mut self, conversation: &Conversation, now: u64) {
        let m = self.meta_mut(conversation);
        m.marked_unread = false;
        m.read_at = m.read_at.max(now);
    }

    /// No notifications for this conversation: archived or muted.
    pub fn is_quiet(&self, conversation: &Conversation) -> bool {
        self.meta
            .get(&conversation.key())
            .is_some_and(|m| m.archived || m.muted)
    }

    fn tidy_meta(&mut self, conversation: &Conversation) {
        if self.meta.get(&conversation.key()) == Some(&ConvMeta::default()) {
            self.meta.remove(&conversation.key());
        }
    }

    // ────────────────────────────── receiving ──────────────────────────────

    /// Offer a packet from the mesh. Returns `None` when it is not for us
    /// (the normal case for packets we are only relaying).
    pub fn receive(&mut self, packet: &Packet, now: u64) -> Option<Outcome> {
        let plain = Zeroizing::new(envelope::open(self.identity.inbox_secret(), &packet.body)?);
        let mut out = Outcome::default();
        // A renewed copy of a message we already have: our receipt must have
        // been lost, so confirm it again (the message itself cannot be
        // decrypted twice).
        // Only once: anyone can re-wrap an old body, and a receipt for each
        // copy would show who the recipient is.
        if let Some((token, id)) = self.acks.remove(&packet.id) {
            self.ack_order.retain(|p| *p != packet.id);
            self.receipt_to(&token, id, true, now, &mut out);
            return Some(out);
        }
        let inner = Inner::from_bytes(&plain).ok()?;
        self.current_packet = Some(packet.id);
        if let Handled::Defer = self.handle_inner(&inner, now, &mut out) {
            self.defer(Pending::Inner { inner, at: now });
        }
        self.current_packet = None;
        self.retry_pending(now, &mut out);
        Some(out)
    }

    fn defer(&mut self, p: Pending) {
        // Anyone can send packets for a group we do not know, and a stranger
        // with a session can send group payloads: those get small quotas of
        // their own, so they cannot push out other deferred messages.
        match &p {
            Pending::Inner {
                inner: Inner::Group { group_id, .. },
                ..
            } if !self.groups.contains_key(group_id) => {
                let unknown = self
                    .pending
                    .iter()
                    .filter(|q| matches!(q, Pending::Inner { inner: Inner::Group { group_id: g, .. }, .. } if !self.groups.contains_key(g)))
                    .count();
                if unknown >= MAX_PENDING_UNKNOWN_GROUP {
                    return;
                }
            }
            Pending::Payload { from, .. } => {
                let theirs = self
                    .pending
                    .iter()
                    .filter(|q| matches!(q, Pending::Payload { from: f, .. } if f == from))
                    .count();
                if theirs >= MAX_PENDING_PER_SENDER {
                    return;
                }
            }
            _ => {}
        }
        if self.pending.len() >= MAX_PENDING {
            self.pending.remove(0);
        }
        self.pending.push(p);
    }

    fn retry_pending(&mut self, now: u64, out: &mut Outcome) {
        self.pending.retain(|p| p.at() + MAX_TTL_SECS > now);
        loop {
            let mut progress = false;
            for p in std::mem::take(&mut self.pending) {
                let handled = match &p {
                    Pending::Inner { inner, .. } => self.handle_inner(inner, now, out),
                    Pending::Payload { from, body, .. } => {
                        self.handle_direct_body(*from, body.clone(), now, out)
                    }
                };
                match handled {
                    Handled::Done => progress = true,
                    Handled::Defer => self.pending.push(p),
                }
            }
            if !progress || self.pending.is_empty() {
                break;
            }
        }
    }

    fn handle_inner(&mut self, inner: &Inner, now: u64, out: &mut Outcome) -> Handled {
        match inner {
            Inner::Direct {
                sender,
                message_type,
                ciphertext,
            } => {
                let Ok(message) = OlmMessage::from_parts(*message_type as usize, ciphertext) else {
                    return Handled::Done;
                };
                match self.olm_decrypt(*sender, &message, now, out) {
                    Decrypted::Payload(body) => {
                        if let Handled::Defer =
                            self.handle_direct_body(*sender, body.clone(), now, out)
                        {
                            self.defer(Pending::Payload {
                                from: *sender,
                                body,
                                at: now,
                            });
                        }
                        Handled::Done
                    }
                    Decrypted::NotYet => Handled::Defer,
                    Decrypted::Drop => Handled::Done,
                }
            }
            Inner::Group {
                sender,
                group_id,
                session_id,
                ciphertext,
            } => self.handle_group(*sender, group_id, session_id, ciphertext, now, out),
            Inner::Chunk(chunk) => {
                self.handle_chunk(chunk.clone(), out);
                Handled::Done
            }
        }
    }

    fn olm_decrypt(
        &mut self,
        sender: [u8; 32],
        message: &OlmMessage,
        now: u64,
        out: &mut Outcome,
    ) -> Decrypted {
        let sender_key = Curve25519PublicKey::from_bytes(sender);
        if let Some(token) = self.by_identity_key.get(&sender).cloned() {
            let contact = self.contacts.get_mut(&token).expect("index in sync");
            if contact.status == ContactStatus::Blocked {
                return Decrypted::Drop;
            }
            let mut plaintext = None;
            for i in 0..contact.sessions.len() {
                if let Ok(p) = contact.sessions[i].decrypt(message) {
                    let s = contact.sessions.remove(i);
                    contact.sessions.insert(0, s);
                    plaintext = Some(p);
                    break;
                }
            }
            if plaintext.is_none()
                && let OlmMessage::PreKey(pre) = message
            {
                // A first message whose session we already opened once: a
                // recording played back. Never open it again.
                if self.used_prekeys.contains(&prekey_key(pre)) {
                    return Decrypted::Drop;
                }
            }
            if plaintext.is_none()
                && matches!(message, OlmMessage::PreKey(_))
                && !self.take_session_budget(sender, false, now)
            {
                return Decrypted::Drop;
            }
            let contact = self.contacts.get_mut(&token).expect("index in sync");
            if plaintext.is_none()
                && let OlmMessage::PreKey(pre) = message
                && let Ok(r) = self.identity.account.create_inbound_session(
                    SessionConfig::version_1(),
                    sender_key,
                    pre,
                )
            {
                contact.sessions.insert(0, r.session);
                contact.sessions.truncate(MAX_SESSIONS_PER_CONTACT);
                self.used_prekeys.insert(prekey_key(pre));
                plaintext = Some(r.plaintext);
            }
            let Some(plaintext) = plaintext.map(Zeroizing::new) else {
                return Decrypted::NotYet;
            };
            let Ok(payload) = postcard::from_bytes::<DirectPayload>(&plaintext) else {
                return Decrypted::Drop;
            };
            contact.confirmed = true;
            if let Some(card) = payload.intro
                && card.same_keys(&contact.card)
                && card != contact.card
                // Never back to an older card without the identity-key
                // signature.
                && (card.is_bound() || !contact.card.is_bound())
                && now >= contact.card_changed_at + CARD_CHANGE_INTERVAL_SECS
                && card.verify().is_ok()
            {
                contact.card = card;
                contact.card_changed_at = now;
                out.events.push(Event::ContactUpdated { token });
            }
            Decrypted::Payload(payload.body)
        } else {
            // A stranger (or a fellow group member) writing for the first time.
            // Until we answer, every message from them is a first (pre-key)
            // message; anything else from an unknown key can never be opened.
            let OlmMessage::PreKey(pre) = message else {
                return Decrypted::Drop;
            };
            // A request that was pushed out by newer ones may come back once
            // with its own first message.
            let returning = self.evicted_requests.remove(&sender);
            if self.used_prekeys.contains(&prekey_key(pre)) && !returning {
                return Decrypted::Drop;
            }
            if !self.take_session_budget(sender, true, now) {
                return Decrypted::Drop;
            }
            let Ok(r) = self.identity.account.create_inbound_session(
                SessionConfig::version_1(),
                sender_key,
                pre,
            ) else {
                return Decrypted::Drop;
            };
            let plaintext = Zeroizing::new(r.plaintext);
            let Ok(payload) = postcard::from_bytes::<DirectPayload>(&plaintext) else {
                return Decrypted::Drop;
            };
            let Some(card) = payload
                .intro
                .filter(|c| c.identity_key == sender && c.is_bound() && c.verify().is_ok())
            else {
                return Decrypted::Drop;
            };
            let in_a_group = self.groups.values().any(|g| g.state.is_member(&sender));
            // A signed invitation into a group we are listed in is surfaced as
            // a group event, not as a separate contact request.
            let me = self.my_identity_key();
            let is_invite = matches!(&payload.body, DirectBody::GroupState(s)
                if s.admin == card.signing_key && s.is_member(&me) && s.verify().is_ok());
            let status = if in_a_group || is_invite {
                ContactStatus::GroupOnly
            } else {
                ContactStatus::Request
            };
            self.used_prekeys.insert(prekey_key(pre));
            if status == ContactStatus::Request {
                self.make_room_for_request();
            }
            let token = self.upsert_contact(card, status, now);
            let contact = self.contacts.get_mut(&token).expect("inserted");
            contact.sessions.insert(0, r.session);
            contact.confirmed = true;
            if status == ContactStatus::Request {
                out.events.push(Event::ContactRequest { token });
            }
            Decrypted::Payload(payload.body)
        }
    }

    /// May `sender` open one more session with us today? Counts it if so.
    fn take_session_budget(&mut self, sender: [u8; 32], stranger: bool, now: u64) -> bool {
        let day = now / 86_400;
        if stranger {
            if self.stranger_budget.0 != day {
                self.stranger_budget = (day, 0);
            }
            if self.stranger_budget.1 >= MAX_NEW_STRANGER_SESSIONS_PER_DAY {
                return false;
            }
        }
        if self.session_budget.len() > 10_000 {
            self.session_budget.retain(|_, (d, _)| *d == day);
        }
        let entry = self.session_budget.entry(sender).or_insert((day, 0));
        if entry.0 != day {
            *entry = (day, 0);
        }
        if entry.1 >= MAX_NEW_SESSIONS_PER_CONTACT_PER_DAY {
            return false;
        }
        entry.1 += 1;
        if stranger {
            self.stranger_budget.1 += 1;
        }
        true
    }

    /// Keep at most [`MAX_REQUESTS`] contact requests: the oldest goes.
    fn make_room_for_request(&mut self) {
        let mut requests: Vec<(u64, Token)> = self
            .contacts
            .iter()
            .filter(|(_, c)| c.status == ContactStatus::Request)
            .map(|(t, c)| (c.added_at, t.clone()))
            .collect();
        if requests.len() < MAX_REQUESTS {
            return;
        }
        requests.sort();
        for (_, t) in requests.iter().take(requests.len() + 1 - MAX_REQUESTS) {
            if let Some(c) = self.contacts.get(t) {
                if self.evicted_requests.len() >= MAX_REQUESTS * 20 {
                    self.evicted_requests.clear();
                }
                self.evicted_requests.insert(c.card.identity_key);
            }
            let removed = self.drop_request(t);
            self.bury(&removed);
        }
    }

    /// Someone we have not accepted already sent us this many messages.
    fn stranger_quota_used(&self, token: &Token) -> bool {
        let accepted = self
            .contacts
            .get(token)
            .is_some_and(|c| c.status == ContactStatus::Accepted);
        !accepted
            && self
                .messages(&Conversation::Direct(token.clone()))
                .iter()
                .filter(|m| m.from.as_ref() == Some(token))
                .count()
                >= MAX_STRANGER_MESSAGES
    }

    /// A group member we never accepted writes to us directly: show it as a
    /// contact request.
    fn mark_direct_request(&mut self, token: &Token, out: &mut Outcome) {
        if let Some(c) = self.contacts.get_mut(token)
            && c.status == ContactStatus::GroupOnly
            && !c.direct_request
        {
            c.direct_request = true;
            out.events.push(Event::ContactRequest {
                token: token.clone(),
            });
        }
    }

    fn token_of(&self, identity_key: &[u8; 32]) -> Option<Token> {
        self.by_identity_key.get(identity_key).cloned()
    }

    fn handle_direct_body(
        &mut self,
        from: [u8; 32],
        body: DirectBody,
        now: u64,
        out: &mut Outcome,
    ) -> Handled {
        let Some(token) = self.token_of(&from) else {
            return Handled::Done;
        };
        let conversation = Conversation::Direct(token.clone());
        match body {
            DirectBody::Text {
                id,
                sent_at,
                text,
                timer,
            } => {
                if self.has_message(&conversation, &hex(&id))
                    || text.chars().count() > MAX_TEXT_CHARS
                    || self.stranger_quota_used(&token)
                {
                    return Handled::Done;
                }
                self.mark_direct_request(&token, out);
                let msg = StoredMessage {
                    id: hex(&id),
                    conversation,
                    from: Some(token.clone()),
                    sent_at,
                    received_at: now,
                    content: MessageContent::Text(text),
                    status: MessageStatus::Received,
                    expires_at: expiry(now, timer),
                };
                self.push_message(msg.clone());
                out.events.push(Event::Message(msg));
                self.send_receipt(&token, id, now, out);
            }
            DirectBody::Attachment {
                id,
                sent_at,
                manifest,
                caption,
                timer,
            } => {
                if self.has_message(&conversation, &hex(&id)) || self.stranger_quota_used(&token) {
                    return Handled::Done;
                }
                self.mark_direct_request(&token, out);
                self.receive_attachment(
                    conversation,
                    Some(token.clone()),
                    id,
                    sent_at,
                    manifest,
                    caption,
                    timer,
                    false,
                    now,
                    out,
                );
                self.send_receipt(&token, id, now, out);
            }
            DirectBody::AttachmentOnce {
                id,
                sent_at,
                manifest,
                timer,
            } => {
                if self.has_message(&conversation, &hex(&id)) || self.stranger_quota_used(&token) {
                    return Handled::Done;
                }
                self.mark_direct_request(&token, out);
                self.receive_attachment(
                    conversation,
                    Some(token.clone()),
                    id,
                    sent_at,
                    manifest,
                    String::new(),
                    timer,
                    true,
                    now,
                    out,
                );
                self.send_receipt(&token, id, now, out);
            }
            DirectBody::Viewed { ids } => {
                let ids: HashSet<String> = ids.iter().take(256).map(|i| hex(i)).collect();
                let mut opened_now = Vec::new();
                if let Some(list) = self.messages.get_mut(&conversation.key()) {
                    for m in list
                        .iter_mut()
                        .filter(|m| m.from.is_none() && ids.contains(&m.id))
                    {
                        if let MessageContent::Attachment {
                            view_once: true,
                            opened,
                            ..
                        } = &mut m.content
                            && !*opened
                        {
                            *opened = true;
                            opened_now.push(m.id.clone());
                        }
                    }
                }
                if !opened_now.is_empty() {
                    out.events.push(Event::Viewed {
                        conversation,
                        ids: opened_now,
                    });
                }
            }
            DirectBody::SetTimer { id, secs } => {
                if !self.has_message(&conversation, &hex(&id)) && !self.stranger_quota_used(&token)
                {
                    let msg = self.apply_timer(conversation, Some(token), id, secs, now);
                    out.events.push(Event::Message(msg));
                }
            }
            DirectBody::CardUpdate(card) => {
                if let Some(c) = self.contacts.get_mut(&token)
                    && card.same_keys(&c.card)
                    && card != c.card
                    && now >= c.card_changed_at + CARD_CHANGE_INTERVAL_SECS
                    && card.verify().is_ok()
                {
                    c.card = card;
                    c.card_changed_at = now;
                    out.events.push(Event::ContactUpdated { token });
                }
            }
            DirectBody::Receipt { ids } => {
                let ids: HashSet<String> = ids.iter().map(|i| hex(i)).collect();
                // They have it: stop carrying those packets for them.
                self.outbox
                    .retain(|o| !(o.to == token && ids.contains(&o.msg)));
                self.confirm_group_messages(&token, &ids, out);
                let mut confirmed = Vec::new();
                if let Some(list) = self.messages.get_mut(&conversation.key()) {
                    for m in list
                        .iter_mut()
                        .filter(|m| m.from.is_none() && ids.contains(&m.id))
                    {
                        if m.status != MessageStatus::Delivered {
                            m.status = MessageStatus::Delivered;
                            confirmed.push(m.id.clone());
                        }
                    }
                }
                if !confirmed.is_empty() {
                    out.events.push(Event::Delivered {
                        conversation,
                        ids: confirmed,
                    });
                }
            }
            DirectBody::GroupState(state) => self.handle_group_state(from, state, now, out),
            DirectBody::GroupKey {
                group_id,
                session_key,
            } => {
                let Some(group) = self.groups.get_mut(&group_id) else {
                    return Handled::Defer;
                };
                if !group.state.is_member(&from) || group.left.contains(&from) {
                    return Handled::Done;
                }
                let Ok(key) = SessionKey::from_bytes(&session_key) else {
                    return Handled::Done;
                };
                let inbound = InboundGroupSession::new(&key, MegolmConfig::version_1());
                let prefix = format!("{}:", hex(&from));
                let name = format!("{prefix}{}", inbound.session_id());
                if !group.inbound.contains_key(&name) {
                    // Keep only the newest few keys of each member.
                    let mut theirs: Vec<String> = group
                        .inbound
                        .keys()
                        .filter(|k| k.starts_with(&prefix))
                        .cloned()
                        .collect();
                    while theirs.len() >= MAX_INBOUND_SESSIONS_PER_MEMBER {
                        let k = group.inbound_order.iter().position(|o| theirs.contains(o));
                        let old = match k {
                            Some(i) => group.inbound_order.remove(i),
                            None => theirs[0].clone(),
                        };
                        group.inbound.remove(&old);
                        theirs.retain(|t| *t != old);
                    }
                    group.inbound_order.push(name.clone());
                    group.inbound.insert(name, inbound);
                }
            }
            DirectBody::GroupLeave { group_id } => {
                let Some(group) = self.groups.get_mut(&group_id) else {
                    return Handled::Done;
                };
                if group.state.is_member(&from) && group.left.insert(from) {
                    let gid_hex = hex(&group_id);
                    out.events.push(Event::MemberLeft {
                        group_id: gid_hex.clone(),
                        token: token.clone(),
                    });
                    if group.state.admin == self.identity.card().signing_key
                        && let Ok((info, packets)) =
                            self.update_group_members(&gid_hex, &[], &[token], now)
                    {
                        out.outgoing.extend(packets);
                        out.events.push(Event::GroupUpdated(info));
                    }
                }
            }
            DirectBody::SessionReset => {
                // The Olm side is already done: this message arrived on their
                // new session, which is now first in our list. Our group keys
                // were shared with their old installation, so rotate them; the
                // next group message brings a fresh key they can read.
                for group in self.groups.values_mut() {
                    if group.state.is_member(&from) {
                        group.outbound = None;
                    }
                }
            }
            DirectBody::Presence(presence) => {
                let Some(contact) = self.contacts.get_mut(&token) else {
                    return Handled::Done;
                };
                // Only people we accepted get to show a status.
                if contact.status != ContactStatus::Accepted {
                    return Handled::Done;
                }
                // The first status we hear from them since start-up (or
                // since one of us accepted the other): answer at once
                // instead of at our next round, so both dots light up
                // together. Each side answers at most once, so it stops.
                let answer = contact.presence.is_none();
                let before = contact
                    .presence
                    .filter(|(_, until)| now < *until)
                    .map(|(p, _)| p);
                contact.presence = Some((presence, now + PRESENCE_TTL_SECS));
                if before != Some(presence) {
                    out.events.push(Event::PresenceChanged {
                        token: token.clone(),
                        presence,
                    });
                }
                if answer && self.settings.presence != MyPresence::Invisible {
                    let mine = match self.settings.presence {
                        MyPresence::Busy => Presence::Busy,
                        _ => Presence::Online,
                    };
                    if let Ok(p) = self.direct_packet_ttl(
                        &token,
                        DirectBody::Presence(mine),
                        now,
                        PRESENCE_TTL_SECS,
                    ) {
                        out.outgoing.push(p);
                    }
                }
            }
        }
        Handled::Done
    }

    /// Our group messages whose every recipient has now confirmed them.
    fn confirm_group_messages(&mut self, from: &Token, ids: &HashSet<String>, out: &mut Outcome) {
        let waiting: HashSet<&str> = self.outbox.iter().map(|o| o.msg.as_str()).collect();
        // Only a member of the group can confirm one of its messages.
        let member_of: HashSet<String> = self
            .groups
            .iter()
            .filter(|(_, g)| g.state.members.iter().any(|c| &c.token() == from))
            .map(|(gid, _)| hex(gid))
            .collect();
        for list in self.messages.values_mut() {
            let mut confirmed = Vec::new();
            for m in list.iter_mut().filter(|m| {
                m.from.is_none()
                    && matches!(&m.conversation, Conversation::Group(g) if member_of.contains(g))
                    && ids.contains(&m.id)
                    && !waiting.contains(m.id.as_str())
                    && m.status == MessageStatus::Sent
            }) {
                m.status = MessageStatus::Delivered;
                confirmed.push(m.id.clone());
            }
            if let (false, Some(first)) = (confirmed.is_empty(), list.first()) {
                out.events.push(Event::Delivered {
                    conversation: first.conversation.clone(),
                    ids: confirmed,
                });
            }
        }
    }

    fn send_receipt(&mut self, token: &Token, id: MessageId, now: u64, out: &mut Outcome) {
        self.receipt_to(token, id, false, now, out);
    }

    /// Group members we have not accepted as contacts still confirm group
    /// messages to their sender, so the sender can stop carrying them.
    fn group_receipt(&mut self, token: &Token, id: MessageId, now: u64, out: &mut Outcome) {
        self.receipt_to(token, id, true, now, out);
    }

    fn receipt_to(
        &mut self,
        token: &Token,
        id: MessageId,
        group: bool,
        now: u64,
        out: &mut Outcome,
    ) {
        let allowed = self.contacts.get(token).is_some_and(|c| {
            c.status == ContactStatus::Accepted || (group && c.status == ContactStatus::GroupOnly)
        });
        if self.settings.send_receipts
            && self.settings.presence != MyPresence::Invisible
            && allowed
            && let Ok(p) = self.direct_packet(token, DirectBody::Receipt { ids: vec![id] }, now)
        {
            out.outgoing.push(p);
            if let Some(packet) = self.current_packet
                && self.acks.insert(packet, (token.clone(), id)).is_none()
            {
                self.ack_order.push_back(packet);
                while self.ack_order.len() > MAX_ACKS {
                    if let Some(old) = self.ack_order.pop_front() {
                        self.acks.remove(&old);
                    }
                }
            }
        }
    }

    fn handle_group_state(
        &mut self,
        from: [u8; 32],
        state: GroupState,
        now: u64,
        out: &mut Outcome,
    ) {
        let Some(from_card) = self.token_of(&from).map(|t| self.contacts[&t].card.clone()) else {
            return;
        };
        // Only the admin distributes membership, and the state must verify.
        if from_card.signing_key != state.admin || state.verify().is_err() {
            return;
        }
        let gid = state.id;
        let me = self.my_identity_key();
        if let Some(existing) = self.groups.get(&gid)
            && (existing.state.admin != state.admin || state.revision <= existing.state.revision)
        {
            return;
        }
        // A group we do not know yet must carry an id its admin made: no
        // other member can then pass off a group of their own as this one.
        if !self.groups.contains_key(&gid) && !state.id_belongs_to_admin() {
            return;
        }
        // A member card that claims a known identity key under another
        // token (or ours) is forged: the whole state is refused.
        let my_token = self.my_token();
        if state.members.iter().any(|c| {
            (c.identity_key == me && c.token() != my_token)
                || self
                    .by_identity_key
                    .get(&c.identity_key)
                    .is_some_and(|t| *t != c.token())
        }) {
            return;
        }
        // People we do not know yet come in with a card their identity key
        // signed too (version 3): an older card could name anyone's key.
        if state.members.iter().any(|c| {
            c.identity_key != me && !self.contacts.contains_key(&c.token()) && !c.is_bound()
        }) {
            return;
        }
        // Limits on what group states can make us store.
        if !self.groups.contains_key(&gid) && self.groups.len() >= MAX_GROUPS {
            return;
        }
        let group_only = self
            .contacts
            .values()
            .filter(|c| c.status == ContactStatus::GroupOnly)
            .count();
        let new_cards = state
            .members
            .iter()
            .filter(|c| c.identity_key != me && !self.contacts.contains_key(&c.token()))
            .count();
        if group_only + new_cards > MAX_GROUP_ONLY_CONTACTS {
            return;
        }
        if !state.is_member(&me) {
            self.group_invites.remove(&gid);
            if self.groups.remove(&gid).is_some() {
                self.forget_unused_group_contacts();
                out.events.push(Event::GroupRemoved {
                    group_id: hex(&gid),
                });
            }
            return;
        }
        // Someone we have not accepted cannot put us in a group on their
        // own: the invitation waits for our answer.
        let inviter = self.token_of(&from).expect("checked above");
        let accepted = self
            .contacts
            .get(&inviter)
            .is_some_and(|c| c.status == ContactStatus::Accepted);
        if !self.groups.contains_key(&gid) && !accepted {
            if let Some(old) = self.group_invites.get(&gid)
                && (old.state.admin != state.admin || old.state.revision >= state.revision)
            {
                return;
            }
            let fresh = !self.group_invites.contains_key(&gid);
            if fresh && self.group_invites.len() >= MAX_GROUP_INVITES {
                let oldest = self
                    .group_invites
                    .iter()
                    .min_by_key(|(_, i)| i.at)
                    .map(|(g, _)| *g);
                if let Some(g) = oldest {
                    self.group_invites.remove(&g);
                }
            }
            let invite = GroupInvite {
                state,
                from: inviter,
                at: now,
            };
            let info = self.invite_info(&invite);
            self.group_invites.insert(gid, invite);
            if fresh {
                out.events.push(Event::GroupInvite(info));
            }
            return;
        }
        self.join_group_state(state, now, out);
    }

    fn invite_info(&self, i: &GroupInvite) -> GroupInviteInfo {
        GroupInviteInfo {
            group_id: hex(&i.state.id),
            name: i.state.name.clone(),
            from: i.from.clone(),
            members: i.state.members.len(),
            at: i.at,
        }
    }

    /// Group invitations waiting for our answer, newest first.
    pub fn group_invites(&self) -> Vec<GroupInviteInfo> {
        let mut v: Vec<_> = self
            .group_invites
            .values()
            .map(|i| self.invite_info(i))
            .collect();
        v.sort_by_key(|i| std::cmp::Reverse(i.at));
        v
    }

    /// Join a group we were invited to. The messages that arrived for it
    /// meanwhile are opened now (they are in the returned outcome).
    pub fn accept_group_invite(&mut self, group_id: &str, now: u64) -> Result<Outcome> {
        let gid = from_hex::<16>(group_id)?;
        let invite = self.group_invites.remove(&gid).ok_or(Error::UnknownGroup)?;
        let mut out = Outcome::default();
        if self.groups.len() >= MAX_GROUPS {
            return Ok(out);
        }
        self.join_group_state(invite.state, now, &mut out);
        self.retry_pending(now, &mut out);
        Ok(out)
    }

    /// Say no to a group invitation (the inviter is not told).
    pub fn decline_group_invite(&mut self, group_id: &str) -> Result<()> {
        let gid = from_hex::<16>(group_id)?;
        self.group_invites.remove(&gid).ok_or(Error::UnknownGroup)?;
        // Messages that were waiting for this group go too.
        self.pending.retain(|p| match p {
            Pending::Inner {
                inner: Inner::Group { group_id, .. },
                ..
            } => *group_id != gid,
            Pending::Payload {
                body: DirectBody::GroupKey { group_id, .. },
                ..
            } => *group_id != gid,
            _ => true,
        });
        self.forget_unused_group_contacts();
        Ok(())
    }

    fn join_group_state(&mut self, state: GroupState, now: u64, out: &mut Outcome) {
        let gid = state.id;
        let me = self.my_identity_key();
        for card in &state.members {
            if card.identity_key == me {
                continue;
            }
            let token = self.upsert_contact(card.clone(), ContactStatus::GroupOnly, now);
            let c = self.contacts.get_mut(&token).expect("upserted");
            if c.status == ContactStatus::Request {
                c.status = ContactStatus::GroupOnly;
            }
        }
        let joined = match self.groups.get_mut(&gid) {
            Some(g) => {
                g.state = state;
                g.left.clear();
                false
            }
            None => {
                self.groups.insert(
                    gid,
                    Group {
                        state,
                        outbound: None,
                        inbound: HashMap::new(),
                        inbound_order: Vec::new(),
                        left: HashSet::new(),
                    },
                );
                true
            }
        };
        let info = self.group_info(&self.groups[&gid]);
        out.events.push(if joined {
            Event::GroupJoined(info)
        } else {
            Event::GroupUpdated(info)
        });
    }

    fn handle_group(
        &mut self,
        sender: [u8; 32],
        gid: &GroupId,
        session_id: &str,
        ciphertext: &[u8],
        now: u64,
        out: &mut Outcome,
    ) -> Handled {
        let Some(group) = self.groups.get_mut(gid) else {
            return Handled::Defer;
        };
        if !group.state.is_member(&sender) || group.left.contains(&sender) {
            return Handled::Done;
        }
        let Some(inbound) = group
            .inbound
            .get_mut(&format!("{}:{}", hex(&sender), session_id))
        else {
            return Handled::Defer;
        };
        let Ok(message) = MegolmMessage::from_bytes(ciphertext) else {
            return Handled::Done;
        };
        let Ok(decrypted) = inbound.decrypt(&message) else {
            return Handled::Done;
        };
        let plaintext = Zeroizing::new(decrypted.plaintext);
        let Ok(payload) = postcard::from_bytes::<GroupPayload>(&plaintext) else {
            return Handled::Done;
        };
        if payload.group_id != *gid {
            return Handled::Done;
        }
        let Some(token) = self.token_of(&sender) else {
            return Handled::Done;
        };
        if self
            .contacts
            .get(&token)
            .is_some_and(|c| c.status == ContactStatus::Blocked)
        {
            return Handled::Done;
        }
        let conversation = Conversation::Group(hex(gid));
        match payload.body {
            GroupBody::Text {
                id,
                sent_at,
                text,
                timer,
            } => {
                let Some(local) = self.group_local_id(&conversation, &token, &id) else {
                    return Handled::Done;
                };
                if text.chars().count() > MAX_TEXT_CHARS {
                    return Handled::Done;
                }
                let msg = StoredMessage {
                    id: hex(&local),
                    conversation,
                    from: Some(token.clone()),
                    sent_at,
                    received_at: now,
                    content: MessageContent::Text(text),
                    status: MessageStatus::Received,
                    expires_at: expiry(now, timer),
                };
                self.push_message(msg.clone());
                out.events.push(Event::Message(msg));
                self.group_receipt(&token, id, now, out);
            }
            GroupBody::Attachment {
                id,
                sent_at,
                manifest,
                caption,
                timer,
            } => {
                if let Some(local) = self.group_local_id(&conversation, &token, &id) {
                    self.receive_attachment(
                        conversation,
                        Some(token.clone()),
                        local,
                        sent_at,
                        manifest,
                        caption,
                        timer,
                        false,
                        now,
                        out,
                    );
                    self.group_receipt(&token, id, now, out);
                }
            }
            GroupBody::AttachmentOnce {
                id,
                sent_at,
                manifest,
                timer,
            } => {
                if let Some(local) = self.group_local_id(&conversation, &token, &id) {
                    self.receive_attachment(
                        conversation,
                        Some(token.clone()),
                        local,
                        sent_at,
                        manifest,
                        String::new(),
                        timer,
                        true,
                        now,
                        out,
                    );
                    self.group_receipt(&token, id, now, out);
                }
            }
            GroupBody::SetTimer { id, secs } => {
                if let Some(local) = self.group_local_id(&conversation, &token, &id) {
                    let msg = self.apply_timer(conversation, Some(token), local, secs, now);
                    out.events.push(Event::Message(msg));
                }
            }
        }
        Handled::Done
    }

    #[allow(clippy::too_many_arguments)]
    fn receive_attachment(
        &mut self,
        conversation: Conversation,
        from: Option<Token>,
        id: MessageId,
        sent_at: u64,
        manifest: AttachmentManifest,
        caption: String,
        timer: u32,
        view_once: bool,
        now: u64,
        out: &mut Outcome,
    ) {
        if view_once && !manifest.mime.starts_with("image/") {
            return;
        }
        if self.attachment_id_in_use(&manifest.id) {
            return;
        }
        let Ok(assembler) = Assembler::new(manifest.clone()) else {
            return;
        };
        // Files from people we have not accepted are not downloaded: only the
        // preview is shown. Otherwise any stranger holding our card could
        // fill our memory and disk.
        let direct = matches!(conversation, Conversation::Direct(_));
        let from_stranger = from.as_ref().is_some_and(|t| {
            self.contacts.get(t).is_none_or(|c| {
                c.status == ContactStatus::Request
                    || (direct && c.status == ContactStatus::GroupOnly)
            })
        });
        let msg = StoredMessage {
            id: hex(&id),
            conversation: conversation.clone(),
            from,
            sent_at,
            received_at: now,
            content: MessageContent::Attachment {
                attachment_id: hex(&manifest.id),
                mime: manifest.mime.clone(),
                name: manifest.name.clone(),
                size: manifest.size,
                caption: if view_once {
                    String::new()
                } else {
                    caption.chars().take(MAX_TEXT_CHARS).collect()
                },
                // A view-once photo shows no preview, whatever was sent.
                thumbnail: if view_once {
                    None
                } else {
                    manifest.thumbnail.clone()
                },
                complete: false,
                view_once,
                opened: false,
            },
            status: MessageStatus::Received,
            expires_at: expiry_once(now, timer, view_once),
        };
        self.push_message(msg.clone());
        out.events.push(Event::Message(msg));
        if from_stranger {
            return;
        }
        self.assemblies.insert(
            manifest.id,
            AssemblyEntry {
                assembler,
                conversation,
                message_id: hex(&id),
            },
        );
        // Chunks that overtook their manifest on the mesh.
        let (early, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.orphan_chunks)
            .into_iter()
            .partition(|(c, _)| c.attachment_id == manifest.id);
        self.orphan_chunks = rest;
        for (c, _) in early {
            self.handle_chunk(c, out);
        }
    }

    fn handle_chunk(&mut self, chunk: EncryptedChunk, out: &mut Outcome) {
        let Some(entry) = self.assemblies.get_mut(&chunk.attachment_id) else {
            // Chunks carry no sender, so anyone can send them: keep them a
            // while only, and when full push out a random one (not always
            // the oldest, which would let a flood wipe out the real ones).
            let now = crate::util::unix_now();
            self.orphan_chunks
                .retain(|(_, at)| at + ORPHAN_TTL_SECS > now);
            if self.orphan_chunks.len() >= MAX_ORPHAN_CHUNKS {
                let i = crate::util::random_array::<4>()
                    .map(|b| u32::from_le_bytes(b) as usize % self.orphan_chunks.len())
                    .unwrap_or(0);
                self.orphan_chunks.swap_remove(i);
            }
            self.orphan_chunks.push((chunk, now));
            return;
        };
        let Ok(complete) = entry.assembler.add(&chunk) else {
            return;
        };
        let (received, total) = entry.assembler.progress();
        out.events.push(Event::AttachmentProgress {
            conversation: entry.conversation.clone(),
            message_id: entry.message_id.clone(),
            received,
            total,
        });
        if !complete {
            return;
        }
        let entry = self
            .assemblies
            .remove(&chunk.attachment_id)
            .expect("present");
        let Ok(data) = entry.assembler.finish() else {
            return;
        };
        if let Some(list) = self.messages.get_mut(&entry.conversation.key()) {
            for m in list.iter_mut().filter(|m| m.id == entry.message_id) {
                if let MessageContent::Attachment { complete, .. } = &mut m.content {
                    *complete = true;
                }
            }
        }
        out.events.push(Event::AttachmentComplete {
            conversation: entry.conversation,
            message_id: entry.message_id,
            attachment_id: hex(&entry.assembler.manifest.id),
            mime: entry.assembler.manifest.mime.clone(),
            name: entry.assembler.manifest.name.clone(),
            data,
        });
    }

    // ───────────────────────────── persistence ─────────────────────────────

    /// Serialise everything. Encrypt the result with a
    /// [`VaultKey`](crate::vault::VaultKey) before it touches the disk.
    pub fn export_state(&self) -> Zeroizing<Vec<u8>> {
        let state = EngineState {
            version: STATE_VERSION,
            identity: self.identity.to_state(),
            contacts: self
                .contacts
                .values()
                .map(|c| ContactStore {
                    card: c.card.clone(),
                    nickname: c.nickname.clone(),
                    status: c.status,
                    sessions: c.sessions.iter().map(Session::pickle).collect(),
                    confirmed: c.confirmed,
                    added_at: c.added_at,
                    verified: c.verified,
                    direct_request: c.direct_request,
                })
                .collect(),
            groups: self
                .groups
                .values()
                .map(|g| GroupStore {
                    state: g.state.clone(),
                    outbound: g.outbound.as_ref().map(|o| OutboundStore {
                        session: o.session.pickle(),
                        created_at: o.created_at,
                        messages: o.messages,
                        members_fingerprint: o.members_fingerprint,
                    }),
                    inbound: g
                        .inbound
                        .iter()
                        .map(|(k, s)| (k.clone(), s.pickle()))
                        .collect(),
                    left: g.left.iter().copied().collect(),
                })
                .collect(),
            messages: self.messages.clone(),
            timers: self.timers.clone(),
            meta: self.meta.clone(),
            assemblies: self
                .assemblies
                .values()
                .map(|a| AssemblyStore {
                    assembler: a.assembler.clone(),
                    conversation: a.conversation.clone(),
                    message_id: a.message_id.clone(),
                })
                .collect(),
            orphan_chunks: self.orphan_chunks.iter().map(|(c, _)| c.clone()).collect(),
            pending: self.pending.clone(),
            group_invites: self.group_invites.values().cloned().collect(),
            settings: self.settings,
            outbox: self.outbox.clone(),
            acks: self
                .ack_order
                .iter()
                .filter_map(|p| self.acks.get(p).map(|(t, m)| (*p, t.clone(), *m)))
                .collect(),
            used_prekeys: self.used_prekeys.to_vec(),
            buried: self.buried.to_vec(),
        };
        // Written into a buffer that is wiped when it has to grow, so no
        // freed copy of the keys stays behind in memory.
        let mut out = crate::util::ZeroizingWriter(Zeroizing::new(Vec::with_capacity(64 * 1024)));
        serde_json::to_writer(&mut out, &state).expect("state serialises");
        out.0
    }

    pub fn import_state(bytes: &[u8]) -> Result<Self> {
        let state: EngineState = serde_json::from_slice(bytes).map_err(|_| Error::Vault)?;
        if state.version != STATE_VERSION {
            return Err(Error::Vault);
        }
        let mut engine = Self::with_identity(Identity::from_state(state.identity)?);
        for c in state.contacts {
            let token = c.card.token();
            engine
                .by_identity_key
                .insert(c.card.identity_key, token.clone());
            engine.contacts.insert(
                token,
                Contact {
                    card: c.card,
                    nickname: c.nickname,
                    status: c.status,
                    sessions: c.sessions.into_iter().map(Session::from_pickle).collect(),
                    confirmed: c.confirmed,
                    added_at: c.added_at,
                    presence: None,
                    verified: c.verified,
                    direct_request: c.direct_request,
                    card_changed_at: 0,
                },
            );
        }
        for g in state.groups {
            engine.groups.insert(
                g.state.id,
                Group {
                    state: g.state,
                    outbound: g.outbound.map(|o| OutboundGroup {
                        session: GroupSession::from_pickle(o.session),
                        created_at: o.created_at,
                        messages: o.messages,
                        members_fingerprint: o.members_fingerprint,
                    }),
                    inbound: g
                        .inbound
                        .into_iter()
                        .map(|(k, p)| (k, InboundGroupSession::from_pickle(p)))
                        .collect(),
                    inbound_order: Vec::new(),
                    left: g.left.into_iter().collect(),
                },
            );
        }
        engine.messages = state.messages;
        engine.timers = state.timers;
        engine.meta = state.meta;
        engine.outbox = state.outbox;
        for a in state.assemblies {
            engine.assemblies.insert(
                a.assembler.manifest.id,
                AssemblyEntry {
                    assembler: a.assembler,
                    conversation: a.conversation,
                    message_id: a.message_id,
                },
            );
        }
        let loaded = crate::util::unix_now();
        engine.orphan_chunks = state
            .orphan_chunks
            .into_iter()
            .map(|c| (c, loaded))
            .collect();
        engine.pending = state.pending;
        for i in state.group_invites {
            engine.group_invites.insert(i.state.id, i);
        }
        engine.settings = state.settings;
        for (p, t, m) in state.acks {
            engine.acks.insert(p, (t, m));
            engine.ack_order.push_back(p);
        }
        engine.used_prekeys = Memory::from_vec(state.used_prekeys, MAX_USED_PREKEYS);
        engine.buried = Memory::from_vec(state.buried, MAX_BURIED);
        Ok(engine)
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(clippy::large_enum_variant)]
enum Decrypted {
    Payload(DirectBody),
    NotYet,
    Drop,
}

fn expiry(now: u64, timer: u32) -> Option<u64> {
    (timer > 0).then(|| now + timer.min(MAX_TIMER_SECS) as u64)
}

/// View-once photos that nobody opens disappear after two weeks anyway.
const VIEW_ONCE_TTL_SECS: u32 = 14 * 24 * 3600;

fn expiry_once(now: u64, timer: u32, view_once: bool) -> Option<u64> {
    if view_once {
        let t = if timer == 0 {
            VIEW_ONCE_TTL_SECS
        } else {
            timer.min(VIEW_ONCE_TTL_SECS)
        };
        expiry(now, t)
    } else {
        expiry(now, timer)
    }
}

fn removed_of(m: &StoredMessage) -> RemovedMessage {
    RemovedMessage {
        conversation: m.conversation.clone(),
        id: m.id.clone(),
        attachment_id: match &m.content {
            MessageContent::Attachment { attachment_id, .. } => Some(attachment_id.clone()),
            _ => None,
        },
        mine: m.from.is_none(),
    }
}

fn validate_text(text: &str) -> Result<String> {
    let t = text.trim();
    if t.is_empty() || t.chars().count() > MAX_TEXT_CHARS {
        return Err(Error::TooLarge);
    }
    Ok(t.to_owned())
}

#[derive(Serialize, Deserialize)]
struct EngineState {
    version: u32,
    identity: IdentityState,
    contacts: Vec<ContactStore>,
    groups: Vec<GroupStore>,
    messages: BTreeMap<String, Vec<StoredMessage>>,
    #[serde(default)]
    timers: BTreeMap<String, u32>,
    #[serde(default)]
    meta: BTreeMap<String, ConvMeta>,
    assemblies: Vec<AssemblyStore>,
    orphan_chunks: Vec<EncryptedChunk>,
    pending: Vec<Pending>,
    settings: Settings,
    #[serde(default)]
    outbox: Vec<Outgoing>,
    #[serde(default)]
    acks: Vec<(PacketId, Token, MessageId)>,
    #[serde(default)]
    used_prekeys: Vec<[u8; 32]>,
    #[serde(default)]
    buried: Vec<String>,
    #[serde(default)]
    group_invites: Vec<GroupInvite>,
}

#[derive(Serialize, Deserialize)]
struct ContactStore {
    card: ContactCard,
    nickname: String,
    status: ContactStatus,
    sessions: Vec<SessionPickle>,
    confirmed: bool,
    added_at: u64,
    #[serde(default)]
    verified: bool,
    #[serde(default)]
    direct_request: bool,
}

#[derive(Serialize, Deserialize)]
struct OutboundStore {
    session: GroupSessionPickle,
    created_at: u64,
    messages: u32,
    members_fingerprint: [u8; 32],
}

#[derive(Serialize, Deserialize)]
struct GroupStore {
    state: GroupState,
    outbound: Option<OutboundStore>,
    inbound: Vec<(String, InboundGroupSessionPickle)>,
    left: Vec<[u8; 32]>,
}

#[derive(Serialize, Deserialize)]
struct AssemblyStore {
    assembler: Assembler,
    conversation: Conversation,
    message_id: String,
}

#[cfg(test)]
mod identity_index_tests {
    use super::*;

    #[test]
    fn a_second_card_with_a_known_identity_key_does_not_take_over() {
        let mut me = Engine::new();
        let bob = Engine::new();
        let mallory = Engine::new();
        let bob_card = ContactCard::decode(&bob.my_card()).unwrap();
        let bt = me.upsert_contact(bob_card.clone(), ContactStatus::Accepted, 1);
        let mut forged = ContactCard::decode(&mallory.my_card()).unwrap();
        forged.identity_key = bob_card.identity_key;
        let got = me.upsert_contact(forged.clone(), ContactStatus::GroupOnly, 2);
        assert_eq!(got, bt, "the known contact keeps the identity key");
        assert_eq!(me.by_identity_key[&bob_card.identity_key], bt);
        assert!(!me.contacts.contains_key(&forged.token()));
    }

    #[test]
    fn a_copied_group_message_id_does_not_push_out_the_real_message() {
        let mut me = Engine::new();
        let conv = Conversation::Group("00".repeat(16));
        let (mallory, bob) = (Engine::new().my_token(), Engine::new().my_token());
        let id = [7u8; 16];
        let stored = |from: &Token, mid: MessageId| StoredMessage {
            id: hex(&mid),
            conversation: conv.clone(),
            from: Some(from.clone()),
            sent_at: 1,
            received_at: 1,
            content: MessageContent::Text("x".into()),
            status: MessageStatus::Received,
            expires_at: None,
        };
        // Mallory's copy came first.
        assert_eq!(me.group_local_id(&conv, &mallory, &id), Some(id));
        me.push_message(stored(&mallory, id));
        // Bob's real message is still kept, under an id of its own...
        let alt = me.group_local_id(&conv, &bob, &id).expect("kept");
        assert_ne!(alt, id);
        me.push_message(stored(&bob, alt));
        // ...and copies from either of them are copies.
        assert_eq!(me.group_local_id(&conv, &bob, &id), None);
        assert_eq!(me.group_local_id(&conv, &mallory, &id), None);
    }

    #[test]
    fn orphan_chunks_are_kept_for_a_while_only() {
        let mut me = Engine::new();
        let mut out = Outcome::default();
        for i in 0..(MAX_ORPHAN_CHUNKS + 50) {
            let mut id = [0u8; 16];
            id[..8].copy_from_slice(&(i as u64).to_le_bytes());
            me.handle_chunk(
                EncryptedChunk {
                    attachment_id: id,
                    index: 0,
                    data: vec![0; 8],
                },
                &mut out,
            );
        }
        assert_eq!(me.orphan_chunks.len(), MAX_ORPHAN_CHUNKS);
    }
}
