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

use crate::envelope::{DEFAULT_TTL_SECS, Packet, PacketId};
use crate::error::{Error, Result};

/// A transport-local handle for a currently connected neighbour. It is not an
/// identity: transports must use random, short-lived identifiers.
pub type PeerId = u64;

const MAX_IDS_PER_MESSAGE: usize = 1024;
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
    /// Spam protection: one neighbour may fill at most this fraction
    /// (1/n) of the store per connection.
    pub peer_store_share: usize,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            max_store_bytes: 256 * 1024 * 1024,
            peer_burst: 600,
            peer_refill_per_sec: 10,
            peer_store_share: 4,
        }
    }
}

#[derive(Default)]
struct PeerState {
    /// Packets this peer is known to have (it told us, or we sent them).
    known: HashSet<PacketId>,
    /// Token bucket for new packets from this peer.
    tokens: u32,
    last_refill: u64,
    /// Bytes of new packets this peer added to our store.
    contributed: usize,
}

impl PeerState {
    fn new(config: &RouterConfig, now: u64) -> Self {
        Self {
            known: HashSet::new(),
            tokens: config.peer_burst,
            last_refill: now,
            contributed: 0,
        }
    }

    fn refill(&mut self, config: &RouterConfig, now: u64) {
        let elapsed = now.saturating_sub(self.last_refill);
        if elapsed > 0 {
            let add = elapsed.saturating_mul(config.peer_refill_per_sec as u64);
            self.tokens = (self.tokens as u64 + add).min(config.peer_burst as u64) as u32;
            self.last_refill = now;
        }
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
                self.insert(p);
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
        let config = self.config;
        self.peers
            .entry(peer)
            .or_insert_with(|| PeerState::new(&config, now));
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
        self.insert(packet);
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
            .or_insert_with(|| PeerState::new(&config, now));
        state.refill(&config, now);
        match message {
            MeshMessage::Have(ids) => {
                let ids: Vec<PacketId> = ids.into_iter().take(MAX_IDS_PER_MESSAGE).collect();
                let state = self.peers.get_mut(&peer).expect("inserted above");
                state.known.extend(ids.iter().copied());
                // Never ask a neighbour for more than it may currently send.
                let allowance = state.tokens as usize;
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
                for id in ids.into_iter().take(MAX_IDS_PER_MESSAGE) {
                    if let Some(p) = self.store.get(&id) {
                        if p.hops_left == 0 || p.expires_at <= now {
                            continue;
                        }
                        let mut copy = p.clone();
                        copy.hops_left -= 1;
                        self.peers
                            .get_mut(&peer)
                            .expect("inserted above")
                            .known
                            .insert(id);
                        out.send.push((peer, MeshMessage::Packet(copy)));
                    }
                }
            }
            MeshMessage::Packet(packet) => {
                let share = self.config.max_store_bytes / self.config.peer_store_share.max(1);
                let state = self.peers.get_mut(&peer).expect("inserted above");
                if self.seen.contains_key(&packet.id) {
                    state.known.insert(packet.id);
                    return out;
                }
                // Spam protection: rate limit and per-neighbour quota are
                // checked before the (more expensive) validity checks.
                if state.tokens == 0 || state.contributed + packet.body.len() > share {
                    out.throttled += 1;
                    return out;
                }
                state.tokens -= 1;
                if !packet.is_acceptable(now) {
                    return out;
                }
                state.known.insert(packet.id);
                state.contributed += packet.body.len();
                self.seen.insert(packet.id, packet.expires_at);
                let id = packet.id;
                out.new_packets.push(packet.clone());
                self.insert(packet);
                self.announce(id, Some(peer), &mut out);
            }
        }
        out
    }

    fn insert(&mut self, packet: Packet) {
        self.store_bytes += packet.body.len();
        self.store.insert(packet.id, packet);
        self.evict_to_budget();
    }

    fn evict_to_budget(&mut self) {
        if self.store_bytes <= self.config.max_store_bytes {
            return;
        }
        let mut by_expiry: Vec<(u64, PacketId)> = self
            .store
            .values()
            .filter(|p| !self.pinned.contains(&p.id))
            .map(|p| (p.expires_at, p.id))
            .collect();
        by_expiry.sort_unstable();
        for (_, id) in by_expiry {
            if self.store_bytes <= self.config.max_store_bytes {
                break;
            }
            if let Some(p) = self.store.remove(&id) {
                self.store_bytes -= p.body.len();
            }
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
            if let Some(p) = self.store.remove(&id) {
                self.store_bytes -= p.body.len();
            }
        }
        let pinned = &self.pinned;
        self.seen
            .retain(|id, exp| *exp > now || pinned.contains(id));
        for state in self.peers.values_mut() {
            state.known.retain(|id| self.seen.contains_key(id));
        }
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
    fn budget_and_expiry() {
        let one = packet().body.len();
        let mut r = Router::new(RouterConfig {
            max_store_bytes: one * 2,
            ..Default::default()
        });
        for _ in 0..5 {
            r.originate(packet(), NOW);
        }
        assert_eq!(r.stored_packets(), 2);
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
        r.originate(other.clone(), NOW);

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
