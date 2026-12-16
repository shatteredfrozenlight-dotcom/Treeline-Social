//! A Space from start to finish, with real Opus voice audio.

use treeline_core::identity::{Identity, KeyKind};
use treeline_spaces::host::{HandOutcome, SpaceHost};
use treeline_spaces::jitter::Playout;
use treeline_spaces::listener::SpaceListener;
use treeline_spaces::protocol::{AudioBody, AudioPacket, FloorRequest, RoomState, Signed, MAX_AUDIO_HOPS, MAX_SPEAKERS};
use treeline_spaces::recorder::OggOpusWriter;
use treeline_spaces::SpaceError;

const T0: u64 = 1_790_000_000;
const VOICE: &[u8] = include_bytes!("../../treeline-shield/tests/fixtures/voice.opus");

/// The Opus audio packets inside the test clip (skips the two header packets).
fn opus_packets() -> Vec<Vec<u8>> {
    let (mut pos, mut packets, mut cur) = (0, Vec::new(), Vec::new());
    while pos + 27 <= VOICE.len() {
        let nseg = VOICE[pos + 26] as usize;
        let lacing = &VOICE[pos + 27..pos + 27 + nseg];
        let mut off = pos + 27 + nseg;
        for &l in lacing {
            cur.extend_from_slice(&VOICE[off..off + l as usize]);
            off += l as usize;
            if l < 255 {
                packets.push(std::mem::take(&mut cur));
            }
        }
        pos = off;
    }
    packets.split_off(2)
}

fn human() -> Identity {
    Identity::generate(KeyKind::Human, T0)
}

struct Room {
    host_id: Identity,
    host: SpaceHost,
    state: Signed<RoomState>,
}

fn start(recording: bool) -> Room {
    let host_id = human();
    let (host, state) = SpaceHost::start(&host_id, "Community garden: spring planning", recording, T0).unwrap();
    Room { host_id, host, state }
}

fn listen(room: &mut Room, who: &Identity) -> SpaceListener {
    let ann = room.host.announce(&room.host_id).unwrap();
    let mut l = SpaceListener::join(who.public(), ann).unwrap();
    l.apply_state(room.state.clone()).unwrap();
    l
}

/// The host answers a floor request; every listener applies the new state.
fn floor(room: &mut Room, req: Signed<FloorRequest>, now: u64, everyone: &mut [&mut SpaceListener]) {
    if let Some(s) = room.host.handle_floor(&room.host_id, &req, now).unwrap() {
        room.state = s.clone();
        for l in everyone.iter_mut() {
            l.apply_state(s.clone()).unwrap();
        }
    }
}

#[test]
fn approval_is_the_default_and_real_audio_plays_back_exactly() {
    let mut room = start(false);
    let alice = human();
    let bob = human();
    let mut a = listen(&mut room, &alice);
    let mut b = listen(&mut room, &bob);
    assert!(!room.state.body.auto_approve, "approval by default");

    // Alice raises her hand: she waits for the host.
    let hand = a.raise_hand(&alice, T0 + 5).unwrap();
    assert_eq!(room.host.handle_hand(&room.host_id, &hand, true, T0 + 5).unwrap(), HandOutcome::Queued);
    assert_eq!(room.host.requests(T0 + 6).len(), 1);
    assert!(a.speak(&alice, vec![vec![0xf8, 1]], 0).is_err(), "can't speak before approval");

    let s = room.host.approve(&room.host_id, &alice.id(), T0 + 10).unwrap();
    assert!(a.apply_state(s.clone()).unwrap().became_speaker);
    b.apply_state(s).unwrap();
    let req = a.request_floor(&alice, T0 + 10).unwrap();
    let s = room.host.handle_floor(&room.host_id, &req, T0 + 10).unwrap().unwrap();
    assert!(a.apply_state(s.clone()).unwrap().got_floor);
    b.apply_state(s).unwrap();

    // Alice speaks 3 seconds of real Opus audio; Bob's device verifies and plays it.
    let source = opus_packets();
    assert!(source.len() > 100);
    let start_ms = (T0 + 10) * 1_000;
    let mut played = Vec::new();
    for (i, frame) in source.iter().enumerate() {
        let now = start_ms + i as u64 * 20;
        let pkt = a.speak(&alice, vec![frame.clone()], now).unwrap();
        b.receive_audio(&pkt, now + 15).unwrap();
        played.extend(b.playout(now + 15));
    }
    played.extend(b.playout(start_ms + 10_000));
    let frames: Vec<Vec<u8>> = played
        .into_iter()
        .map(|(_, p)| match p {
            Playout::Frame(f) => f,
            Playout::Lost => panic!("nothing was lost"),
        })
        .collect();
    assert_eq!(frames, source, "every frame played, in order, unchanged");
}

