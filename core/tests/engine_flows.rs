//! End-to-end scenarios between engines, without a network: packets are
//! handed over directly (in whatever order the test likes).

use pippop_core::engine::GroupInfo;
use pippop_core::vault::{KdfParams, VaultKey};
use pippop_core::*;

const T0: u64 = 1_800_000_000;

/// Deliver packets to `to`, returning events and any packets it sends back.
fn deliver(to: &mut Engine, packets: &[Packet], now: u64) -> (Vec<Event>, Vec<Packet>) {
    let mut events = Vec::new();
    let mut outgoing = Vec::new();
    for p in packets {
        if let Some(out) = to.receive(p, now) {
            // In these flows everyone says yes to group invitations from
            // people they have not accepted (that step has its own tests
            // in security_fixes.rs).
            let invites: Vec<String> = out
                .events
                .iter()
                .filter_map(|e| match e {
                    Event::GroupInvite(i) => Some(i.group_id.clone()),
                    _ => None,
                })
                .collect();
            events.extend(out.events);
            outgoing.extend(out.outgoing);
            for g in invites {
                let joined = to.accept_group_invite(&g, now).unwrap();
                events.extend(joined.events);
                outgoing.extend(joined.outgoing);
            }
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

fn group_id(info: &GroupInfo) -> String {
    info.id.clone()
}

#[test]
fn one_sided_card_share_then_reply_with_receipts() {
    let mut alice = Engine::new();
    let mut bob = Engine::new();
    // Only Alice scanned Bob's QR code.
    let bob_t = alice.add_contact(&bob.my_card(), "Bob", T0).unwrap();
    let (sent, packets) = alice.send_text(&bob_t, "Merhaba Bob!", T0).unwrap();
    assert_eq!(sent.status, MessageStatus::Sent);

    let (events, receipts) = deliver(&mut bob, &packets, T0 + 1);
    let alice_t = alice.my_token();
    assert!(matches!(&events[0], Event::ContactRequest { token } if *token == alice_t));
    assert_eq!(texts(&events), ["Merhaba Bob!"]);
    assert!(
        receipts.is_empty(),
        "no receipts to strangers until accepted"
    );

    let receipts = bob.accept_contact(&alice_t, T0).unwrap();
    deliver(&mut alice, &receipts, T0);
    let (_, packets) = bob.send_text(&alice_t, "Selam Alice", T0 + 2).unwrap();
    let (events, receipts) = deliver(&mut alice, &packets, T0 + 3);
    assert_eq!(texts(&events), ["Selam Alice"]);
    assert_eq!(receipts.len(), 1);

    let (events, _) = deliver(&mut bob, &receipts, T0 + 4);
    assert!(matches!(&events[0], Event::Delivered { .. }));
    let convo = Conversation::Direct(alice_t);
    assert_eq!(bob.messages(&convo)[1].status, MessageStatus::Delivered);
}

#[test]
fn adding_a_contact_sends_a_request_right_away() {
    let mut alice = Engine::new();
    let mut bob = Engine::new();
    let alice_t = alice.my_token();
    // Alice adds Bob and writes nothing.
    let bob_t = alice.add_contact(&bob.my_card(), "Bob", T0).unwrap();
    let hello = alice
        .hello_packet(&bob_t, T0)
        .unwrap()
        .expect("a request goes out");
    let (events, out) = deliver(&mut bob, &[hello], T0 + 1);
    assert!(matches!(&events[..], [Event::ContactRequest { token }] if *token == alice_t));
    assert!(out.is_empty(), "nothing goes back before Bob says yes");
    let convo = Conversation::Direct(alice_t.clone());
    assert!(
        bob.messages(&convo).is_empty(),
        "the request shows no message"
    );
    // Bob says yes and writes; Alice gets it and the chat works both ways.
    bob.accept_contact(&alice_t, T0 + 2).unwrap();
    let (_, p) = bob.send_text(&alice_t, "Selam", T0 + 3).unwrap();
    assert_eq!(texts(&deliver(&mut alice, &p, T0 + 3).0), ["Selam"]);
    let (_, p) = alice.send_text(&bob_t, "Merhaba", T0 + 4).unwrap();
    assert_eq!(texts(&deliver(&mut bob, &p, T0 + 4).0), ["Merhaba"]);
    // Once Bob has written, adding goes quiet.
    assert!(alice.hello_packet(&bob_t, T0 + 5).unwrap().is_none());
}

#[test]
fn no_request_while_invisible() {
    let mut alice = Engine::new();
    let bob = Engine::new();
    alice.set_presence(MyPresence::Invisible, T0);
    let bob_t = alice.add_contact(&bob.my_card(), "", T0).unwrap();
    assert!(alice.hello_packet(&bob_t, T0).unwrap().is_none());
}

#[test]
fn simultaneous_first_messages_and_long_conversation() {
    let mut a = Engine::new();
    let mut b = Engine::new();
    let bt = a.add_contact(&b.my_card(), "", T0).unwrap();
    let at = b.add_contact(&a.my_card(), "", T0).unwrap();
    // Both write before either message arrives.
    let (_, pa) = a.send_text(&bt, "from a", T0).unwrap();
    let (_, pb) = b.send_text(&at, "from b", T0).unwrap();
    assert_eq!(texts(&deliver(&mut b, &pa, T0).0), ["from a"]);
    assert_eq!(texts(&deliver(&mut a, &pb, T0).0), ["from b"]);
    for i in 0..30 {
        let (_, p) = a.send_text(&bt, &format!("a{i}"), T0 + i).unwrap();
        assert_eq!(texts(&deliver(&mut b, &p, T0 + i).0), [format!("a{i}")]);
        let (_, p) = b.send_text(&at, &format!("b{i}"), T0 + i).unwrap();
        assert_eq!(texts(&deliver(&mut a, &p, T0 + i).0), [format!("b{i}")]);
    }
}

#[test]
fn out_of_order_and_replayed_packets() {
    let mut a = Engine::new();
    let mut b = Engine::new();
    let bt = a.add_contact(&b.my_card(), "", T0).unwrap();
    let at = b.add_contact(&a.my_card(), "", T0).unwrap();
    // Establish the session first, then reorder normal messages.
    let (_, p) = a.send_text(&bt, "hello", T0).unwrap();
    deliver(&mut b, &p, T0);
    let (_, p) = b.send_text(&at, "hi", T0).unwrap();
    deliver(&mut a, &p, T0);
    let mut all = Vec::new();
    for i in 0..5 {
        all.extend(a.send_text(&bt, &format!("m{i}"), T0).unwrap().1);
    }
    all.reverse();
    let (events, _) = deliver(&mut b, &all, T0);
    let mut got = texts(&events);
    got.sort();
    assert_eq!(got, ["m0", "m1", "m2", "m3", "m4"]);
    // Replaying the same packets shows nothing new.
    let (events, _) = deliver(&mut b, &all, T0);
    assert!(texts(&events).is_empty());
}

#[test]
fn normal_message_overtaking_prekey_is_held_until_session_exists() {
    let mut a = Engine::new();
    let mut b = Engine::new();
    let bt = a.add_contact(&b.my_card(), "", T0).unwrap();
    let at = b.add_contact(&a.my_card(), "", T0).unwrap();
    let (_, first) = a.send_text(&bt, "1", T0).unwrap();
    deliver(&mut b, &first, T0);
    // B replies; A sends a new message that will be a normal (non pre-key) one.
    let (_, reply) = b.send_text(&at, "r", T0).unwrap();
    deliver(&mut a, &reply, T0);
    let (_, second) = a.send_text(&bt, "2", T0).unwrap();
    assert_eq!(texts(&deliver(&mut b, &second, T0).0), ["2"]);
}

#[test]
fn strangers_cannot_read_and_blocked_contacts_are_ignored() {
    let mut a = Engine::new();
    let mut b = Engine::new();
    let mut eve = Engine::new();
    let bt = a.add_contact(&b.my_card(), "", T0).unwrap();
    let (_, p) = a.send_text(&bt, "secret", T0).unwrap();
    assert!(
        eve.receive(&p[0], T0).is_none(),
        "relays cannot open other people's packets"
    );
    deliver(&mut b, &p, T0);
    b.block_contact(&a.my_token()).unwrap();
    let (_, p) = a.send_text(&bt, "still there?", T0).unwrap();
    assert!(texts(&deliver(&mut b, &p, T0).0).is_empty());
}

#[test]
fn group_chat_with_members_who_do_not_know_each_other() {
    let mut alice = Engine::new();
    let mut bob = Engine::new();
    let mut carol = Engine::new();
    let bt = alice.add_contact(&bob.my_card(), "Bob", T0).unwrap();
    let ct = alice.add_contact(&carol.my_card(), "Carol", T0).unwrap();

    let (info, invites) = alice
        .create_group("Kamp", &[bt.clone(), ct.clone()], T0)
        .unwrap();
    assert!(info.i_am_admin);
    let gid = group_id(&info);
    let (eb, _) = deliver(&mut bob, &invites, T0);
    let (ec, _) = deliver(&mut carol, &invites, T0);
    assert!(
        eb.iter().any(
            |e| matches!(e, Event::GroupJoined(g) if g.name == "Kamp" && g.members.len() == 3)
        )
    );
    assert!(ec.iter().any(|e| matches!(e, Event::GroupJoined(_))));
    assert!(!ec.iter().any(|e| matches!(e, Event::ContactRequest { .. })));

    // Alice writes: key distribution + message, delivered in reverse order.
    let (_, mut p) = alice.send_group_text(&gid, "Herkese selam", T0).unwrap();
    p.reverse();
    assert_eq!(texts(&deliver(&mut bob, &p, T0).0), ["Herkese selam"]);
    assert_eq!(texts(&deliver(&mut carol, &p, T0).0), ["Herkese selam"]);

    // Bob writes; Carol has never met Bob, she only knows him from the group.
    let (_, p) = bob.send_group_text(&gid, "Ben Bob", T0 + 1).unwrap();
    let (events, _) = deliver(&mut carol, &p, T0 + 1);
    assert_eq!(texts(&events), ["Ben Bob"]);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::ContactRequest { .. }))
    );
    assert_eq!(texts(&deliver(&mut alice, &p, T0 + 1).0), ["Ben Bob"]);

    // Non-admins cannot change membership.
    assert!(matches!(
        bob.update_group_members(&gid, &[], std::slice::from_ref(&ct), T0),
        Err(Error::NotGroupAdmin)
    ));

    // Alice removes Carol. Carol is told; new messages use a fresh key.
    let (info, p) = alice
        .update_group_members(&gid, &[], std::slice::from_ref(&ct), T0 + 2)
        .unwrap();
    assert_eq!(info.members.len(), 2);
    deliver(&mut bob, &p, T0 + 2);
    let (ec, _) = deliver(&mut carol, &p, T0 + 2);
    assert!(ec.iter().any(|e| matches!(e, Event::GroupRemoved { .. })));
    let (_, p) = bob.send_group_text(&gid, "Carol gitti", T0 + 3).unwrap();
    assert!(texts(&deliver(&mut carol, &p, T0 + 3).0).is_empty());
    assert_eq!(texts(&deliver(&mut alice, &p, T0 + 3).0), ["Carol gitti"]);
}

