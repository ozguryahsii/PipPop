//! Store-carry-forward mesh routing ("epidemic routing").
//!
//! Every device keeps the packets it has seen until they expire and hands
//! them to every device it meets. That is how a message hops from phone to
//! phone (or computer to computer) until it reaches its recipient, even when
//! sender and recipient are never near each other at the same time.
//!
//! When two devices connect they run a tiny three-step exchange:
//!
//! ```text
//! A → B   Have [ids A holds]
//! B → A   Want [ids B has never seen]
//! A → B   Packet, Packet, ...
//! ```
//!
//! The router is transport-agnostic: Bluetooth, Wi-Fi, LAN or Tor just move
//! [`MeshMessage`] bytes between two [`PeerId`]s. It never knows who a packet
//! is for (packets carry no addresses) and it keeps forwarding even packets
//! that turned out to be for this device, so an observer cannot tell which
//! node was the destination.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::envelope::{DEFAULT_HOPS, DEFAULT_TTL_SECS, Packet, PacketId};
use crate::error::{Error, Result};

/// A transport-local handle for a currently connected neighbour. It is not an
/// identity: transports must use random, short-lived identifiers.
pub type PeerId = u64;

const MAX_IDS_PER_MESSAGE: usize = 1024;
/// At most this many packet ids are remembered per neighbour (what it has).
const MAX_KNOWN_PER_PEER: usize = 1 << 16;
/// At most this many accepted ids are remembered. Beyond it, the ones that
/// expire first are forgotten (they may then be downloaded once more).
const MAX_SEEN: usize = 400_000;
/// Spam budgets of a source are dropped after it has been gone this long.
const SOURCE_FORGET_SECS: u64 = 3600;
/// Our own undelivered packets are renewed this long before they expire.
const RENEW_BEFORE_SECS: u64 = 3 * 24 * 3600;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MeshMessage {
    Have(Vec<PacketId>),
    Want(Vec<PacketId>),
    Packet(Packet),
}

impl MeshMessage {
    pub fn to_bytes(&self) -> Vec<u8> {
        postcard::to_stdvec(self).expect("mesh message serialises")
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > crate::envelope::MAX_BODY_LEN + 1024 {
            return Err(Error::TooLarge);
        }
        postcard::from_bytes(bytes).map_err(|_| Error::Malformed)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RouterConfig {
    /// Disk/memory budget for other people's packets.
    pub max_store_bytes: usize,
    /// Spam protection: how many new packets one neighbour may hand us in a
    /// burst, and how fast that allowance refills (packets per second).
    pub peer_burst: u32,
    pub peer_refill_per_sec: u32,
    /// Spam protection: one source may fill at most this fraction (1/n) of
    /// the store.
    pub peer_store_share: usize,
    /// How many bytes of packets one neighbour may ask us for in a burst,
    /// and how fast that allowance refills (bytes per second).
    pub serve_burst_bytes: usize,
    pub serve_refill_bytes_per_sec: usize,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            max_store_bytes: 256 * 1024 * 1024,
            peer_burst: 600,
            peer_refill_per_sec: 10,
            peer_store_share: 4,
            serve_burst_bytes: 32 * 1024 * 1024,
            serve_refill_bytes_per_sec: 2 * 1024 * 1024,
        }
    }
}

struct PeerState {
    /// Packets we hold that this peer is known to have (it told us, or we
    /// sent them).
    known: HashSet<PacketId>,
    /// Where the link comes from (see [`Router::connect_from`]); the spam
    /// budgets live there, so reconnecting does not refill them.
    source: String,
    /// Bytes of packets this peer may still ask us for.
    serve_bytes: usize,
    serve_refill: u64,
}

impl PeerState {
    fn new(config: &RouterConfig, source: String, now: u64) -> Self {
        Self {
            known: HashSet::new(),
            source,
            serve_bytes: config.serve_burst_bytes,
            serve_refill: now,
        }
    }

    fn refill(&mut self, config: &RouterConfig, now: u64) {
        let elapsed = now.saturating_sub(self.serve_refill);
        if elapsed > 0 {
            let add = (elapsed as usize).saturating_mul(config.serve_refill_bytes_per_sec);
            self.serve_bytes = self
                .serve_bytes
                .saturating_add(add)
                .min(config.serve_burst_bytes);
            self.serve_refill = now;
        }
    }

