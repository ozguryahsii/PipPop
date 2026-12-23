//! Simulated crowd: devices wander around a park, connect only when within
//! "Bluetooth range", and carry each other's packets. The sender and the
//! recipient start at opposite corners and are never required to meet.

use std::collections::{HashSet, VecDeque};

use pippop_core::*;

const T0: u64 = 1_800_000_000;
const TICK_SECS: u64 = 60;

/// Small deterministic PRNG so the simulation is reproducible.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

struct Node {
    engine: Engine,
    router: Router,
    x: f64,
    y: f64,
    events: Vec<Event>,
    /// Packets this node opened (was the recipient of).
    opened: usize,
}

struct World {
    nodes: Vec<Node>,
    links: HashSet<(usize, usize)>,
    rng: Rng,
    size: f64,
    range: f64,
    now: u64,
}

impl World {
    fn new(n: usize, seed: u64) -> Self {
        let mut rng = Rng(seed);
        let size = 1000.0;
        let nodes = (0..n)
            .map(|_| Node {
                engine: Engine::new(),
                router: Router::new(RouterConfig::default()),
                x: rng.unit() * size,
                y: rng.unit() * size,
                events: Vec::new(),
                opened: 0,
            })
            .collect();
        Self {
            nodes,
            links: HashSet::new(),
            rng,
            size,
            range: 90.0,
            now: T0,
        }
    }

    fn originate(&mut self, from: usize, packets: Vec<Packet>) {
        let mut queue = VecDeque::new();
        for p in packets {
            let out = self.nodes[from].router.originate(p, self.now);
            queue.extend(out.send.into_iter().map(|(to, m)| (from, to as usize, m)));
        }
        self.pump(queue);
    }

    fn pump(&mut self, mut queue: VecDeque<(usize, usize, MeshMessage)>) {
        while let Some((from, to, msg)) = queue.pop_front() {
            if !self.links.contains(&(from.min(to), from.max(to))) {
                continue;
            }
            // Messages really are serialised, like over Bluetooth.
            let msg = MeshMessage::from_bytes(&msg.to_bytes()).unwrap();
            let now = self.now;
            let node = &mut self.nodes[to];
            let out = node.router.handle(from as PeerId, msg, now);
            queue.extend(out.send.into_iter().map(|(next, m)| (to, next as usize, m)));
            for p in out.new_packets {
                if let Some(mut result) = node.engine.receive(&p, now) {
                    node.opened += 1;
                    // Everyone says yes to group invitations here.
                    let invites: Vec<String> = result
                        .events
                        .iter()
                        .filter_map(|e| match e {
                            Event::GroupInvite(i) => Some(i.group_id.clone()),
                            _ => None,
                        })
                        .collect();
                    for g in invites {
                        let joined = node.engine.accept_group_invite(&g, now).unwrap();
                        result.events.extend(joined.events);
                        result.outgoing.extend(joined.outgoing);
                    }
                    node.events.extend(result.events);
                    for reply in result.outgoing {
                        let o = node.router.originate(reply, now);
                        queue.extend(o.send.into_iter().map(|(next, m)| (to, next as usize, m)));
                    }
                }
            }
        }
    }

    fn step(&mut self) {
        self.now += TICK_SECS;
        for i in 0..self.nodes.len() {
            let (dx, dy) = (self.rng.unit() - 0.5, self.rng.unit() - 0.5);
            let n = &mut self.nodes[i];
            n.x = (n.x + dx * 80.0).clamp(0.0, self.size);
            n.y = (n.y + dy * 80.0).clamp(0.0, self.size);
        }
        let mut now_links = HashSet::new();
        for i in 0..self.nodes.len() {
            for j in i + 1..self.nodes.len() {
                let (a, b) = (&self.nodes[i], &self.nodes[j]);
                if (a.x - b.x).hypot(a.y - b.y) <= self.range {
                    now_links.insert((i, j));
                }
            }
        }
        for &(i, j) in self.links.difference(&now_links) {
            self.nodes[i].router.disconnect(j as PeerId);
            self.nodes[j].router.disconnect(i as PeerId);
        }
        let new: Vec<_> = now_links.difference(&self.links).copied().collect();
        self.links = now_links;
        let mut queue = VecDeque::new();
        for (i, j) in new {
            let oi = self.nodes[i].router.connect(j as PeerId, self.now);
            queue.extend(oi.send.into_iter().map(|(to, m)| (i, to as usize, m)));
            let oj = self.nodes[j].router.connect(i as PeerId, self.now);
            queue.extend(oj.send.into_iter().map(|(to, m)| (j, to as usize, m)));
        }
        self.pump(queue);
        if self.now.is_multiple_of(3600) {
            let now = self.now;
            for n in &mut self.nodes {
                n.router.expire(now);
            }
        }
    }