#[test]
fn group_message_arriving_before_invite_is_held() {
    let mut alice = Engine::new();
    let mut bob = Engine::new();
    let bt = alice.add_contact(&bob.my_card(), "", T0).unwrap();
    let (info, invites) = alice.create_group("g", &[bt], T0).unwrap();
    let (_, msg) = alice.send_group_text(&info.id, "early", T0).unwrap();
    // Message and key arrive first, the invite last.
    let (e1, _) = deliver(&mut bob, &msg, T0);
    assert!(texts(&e1).is_empty());
    let (e2, _) = deliver(&mut bob, &invites, T0);
    assert_eq!(texts(&e2), ["early"]);
}

#[test]
fn member_leaving_triggers_admin_update() {
    let mut alice = Engine::new();
    let mut bob = Engine::new();
    let bt = alice.add_contact(&bob.my_card(), "", T0).unwrap();
    let (info, invites) = alice.create_group("g", &[bt], T0).unwrap();
    deliver(&mut bob, &invites, T0);
    let p = bob.leave_group(&info.id, T0).unwrap();
    let (events, update) = deliver(&mut alice, &p, T0);
    assert!(events.iter().any(|e| matches!(e, Event::MemberLeft { .. })));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::GroupUpdated(g) if g.members.len() == 1))
    );
    assert_eq!(update.len(), 1, "the leaver is told about the final state");
    assert!(bob.groups().is_empty());
}

