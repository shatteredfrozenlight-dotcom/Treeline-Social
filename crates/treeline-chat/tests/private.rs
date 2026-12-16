//! DMs and group chats: delivered to the right people, readable by nobody else.

use std::collections::VecDeque;

use treeline_chat::client::{ChatClient, ChatEvent, GroupChange, GroupId, ROTATE_AFTER_MESSAGES};
use treeline_chat::relay::EnvelopeStore;
use treeline_chat::seal::Envelope;
use treeline_chat::ChatError;
use treeline_core::identity::{Identity, KeyKind};

const T0: u64 = 1_790_000_000;
const BITS: u8 = 6;

struct Person {
    id: Identity,
    chat: ChatClient,
    events: Vec<ChatEvent>,
}

fn person(kind: KeyKind) -> Person {
    let id = Identity::generate(kind, T0);
    let mut chat = ChatClient::new(&id, T0).unwrap();
    chat.pow_bits = BITS;
    Person { id, chat, events: vec![] }
}

fn key(p: &Person) -> [u8; 32] {
    p.id.id()
}

/// Everyone meets everyone (adds each other as contacts).
fn meet_all(ps: &mut [Person]) {
    let keys: Vec<_> = ps.iter().map(|p| p.chat.keys().clone()).collect();
    for p in ps.iter_mut() {
        for k in &keys {
            if k.owner_id() != p.id.id() {
                p.chat.add_contact(k).unwrap();
            }
        }
    }
}

/// Floods envelopes to every device (like the mesh does), following replies,
/// until quiet. Returns everything a relay-only observer saw.
fn flood(ps: &mut [Person], start: Vec<Envelope>, now: u64) -> Vec<Envelope> {
    let mut queue: VecDeque<Envelope> = start.into();
    let mut observed = Vec::new();
    while let Some(env) = queue.pop_front() {
        observed.push(env.clone());
        for p in ps.iter_mut() {
            let r = p.chat.receive(&env, now);
            p.events.extend(r.events);
            queue.extend(r.replies);
        }
    }
    observed
}