#[test]
fn auto_approve_covers_vouched_people_unless_opened_up() {
    let mut room = start(false);
    let (vouched, stranger) = (human(), human());
    let lv = listen(&mut room, &vouched);
    let ls = listen(&mut room, &stranger);
    room.host.set_auto_approve(&room.host_id, true, T0 + 1).unwrap();

    let h = lv.raise_hand(&vouched, T0 + 2).unwrap();
    assert!(matches!(room.host.handle_hand(&room.host_id, &h, true, T0 + 2).unwrap(), HandOutcome::Approved(_)));
    let h = ls.raise_hand(&stranger, T0 + 3).unwrap();
    assert_eq!(room.host.handle_hand(&room.host_id, &h, false, T0 + 3).unwrap(), HandOutcome::Queued, "unvouched still asks the host");

    // The host opens it up: the waiting stranger comes on stage.
    let s = room.host.set_vouched_only(&room.host_id, false, T0 + 4).unwrap();
    assert!(s.speaker(&stranger.id()).is_some());
}

#[test]
fn stage_holds_six_and_frees_a_spot_for_the_queue() {
    let mut room = start(false);
    room.host.set_auto_approve(&room.host_id, true, T0).unwrap();
    let people: Vec<Identity> = (0..7).map(|_| human()).collect();
    for p in &people {
        let l = listen(&mut room, p);
        let h = l.raise_hand(p, T0 + 1).unwrap();
        room.host.handle_hand(&room.host_id, &h, true, T0 + 1).unwrap();
    }
    assert_eq!(room.host.state().speakers.len(), MAX_SPEAKERS);
    assert_eq!(room.host.requests(T0 + 2).len(), 2, "two wait for a spot");
    let first = people[0].id();
    let s = room.host.move_to_audience(&room.host_id, &first, T0 + 3).unwrap();
    assert!(s.speaker(&first).is_none());
    assert_eq!(s.body.speakers.len(), MAX_SPEAKERS, "the next in line took the spot");
    assert!(room.host.move_to_audience(&room.host_id, &room.host_id.id(), T0 + 4).is_err(), "host stays on stage");
}

#[test]
fn ai_keys_never_host_request_or_speak() {
    let bot = Identity::generate(KeyKind::Machine, T0);
    assert_eq!(SpaceHost::start(&bot, "Robot hour", false, T0).err(), Some(SpaceError::Machine));

    let mut room = start(false);
    let ann = room.host.announce(&room.host_id).unwrap();
    let mut l = SpaceListener::join(bot.public(), ann).unwrap(); // bots may listen
    l.apply_state(room.state.clone()).unwrap();
    assert_eq!(l.raise_hand(&bot, T0).unwrap_err(), SpaceError::Machine);

    // Even a host who signs a state putting a bot on stage is refused by everyone.
    let mut forged = room.host.state().clone();
    forged.version += 1;
    forged.speakers.push(bot.public().clone());
    let signed = Signed::sign(&room.host_id, forged).unwrap();
    assert_eq!(signed.verify().unwrap_err(), SpaceError::Machine);
    assert!(l.apply_state(signed).is_err());
}