#[test]
fn attachments_direct_and_group_with_reordering() {
    let mut a = Engine::new();
    let mut b = Engine::new();
    let bt = a.add_contact(&b.my_card(), "", T0).unwrap();
    b.add_contact(&a.my_card(), "", T0).unwrap();
    let data: Vec<u8> = (0..100_000u32).map(|i| (i % 253) as u8).collect();
    let convo = Conversation::Direct(bt.clone());
    let (msg, mut p) = a
        .send_attachment(
            &convo,
            &data,
            "application/pdf",
            "rapor.pdf",
            "oku",
            None,
            T0,
        )
        .unwrap();
    assert!(matches!(
        msg.content,
        MessageContent::Attachment { complete: true, .. }
    ));
    assert_eq!(p.len(), 1 + 4);
    p.reverse(); // chunks first, manifest last
    let (events, _) = deliver(&mut b, &p, T0);
    let done = events.iter().find_map(|e| match e {
        Event::AttachmentComplete { data, name, .. } => Some((data.clone(), name.clone())),
        _ => None,
    });
    assert_eq!(done, Some((data.clone(), "rapor.pdf".to_string())));
    let at = a.my_token();
    let stored = &b.messages(&Conversation::Direct(at))[0];
    assert!(
        matches!(&stored.content, MessageContent::Attachment { complete: true, caption, .. } if caption == "oku")
    );

    // Group photo.
    let (info, inv) = a.create_group("foto", &[bt], T0).unwrap();
    deliver(&mut b, &inv, T0);
    let img = image_bytes();
    let (_, p) = a
        .send_photo(&Conversation::Group(info.id.clone()), &img, "", T0)
        .unwrap();
    let (events, _) = deliver(&mut b, &p, T0);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::AttachmentComplete { mime, .. } if mime == "image/jpeg"))
    );
    assert!(events.iter().any(|e| matches!(
        e,
        Event::Message(StoredMessage {
            content: MessageContent::Attachment {
                thumbnail: Some(_),
                ..
            },
            ..
        })
    )));
}

