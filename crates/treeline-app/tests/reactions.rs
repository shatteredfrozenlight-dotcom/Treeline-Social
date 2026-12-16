//! Reactions and comments on posts, as the screens see them.

use treeline_app::session::Session;

#[test]
fn react_toggle_and_comment() {
    let dir = std::env::temp_dir().join(format!("tl-react-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    {
        let mut s = Session::open(dir.clone());
        let id = s.publish("story", "Trail crew meets at 9".into(), None, &[], None).unwrap();
        let id = id.as_str().unwrap().to_string();

        let r = s.react_post(&id, 1).unwrap();
        assert_eq!(r["reactions"]["up"], 1);
        assert_eq!(r["my_reaction"], 1);
        let r = s.react_post(&id, 3).unwrap(); // change of mind
        assert_eq!((r["reactions"]["up"].as_u64(), r["reactions"]["finger"].as_u64()), (Some(0), Some(1)));
        let r = s.react_post(&id, 3).unwrap(); // the same again takes it back
        assert_eq!(r["my_reaction"], 0);
        s.react_post(&id, 1).unwrap();

        s.comment_post(&id, "I'll bring coffee").unwrap();
        s.comment_post(&id, "Running 10 late").unwrap();
        let feed = s.feed(true, None).unwrap();
        assert_eq!(feed.as_array().unwrap().len(), 1, "comments aren't on the timeline");
        assert_eq!(feed[0]["comments"], 2);
        assert_eq!(feed[0]["reactions"]["up"], 1);
        let c = s.post_comments(&id).unwrap();
        let mut texts: Vec<&str> = c.as_array().unwrap().iter().map(|x| x["text"].as_str().unwrap()).collect();
        // Both posted within the same second here: times are kept to the
        // second, so their order between themselves isn't defined (it is
        // stable, though: it doesn't change from one look to the next).
        assert_eq!(texts, s.post_comments(&id).unwrap().as_array().unwrap().iter().map(|x| x["text"].as_str().unwrap()).collect::<Vec<_>>());
        texts.sort();
        assert_eq!(texts, vec!["I'll bring coffee", "Running 10 late"]);
        s.save_carried();
    }
    // Reactions and comments are saved with the posts.
    let s = Session::open(dir.clone());
    let feed = s.feed(true, None).unwrap();
    assert_eq!(feed[0]["reactions"]["up"], 1);
    assert_eq!(feed[0]["comments"], 2);
    let _ = std::fs::remove_dir_all(&dir);
}