#[test]
fn injected_forged_replayed_and_far_travelled_audio_is_refused() {
    let mut room = start(false);
    let (alice, mallory, bob) = (human(), human(), human());
    let mut a = listen(&mut room, &alice);
    let mut b = listen(&mut room, &bob);
    let h = a.raise_hand(&alice, T0).unwrap();
    room.host.handle_hand(&room.host_id, &h, true, T0).unwrap();
    let s = room.host.approve(&room.host_id, &alice.id(), T0 + 1).unwrap();
    a.apply_state(s.clone()).unwrap();
    b.apply_state(s).unwrap();
    let req = a.request_floor(&alice, T0 + 1).unwrap();
    let s = room.host.handle_floor(&room.host_id, &req, T0 + 1).unwrap().unwrap();
    a.apply_state(s.clone()).unwrap();
    b.apply_state(s).unwrap();
    let now_ms = (T0 + 2) * 1_000;
    let frame = opus_packets()[0].clone();

    // Mallory isn't on stage.
    let fake = AudioBody { space: b.id(), speaker: mallory.id(), session: 1, sent_at: T0 + 2, seq: 0, ts_ms: 0, frames: vec![frame.clone()] };
    let pkt = AudioPacket { hops: 0, audio: Signed::sign(&mallory, fake).unwrap() };
    assert_eq!(b.receive_audio(&pkt, now_ms).unwrap_err(), SpaceError::NotOnStage);

    // Mallory claims to be Alice: signature fails.
    let fake = AudioBody { space: b.id(), speaker: alice.id(), session: 1, sent_at: T0 + 2, seq: 0, ts_ms: 0, frames: vec![frame.clone()] };
    let pkt = AudioPacket { hops: 0, audio: Signed::sign(&mallory, fake).unwrap() };
    assert_eq!(b.receive_audio(&pkt, now_ms).unwrap_err(), SpaceError::BadSignature);

    // Real audio: accepted once, duplicates refused, forwarded with hop+1.
    let real = a.speak(&alice, vec![frame.clone()], now_ms).unwrap();
    let acc = b.receive_audio(&real, now_ms).unwrap();
    assert_eq!(acc.forward.as_ref().unwrap().hops, 1);
    assert_eq!(b.receive_audio(&real, now_ms).unwrap_err(), SpaceError::Duplicate);

    // A listener who joined later gets a recording of that packet a minute on: too old.
    let mut d = listen(&mut room, &human());
    d.apply_state(Signed::sign(&room.host_id, room.host.state().clone()).unwrap()).unwrap();
    let late = (T0 + 62) * 1_000;
    assert!(d.receive_audio(&real, late).is_err(), "old audio can't be replayed");

    // Too many hops.
    let far = AudioPacket { hops: MAX_AUDIO_HOPS + 1, audio: real.audio.clone() };
    assert!(d.receive_audio(&far, now_ms).is_err());
}

#[test]
fn recording_requires_every_speaker_to_see_the_notice() {
    let mut room = start(false);
    let alice = human();
    let mut a = listen(&mut room, &alice);
    let h = a.raise_hand(&alice, T0).unwrap();
    room.host.handle_hand(&room.host_id, &h, true, T0).unwrap();
    a.apply_state(room.host.approve(&room.host_id, &alice.id(), T0).unwrap()).unwrap();
    let req = a.request_floor(&alice, T0).unwrap();
    a.apply_state(room.host.handle_floor(&room.host_id, &req, T0).unwrap().unwrap()).unwrap();
    assert!(a.speak(&alice, vec![opus_packets()[0].clone()], 1_000).is_ok());

    let change = a.apply_state(room.host.set_recording(&room.host_id, true, T0 + 60).unwrap()).unwrap();
    assert!(change.recording_started && a.is_recorded());
    assert_eq!(a.speak(&alice, vec![opus_packets()[1].clone()], 2_000).unwrap_err(), SpaceError::RecordingNotAcknowledged);
    a.acknowledge_recording();
    assert!(a.speak(&alice, vec![opus_packets()[1].clone()], 2_000).is_ok());
}