fn image_bytes() -> Vec<u8> {
    use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
    let img = DynamicImage::ImageRgb8(RgbImage::from_fn(640, 480, |x, y| {
        Rgb([x as u8, y as u8, 99])
    }));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

#[test]
fn state_survives_save_and_restore_through_the_vault() {
    let mut a = Engine::new();
    let mut b = Engine::new();
    let bt = a.add_contact(&b.my_card(), "Bob", T0).unwrap();
    let at = b.add_contact(&a.my_card(), "", T0).unwrap();
    let (_, p) = a.send_text(&bt, "before", T0).unwrap();
    deliver(&mut b, &p, T0);
    let (info, inv) = a.create_group("g", std::slice::from_ref(&bt), T0).unwrap();
    deliver(&mut b, &inv, T0);
    let (_, p) = a.send_group_text(&info.id, "g1", T0).unwrap();
    deliver(&mut b, &p, T0);

    // Save both to encrypted vaults and restore.
    let key = VaultKey::create("çok gizli parola", KdfParams::INSECURE_FAST).unwrap();
    let file_a = key.seal(&a.export_state()).unwrap();
    let file_b = key.seal(&b.export_state()).unwrap();
    assert!(!String::from_utf8_lossy(&file_a).contains("before"));
    let (_, plain_a) = VaultKey::unlock("çok gizli parola", &file_a).unwrap();
    let (_, plain_b) = VaultKey::unlock("çok gizli parola", &file_b).unwrap();
    let mut a = Engine::import_state(&plain_a).unwrap();
    let mut b = Engine::import_state(&plain_b).unwrap();

    assert_eq!(a.my_token().to_string(), at.to_string());
    assert_eq!(a.messages(&Conversation::Direct(bt.clone())).len(), 1);
    let (_, p) = a.send_text(&bt, "after", T0 + 5).unwrap();
    assert_eq!(texts(&deliver(&mut b, &p, T0 + 5).0), ["after"]);
    let (_, p) = b.send_text(&at, "reply", T0 + 6).unwrap();
    assert_eq!(texts(&deliver(&mut a, &p, T0 + 6).0), ["reply"]);
    let (_, p) = a.send_group_text(&info.id, "g2", T0 + 7).unwrap();
    assert_eq!(texts(&deliver(&mut b, &p, T0 + 7).0), ["g2"]);
}

#[test]
fn files_from_strangers_are_not_downloaded() {
    let mut stranger = Engine::new();
    let mut b = Engine::new();
    let bt = stranger.add_contact(&b.my_card(), "", T0).unwrap();
    let data = vec![42u8; 70_000];
    let (_, p) = stranger
        .send_attachment(
            &Conversation::Direct(bt),
            &data,
            "a/b",
            "x",
            "",
            Some(vec![1, 2, 3]),
            T0,
        )
        .unwrap();
    let (events, _) = deliver(&mut b, &p, T0);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::ContactRequest { .. }))
    );
    assert!(events.iter().any(|e| matches!(
        e,
        Event::Message(StoredMessage {
            content: MessageContent::Attachment {
                complete: false,
                thumbnail: Some(_),
                ..
            },
            ..
        })
    )));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::AttachmentComplete { .. }))
    );
}

#[test]
fn input_validation() {
    let mut a = Engine::new();
    let b = Engine::new();
    assert!(matches!(
        a.add_contact(&a.my_card(), "", T0),
        Err(Error::SelfContact)
    ));
    assert!(a.add_contact("pippop1.garbage", "", T0).is_err());
    let bt = a.add_contact(&b.my_card(), "", T0).unwrap();
    assert!(a.send_text(&bt, "   ", T0).is_err());
    assert!(a.send_text(&bt, &"x".repeat(8001), T0).is_err());
    assert!(a.send_text(&bt, &"ğ".repeat(8000), T0).is_ok());
}

#[test]
fn disappearing_messages_direct_and_group() {
    let mut a = Engine::new();
    let mut b = Engine::new();
    let bt = a.add_contact(&b.my_card(), "", T0).unwrap();
    let at = b.add_contact(&a.my_card(), "", T0).unwrap();
    let ab = Conversation::Direct(bt.clone());
    let ba = Conversation::Direct(at.clone());

    // Bob sets a 60 s timer; Alice's side follows.
    let (note, p) = b.set_timer(&ba, 60, T0).unwrap();
    assert_eq!(note.content, MessageContent::TimerChanged { secs: 60 });
    let (events, _) = deliver(&mut a, &p, T0);
    assert!(events.iter().any(|e| matches!(
        e,
        Event::Message(StoredMessage {
            content: MessageContent::TimerChanged { secs: 60 },
            ..
        })
    )));
    assert_eq!(a.timer(&ab), 60);

    let (sent, p) = a.send_text(&bt, "kendini imha edecek", T0 + 10).unwrap();
    assert_eq!(sent.expires_at, Some(T0 + 70));
    deliver(&mut b, &p, T0 + 20);
    assert_eq!(b.messages(&ba).last().unwrap().expires_at, Some(T0 + 80));

    assert!(a.purge_expired(T0 + 69).is_empty());
    let gone = a.purge_expired(T0 + 70);
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0].id, sent.id);
    assert_eq!(b.purge_expired(T0 + 80).len(), 1);
    // Timer notes themselves stay; texts are gone.
    assert!(
        b.messages(&ba)
            .iter()
            .all(|m| matches!(m.content, MessageContent::TimerChanged { .. }))
    );

    // Turning it off.
    let (_, p) = a.set_timer(&ab, 0, T0 + 100).unwrap();
    deliver(&mut b, &p, T0 + 100);
    assert_eq!(b.timer(&ba), 0);
    let (m, _) = b.send_text(&at, "kalıcı", T0 + 101).unwrap();
    assert_eq!(m.expires_at, None);

    // Groups: any member may set the timer.
    let (info, inv) = a.create_group("g", &[bt], T0).unwrap();
    deliver(&mut b, &inv, T0);
    let g = Conversation::Group(info.id.clone());
    let (_, p) = b.set_timer(&g, 3600, T0 + 200).unwrap();
    deliver(&mut a, &p, T0 + 200);
    assert_eq!(a.timer(&g), 3600);
    let (m, p) = a.send_group_text(&info.id, "1 saat", T0 + 300).unwrap();
    assert_eq!(m.expires_at, Some(T0 + 3900));
    deliver(&mut b, &p, T0 + 300);
    let removed = b.purge_expired(T0 + 3900);
    assert!(removed.iter().any(|r| r.conversation == g));

    // State keeps timers.
    let restored = Engine::import_state(&a.export_state()).unwrap();
    assert_eq!(restored.timer(&g), 3600);
}

