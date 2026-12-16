//! Private messages survive the app closing: the conversation history, and
//! the same chat keys (so people who paired with you can still reach you).

use treeline_app::session::Session;
use treeline_chat::client::ChatClient;
use treeline_core::identity::{Identity, KeyKind};

#[test]
fn conversations_and_keys_survive_closing_the_app() {
    let dir = std::env::temp_dir().join(format!("tl-msgs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // Someone to talk to.
    let friend = Identity::generate(KeyKind::Human, 1_790_000_000);
    let friend_chat = ChatClient::new(&friend, 1_790_000_000).unwrap();
    let code = treeline_app::encode_pair(friend.public(), friend_chat.keys()).unwrap();
    let friend_id = hex::encode(friend.id());

    let my_code;
    {
        let mut s = Session::open(dir.clone());
        my_code = s.me().unwrap()["pair_code"].as_str().unwrap().to_string();
        s.confirm_pair(&code, "Juniper").unwrap();
        s.send_dm(&friend_id, "See you at the trailhead at 7", &[]).unwrap();
        let photo = s.attach_private("map.jpg", include_bytes!("../../treeline-shield/tests/fixtures/plain.jpg")).unwrap();
        s.send_dm(&friend_id, "Bring the bear spray", &[photo["hash"].as_str().unwrap().to_string()]).unwrap();
    }
    let s = Session::open(dir.clone());
    assert_eq!(s.me().unwrap()["pair_code"], my_code.as_str(), "same chat keys after a restart");
    let thread = s.dm_thread(&friend_id).unwrap();
    let texts: Vec<&str> = thread.as_array().unwrap().iter().map(|m| m["text"].as_str().unwrap()).collect();
    assert_eq!(texts, vec!["See you at the trailhead at 7", "Bring the bear spray"]);
    // The photo sent with it is still there, still sealed, and opens.
    let m = &thread[1]["media"][0];
    assert_eq!(m["here"], true);
    let (_, shown) = s.media_bytes(m["hash"].as_str().unwrap()).unwrap();
    assert!(shown.starts_with(&[0xff, 0xd8]), "a JPEG again once opened");
    let sealed = std::fs::read_dir(dir.join("chat-media")).unwrap().flatten().next().unwrap().path();
    let raw = std::fs::read(&sealed).unwrap();
    assert!(!raw.windows(shown.len().min(64)).any(|w| w == &shown[100..100 + shown.len().min(64)]), "kept sealed on disk");

    // On disk it's sealed: the words aren't readable in any file.
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let bytes = std::fs::read(e.path()).unwrap_or_default();
        assert!(!bytes.windows(9).any(|w| w == b"trailhead"), "{:?} holds the message in the clear", e.path());
    }
    let _ = std::fs::remove_dir_all(&dir);
}
