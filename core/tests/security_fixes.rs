//! Regression tests for the 0.5.0 security review: replayed packets, contact
//! request limits and group members writing directly.

use pippop_core::*;

const T0: u64 = 1_800_000_000;
const DAY: u64 = 24 * 3600;

fn deliver(to: &mut Engine, packets: &[Packet], now: u64) -> (Vec<Event>, Vec<Packet>) {
    let mut events = Vec::new();
    let mut outgoing = Vec::new();
    for p in packets {
        if let Some(out) = to.receive(p, now) {
            events.extend(out.events);
            outgoing.extend(out.outgoing);
        }
    }
    (events, outgoing)
}

fn texts(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Message(StoredMessage {
                content: MessageContent::Text(t),
                ..
            }) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

/// A relay re-wraps an old envelope body into a fresh packet, as anyone
/// carrying it could.
fn rewrap(packets: &[Packet], now: u64) -> Vec<Packet> {
    packets
        .iter()
        .map(|p| Packet::new(p.body.clone(), now, 3600))
        .collect()
}

fn restart(e: &Engine) -> Engine {
    Engine::import_state(&e.export_state()).unwrap()
}

#[test]
fn deleted_message_does_not_come_back_when_replayed() {
    let mut alice = Engine::new();
    let mut bob = Engine::new();
    let bob_t = alice.add_contact(&bob.my_card(), "", T0).unwrap();
    let alice_t = bob.add_contact(&alice.my_card(), "", T0).unwrap();
    let (_, packets) = alice.send_text(&bob_t, "gizli", T0).unwrap();
    let (events, _) = deliver(&mut bob, &packets, T0 + 1);
    assert_eq!(texts(&events), ["gizli"]);
    let conv = Conversation::Direct(alice_t);
    let id = bob.messages(&conv)[0].id.clone();
    bob.delete_message(&conv, &id).unwrap();

    // Same process, then after a restart, then 40 days later.
    let later = T0 + 40 * DAY;
    assert!(texts(&deliver(&mut bob, &rewrap(&packets, T0 + 2), T0 + 2).0).is_empty());
    let mut bob = restart(&bob);
    assert!(texts(&deliver(&mut bob, &rewrap(&packets, later), later).0).is_empty());
    assert!(bob.messages(&conv).is_empty());
}

#[test]
fn replayed_first_message_is_dropped_even_if_the_message_was_kept() {
    // Without the pre-key record, a played-back first message opens a new
    // session (which also replays control messages such as SessionReset).
    let mut alice = Engine::new();
    let mut bob = Engine::new();
    let bob_t = alice.add_contact(&bob.my_card(), "", T0).unwrap();
    bob.add_contact(&alice.my_card(), "", T0).unwrap();
    let (_, packets) = alice.send_text(&bob_t, "bir", T0).unwrap();
    deliver(&mut bob, &packets, T0);
    let mut bob = restart(&bob);
    let replay = rewrap(&packets, T0 + 5 * DAY);
    let out = bob.receive(&replay[0], T0 + 5 * DAY).unwrap();
    assert!(out.events.is_empty());
    // The conversation still works afterwards.
    let (_, p) = alice.send_text(&bob_t, "iki", T0 + 6 * DAY).unwrap();
    assert_eq!(texts(&deliver(&mut bob, &p, T0 + 6 * DAY).0), ["iki"]);
}

#[test]
fn expired_disappearing_message_does_not_come_back() {
    let mut a = Engine::new();
    let mut b = Engine::new();
    let bt = a.add_contact(&b.my_card(), "", T0).unwrap();
    let at = b.add_contact(&a.my_card(), "", T0).unwrap();
    let (_, p) = a
        .set_timer(&Conversation::Direct(bt.clone()), 60, T0)
        .unwrap();
    deliver(&mut b, &p, T0);
    let (_, msg) = a.send_text(&bt, "kaybolacak", T0 + 1).unwrap();
    deliver(&mut b, &msg, T0 + 1);
    assert!(!b.purge_expired(T0 + 100).is_empty());
    let mut b = restart(&b);
    let later = T0 + 10 * DAY;
    assert!(texts(&deliver(&mut b, &rewrap(&msg, later), later).0).is_empty());
    assert!(texts_of(&b, &Conversation::Direct(at)).is_empty());
}

#[test]
fn deleted_group_message_does_not_come_back() {
    let mut a = Engine::new();
    let mut b = Engine::new();
    let bt = a.add_contact(&b.my_card(), "", T0).unwrap();
    b.add_contact(&a.my_card(), "", T0).unwrap();
    let (info, invites) = a.create_group("g", &[bt], T0).unwrap();
    deliver(&mut b, &invites, T0);
    let (_, p) = a.send_group_text(&info.id, "grup gizli", T0 + 1).unwrap();
    assert_eq!(texts(&deliver(&mut b, &p, T0 + 1).0), ["grup gizli"]);
    let conv = Conversation::Group(info.id.clone());
    let id = b.messages(&conv)[0].id.clone();
    b.delete_message(&conv, &id).unwrap();
    let mut b = restart(&b);
    let later = T0 + 3 * DAY;
    assert!(texts(&deliver(&mut b, &rewrap(&p, later), later).0).is_empty());
    assert!(b.messages(&conv).is_empty());
}

#[test]
fn renewed_copy_is_still_confirmed_after_restart() {
    // The sender renews undelivered packets; if our receipt was lost we must
    // answer the renewed copy again, also after a restart.
    let mut a = Engine::new();
    let mut b = Engine::new();
    let bt = a.add_contact(&b.my_card(), "", T0).unwrap();
    b.add_contact(&a.my_card(), "", T0).unwrap();
    let (_, p) = a.send_text(&bt, "x", T0).unwrap();
    let (_, receipts) = deliver(&mut b, &p, T0);
    assert_eq!(receipts.len(), 1);
    let mut b = restart(&b);
    let renewed: Vec<Packet> = p
        .iter()
        .map(|q| Packet::new(q.body.clone(), T0 + 20 * DAY, 30 * DAY))
        .collect();
    let (events, receipts) = deliver(&mut b, &renewed, T0 + 20 * DAY);
    assert!(texts(&events).is_empty());
    assert_eq!(receipts.len(), 1, "receipt sent again");
    // Only once: anyone can re-wrap an old body, and a receipt for every
    // copy would show who the recipient is.
    let (_, receipts) = deliver(&mut b, &rewrap(&p, T0 + 21 * DAY), T0 + 21 * DAY);
    assert!(receipts.is_empty(), "no second receipt for a replayed copy");
}

#[test]
fn strangers_are_limited() {
    let mut me = Engine::new();
    // One stranger may leave at most 20 messages.
    let mut eve = Engine::new();
    let me_t = eve.add_contact(&me.my_card(), "", T0).unwrap();
    let mut shown = 0;
    for i in 0..30 {
        let (_, p) = eve.send_text(&me_t, &format!("spam {i}"), T0 + i).unwrap();
        shown += texts(&deliver(&mut me, &p, T0 + i).0).len();
    }
    assert_eq!(shown, 20);

    // At most 50 open requests: the oldest go first.
    let first_t = eve.my_token();
    for i in 0..55 {
        let mut s = Engine::new();
        let t = s.add_contact(&me.my_card(), "", T0).unwrap();
        let (_, p) = s.send_text(&t, "selam", T0 + 100 + i).unwrap();
        deliver(&mut me, &p, T0 + 100 + i);
    }
    let requests: Vec<_> = me
        .contacts(T0)
        .into_iter()
        .filter(|c| c.status == ContactStatus::Request)
        .collect();
    assert_eq!(requests.len(), 50);
    assert!(requests.iter().all(|c| c.token != first_t));

    // Unanswered requests disappear after 30 days.
    let removed = me.purge_expired(T0 + 31 * DAY);
    assert_eq!(removed.len(), 50);
    assert!(me.contacts(T0).is_empty());
}

#[test]
fn group_member_writing_directly_becomes_a_request() {
    // Alice (admin) knows Bob and Carol; Bob and Carol do not know each other.
    let mut alice = Engine::new();
    let mut bob = Engine::new();
    let mut carol = Engine::new();
    let bt = alice.add_contact(&bob.my_card(), "", T0).unwrap();
    let ct = alice.add_contact(&carol.my_card(), "", T0).unwrap();
    bob.add_contact(&alice.my_card(), "", T0).unwrap();
    carol.add_contact(&alice.my_card(), "", T0).unwrap();
    let (_, invites) = alice.create_group("g", &[bt, ct], T0).unwrap();
    deliver(&mut bob, &invites, T0);
    deliver(&mut carol, &invites, T0);

    let carol_t = carol.my_token();
    let bob_t = bob.my_token();
    let status = |e: &Engine, t: &Token| {
        e.contacts(T0)
            .into_iter()
            .find(|c| &c.token == t)
            .map(|c| c.status)
    };
    assert_eq!(status(&bob, &carol_t), Some(ContactStatus::GroupOnly));
    let (_, p) = carol.send_text(&bob_t, "özelden selam", T0 + 1).unwrap();
    let (events, _) = deliver(&mut bob, &p, T0 + 1);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::ContactRequest { token } if *token == carol_t))
    );
    assert_eq!(status(&bob, &carol_t), Some(ContactStatus::Request));
    // Still a request after a restart.
    let bob = restart(&bob);
    assert_eq!(status(&bob, &carol_t), Some(ContactStatus::Request));
}