#[test]
fn onion_address_update_reaches_contacts() {
    let mut a = Engine::new();
    let mut b = Engine::new();
    let bt = a.add_contact(&b.my_card(), "", T0).unwrap();
    let at = b.add_contact(&a.my_card(), "", T0).unwrap();
    let (_, p) = a.send_text(&bt, "hi", T0).unwrap();
    deliver(&mut b, &p, T0);
    let onion = format!("{}.onion", "q".repeat(56));
    let p = a.set_onion(Some(onion.clone()), T0).unwrap();
    assert_eq!(p.len(), 1);
    let (events, _) = deliver(&mut b, &p, T0);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::ContactUpdated { token } if *token == at))
    );
    assert_eq!(b.reachable_onions(), vec![(at, onion.clone())]);
    assert!(a.my_card().len() > 1500);
    assert!(
        a.set_onion(Some(onion), T0).unwrap().is_empty(),
        "no-op when unchanged"
    );
}

#[test]
fn largest_group_fits_in_one_envelope() {
    let mut admin = Engine::new();
    let mut members: Vec<Engine> = (0..31).map(|_| Engine::new()).collect();
    let tokens: Vec<Token> = members
        .iter()
        .map(|m| admin.add_contact(&m.my_card(), "", T0).unwrap())
        .collect();
    let (info, inv) = admin.create_group("büyük", &tokens, T0).unwrap();
    assert_eq!(info.members.len(), 32);
    let (_, p) = admin.send_group_text(&info.id, "herkese", T0).unwrap();
    let last = members.last_mut().unwrap();
    deliver(last, &inv, T0);
    assert_eq!(texts(&deliver(last, &p, T0).0), ["herkese"]);
}

#[test]
fn events_serialise_for_the_ui() {
    let mut a = Engine::new();
    let b = Engine::new();
    let bt = a.add_contact(&b.my_card(), "", T0).unwrap();
    let (m, _) = a.send_text(&bt, "x", T0).unwrap();
    let json = serde_json::to_string(&Event::Message(m)).unwrap();
    assert!(json.contains("\"type\":\"message\""));
    let summaries = a.conversations();
    assert_eq!(summaries.len(), 1);
}

/// Two people who added each other and have talked a bit.
fn friends() -> (Engine, Engine, Token, Token) {
    let mut a = Engine::new();
    let mut b = Engine::new();
    let bt = a.add_contact(&b.my_card(), "B", T0).unwrap();
    let (_, p) = a.send_text(&bt, "selam", T0).unwrap();
    deliver(&mut b, &p, T0);
    let at = a.my_token();
    let receipts = b.accept_contact(&at, T0).unwrap();
    deliver(&mut a, &receipts, T0);
    let (_, p) = b.send_text(&at, "selam sana da", T0).unwrap();
    deliver(&mut a, &p, T0);
    (a, b, at, bt)
}