    fn know(&mut self, id: PacketId) {
        if self.known.len() >= MAX_KNOWN_PER_PEER {
            self.known.clear();
        }
        self.known.insert(id);
    }
}

/// Spam budgets of one source (an address on the local network, a contact,
/// or all anonymous Tor callers together). They outlive the connection.
struct SourceState {
    /// Token bucket for new packets.
    tokens: u32,
    last_refill: u64,
    /// Bytes of new packets this source added to our store.
    contributed: usize,
    last_seen: u64,
}

impl SourceState {
    fn new(config: &RouterConfig, now: u64) -> Self {
        Self {
            tokens: config.peer_burst,
            last_refill: now,
            contributed: 0,
            last_seen: now,
        }
    }

    fn refill(&mut self, config: &RouterConfig, now: u64) {
        let elapsed = now.saturating_sub(self.last_refill);
        if elapsed > 0 {
            let add = elapsed.saturating_mul(config.peer_refill_per_sec as u64);
            self.tokens = (self.tokens as u64 + add).min(config.peer_burst as u64) as u32;
            self.last_refill = now;
        }
        self.last_seen = now;
    }
}

/// What the router wants the caller to do after an event.
#[derive(Default, Debug)]
pub struct RouterOutput {
    /// Messages to send to neighbours.
    pub send: Vec<(PeerId, MeshMessage)>,
    /// Packets seen for the first time: try to open them locally.
    pub new_packets: Vec<Packet>,
    /// Packets dropped by spam protection.
    pub throttled: usize,
}

pub struct Router {
    config: RouterConfig,
    store: HashMap<PacketId, Packet>,
    store_bytes: usize,
    /// Every id we have ever accepted, with its expiry, so evicted packets
    /// are not downloaded again.
    seen: HashMap<PacketId, u64>,
    peers: HashMap<PeerId, PeerState>,
    sources: HashMap<String, SourceState>,
    /// When each stored packet arrived. Eviction goes by
    /// min(claimed expiry, arrival + default lifetime), so a sender cannot
    /// keep its packets longer by claiming a later expiry.
    arrived: HashMap<PacketId, u64>,
    /// Our own packets whose recipient has not confirmed them yet: never
    /// evicted, and renewed instead of expiring.
    pinned: HashSet<PacketId>,
}

impl Router {
    pub fn new(config: RouterConfig) -> Self {
        Self {
            config,
            store: HashMap::new(),
            store_bytes: 0,
            seen: HashMap::new(),
            peers: HashMap::new(),
            sources: HashMap::new(),
            arrived: HashMap::new(),
            pinned: HashSet::new(),
        }
    }

    pub fn stored_packets(&self) -> usize {
        self.store.len()
    }

    pub fn stored_bytes(&self) -> usize {
        self.store_bytes
    }

    pub fn connected_peers(&self) -> usize {
        self.peers.len()
    }

    pub fn has_seen(&self, id: &PacketId) -> bool {
        self.seen.contains_key(id)
    }

    /// All stored packets, e.g. to persist them across restarts.
    pub fn export_packets(&self) -> Vec<Packet> {
        self.store.values().cloned().collect()
    }

    /// Which of the stored packets are our own, still undelivered messages
    /// (see `Engine::undelivered_packets`). Call before
    /// [`Router::import_packets`] and whenever it changes.
    pub fn set_pinned(&mut self, ids: HashSet<PacketId>) {
        self.pinned = ids;
    }

    /// Give our undelivered packets a fresh lifetime shortly before they
    /// would expire, so relays keep accepting them. The packet id stays the
    /// same (it is derived from the encrypted body), so devices that already
    /// have it do not take it again. Returns how many were renewed.
    pub fn renew_pinned(&mut self, now: u64) -> usize {
        let due: Vec<PacketId> = self
            .store
            .values()
            .filter(|p| self.pinned.contains(&p.id) && p.expires_at <= now + RENEW_BEFORE_SECS)
            .map(|p| p.id)
            .collect();
        for id in &due {
            let old = self.store.get(id).expect("listed above");
            let fresh = Packet::new(old.body.clone(), now, DEFAULT_TTL_SECS);
            self.seen.insert(fresh.id, fresh.expires_at);
            self.arrived.insert(fresh.id, now);
            self.store.insert(fresh.id, fresh);
        }
        due.len()
    }