fn texts_of(e: &Engine, c: &Conversation) -> Vec<String> {
    e.messages(c)
        .iter()
        .filter_map(|m| match &m.content {
            MessageContent::Text(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_blocked_member_does_not_stop_a_membership_change() {
    let mut alice = Engine::new();
    let mut bob = Engine::new();
    let mut carol = Engine::new();
    let bt = alice.add_contact(&bob.my_card(), "", T0).unwrap();
    let ct = alice.add_contact(&carol.my_card(), "", T0).unwrap();
    bob.add_contact(&alice.my_card(), "", T0).unwrap();
    carol.add_contact(&alice.my_card(), "", T0).unwrap();
    let (info, invites) = alice
        .create_group("g", &[bt.clone(), ct.clone()], T0)
        .unwrap();
    deliver(&mut bob, &invites, T0);
    deliver(&mut carol, &invites, T0);
    alice.block_contact(&ct).unwrap();
    // Removing Carol must still reach Bob.
    let (_, packets) = alice
        .update_group_members(&info.id, &[], &[ct], T0 + 10)
        .expect("a blocked member is skipped, not an error");
    assert!(!packets.is_empty());
    deliver(&mut bob, &packets, T0 + 10);
    let g = bob.groups().into_iter().find(|g| g.id == info.id).unwrap();
    assert_eq!(g.members.len(), 2);
}

#[test]
fn a_stranger_cannot_put_us_in_a_group_without_asking() {
    let mut me = Engine::new();
    let mut stranger = Engine::new();
    let mt = stranger.add_contact(&me.my_card(), "", T0).unwrap();
    let (info, invites) = stranger
        .create_group("g", std::slice::from_ref(&mt), T0)
        .unwrap();
    let (events, _) = deliver(&mut me, &invites, T0);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::GroupInvite(i) if i.group_id == info.id))
    );
    assert!(me.groups().is_empty(), "not joined yet");
    assert_eq!(me.group_invites().len(), 1);
    // A message sent to the group meanwhile waits too.
    let (_, packets) = stranger.send_group_text(&info.id, "selam", T0 + 1).unwrap();
    let (events, _) = deliver(&mut me, &packets, T0 + 1);
    assert!(texts(&events).is_empty());
    // Still waiting after a restart; accepting opens the waiting message.
    let mut me = restart(&me);
    assert_eq!(me.group_invites().len(), 1);
    let out = me.accept_group_invite(&info.id, T0 + 2).unwrap();
    assert!(
        out.events
            .iter()
            .any(|e| matches!(e, Event::GroupJoined(_)))
    );
    assert_eq!(texts(&out.events), ["selam"]);
    assert_eq!(me.groups().len(), 1);
    assert!(me.group_invites().is_empty());
}

#[test]
fn a_declined_invite_leaves_nothing_behind() {
    let mut me = Engine::new();
    let mut stranger = Engine::new();
    let mt = stranger.add_contact(&me.my_card(), "", T0).unwrap();
    let (info, invites) = stranger.create_group("g", &[mt], T0).unwrap();
    deliver(&mut me, &invites, T0);
    me.decline_group_invite(&info.id).unwrap();
    assert!(me.groups().is_empty());
    assert!(me.group_invites().is_empty());
    assert!(me.contacts(T0).is_empty(), "the inviter is forgotten");
}
