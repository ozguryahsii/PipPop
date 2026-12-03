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

use crate::envelope::{Packet, PacketId};
use crate::error::{Error, Result};

/// A transport-local handle for a currently connected neighbour. It is not an
/// identity: transports must use random, short-lived identifiers.
pub type PeerId = u64;

const MAX_IDS_PER_MESSAGE: usize = 1024;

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
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            max_store_bytes: 256 * 1024 * 1024,
        }
    }
}

#[derive(Default)]
struct PeerState {
    /// Packets this peer is known to have (it told us, or we sent them).
    known: HashSet<PacketId>,
}

/// What the router wants the caller to do after an event.
#[derive(Default, Debug)]
pub struct RouterOutput {
    /// Messages to send to neighbours.
    pub send: Vec<(PeerId, MeshMessage)>,
    /// Packets seen for the first time: try to open them locally.
    pub new_packets: Vec<Packet>,
}

pub struct Router {
    config: RouterConfig,
    store: HashMap<PacketId, Packet>,
    store_bytes: usize,
    /// Every id we have ever accepted, with its expiry, so evicted packets
    /// are not downloaded again.
    seen: HashMap<PacketId, u64>,
    peers: HashMap<PeerId, PeerState>,
}

impl Router {
    pub fn new(config: RouterConfig) -> Self {
        Self {
            config,
            store: HashMap::new(),
            store_bytes: 0,
            seen: HashMap::new(),
            peers: HashMap::new(),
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

    /// Restore packets saved by [`Router::export_packets`].
    pub fn import_packets(&mut self, packets: Vec<Packet>, now: u64) {
        for p in packets {
            if p.is_acceptable(now) && !self.seen.contains_key(&p.id) {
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
    pub fn connect(&mut self, peer: PeerId) -> RouterOutput {
        self.peers.entry(peer).or_default();
        let ids = self.forwardable_ids();
        RouterOutput {
            send: Self::have_messages(ids)
                .into_iter()
                .map(|m| (peer, m))
                .collect(),
            new_packets: Vec::new(),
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
        self.peers.entry(peer).or_default();
        match message {
            MeshMessage::Have(ids) => {
                let ids: Vec<PacketId> = ids.into_iter().take(MAX_IDS_PER_MESSAGE).collect();
                let state = self.peers.get_mut(&peer).expect("inserted above");
                state.known.extend(ids.iter().copied());
                let wanted: Vec<PacketId> = ids
                    .into_iter()
                    .filter(|id| !self.seen.contains_key(id))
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
                if !packet.is_acceptable(now) {
                    return out;
                }
                self.peers
                    .get_mut(&peer)
                    .expect("inserted above")
                    .known
                    .insert(packet.id);
                if self.seen.contains_key(&packet.id) {
                    return out;
                }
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
        let mut by_expiry: Vec<(u64, PacketId)> =
            self.store.values().map(|p| (p.expires_at, p.id)).collect();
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
            .filter(|p| p.expires_at <= now)
            .map(|p| p.id)
            .collect();
        for id in expired {
            if let Some(p) = self.store.remove(&id) {
                self.store_bytes -= p.body.len();
            }
        }
        self.seen.retain(|_, exp| *exp > now);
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
            start.push((a, r[a].connect(b as PeerId)));
            start.push((b, r[b].connect(a as PeerId)));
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
        let out = vec![(0, r[0].connect(1)), (1, r[1].connect(0))];
        pump(&mut r, out, &[(0, 1)]);
        r[0].disconnect(1);
        r[1].disconnect(0);
        let out = vec![(1, r[1].connect(2)), (2, r[2].connect(1))];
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
        let out = r.connect(9);
        assert!(out.send.is_empty(), "exhausted packets are not offered");
        let mut bad = packet();
        bad.body[3] ^= 1;
        let out = r.handle(9, MeshMessage::Packet(bad), NOW);
        assert!(out.new_packets.is_empty());
    }

    #[test]
    fn budget_and_expiry() {
        let one = packet().body.len();
        let mut r = Router::new(RouterConfig {
            max_store_bytes: one * 2,
        });
        for _ in 0..5 {
            r.originate(packet(), NOW);
        }
        assert_eq!(r.stored_packets(), 2);
        r.expire(NOW + crate::envelope::MAX_TTL_SECS + 7200);
        assert_eq!(r.stored_packets(), 0);
        assert_eq!(r.stored_bytes(), 0);
    }
}