    /// Ids of every packet accepted so far and when they expire, saved so a
    /// restart does not make old packets look new.
    pub fn export_seen(&self) -> Vec<(PacketId, u64)> {
        self.seen.iter().map(|(id, exp)| (*id, *exp)).collect()
    }

    /// Restore ids saved by [`Router::export_seen`] (call before
    /// [`Router::import_packets`]).
    pub fn import_seen(&mut self, seen: Vec<(PacketId, u64)>, now: u64) {
        self.seen
            .extend(seen.into_iter().filter(|(_, exp)| *exp > now));
    }

    /// Restore packets saved by [`Router::export_packets`].
    pub fn import_packets(&mut self, packets: Vec<Packet>, now: u64) {
        for p in packets {
            // The app may have been closed for longer than a packet lives;
            // our own undelivered ones come back to life.
            let p = if self.pinned.contains(&p.id) && !p.is_acceptable(now) {
                Packet::new(p.body, now, DEFAULT_TTL_SECS)
            } else {
                p
            };
            if p.is_acceptable(now) && !self.store.contains_key(&p.id) {
                self.seen.insert(p.id, p.expires_at);
                self.insert(p, now);
            }
        }
    }

    fn forwardable_ids(&self) -> Vec<PacketId> {
        self.store
            .values()
            .filter(|p| p.hops_left > 0)
            .map(|p| p.id)
            .collect()
    }

    fn have_messages(ids: Vec<PacketId>) -> Vec<MeshMessage> {
        ids.chunks(MAX_IDS_PER_MESSAGE)
            .map(|c| MeshMessage::Have(c.to_vec()))
            .collect()
    }

    /// A neighbour came into range.
    pub fn connect(&mut self, peer: PeerId, now: u64) -> RouterOutput {
        self.connect_from(peer, &format!("peer:{peer}"), now)
    }

    /// A neighbour came into range over a link from `source`: its address
    /// on the local network, the contact we dialled, or one name for every
    /// anonymous caller. Links from the same source share one spam budget,
    /// which reconnecting does not refill.
    pub fn connect_from(&mut self, peer: PeerId, source: &str, now: u64) -> RouterOutput {
        let config = self.config;
        self.peers
            .entry(peer)
            .or_insert_with(|| PeerState::new(&config, source.to_owned(), now));
        self.sources
            .entry(source.to_owned())
            .or_insert_with(|| SourceState::new(&config, now))
            .last_seen = now;
        let ids = self.forwardable_ids();
        RouterOutput {
            send: Self::have_messages(ids)
                .into_iter()
                .map(|m| (peer, m))
                .collect(),
            ..Default::default()
        }
    }

    pub fn disconnect(&mut self, peer: PeerId) {
        self.peers.remove(&peer);
    }

    /// Inject a packet created on this device.
    pub fn originate(&mut self, packet: Packet, now: u64) -> RouterOutput {
        let mut out = RouterOutput::default();
        if !packet.is_acceptable(now) || self.seen.contains_key(&packet.id) {
            return out;
        }
        self.seen.insert(packet.id, packet.expires_at);
        let id = packet.id;
        // Pinned before it is stored, so it can never be evicted on the way in.
        self.pinned.insert(id);
        self.insert(packet, now);
        self.announce(id, None, &mut out);
        out
    }

    fn announce(&mut self, id: PacketId, except: Option<PeerId>, out: &mut RouterOutput) {
        if !self.store.get(&id).is_some_and(|p| p.hops_left > 0) {
            return;
        }
        for (&peer, state) in &self.peers {
            if Some(peer) != except && !state.known.contains(&id) {
                out.send.push((peer, MeshMessage::Have(vec![id])));
            }
        }
    }