#[test]
fn only_newer_states_from_the_host_count() {
    let mut room = start(false);
    let (bob, mallory) = (human(), human());
    let mut b = listen(&mut room, &bob);
    let old = room.state.clone();
    let newer = room.host.set_auto_approve(&room.host_id, true, T0 + 1).unwrap();
    b.apply_state(newer).unwrap();
    assert_eq!(b.apply_state(old).unwrap_err(), SpaceError::Stale, "can't roll back the host's settings");

    // Mallory signs her own "state" for the host's Space.
    let mut st = room.host.state().clone();
    st.version += 5;
    st.host = mallory.public().clone();
    st.speakers[0] = mallory.public().clone();
    assert_eq!(b.apply_state(Signed::sign(&mallory, st).unwrap()).unwrap_err(), SpaceError::NotHost);
}

#[test]
fn recorded_space_is_a_standard_opus_file_that_passes_shield() {
    let source = opus_packets();
    let mut w = OggOpusWriter::new(1);
    for p in &source {
        assert!(w.push(p));
    }
    assert!(!w.push(&[]), "non-Opus input is skipped");
    let dur = w.duration_ms();
    assert!((2_900..=3_100).contains(&dur), "{dur} ms");
    let file = w.finish();

    let v = treeline_shield::Shield::new().check_outgoing("space-replay.opus", &file);
    let treeline_shield::Verdict::Clean(f) = v else { panic!("Shield refused the recording: {v:?}") };
    assert!((2_900..=3_100).contains(&f.media.duration_ms.unwrap()));
    std::fs::write(std::env::temp_dir().join("treeline-space-replay.opus"), &file).unwrap();
}

#[test]
fn ended_space_stops_audio() {
    let mut room = start(false);
    let alice = human();
    let mut a = listen(&mut room, &alice);
    let (s, ann) = room.host.end(&room.host_id, T0 + 100).unwrap();
    assert!(ann.body.ended);
    assert!(a.apply_state(s).unwrap().ended);
    assert!(SpaceListener::join(alice.public(), ann).is_err(), "can't join an ended Space");
}