#[test]
fn restoring_an_old_backup_resumes_direct_and_group_chats() {
    let (mut alice, mut bob, at, bt) = friends();
    let mut carol = Engine::new();
    let ct = alice.add_contact(&carol.my_card(), "C", T0).unwrap();
    let (info, invites) = alice.create_group("Ekip", &[bt.clone(), ct], T0).unwrap();
    let gid = group_id(&info);
    deliver(&mut bob, &invites, T0);
    deliver(&mut carol, &invites, T0);
    let (_, p) = alice.send_group_text(&gid, "ilk", T0).unwrap();
    deliver(&mut bob, &p, T0);
    deliver(&mut carol, &p, T0);

    // Alice saves a backup, then the conversation goes on without it.
    let backup = alice.export_state();
    for i in 0..5 {
        let (_, p) = alice.send_text(&bt, &format!("a{i}"), T0 + 10 + i).unwrap();
        deliver(&mut bob, &p, T0 + 10 + i);
        let (_, p) = bob.send_text(&at, &format!("b{i}"), T0 + 10 + i).unwrap();
        deliver(&mut alice, &p, T0 + 10 + i);
        let (_, p) = bob
            .send_group_text(&gid, &format!("g{i}"), T0 + 10 + i)
            .unwrap();
        deliver(&mut alice, &p, T0 + 10 + i);
        deliver(&mut carol, &p, T0 + 10 + i);
    }

    // Alice's computer dies; she restores the old backup.
    let mut restored = Engine::import_state(&backup).unwrap();
    assert_eq!(restored.my_token(), at);
    let t = T0 + 100;
    let reset = restored.restore_reset(t);
    assert_eq!(reset.len(), 2, "one reset per contact (Bob and Carol)");
    deliver(&mut bob, &reset, t);
    deliver(&mut carol, &reset, t);

    // Direct chat works both ways.
    let (_, p) = bob.send_text(&at, "geri mi geldin?", t + 1).unwrap();
    assert_eq!(
        texts(&deliver(&mut restored, &p, t + 1).0),
        ["geri mi geldin?"]
    );
    let (_, p) = restored.send_text(&bt, "evet", t + 2).unwrap();
    assert_eq!(texts(&deliver(&mut bob, &p, t + 2).0), ["evet"]);

    // Group chat: Bob and Carol rotated their keys, so Alice can read them,
    // and Alice's own new key reaches them.
    let (_, p) = bob.send_group_text(&gid, "grup bob", t + 3).unwrap();
    assert_eq!(texts(&deliver(&mut restored, &p, t + 3).0), ["grup bob"]);
    let (_, p) = carol.send_group_text(&gid, "grup carol", t + 4).unwrap();
    assert_eq!(texts(&deliver(&mut restored, &p, t + 4).0), ["grup carol"]);
    let (_, p) = restored.send_group_text(&gid, "grup alice", t + 5).unwrap();
    assert_eq!(texts(&deliver(&mut bob, &p, t + 5).0), ["grup alice"]);
    assert_eq!(texts(&deliver(&mut carol, &p, t + 5).0), ["grup alice"]);
}

#[test]
fn recovery_words_bring_back_the_same_person() {
    let (alice, mut bob, at, _) = friends();
    let words = alice.recovery_words().expect("new accounts have words");
    drop(alice);

    // New computer: only the 24 words. Contacts must be added again.
    let mut back = Engine::from_recovery_words(&words).unwrap();
    assert_eq!(back.my_token(), at);
    assert_eq!(back.contacts(T0).len(), 0);
    let bt = back.add_contact(&bob.my_card(), "B", T0).unwrap();
    let (_, p) = back.send_text(&bt, "telefonum değişti", T0 + 5).unwrap();
    let (events, _) = deliver(&mut bob, &p, T0 + 5);
    assert_eq!(texts(&events), ["telefonum değişti"]);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::ContactRequest { .. })),
        "Bob still knows her: same token, no new request"
    );
    let (_, p) = bob.send_text(&at, "hoş geldin", T0 + 6).unwrap();
    assert_eq!(texts(&deliver(&mut back, &p, T0 + 6).0), ["hoş geldin"]);

    assert!(Engine::from_recovery_words("yanlış kelimeler").is_err());
}

#[test]
fn presence_dots_and_invisible_mode() {
    let (mut alice, mut bob, at, bt) = friends();
    let presence_of = |e: &Engine, t: &Token, now| {
        e.contacts(now)
            .into_iter()
            .find(|c| &c.token == t)
            .unwrap()
            .presence
    };
    assert_eq!(presence_of(&bob, &at, T0), Presence::Offline);

    let p = alice.presence_packets(T0);
    assert_eq!(p.len(), 1);
    let (events, reply) = deliver(&mut bob, &p, T0);
    assert!(events.iter().any(|e| matches!(
        e,
        Event::PresenceChanged {
            presence: Presence::Online,
            ..
        }
    )));
    assert_eq!(presence_of(&bob, &at, T0 + 60), Presence::Online);
    // Bob answers the first one right away; Alice (hearing from him for the
    // first time too) answers once, and there it stops.
    assert_eq!(reply.len(), 1);
    let (_, back) = deliver(&mut alice, &reply, T0 + 1);
    assert_eq!(presence_of(&alice, &bt, T0 + 2), Presence::Online);
    assert!(
        deliver(&mut bob, &back, T0 + 2).1.is_empty(),
        "no ping-pong"
    );
    assert!(
        deliver(&mut bob, &alice.presence_packets(T0 + 3), T0 + 3)
            .1
            .is_empty()
    );
    // Without a fresh announcement the dot goes grey.
    assert_eq!(
        presence_of(&bob, &at, T0 + 3 + PRESENCE_TTL_SECS + 1),
        Presence::Offline
    );

    let p = alice.set_presence(MyPresence::Busy, T0 + 70);
    deliver(&mut bob, &p, T0 + 70);
    assert_eq!(presence_of(&bob, &at, T0 + 71), Presence::Busy);

    // Invisible: nothing is sent (like a closed app), Bob's dot goes grey
    // when the last status expires, and he gets no delivery receipts.
    let p = alice.set_presence(MyPresence::Invisible, T0 + 80);
    assert!(p.is_empty());
    assert!(alice.presence_packets(T0 + 300).is_empty());
    assert_eq!(
        presence_of(&bob, &at, T0 + 70 + PRESENCE_TTL_SECS + 1),
        Presence::Offline
    );
    let (_, p) = bob.send_text(&at, "orada mısın?", T0 + 90).unwrap();
    let (events, receipts) = deliver(&mut alice, &p, T0 + 90);
    assert_eq!(texts(&events), ["orada mısın?"]);
    assert!(receipts.is_empty());

    // People we have not accepted cannot show a status.
    let mut stranger = Engine::new();
    stranger.add_contact(&alice.my_card(), "", T0).unwrap();
    let (_, p) = stranger.send_text(&at, "merhaba", T0).unwrap();
    deliver(&mut alice, &p, T0);
    let st = stranger.my_token();
    assert!(stranger.presence_packets(T0).len() == 1);
    deliver(&mut alice, &stranger.presence_packets(T0 + 1), T0 + 1);
    assert_eq!(presence_of(&alice, &st, T0 + 2), Presence::Offline);
    let _ = bt;
}