    /// Handle a message received from a neighbour.
    pub fn handle(&mut self, peer: PeerId, message: MeshMessage, now: u64) -> RouterOutput {
        let mut out = RouterOutput::default();
        let config = self.config;
        let state = self
            .peers
            .entry(peer)
            .or_insert_with(|| PeerState::new(&config, format!("peer:{peer}"), now));
        state.refill(&config, now);
        let source = self
            .sources
            .entry(state.source.clone())
            .or_insert_with(|| SourceState::new(&config, now));
        source.refill(&config, now);
        match message {
            MeshMessage::Have(ids) => {
                let ids: Vec<PacketId> = ids.into_iter().take(MAX_IDS_PER_MESSAGE).collect();
                let allowance = source.tokens as usize;
                let state = self.peers.get_mut(&peer).expect("inserted above");
                // Only ids we hold matter (they decide whom we announce to);
                // remembering the rest would let a peer fill our memory.
                for id in &ids {
                    if self.store.contains_key(id) {
                        state.know(*id);
                    }
                }
                // Never ask a neighbour for more than it may currently send.
                let wanted: Vec<PacketId> = ids
                    .into_iter()
                    .filter(|id| !self.seen.contains_key(id))
                    .take(allowance)
                    .collect();
                if !wanted.is_empty() {
                    out.send.push((peer, MeshMessage::Want(wanted)));
                }
            }
            MeshMessage::Want(ids) => {
                let state = self.peers.get_mut(&peer).expect("inserted above");
                for id in ids.into_iter().take(MAX_IDS_PER_MESSAGE) {
                    // Each packet goes to a neighbour once per link, and
                    // within a byte budget, so a small Want cannot be turned
                    // into a flood of copies.
                    if state.known.contains(&id) {
                        continue;
                    }
                    if let Some(p) = self.store.get(&id) {
                        if p.hops_left == 0 || p.expires_at <= now {
                            continue;
                        }
                        if p.body.len() > state.serve_bytes {
                            out.throttled += 1;
                            break;
                        }
                        state.serve_bytes -= p.body.len();
                        let mut copy = p.clone();
                        copy.hops_left -= 1;
                        state.know(id);
                        out.send.push((peer, MeshMessage::Packet(copy)));
                    }
                }
            }
            MeshMessage::Packet(mut packet) => {
                let share = self.config.max_store_bytes / self.config.peer_store_share.max(1);
                // The hop counter is not signed: never trust more than a
                // fresh packet would have.
                packet.hops_left = packet.hops_left.min(DEFAULT_HOPS - 1);
                if self.seen.contains_key(&packet.id) {
                    // A neighbour may have sent a copy with no hops left
                    // first, to stop us passing it on: a later, honest copy
                    // brings the hops back.
                    if let Some(stored) = self.store.get_mut(&packet.id)
                        && stored.hops_left < packet.hops_left
                        && stored.body == packet.body
                    {
                        let was_zero = stored.hops_left == 0;
                        stored.hops_left = packet.hops_left;
                        if was_zero {
                            let id = packet.id;
                            self.peers.get_mut(&peer).expect("inserted above").know(id);
                            self.announce(id, Some(peer), &mut out);
                            return out;
                        }
                    }
                    if self.store.contains_key(&packet.id) {
                        self.peers
                            .get_mut(&peer)
                            .expect("inserted above")
                            .know(packet.id);
                    }
                    return out;
                }
                // Spam protection: rate limit and per-source quota are
                // checked before the (more expensive) validity checks.
                if source.tokens == 0 || source.contributed + packet.body.len() > share {
                    out.throttled += 1;
                    return out;
                }
                source.tokens -= 1;
                if !packet.is_acceptable(now) {
                    return out;
                }
                source.contributed += packet.body.len();
                self.peers
                    .get_mut(&peer)
                    .expect("inserted above")
                    .know(packet.id);
                self.seen.insert(packet.id, packet.expires_at);
                let id = packet.id;
                out.new_packets.push(packet.clone());
                self.insert(packet, now);
                self.announce(id, Some(peer), &mut out);
            }
        }
        out
    }

    fn insert(&mut self, packet: Packet, now: u64) {
        self.store_bytes += packet.body.len();
        self.arrived.insert(packet.id, now);
        if let Some(old) = self.store.insert(packet.id, packet) {
            self.store_bytes -= old.body.len();
        }
        self.evict_to_budget();
        self.cap_seen();
    }

    fn remove(&mut self, id: &PacketId) {
        if let Some(p) = self.store.remove(id) {
            self.store_bytes -= p.body.len();
        }
        self.arrived.remove(id);
    }