/// One voice at a time: whoever has the floor speaks, nobody can talk over
/// them (the host included), others wait in line, and the floor passes on
/// when the speaker closes their mic, goes quiet, or the host closes it.
#[test]
fn one_voice_at_a_time_and_hands_queue_for_the_floor() {
    let mut room = start(false);
    room.host.set_auto_approve(&room.host_id, true, T0).unwrap();
    let (alice, bob, carol) = (human(), human(), human());
    let mut a = listen(&mut room, &alice);
    let mut b = listen(&mut room, &bob);
    let mut c = listen(&mut room, &carol); // stays in the audience
    let ann = room.host.announce(&room.host_id).unwrap();
    let mut h = SpaceListener::join(room.host_id.public(), ann).unwrap(); // the host's own device
    h.apply_state(room.state.clone()).unwrap();
    let mut last = None;
    for (l, who) in [(&a, &alice), (&b, &bob)] {
        let hand = l.raise_hand(who, T0).unwrap();
        if let HandOutcome::Approved(s) = room.host.handle_hand(&room.host_id, &hand, true, T0).unwrap() {
            last = Some(s);
        }
    }
    let s = last.unwrap();
    for l in [&mut a, &mut b, &mut c, &mut h] {
        l.apply_state(s.clone()).unwrap();
    }
    assert!(a.is_speaker() && b.is_speaker() && !c.is_speaker());
    let frame = opus_packets()[0].clone();
    let ms = |t: u64| t * 1_000;

    // Nobody has the floor yet, so nobody can send.
    assert_eq!(a.speak(&alice, vec![frame.clone()], ms(T0 + 2)).unwrap_err(), SpaceError::NotYourTurn);

    // Alice opens her mic: the floor is free, so it's hers.
    let req = a.request_floor(&alice, T0 + 2).unwrap();
    floor(&mut room, req, T0 + 2, &mut [&mut a, &mut b, &mut c, &mut h]);
    assert!(a.has_floor());
    let pkt = a.speak(&alice, vec![frame.clone()], ms(T0 + 2)).unwrap();
    assert!(c.receive_audio(&pkt, ms(T0 + 2)).is_ok());

    // Bob tries to jump in: he goes in line instead, and can't send.
    let req = b.request_floor(&bob, T0 + 3).unwrap();
    floor(&mut room, req, T0 + 3, &mut [&mut a, &mut b, &mut c, &mut h]);
    assert!(a.has_floor() && !b.has_floor());
    assert_eq!(b.place_in_line(), Some(0));
    assert_eq!(b.speak(&bob, vec![frame.clone()], ms(T0 + 3)).unwrap_err(), SpaceError::NotYourTurn);

    // A modified app that sends anyway is refused by every listener.
    let sneaky = AudioBody { space: c.id(), speaker: bob.id(), session: 9, sent_at: T0 + 3, seq: 0, ts_ms: 0, frames: vec![frame.clone()] };
    let sneaky = AudioPacket { hops: 0, audio: Signed::sign(&bob, sneaky).unwrap() };
    assert_eq!(c.receive_audio(&sneaky, ms(T0 + 3)).unwrap_err(), SpaceError::NotYourTurn);

    // Not even the host can talk over Alice.
    assert_eq!(h.speak(&room.host_id, vec![frame.clone()], ms(T0 + 3)).unwrap_err(), SpaceError::NotYourTurn);

    // Someone in the audience can't take the floor.
    assert!(c.request_floor(&carol, T0 + 3).is_err());

    // Alice keeps talking: the host hears her, so her turn stays open past 15 s.
    for t in (T0 + 4)..(T0 + 30) {
        room.host.heard_audio(&alice.id(), t);
        assert!(room.host.tick_floor(&room.host_id, t).unwrap().is_none());
    }

    // Alice closes her mic: the floor goes to Bob, who was next.
    let rel = a.release_floor(&alice, T0 + 30).unwrap();
    let s = room.host.handle_floor(&room.host_id, &rel, T0 + 30).unwrap().unwrap();
    assert!(a.apply_state(s.clone()).unwrap().lost_floor);
    assert!(b.apply_state(s.clone()).unwrap().got_floor);
    c.apply_state(s).unwrap();
    assert!(b.speak(&bob, vec![frame.clone()], ms(T0 + 30)).is_ok());
    assert_eq!(a.speak(&alice, vec![frame.clone()], ms(T0 + 30)).unwrap_err(), SpaceError::NotYourTurn);

    // Bob goes silent (left without closing his mic): after 15 s the floor is free.
    assert!(room.host.tick_floor(&room.host_id, T0 + 44).unwrap().is_none());
    let s = room.host.tick_floor(&room.host_id, T0 + 45).unwrap().unwrap();
    assert_eq!(s.body.floor, None);

    // The host can close a speaker's mic.
    let req = a.request_floor(&alice, T0 + 50).unwrap();
    room.host.handle_floor(&room.host_id, &req, T0 + 50).unwrap().unwrap();
    let s = room.host.close_mic(&room.host_id, &alice.id(), T0 + 51).unwrap();
    assert_eq!(s.body.floor, None);

    // Moving the floor holder to the audience passes the floor on.
    let req = b.request_floor(&bob, T0 + 52).unwrap();
    room.host.handle_floor(&room.host_id, &req, T0 + 52).unwrap().unwrap();
    let req = a.request_floor(&alice, T0 + 53).unwrap();
    room.host.handle_floor(&room.host_id, &req, T0 + 53).unwrap().unwrap();
    let s = room.host.move_to_audience(&room.host_id, &bob.id(), T0 + 54).unwrap();
    assert_eq!(s.body.floor, Some(alice.id()));
    assert!(s.body.up_next.is_empty());
}

/// A host can't sign a state that gives the floor to someone off stage.
#[test]
fn floor_must_be_on_stage() {
    let room = start(false);
    let mut st = room.host.state().clone();
    st.version += 1;
    st.floor = Some(human().id());
    assert!(Signed::sign(&room.host_id, st).unwrap().verify().is_err());
}