fn messages(p: &Person) -> Vec<String> {
    p.events
        .iter()
        .filter_map(|e| match e {
            ChatEvent::Message { text, .. } | ChatEvent::GroupMessage { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

// ---------- Direct messages ----------

#[test]
fn dm_arrives_with_sent_received_and_delivered_times() {
    let mut ps = vec![person(KeyKind::Human), person(KeyKind::Human), person(KeyKind::Human)];
    meet_all(&mut ps);
    let bob = key(&ps[1]);
    let (id, env) = ps[0].chat.send_message(&bob, "Same spot Saturday?", vec![], T0).unwrap();
    flood(&mut ps, vec![env], T0 + 90);

    assert!(ps[1].events.iter().any(|e| matches!(e,
        ChatEvent::Message { text, sent_at, received_at, .. } if text == "Same spot Saturday?" && *sent_at == T0 && *received_at == T0 + 90)));
    let d = ps[0].chat.delivery(&id).unwrap();
    assert_eq!((d.sent_at, d.delivered_at), (T0, Some(T0 + 90)));
    assert!(ps[0].events.iter().any(|e| matches!(e, ChatEvent::Delivered { .. })));
    assert!(messages(&ps[2]).is_empty(), "carol, on the same mesh, sees nothing");
}

#[test]
fn long_conversation_ratchets_and_replays_are_ignored() {
    let mut ps = vec![person(KeyKind::Human), person(KeyKind::Human)];
    meet_all(&mut ps);
    let (a, b) = (key(&ps[0]), key(&ps[1]));
    let mut last = None;
    for i in 0..30 {
        let (from, to) = if i % 3 == 0 { (1, a) } else { (0, b) };
        let (_, env) = ps[from].chat.send_message(&to, &format!("message {i}"), vec![], T0 + i).unwrap();
        last = Some(env.clone());
        flood(&mut ps, vec![env], T0 + i);
    }
    let total = messages(&ps[0]).len() + messages(&ps[1]).len();
    assert_eq!(total, 30, "every message decrypted, in both directions");
    let before = messages(&ps[1]).len();
    flood(&mut ps, vec![last.unwrap()], T0 + 100); // replay
    assert_eq!(messages(&ps[1]).len(), before);
}

#[test]
fn first_message_reaches_someone_who_was_out_of_range() {
    // Bob has never added Alice. Alice has Bob's keys (heard on the mesh).
    let mut alice = person(KeyKind::Human);
    let mut bob = person(KeyKind::Human);
    alice.chat.learn_keys(bob.chat.keys()).unwrap();
    let (_, env) = alice.chat.send_message(&key(&bob), "Hi, we met at the garden cleanup", vec![], T0).unwrap();

    // A stranger's phone carries it for an hour, unable to read it.
    let mut carrier = EnvelopeStore::new(100);
    carrier.min_pow_bits = BITS;
    assert_eq!(carrier.accept(&env, 0, T0), Ok(true));
    let mut stranger = person(KeyKind::Human);
    let r = stranger.chat.receive(&env, T0);
    assert!(r.events.is_empty() && !r.was_for_us);

    // Bob comes into range of the carrier later.
    let (copy, hops) = carrier.to_share(T0 + 3_600).pop().unwrap();
    assert_eq!(hops, 1);
    let r = bob.chat.receive(&copy, T0 + 3_600);
    assert!(r.was_for_us);
    assert!(matches!(&r.events[0], ChatEvent::Message { from, text, .. } if *from == key(&alice) && text.starts_with("Hi, we met")));
    assert_eq!(r.replies.len(), 1, "Bob's phone sends a delivered receipt");
}

#[test]
fn relays_learn_nothing_about_who_or_what() {
    let mut ps = vec![person(KeyKind::Human), person(KeyKind::Human)];
    meet_all(&mut ps);
    let bob = key(&ps[1]);
    let (_, short) = ps[0].chat.send_message(&bob, "ok", vec![], T0).unwrap();
    let (_, longer) = ps[0].chat.send_message(&bob, "Meet at the dock at 6:30, bring the thermos and the spare paddle", vec![], T0).unwrap();

    for env in [&short, &longer] {
        let bytes = env.encode().unwrap();
        for secret in [
            &ps[0].id.id()[..],
            &ps[1].id.id()[..],
            &ps[0].chat.keys().olm_identity[..],
            &ps[1].chat.keys().olm_identity[..],
            &ps[1].chat.keys().envelope[..],
            b"thermos",
        ] {
            assert!(!contains(&bytes, secret), "envelope leaks something");
        }
    }
    assert_eq!(short.ct.len(), longer.ct.len(), "lengths are padded to the same size");
    assert_ne!(short.enc, longer.enc, "no stable identifier links two messages");
}

#[test]
fn ai_accounts_cannot_dm() {
    let mut ps = vec![person(KeyKind::Human), person(KeyKind::Machine)];
    meet_all(&mut ps);
    let (alice, bot) = (key(&ps[0]), key(&ps[1]));
    assert_eq!(ps[0].chat.send_message(&bot, "hi", vec![], T0).unwrap_err(), ChatError::MachineNotAllowed);
    assert_eq!(ps[1].chat.send_message(&alice, "hi", vec![], T0).unwrap_err(), ChatError::MachineNotAllowed);
}

#[test]
fn tampered_envelope_is_rejected_by_relays_and_recipient() {
    let mut ps = vec![person(KeyKind::Human), person(KeyKind::Human)];
    meet_all(&mut ps);
    let bob = key(&ps[1]);
    let (_, mut env) = ps[0].chat.send_message(&bob, "hello", vec![], T0).unwrap();
    env.ct[10] ^= 1;
    let r = ps[1].chat.receive(&env, T0);
    assert!(r.events.is_empty() && !r.was_for_us);
}

// ---------- Groups ----------

fn group_of(ps: &mut [Person], members: &[usize], machines: bool) -> GroupId {
    let ids: Vec<[u8; 32]> = members.iter().map(|i| key(&ps[*i])).collect();
    let p0 = &mut ps[0];
    let (admin_id, admin_chat) = (&p0.id, &mut p0.chat);
    let (gid, envs) = admin_chat.create_group(admin_id, "Garden crew", &ids, machines, T0).unwrap();
    flood(ps, envs, T0);
    gid
}

#[test]
fn group_messages_reach_members_only() {
    // 0 = admin, 1 & 2 members, 3 outsider who knows everyone, 4 nobody.
    let mut ps: Vec<Person> = (0..5).map(|_| person(KeyKind::Human)).collect();
    meet_all(&mut ps[..4]);
    let gid = group_of(&mut ps, &[1, 2], false);
    for i in [1, 2] {
        assert!(ps[i].events.iter().any(|e| matches!(e, ChatEvent::GroupJoined { members: 3, .. })));
    }
    let (_, envs) = ps[1].chat.send_group(&gid, "Bring gloves Saturday", vec![], T0 + 10).unwrap();
    let observed = flood(&mut ps, envs, T0 + 10);

    assert_eq!(messages(&ps[0]), vec!["Bring gloves Saturday"]);
    assert_eq!(messages(&ps[2]), vec!["Bring gloves Saturday"]);
    assert!(messages(&ps[3]).is_empty(), "a contact who isn't in the group reads nothing");
    assert!(messages(&ps[4]).is_empty());
    for e in observed {
        assert!(!contains(&e.encode().unwrap(), b"gloves"));
        assert!(!contains(&e.encode().unwrap(), &gid));
    }
}

#[test]
fn removed_member_is_locked_out() {
    let mut ps: Vec<Person> = (0..3).map(|_| person(KeyKind::Human)).collect();
    meet_all(&mut ps);
    let gid = group_of(&mut ps, &[1, 2], false);
    let (_, envs) = ps[1].chat.send_group(&gid, "before", vec![], T0 + 1).unwrap();
    flood(&mut ps, envs, T0 + 1);
    assert_eq!(messages(&ps[2]), vec!["before"]);

    let carol = key(&ps[2]);
    let p0 = &mut ps[0];
    let (admin_id, admin_chat) = (&p0.id, &mut p0.chat);
    let envs = admin_chat.remove_member(admin_id, &gid, &carol, T0 + 2).unwrap();
    flood(&mut ps, envs, T0 + 2);
    assert_eq!(ps[1].chat.group_epoch(&gid), Some(2));
    assert_eq!(ps[1].chat.group_members(&gid).unwrap().len(), 2);

    let (_, envs) = ps[1].chat.send_group(&gid, "after", vec![], T0 + 3).unwrap();
    flood(&mut ps, envs, T0 + 3);
    assert_eq!(messages(&ps[0]), vec!["before", "after"]);
    assert_eq!(messages(&ps[2]), vec!["before"], "carol can't read anything sent after she was removed");

    // Carol was told (build 46), so the group is gone from her phone...
    assert!(ps[2].chat.group_state(&gid).is_none());
    assert!(ps[2].chat.send_group(&gid, "I'm still here", vec![], T0 + 4).is_err());
}

/// A phone that missed the news (or ignores it) and posts with the old
/// keys: nobody accepts it.
#[test]
fn a_removed_member_with_old_keys_is_ignored() {
    let mut ps: Vec<Person> = (0..3).map(|_| person(KeyKind::Human)).collect();
    meet_all(&mut ps);
    let gid = group_of(&mut ps, &[1, 2], false);
    let carol = key(&ps[2]);
    let p0 = &mut ps[0];
    let envs = p0.chat.remove_member(&p0.id, &gid, &carol, T0 + 2).unwrap();
    // Carol never hears about it.
    flood(&mut ps[..2], envs, T0 + 2);
    let (_, envs) = ps[2].chat.send_group(&gid, "I'm still here", vec![], T0 + 4).unwrap();
    flood(&mut ps, envs, T0 + 4);
    assert!(!messages(&ps[0]).contains(&"I'm still here".to_string()));
    assert!(!messages(&ps[1]).contains(&"I'm still here".to_string()));
}

#[test]
fn ai_members_only_where_allowed_and_always_labelled() {
    let mut ps = vec![person(KeyKind::Human), person(KeyKind::Human), person(KeyKind::Machine)];
    meet_all(&mut ps);
    let (bob, bot) = (key(&ps[1]), key(&ps[2]));
    let p0 = &mut ps[0];
    let (admin_id, admin_chat) = (&p0.id, &mut p0.chat);
    assert!(admin_chat.create_group(admin_id, "No bots", &[bob, bot], false, T0).is_err());

    let gid = group_of(&mut ps, &[1, 2], true);
    let (_, envs) = ps[2].chat.send_group(&gid, "Summary: gloves, 9am, north gate", vec![], T0 + 5).unwrap();
    flood(&mut ps, envs, T0 + 5);
    assert!(ps[1].events.iter().any(|e| matches!(e, ChatEvent::GroupMessage { from_machine: true, from, .. } if *from == bot)));
}

/// Someone Bob never paired with (they may only have his keys from the
/// mesh) can't put him in a group: the invite waits for his yes, like a
/// message from someone not paired back, and a no is final. (Before build
/// 45 it was dropped, which also lost invites from people Bob met but
/// hadn't scanned back.)
#[test]
fn invites_from_non_contacts_wait_for_a_yes() {
    let mut ps = vec![person(KeyKind::Human), person(KeyKind::Human)];
    // The stranger (0) knows Bob's keys, but Bob never added them.
    let bob_keys = ps[1].chat.keys().clone();
    ps[0].chat.learn_keys(&bob_keys).unwrap();
    let bob = key(&ps[1]);
    let p0 = &mut ps[0];
    let (admin_id, admin_chat) = (&p0.id, &mut p0.chat);
    let (_, envs) = admin_chat.create_group(admin_id, "Free stuff!!", &[bob], false, T0).unwrap();
    flood(&mut ps, envs, T0);
    assert!(ps[1].events.iter().any(|e| matches!(e, ChatEvent::GroupInvite { name, .. } if name == "Free stuff!!")));
    assert!(!ps[1].events.iter().any(|e| matches!(e, ChatEvent::GroupJoined { .. })), "never joined without a yes");
    let gid = ps[1].chat.group_invites()[0].0;
    assert!(ps[1].chat.decline_invite(&gid));
    assert!(ps[1].chat.group_invites().is_empty());
    // Asking again doesn't bring it back.
    let p0 = &mut ps[0];
    let (admin_id, admin_chat) = (&p0.id, &mut p0.chat);
    let envs = admin_chat.add_member(admin_id, &gid, &bob, T0 + 5).unwrap_or_default();
    flood(&mut ps, envs, T0 + 5);
    assert!(ps[1].chat.group_invites().is_empty());
}

#[test]
fn keys_rotate_and_late_keys_still_work() {
    let mut ps: Vec<Person> = (0..3).map(|_| person(KeyKind::Human)).collect();
    meet_all(&mut ps);
    let gid = group_of(&mut ps, &[1, 2], false);
    let mut rotations = 0;
    for i in 0..(ROTATE_AFTER_MESSAGES + 5) {
        let (_, envs) = ps[1].chat.send_group(&gid, &format!("m{i}"), vec![], T0 + 10).unwrap();
        if envs.len() > 1 {
            rotations += 1;
        }
        // Deliver the message envelope before the key envelopes: out of order.
        let mut envs = envs;
        envs.reverse();
        flood(&mut ps, envs, T0 + 10);
    }
    assert_eq!(rotations, 1, "the sender key was replaced after {ROTATE_AFTER_MESSAGES} messages");
    assert_eq!(messages(&ps[2]).len() as u32, ROTATE_AFTER_MESSAGES + 5, "every message readable, even when it beat its key");
}

#[test]
fn recorded_first_message_cannot_be_replayed_later() {
    let mut alice = person(KeyKind::Human);
    let mut bob = person(KeyKind::Human);
    alice.chat.learn_keys(bob.chat.keys()).unwrap();
    let (_, env) = alice.chat.send_message(&key(&bob), "first contact", vec![], T0).unwrap();
    assert_eq!(bob.chat.receive(&env, T0).events.len(), 1);

    // Bob's device forgets processed envelopes (as it does once they expire)...
    bob.chat.prune(u64::MAX);
    // ...and an attacker replays the recorded envelope while it's still valid.
    assert!(bob.chat.receive(&env, T0 + 60).events.is_empty(), "replayed first message refused");
    // After expiry it isn't even opened.
    assert!(bob.chat.receive(&env, env.expires_at).events.is_empty());
}

// ---------- surviving a restart ----------

/// "Restarts" a person: their chat state goes through the encrypted vault.
fn restart(p: &mut Person, vault_key: &[u8; 32]) {
    let sealed = p.chat.save(vault_key).unwrap();
    let mut chat = ChatClient::restore(&p.id, &sealed, vault_key).unwrap();
    chat.pow_bits = BITS;
    p.chat = chat;
}

#[test]
fn private_messages_keep_working_after_both_sides_restart() {
    let mut ps = vec![person(KeyKind::Human), person(KeyKind::Human)];
    meet_all(&mut ps);
    let b = key(&ps[1]);
    let a = key(&ps[0]);
    let (_, e) = ps[0].chat.send_message(&b, "before the restart", vec![], T0).unwrap();
    flood(&mut ps, vec![e], T0);
    let (_, e) = ps[1].chat.send_message(&a, "got it", vec![], T0 + 1).unwrap();
    flood(&mut ps, vec![e], T0 + 1);

    let k = [7u8; 32];
    restart(&mut ps[0], &k);
    restart(&mut ps[1], &k);

    let (_, e) = ps[0].chat.send_message(&b, "after the restart", vec![], T0 + 10).unwrap();
    flood(&mut ps, vec![e], T0 + 10);
    let (_, e) = ps[1].chat.send_message(&a, "still here", vec![], T0 + 11).unwrap();
    flood(&mut ps, vec![e], T0 + 11);
    assert!(messages(&ps[1]).contains(&"after the restart".to_string()));
    assert!(messages(&ps[0]).contains(&"still here".to_string()));
}

#[test]
fn a_message_seen_before_a_restart_is_not_shown_again() {
    let mut ps = vec![person(KeyKind::Human), person(KeyKind::Human)];
    meet_all(&mut ps);
    let b = key(&ps[1]);
    let (_, e) = ps[0].chat.send_message(&b, "once", vec![], T0).unwrap();
    flood(&mut ps, vec![e.clone()], T0);
    restart(&mut ps[1], &[9u8; 32]);
    ps[1].events.clear();
    flood(&mut ps, vec![e], T0 + 5); // the mesh hands it over again
    assert!(messages(&ps[1]).is_empty(), "a replayed message stays hidden after a restart");
}

#[test]
fn group_chats_survive_a_restart() {
    let mut ps = vec![person(KeyKind::Human), person(KeyKind::Human), person(KeyKind::Human)];
    meet_all(&mut ps);
    let members = vec![key(&ps[1]), key(&ps[2])];
    let p0 = &mut ps[0];
    let (gid, envs) = p0.chat.create_group(&p0.id, "Cabin trip", &members, false, T0).unwrap();
    flood(&mut ps, envs, T0);
    let (_, envs) = ps[1].chat.send_group(&gid, "who's bringing the canoe", vec![], T0 + 1).unwrap();
    flood(&mut ps, envs, T0 + 1);

    let k = [3u8; 32];
    for p in ps.iter_mut() {
        restart(p, &k);
        p.events.clear();
    }
    let (_, envs) = ps[2].chat.send_group(&gid, "me", vec![], T0 + 20).unwrap();
    flood(&mut ps, envs, T0 + 20);
    let (_, envs) = ps[0].chat.send_group(&gid, "great", vec![], T0 + 21).unwrap();
    flood(&mut ps, envs, T0 + 21);
    assert!(messages(&ps[0]).contains(&"me".to_string()));
    assert!(messages(&ps[1]).contains(&"me".to_string()));
    assert!(messages(&ps[2]).contains(&"great".to_string()));
    let _: GroupId = gid;
}

#[test]
fn the_vault_refuses_a_wrong_key_a_changed_file_or_someone_else() {
    let p = person(KeyKind::Human);
    let other = person(KeyKind::Human);
    let k = [1u8; 32];
    let sealed = p.chat.save(&k).unwrap();
    assert!(ChatClient::restore(&p.id, &sealed, &[2u8; 32]).is_err(), "wrong key");
    let mut changed = sealed.clone();
    let n = changed.len();
    changed[n - 5] ^= 1;
    assert!(ChatClient::restore(&p.id, &changed, &k).is_err(), "changed on disk");
    assert!(ChatClient::restore(&other.id, &sealed, &k).is_err(), "someone else's identity");
    // Nothing readable inside.
    assert!(!contains(&sealed, &p.chat.keys().envelope));
}

fn reactions(p: &Person) -> Vec<(Option<GroupId>, u8)> {
    p.events
        .iter()
        .filter_map(|e| match e {
            ChatEvent::Reaction { group, emoji, .. } => Some((*group, *emoji)),
            _ => None,
        })
        .collect()
}

#[test]
fn reactions_on_dms_and_group_messages() {
    let mut ps = vec![person(KeyKind::Human), person(KeyKind::Human), person(KeyKind::Human)];
    meet_all(&mut ps);
    let (a, b) = (key(&ps[0]), key(&ps[1]));
    let (mid, e) = ps[0].chat.send_message(&b, "Canoe's on the truck", vec![], T0).unwrap();
    flood(&mut ps, vec![e], T0);
    let e = ps[1].chat.react_dm(&a, &mid, 1, T0 + 1).unwrap();
    let seen = flood(&mut ps, vec![e], T0 + 1);
    assert_eq!(reactions(&ps[0]), vec![(None, 1)]);
    assert!(reactions(&ps[2]).is_empty(), "only the two of them see it");
    assert!(!seen.iter().any(|env| contains(&env.ct, &mid)), "the message id isn't visible to relays");

    let members = vec![key(&ps[1]), key(&ps[2])];
    let p0 = &mut ps[0];
    let (gid, envs) = p0.chat.create_group(&p0.id, "Paddlers", &members, false, T0).unwrap();
    flood(&mut ps, envs, T0 + 2);
    let (gm, envs) = ps[0].chat.send_group(&gid, "Lake's flat today", vec![], T0 + 3).unwrap();
    flood(&mut ps, envs, T0 + 3);
    let envs = ps[2].chat.react_group(&gid, &gm, 3, T0 + 4).unwrap();
    flood(&mut ps, envs, T0 + 4);
    assert!(reactions(&ps[0]).contains(&(Some(gid), 3)));
    assert!(reactions(&ps[1]).contains(&(Some(gid), 3)));
    assert!(ps[0].chat.react_dm(&b, &mid, 9, T0 + 5).is_err());
}

/// A phone carrying a group's mail hands it over in any order. The news
/// that you're in the group can come after the first messages; they must
/// still be read, not dropped. (Lost before build 24.)
#[test]
fn group_mail_that_arrives_before_the_invite_is_still_read() {
    let mut ps: Vec<Person> = (0..3).map(|_| person(KeyKind::Human)).collect();
    meet_all(&mut ps);
    let ids = [key(&ps[1]), key(&ps[2])];
    let p0 = &mut ps[0];
    let (gid, setup) = p0.chat.create_group(&p0.id, "Cabin", &ids, false, T0).unwrap();
    let (_, msg) = p0.chat.send_group(&gid, "Bring firewood", vec![], T0 + 1).unwrap();
    let parts = p0.chat.media_parts_group(&gid, [9; 32], b"a small file", T0 + 1).unwrap();

    // Member 1 gets the message and the file first, then the invite.
    let mut late: Vec<Envelope> = msg.into_iter().chain(parts).collect();
    late.extend(setup);
    for env in late {
        let r = ps[1].chat.receive(&env, T0 + 60);
        ps[1].events.extend(r.events);
    }
    assert_eq!(messages(&ps[1]), vec!["Bring firewood"]);
    assert!(ps[1].events.iter().any(|e| matches!(e, ChatEvent::MediaPart { bytes, .. } if bytes == b"a small file")));
}

/// Juniper joins a group before she has Alder's chat keys (they reach her
/// later, through others). Her group key goes to Alder as soon as his keys
/// arrive, so he can read her messages. (Build 45 fix: before, he was
/// skipped for good and never could.)
#[test]
fn a_member_whose_keys_arrive_late_still_gets_the_group_key() {
    // 0 = Rowan (admin), 1 = Juniper, 2 = Alder. Rowan knows both; Juniper
    // and Alder only know Rowan.
    let mut ps: Vec<Person> = (0..3).map(|_| person(KeyKind::Human)).collect();
    let (rk, jk, ak) = (ps[0].chat.keys().clone(), ps[1].chat.keys().clone(), ps[2].chat.keys().clone());
    ps[0].chat.add_contact(&jk).unwrap();
    ps[0].chat.add_contact(&ak).unwrap();
    ps[1].chat.add_contact(&rk).unwrap();
    ps[2].chat.add_contact(&rk).unwrap();
    let gid = group_of(&mut ps, &[1, 2], false);
    // Build 46: Rowan's phone hands everyone the members' chat keys with
    // the group, so Juniper and Alder reach each other straight away. (In
    // build 45 this was the "it only works like a two-way chat" bug.)
    let (_, envs) = ps[1].chat.send_group(&gid, "I'll bring the map", vec![], T0 + 10).unwrap();
    flood(&mut ps, envs, T0 + 10);
    assert!(messages(&ps[2]).contains(&"I'll bring the map".to_string()), "{:?}", messages(&ps[2]));
    let (_, envs) = ps[2].chat.send_group(&gid, "See you there", vec![], T0 + 30).unwrap();
    flood(&mut ps, envs, T0 + 30);
    assert!(messages(&ps[1]).contains(&"See you there".to_string()), "{:?}", messages(&ps[1]));
    let alder = key(&ps[2]);
    assert!(ps[1].chat.keys_owed_to(&alder, T0 + 40).is_empty(), "nothing left owed");
    let _ = ak;
}

// ---------- Build 46: owners, admins, settings, leaving ----------

fn updates(p: &Person) -> Vec<GroupChange> {
    p.events
        .iter()
        .flat_map(|e| match e {
            ChatEvent::GroupUpdated { changes, .. } => changes.clone(),
            _ => vec![],
        })
        .collect()
}

fn change(ps: &mut [Person], who: usize, now: u64, f: impl FnOnce(&Identity, &mut ChatClient) -> Result<(Vec<Envelope>, Vec<GroupChange>), ChatError>) -> Vec<GroupChange> {
    let p = &mut ps[who];
    let (envs, changes) = f(&p.id, &mut p.chat).unwrap();
    flood(ps, envs, now);
    changes
}

#[test]
fn an_admin_runs_the_group_but_cant_overrule_the_owner() {
    // 0 = Rowan (owner), 1 = Juniper, 2 = Alder, 3 = Birch.
    let mut ps: Vec<Person> = (0..4).map(|_| person(KeyKind::Human)).collect();
    meet_all(&mut ps);
    let gid = group_of(&mut ps, &[1, 2], false);
    let (rowan, juniper, alder, birch) = (key(&ps[0]), key(&ps[1]), key(&ps[2]), key(&ps[3]));

    // Rowan makes Juniper an admin; everyone sees it.
    let c = change(&mut ps, 0, T0 + 1, |id, c| c.set_admin(id, &gid, &juniper, true, T0 + 1));
    assert_eq!(c, vec![GroupChange::AdminOn(juniper)]);
    for p in &ps[1..3] {
        assert_eq!(p.chat.group_state(&gid).unwrap().admins, vec![juniper]);
        assert!(updates(p).contains(&GroupChange::AdminOn(juniper)));
    }

    // Juniper adds Birch, renames the group and describes it.
    change(&mut ps, 1, T0 + 2, |id, c| c.add_members(id, &gid, &[birch], T0 + 2));
    change(&mut ps, 1, T0 + 3, |id, c| c.edit_group(id, &gid, "Trail crew", "Saturday hikes", T0 + 3));
    for p in &ps {
        let st = p.chat.group_state(&gid).expect("everyone is in it, Birch too");
        assert_eq!((st.name.as_str(), st.about.as_str(), st.members.len()), ("Trail crew", "Saturday hikes", 4));
    }
    // Birch (added by Juniper, who he's never been sent keys by the owner
    // for) can talk with everyone straight away.
    let (_, envs) = ps[3].chat.send_group(&gid, "Hi all", vec![], T0 + 4).unwrap();
    flood(&mut ps, envs, T0 + 4);
    for p in &ps[0..3] {
        assert!(messages(p).contains(&"Hi all".to_string()));
    }

    // An admin can't remove the owner, make admins or close the group.
    let p1 = &mut ps[1];
    assert!(p1.chat.remove_members(&p1.id, &gid, &[rowan], T0 + 5).is_err());
    assert!(p1.chat.set_admin(&p1.id, &gid, &alder, true, T0 + 5).is_err());
    assert!(p1.chat.close_group(&p1.id, &gid, T0 + 5).is_err());
    // A plain member can't change anything.
    let p2 = &mut ps[2];
    assert!(p2.chat.edit_group(&p2.id, &gid, "Mine now", "", T0 + 5).is_err());
    assert!(p2.chat.remove_members(&p2.id, &gid, &[birch], T0 + 5).is_err());

    // Juniper removes Alder: Alder is told, the others carry on.
    change(&mut ps, 1, T0 + 6, |id, c| c.remove_members(id, &gid, &[alder], T0 + 6));
    assert!(ps[2].chat.group_state(&gid).is_none());
    assert!(updates(&ps[2]).contains(&GroupChange::Removed(alder)));
    assert_eq!(ps[0].chat.group_state(&gid).unwrap().members.len(), 3);
}

#[test]
fn a_forged_change_from_a_member_is_refused() {
    let mut ps: Vec<Person> = (0..3).map(|_| person(KeyKind::Human)).collect();
    meet_all(&mut ps);
    let gid = group_of(&mut ps, &[1, 2], false);
    let old = ps[2].chat.group_state(&gid).unwrap().clone();
    let mut new = old.clone();
    new.epoch += 1;
    new.signer = ps[2].id.public().clone();
    new.name = "Free stuff!!".into();
    assert!(!old.allows(&new), "a member can't rename");
    let mut new2 = old.clone();
    new2.epoch += 1;
    new2.signer = ps[2].id.public().clone();
    new2.owner = key(&ps[2]);
    assert!(!old.allows(&new2), "or take the group");
    let mut same = old.clone();
    same.signer = ps[0].id.public().clone();
    assert!(!old.allows(&same), "not newer");
}

#[test]
fn announcement_groups_only_take_messages_from_admins() {
    let mut ps: Vec<Person> = (0..3).map(|_| person(KeyKind::Human)).collect();
    meet_all(&mut ps);
    let gid = group_of(&mut ps, &[1, 2], false);
    change(&mut ps, 0, T0 + 1, |id, c| c.set_only_admins_post(id, &gid, true, T0 + 1));
    assert!(ps[1].chat.group_state(&gid).unwrap().only_admins_post);
    assert!(ps[1].chat.send_group(&gid, "can I?", vec![], T0 + 2).is_err());
    let (_, envs) = ps[0].chat.send_group(&gid, "Trail closed today", vec![], T0 + 3).unwrap();
    flood(&mut ps, envs, T0 + 3);
    assert!(messages(&ps[1]).contains(&"Trail closed today".to_string()));
    assert!(updates(&ps[2]).contains(&GroupChange::OnlyAdminsPost(true)));
}

#[test]
fn leaving_and_handing_the_group_on() {
    // 0 owner, 1 admin, 2 and 3 members.
    let mut ps: Vec<Person> = (0..4).map(|_| person(KeyKind::Human)).collect();
    meet_all(&mut ps);
    let gid = group_of(&mut ps, &[1, 2, 3], false);
    let (rowan, juniper, alder) = (key(&ps[0]), key(&ps[1]), key(&ps[2]));
    change(&mut ps, 0, T0 + 1, |id, c| c.set_admin(id, &gid, &juniper, true, T0 + 1));

    // Alder leaves: the others see it, and his phone forgets the group.
    let p2 = &mut ps[2];
    let envs = p2.chat.leave_group(&p2.id, &gid, T0 + 2).unwrap();
    flood(&mut ps, envs, T0 + 2);
    assert!(ps[2].chat.group_state(&gid).is_none());
    assert_eq!(ps[0].chat.group_state(&gid).unwrap().members.len(), 3);
    assert!(updates(&ps[3]).contains(&GroupChange::Left(alder)));
    // He can't read what's sent next.
    let (_, envs) = ps[3].chat.send_group(&gid, "after Alder", vec![], T0 + 3).unwrap();
    flood(&mut ps, envs, T0 + 3);
    assert!(!messages(&ps[2]).contains(&"after Alder".to_string()));
    assert!(messages(&ps[0]).contains(&"after Alder".to_string()));

    // The owner leaves: Juniper (the admin) owns it now.
    let p0 = &mut ps[0];
    let envs = p0.chat.leave_group(&p0.id, &gid, T0 + 4).unwrap();
    flood(&mut ps, envs, T0 + 4);
    let st = ps[1].chat.group_state(&gid).unwrap().clone();
    assert_eq!(st.owner, juniper);
    assert!(st.admins.is_empty() && !st.is_member(&rowan));
    assert!(updates(&ps[3]).contains(&GroupChange::Owner(juniper)));
    // And she can run it.
    change(&mut ps, 1, T0 + 5, |id, c| c.edit_group(id, &gid, "New name", "", T0 + 5));
    assert_eq!(ps[3].chat.group_state(&gid).unwrap().name, "New name");

    // Closing: nobody can send any more.
    change(&mut ps, 1, T0 + 6, |id, c| c.close_group(id, &gid, T0 + 6));
    assert!(ps[3].chat.group_state(&gid).unwrap().closed);
    assert!(ps[3].chat.send_group(&gid, "hello?", vec![], T0 + 7).is_err());
    assert!(ps[1].chat.send_group(&gid, "hello?", vec![], T0 + 7).is_err());
}

#[test]
fn group_roles_survive_a_restart() {
    let mut ps: Vec<Person> = (0..3).map(|_| person(KeyKind::Human)).collect();
    meet_all(&mut ps);
    let gid = group_of(&mut ps, &[1, 2], false);
    let juniper = key(&ps[1]);
    change(&mut ps, 0, T0 + 1, |id, c| c.set_admin(id, &gid, &juniper, true, T0 + 1));
    let vk = [7u8; 32];
    restart(&mut ps[1], &vk);
    assert_eq!(ps[1].chat.group_state(&gid).unwrap().admins, vec![juniper]);
    // Still an admin after the restart, and still able to act.
    change(&mut ps, 1, T0 + 2, |id, c| c.edit_group(id, &gid, "Renamed", "", T0 + 2));
    assert_eq!(ps[2].chat.group_state(&gid).unwrap().name, "Renamed");
}