    /// Forget the accepted ids that expire first once there are too many.
    fn cap_seen(&mut self) {
        if self.seen.len() <= MAX_SEEN {
            return;
        }
        let mut by_expiry: Vec<(u64, PacketId)> = self
            .seen
            .iter()
            .filter(|(id, _)| !self.pinned.contains(*id) && !self.store.contains_key(*id))
            .map(|(id, exp)| (*exp, *id))
            .collect();
        by_expiry.sort_unstable();
        // Drop a tenth at once, so this runs rarely.
        let excess = self.seen.len() - MAX_SEEN + MAX_SEEN / 10;
        for (_, id) in by_expiry.into_iter().take(excess) {
            self.seen.remove(&id);
        }
    }

    fn evict_to_budget(&mut self) {
        if self.store_bytes <= self.config.max_store_bytes {
            return;
        }
        let mut by_expiry: Vec<(u64, PacketId)> = self
            .store
            .values()
            .filter(|p| !self.pinned.contains(&p.id))
            .map(|p| {
                let arrived = self.arrived.get(&p.id).copied().unwrap_or(0);
                (
                    p.expires_at.min(arrived.saturating_add(DEFAULT_TTL_SECS)),
                    p.id,
                )
            })
            .collect();
        by_expiry.sort_unstable();
        for (_, id) in by_expiry {
            if self.store_bytes <= self.config.max_store_bytes {
                break;
            }
            self.remove(&id);
        }
    }