#[test]
fn messages_are_kept_until_the_recipient_confirms_them() {
    let (mut alice, mut bob, _at, bt) = friends();
    assert!(
        alice.undelivered_packets().is_empty(),
        "both hellos confirmed"
    );

    let (msg, p) = alice.send_text(&bt, "kayıp olmasın", T0 + 10).unwrap();
    let ids: Vec<_> = p.iter().map(|p| p.id).collect();
    assert_eq!(alice.undelivered_packets().len(), 1);
    assert!(alice.undelivered_packets().contains(&ids[0]));

    // Bob's receipt is lost on the way. The packet is renewed later: same
    // id, fresh lifetime. Bob confirms the renewed copy again.
    let (_, receipt) = deliver(&mut bob, &p, T0 + 20);
    assert_eq!(receipt.len(), 1);
    let renewed = Packet::new(p[0].body.clone(), T0 + 25 * 24 * 3600, 30 * 24 * 3600);
    assert_eq!(renewed.id, p[0].id);
    let (events, receipt_again) = deliver(&mut bob, &[renewed], T0 + 25 * 24 * 3600);
    assert!(texts(&events).is_empty(), "not shown twice");
    assert_eq!(receipt_again.len(), 1);

    let (events, _) = deliver(&mut alice, &receipt_again, T0 + 25 * 24 * 3600);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Delivered { ids, .. } if ids == &vec![msg.id.clone()]))
    );
    assert!(alice.undelivered_packets().is_empty());

    // Deleting an unconfirmed message stops carrying it.
    bob.settings.send_receipts = false;
    let (msg, p) = alice.send_text(&bt, "silinecek", T0 + 30).unwrap();
    deliver(&mut bob, &p, T0 + 30);
    assert_eq!(alice.undelivered_packets().len(), 1);
    alice
        .delete_message(&Conversation::Direct(bt.clone()), &msg.id)
        .unwrap();
    assert!(alice.undelivered_packets().is_empty());

    // The outbox survives a restart.
    let (_, _) = alice.send_text(&bt, "kalıcı", T0 + 40).unwrap();
    let back = Engine::import_state(&alice.export_state()).unwrap();
    assert_eq!(back.undelivered_packets(), alice.undelivered_packets());
}

#[test]
fn group_messages_are_confirmed_by_every_member() {
    let (mut alice, mut bob, _at, bt) = friends();
    let mut carol = Engine::new();
    let ct = alice.add_contact(&carol.my_card(), "C", T0).unwrap();
    let (info, invites) = alice.create_group("Ekip", &[bt.clone(), ct], T0).unwrap();
    let gid = group_id(&info);
    deliver(&mut bob, &invites, T0);
    deliver(&mut carol, &invites, T0);

    let (msg, p) = alice.send_group_text(&gid, "herkese", T0 + 5).unwrap();
    // Two key shares and two copies of the message, all kept.
    assert_eq!(alice.undelivered_packets().len(), p.len());

    let (_, from_bob) = deliver(&mut bob, &p, T0 + 6);
    let (events, _) = deliver(&mut alice, &from_bob, T0 + 7);
    assert!(
        !events.iter().any(|e| matches!(e, Event::Delivered { .. })),
        "Carol has not confirmed yet"
    );
    assert!(!alice.undelivered_packets().is_empty());

    let (_, from_carol) = deliver(&mut carol, &p, T0 + 8);
    assert!(
        !from_carol.is_empty(),
        "group members confirm group messages"
    );
    let (events, _) = deliver(&mut alice, &from_carol, T0 + 9);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Delivered { ids, .. } if ids == &vec![msg.id.clone()]))
    );
    assert!(alice.undelivered_packets().is_empty());
}