    fn place(&mut self, i: usize, x: f64, y: f64) {
        self.nodes[i].x = x;
        self.nodes[i].y = y;
    }
}

fn got_text(events: &[Event], text: &str) -> bool {
    events.iter().any(|e| matches!(e, Event::Message(StoredMessage { content: MessageContent::Text(t), .. }) if t == text))
}

#[test]
fn message_hops_across_a_crowd_and_receipt_comes_back() {
    let n = 40;
    let mut w = World::new(n, 0x5EED_1234_ABCD);
    let (alice, bob) = (0, n - 1);
    w.place(alice, 20.0, 20.0);
    w.place(bob, 980.0, 980.0);

    // They exchanged QR codes some other day.
    let bob_card = w.nodes[bob].engine.my_card();
    let alice_card = w.nodes[alice].engine.my_card();
    let bob_t = w.nodes[alice]
        .engine
        .add_contact(&bob_card, "Bob", T0)
        .unwrap();
    w.nodes[bob]
        .engine
        .add_contact(&alice_card, "Alice", T0)
        .unwrap();

    let (_, packets) = w.nodes[alice]
        .engine
        .send_text(&bob_t, "Parkın öbür ucundan selam!", T0)
        .unwrap();
    w.originate(alice, packets);

    let mut delivered_at = None;
    let mut receipt_at = None;
    for tick in 0..2000 {
        w.step();
        if delivered_at.is_none() && got_text(&w.nodes[bob].events, "Parkın öbür ucundan selam!")
        {
            delivered_at = Some(tick);
        }
        if receipt_at.is_none()
            && w.nodes[alice]
                .events
                .iter()
                .any(|e| matches!(e, Event::Delivered { .. }))
        {
            receipt_at = Some(tick);
            break;
        }
    }
    let delivered = delivered_at.expect("message must reach Bob through the crowd");
    let receipt = receipt_at.expect("delivery receipt must come back");
    println!("delivered after {delivered} min, receipt after {receipt} min");

    // Relays carried the packets but could open none of them.
    for (i, node) in w.nodes.iter().enumerate() {
        if i != alice && i != bob {
            assert_eq!(
                node.opened, 0,
                "node {i} opened a packet that was not for it"
            );
            assert!(node.events.is_empty());
        }
    }
    let carriers = w
        .nodes
        .iter()
        .filter(|n| n.router.stored_packets() > 0)
        .count();
    assert!(carriers > 2, "packets should have spread through the crowd");
}

#[test]
fn group_message_reaches_scattered_members() {
    let n = 35;
    let mut w = World::new(n, 0xC0FF_EE00_1111);
    let (admin, m1, m2) = (0, 17, 34);
    w.place(admin, 500.0, 500.0);
    w.place(m1, 10.0, 990.0);
    w.place(m2, 990.0, 10.0);
    let c1 = w.nodes[m1].engine.my_card();
    let c2 = w.nodes[m2].engine.my_card();
    let t1 = w.nodes[admin].engine.add_contact(&c1, "", T0).unwrap();
    let t2 = w.nodes[admin].engine.add_contact(&c2, "", T0).unwrap();

    let (info, invites) = w.nodes[admin]
        .engine
        .create_group("Festival", &[t1, t2], T0)
        .unwrap();
    w.originate(admin, invites);
    let (_, packets) = w.nodes[admin]
        .engine
        .send_group_text(&info.id, "Sahne önünde buluşalım", T0)
        .unwrap();
    w.originate(admin, packets);

    let mut done = false;
    for _ in 0..2000 {
        w.step();
        if got_text(&w.nodes[m1].events, "Sahne önünde buluşalım")
            && got_text(&w.nodes[m2].events, "Sahne önünde buluşalım")
        {
            done = true;
            break;
        }
    }
    assert!(
        done,
        "both scattered members must receive the group message"
    );

    // Now m1 answers the group; m2 has never met m1.
    let (_, packets) = w.nodes[m1]
        .engine
        .send_group_text(&info.id, "Tamam!", w.now)
        .unwrap();
    w.originate(m1, packets);
    let mut done = false;
    for _ in 0..2000 {
        w.step();
        if got_text(&w.nodes[m2].events, "Tamam!") && got_text(&w.nodes[admin].events, "Tamam!") {
            done = true;
            break;
        }
    }
    assert!(done, "member-to-member group message must arrive");
}