    /// Drop expired packets. Call periodically.
    pub fn expire(&mut self, now: u64) {
        let expired: Vec<PacketId> = self
            .store
            .values()
            .filter(|p| p.expires_at <= now && !self.pinned.contains(&p.id))
            .map(|p| p.id)
            .collect();
        for id in expired {
            self.remove(&id);
        }
        let pinned = &self.pinned;
        self.seen
            .retain(|id, exp| *exp > now || pinned.contains(id));
        for state in self.peers.values_mut() {
            state.known.retain(|id| self.store.contains_key(id));
        }
        let live: HashSet<&String> = self.peers.values().map(|p| &p.source).collect();
        self.sources.retain(|name, s| {
            live.contains(name) || now.saturating_sub(s.last_seen) < SOURCE_FORGET_SECS
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::{DEFAULT_TTL_SECS, seal};
    use crate::identity::Identity;

    const NOW: u64 = 1_800_000_000;

    fn packet() -> Packet {
        let id = Identity::generate();
        Packet::new(
            seal(id.inbox_public(), b"x").unwrap(),
            NOW,
            DEFAULT_TTL_SECS,
        )
    }

    /// Deliver every message produced, breadth-first, between routers.
    fn pump(
        routers: &mut [Router],
        start: Vec<(usize, RouterOutput)>,
        links: &[(usize, usize)],
    ) -> Vec<Vec<Packet>> {
        let mut received = vec![Vec::new(); routers.len()];
        let mut queue: std::collections::VecDeque<(usize, PeerId, MeshMessage)> =
            Default::default();
        for (from, out) in start {
            for (to, m) in out.send {
                queue.push_back((from, to, m));
            }
        }
        while let Some((from, to, m)) = queue.pop_front() {
            let to = to as usize;
            assert!(links.contains(&(from, to)) || links.contains(&(to, from)));
            let out = routers[to].handle(from as PeerId, m, NOW);
            received[to].extend(out.new_packets);
            for (next, m) in out.send {
                queue.push_back((to, next, m));
            }
        }
        received
    }

    #[test]
    fn relays_along_a_line() {
        let mut r: Vec<Router> = (0..4)
            .map(|_| Router::new(RouterConfig::default()))
            .collect();
        let links = [(0, 1), (1, 2), (2, 3)];
        let mut start = Vec::new();
        for &(a, b) in &links {
            start.push((a, r[a].connect(b as PeerId, NOW)));
            start.push((b, r[b].connect(a as PeerId, NOW)));
        }
        pump(&mut r, start, &links);
        let p = packet();
        let out = r[0].originate(p.clone(), NOW);
        let got = pump(&mut r, vec![(0, out)], &links);
        assert_eq!(
            got[3],
            vec![Packet {
                hops_left: p.hops_left - 3,
                ..p.clone()
            }]
        );
        assert!(got[0].is_empty(), "originator must not re-receive");
    }

    #[test]
    fn store_carry_forward() {
        // 0 and 2 are never connected. 1 meets 0, walks away, then meets 2.
        let mut r: Vec<Router> = (0..3)
            .map(|_| Router::new(RouterConfig::default()))
            .collect();
        let p = packet();
        r[0].originate(p.clone(), NOW);
        let out = vec![(0, r[0].connect(1, NOW)), (1, r[1].connect(0, NOW))];
        pump(&mut r, out, &[(0, 1)]);
        r[0].disconnect(1);
        r[1].disconnect(0);
        let out = vec![(1, r[1].connect(2, NOW)), (2, r[2].connect(1, NOW))];
        let got = pump(&mut r, out, &[(1, 2)]);
        assert_eq!(got[2].len(), 1);
        assert_eq!(got[2][0].id, p.id);
    }

    #[test]
    fn hop_limit_and_invalid_packets() {
        let mut r = Router::new(RouterConfig::default());
        let mut p = packet();
        p.hops_left = 0;
        r.originate(p.clone(), NOW);
        let out = r.connect(9, NOW);
        assert!(out.send.is_empty(), "exhausted packets are not offered");
        let mut bad = packet();
        bad.body[3] ^= 1;
        let out = r.handle(9, MeshMessage::Packet(bad), NOW);
        assert!(out.new_packets.is_empty());
    }

    #[test]
    fn flooding_neighbour_is_throttled() {
        let config = RouterConfig {
            peer_burst: 5,
            peer_refill_per_sec: 1,
            ..Default::default()
        };
        let mut r = Router::new(config);
        r.connect(7, NOW);
        let packets: Vec<Packet> = (0..8).map(|_| packet()).collect();
        let mut accepted = 0;
        let mut throttled = 0;
        for p in &packets {
            let out = r.handle(7, MeshMessage::Packet(p.clone()), NOW);
            accepted += out.new_packets.len();
            throttled += out.throttled;
        }
        assert_eq!((accepted, throttled), (5, 3));
        // Allowance refills over time.
        let out = r.handle(7, MeshMessage::Packet(packets[7].clone()), NOW + 2);
        assert_eq!(out.new_packets.len(), 1);
        // A Have list never triggers more Wants than the allowance.
        let ids: Vec<PacketId> = (0..10).map(|_| packet().id).collect();
        let out = r.handle(7, MeshMessage::Have(ids), NOW + 2);
        assert!(matches!(&out.send[0].1, MeshMessage::Want(w) if w.len() == 1));
    }

    #[test]
    fn packets_without_proof_of_work_are_dropped() {
        let mut r = Router::new(RouterConfig::default());
        let mut p = packet();
        p.pow = p.pow.wrapping_add(1);
        while p.has_valid_pow() {
            p.pow = p.pow.wrapping_add(1);
        }
        assert!(
            r.handle(3, MeshMessage::Packet(p), NOW)
                .new_packets
                .is_empty()
        );
    }

    #[test]
    fn reconnecting_does_not_refill_the_spam_budget() {
        let mut r = Router::new(RouterConfig {
            peer_burst: 2,
            peer_refill_per_sec: 0,
            ..Default::default()
        });
        let mut taken = 0;
        for link in 0..4 {
            r.connect_from(link, "lan:10.0.0.7", NOW);
            for _ in 0..2 {
                taken += r
                    .handle(link, MeshMessage::Packet(packet()), NOW)
                    .new_packets
                    .len();
            }
            r.disconnect(link);
        }
        assert_eq!(taken, 2);
    }

    #[test]
    fn a_want_is_answered_once_and_within_a_byte_budget() {
        let p = packet();
        let mut r = Router::new(RouterConfig {
            serve_burst_bytes: p.body.len() * 2,
            serve_refill_bytes_per_sec: 0,
            ..Default::default()
        });
        let ps: Vec<Packet> = (0..3).map(|_| packet()).collect();
        for q in &ps {
            r.originate(q.clone(), NOW);
        }
        r.connect_from(1, "lan:1", NOW);
        let ids: Vec<PacketId> = ps.iter().map(|q| q.id).collect();
        let first = r.handle(1, MeshMessage::Want(ids.clone()), NOW);
        assert_eq!(first.send.len(), 2);
        assert_eq!(first.throttled, 1);
        // The same ids again: nothing more for the ones already sent.
        let again = r.handle(1, MeshMessage::Want(ids[..2].to_vec()), NOW);
        assert!(again.send.is_empty());
    }

    #[test]
    fn have_lists_cannot_fill_memory() {
        let mut r = Router::new(RouterConfig::default());
        r.connect_from(1, "lan:1", NOW);
        for i in 0..50u32 {
            let ids: Vec<PacketId> = (0..1024u32)
                .map(|j| {
                    let mut id = [0u8; 16];
                    id[..4].copy_from_slice(&i.to_le_bytes());
                    id[4..8].copy_from_slice(&j.to_le_bytes());
                    id
                })
                .collect();
            r.handle(1, MeshMessage::Have(ids), NOW);
        }
        assert!(r.peers[&1].known.is_empty());
    }

    #[test]
    fn hop_counts_are_clamped_and_a_zero_hop_copy_cannot_block_a_packet() {
        let mut r = Router::new(RouterConfig::default());
        let mut p = packet();
        p.hops_left = 0;
        r.handle(1, MeshMessage::Packet(p.clone()), NOW);
        r.connect_from(2, "lan:2", NOW);
        let mut honest = p.clone();
        honest.hops_left = 255;
        let out = r.handle(3, MeshMessage::Packet(honest), NOW);
        // The honest copy brings the hops back and the packet is passed on.
        assert!(
            out.send
                .iter()
                .any(|(to, m)| *to == 2 && matches!(m, MeshMessage::Have(_)))
        );
        let stored = r
            .export_packets()
            .into_iter()
            .find(|q| q.id == p.id)
            .unwrap();
        assert_eq!(stored.hops_left, DEFAULT_HOPS - 1);
    }

    #[test]
    fn budget_and_expiry() {
        let one = packet().body.len();
        let mut r = Router::new(RouterConfig {
            max_store_bytes: one * 2,
            peer_store_share: 1,
            ..Default::default()
        });
        for i in 0..5 {
            r.connect_from(i, &format!("lan:{i}"), NOW);
            r.handle(i, MeshMessage::Packet(packet()), NOW);
        }
        assert_eq!(r.stored_packets(), 2);
        // Our own packets are never evicted on the way in.
        let mine = packet();
        r.originate(mine.clone(), NOW);
        assert!(r.export_packets().iter().any(|p| p.id == mine.id));
        r.set_pinned(HashSet::new());
        r.expire(NOW + crate::envelope::MAX_TTL_SECS + 7200);
        assert_eq!(r.stored_packets(), 0);
        assert_eq!(r.stored_bytes(), 0);
    }

    #[test]
    fn own_undelivered_packets_are_kept_and_renewed() {
        let mut r = Router::new(RouterConfig::default());
        let mine = packet();
        let other = packet();
        r.set_pinned([mine.id].into_iter().collect());
        r.originate(mine.clone(), NOW);
        r.handle(9, MeshMessage::Packet(other.clone()), NOW);

        // Shortly before expiry ours is renewed (same id, new lifetime).
        let later = mine.expires_at - 3600;
        assert_eq!(r.renew_pinned(later), 1);
        let renewed = r
            .export_packets()
            .into_iter()
            .find(|p| p.id == mine.id)
            .unwrap();
        assert!(renewed.expires_at > mine.expires_at);
        assert!(renewed.is_acceptable(later));

        // Past the original lifetime only the other one is gone.
        r.expire(mine.expires_at + 1);
        let left: Vec<PacketId> = r.export_packets().iter().map(|p| p.id).collect();
        assert_eq!(left, vec![mine.id]);

        // Closed for months: an expired own packet comes back on import.
        let mut fresh = Router::new(RouterConfig::default());
        fresh.set_pinned([mine.id].into_iter().collect());
        let months = NOW + 200 * 24 * 3600;
        fresh.import_packets(vec![mine.clone(), other], months);
        let back = fresh.export_packets();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].id, mine.id);
        assert!(back[0].is_acceptable(months));
    }
}