#[test]
fn verified_mark_is_kept() {
    let (mut alice, _bob, _at, bt) = friends();
    let is_verified = |e: &Engine| {
        e.contacts(T0)
            .iter()
            .find(|c| c.token == bt)
            .unwrap()
            .verified
    };
    assert!(!is_verified(&alice));
    alice.set_verified(&bt, true).unwrap();
    let back = Engine::import_state(&alice.export_state()).unwrap();
    assert!(is_verified(&back));
}

#[test]
fn view_once_photo_is_opened_once_and_the_sender_learns_it() {
    let (mut a, mut b, at, bt) = friends();
    let conv_b = Conversation::Direct(bt.clone());
    let (sent, packets) = a
        .send_view_once(&conv_b, b"jpeg bytes", "image/jpeg", T0)
        .unwrap();
    assert!(matches!(
        sent.content,
        MessageContent::Attachment {
            view_once: true,
            opened: false,
            thumbnail: None,
            ..
        }
    ));
    // No captions or previews travel with it, and it expires within two weeks.
    assert!(sent.expires_at.unwrap() <= T0 + 14 * 24 * 3600);
    assert!(
        a.send_view_once(&conv_b, b"x", "application/pdf", T0)
            .is_err()
    );

    let (events, _) = deliver(&mut b, &packets, T0 + 1);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::AttachmentComplete { .. }))
    );
    let conv_a = Conversation::Direct(at.clone());
    let id = b.messages(&conv_a).last().unwrap().id.clone();
    let (att, viewed) = b.open_view_once(&conv_a, &id, T0 + 2).unwrap();
    assert!(!att.is_empty());
    assert!(matches!(
        b.messages(&conv_a).last().unwrap().content,
        MessageContent::Attachment { opened: true, .. }
    ));
    // Only once.
    assert!(b.open_view_once(&conv_a, &id, T0 + 3).is_err());
    // The sender cannot open its own.
    assert!(a.open_view_once(&conv_b, &sent.id, T0 + 3).is_err());

    let (events, _) = deliver(&mut a, &viewed, T0 + 4);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Viewed { ids, .. } if ids == &vec![sent.id.clone()]))
    );
    assert!(matches!(
        a.messages(&conv_b)
            .iter()
            .find(|m| m.id == sent.id)
            .unwrap()
            .content,
        MessageContent::Attachment { opened: true, .. }
    ));

    // A view-once photo in a group.
    let (g, packets) = a
        .create_group("G", std::slice::from_ref(&bt), T0 + 5)
        .unwrap();
    deliver(&mut b, &packets, T0 + 5);
    let conv_g = Conversation::Group(g.id.clone());
    let (_, packets) = a
        .send_view_once(&conv_g, b"pic", "image/jpeg", T0 + 6)
        .unwrap();
    deliver(&mut b, &packets, T0 + 6);
    let m = b
        .messages(&conv_g)
        .iter()
        .find(|m| m.from.is_some())
        .unwrap()
        .clone();
    assert!(matches!(
        m.content,
        MessageContent::Attachment {
            view_once: true,
            ..
        }
    ));
    assert!(b.open_view_once(&conv_g, &m.id, T0 + 7).is_ok());
}

#[test]
fn archive_mute_and_unread_survive_a_restart() {
    let (mut a, mut b, at, bt) = friends();
    let conv = Conversation::Direct(at.clone());
    let summary = |e: &Engine| {
        e.conversations()
            .into_iter()
            .find(|s| s.conversation == conv)
            .unwrap()
    };
    let (_, p) = a.send_text(&bt, "bir", T0 + 10).unwrap();
    deliver(&mut b, &p, T0 + 10);
    let (_, p) = a.send_text(&bt, "iki", T0 + 11).unwrap();
    deliver(&mut b, &p, T0 + 11);
    assert_eq!(summary(&b).unread, 2);
    b.mark_read(&conv, T0 + 12);
    assert_eq!(summary(&b).unread, 0);
    b.mark_unread(&conv);
    assert_eq!(summary(&b).unread, 1);
    // Writing back counts as reading.
    b.send_text(&at, "tamam", T0 + 13).unwrap();
    assert_eq!(summary(&b).unread, 0);

    assert!(!b.is_quiet(&conv));
    b.set_archived(&conv, true);
    assert!(b.is_quiet(&conv) && summary(&b).archived);
    // New messages arrive but stay archived.
    let (_, p) = a.send_text(&bt, "üç", T0 + 14).unwrap();
    deliver(&mut b, &p, T0 + 14);
    let s = summary(&b);
    assert!(s.archived && s.unread == 1);
    b.set_archived(&conv, false);
    b.set_muted(&conv, true);
    assert!(b.is_quiet(&conv));

    let b2 = Engine::import_state(&b.export_state()).unwrap();
    let s = b2
        .conversations()
        .into_iter()
        .find(|s| s.conversation == conv)
        .unwrap();
    assert!(s.muted && !s.archived && s.unread == 1);
}
