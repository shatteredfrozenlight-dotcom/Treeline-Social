//! The local post store: deduplicated, self-expiring, and strictly
//! chronological. There is no ranking code anywhere in Treeline; the timeline
//! is "newest first", full stop.

use std::collections::{HashMap, HashSet};

use crate::identity::KeyId;
use crate::post::{Post, PostId, PostKind};

#[derive(Clone, Debug)]
pub struct StoredPost {
    pub id: PostId,
    pub post: Post,
    pub received_at: u64,
    /// Relays it took to reach this phone (0 = heard from the author directly).
    pub hops: u8,
}

/// What to show in a timeline.
#[derive(Clone, Debug, Default)]
pub struct TimelineFilter<'a> {
    /// Only these authors (the "Following" tab).
    pub authors: Option<&'a HashSet<KeyId>>,
    /// Only this kind (the "Articles" / "Voices" chips).
    pub kind: Option<PostKind>,
}

pub struct PostStore {
    posts: HashMap<PostId, StoredPost>,
    capacity: usize,
}

impl PostStore {
    pub fn new(capacity: usize) -> Self {
        PostStore { posts: HashMap::new(), capacity: capacity.max(1) }
    }

    pub fn len(&self) -> usize {
        self.posts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.posts.is_empty()
    }

    /// Every stored post (any order).
    pub fn all(&self) -> impl Iterator<Item = &StoredPost> {
        self.posts.values()
    }

    pub fn contains(&self, id: &PostId) -> bool {
        self.posts.contains_key(id)
    }

    pub fn get(&self, id: &PostId) -> Option<&StoredPost> {
        self.posts.get(id)
    }

    /// Stores a post with no trust preference. When full, the post closest
    /// to expiring is evicted.
    pub fn insert(&mut self, post: Post, hops: u8, now: u64) -> bool {
        self.insert_ranked(post, hops, now, true, |_| true)
    }

    /// Stores a post, protecting posts from trusted people.
    ///
    /// `protected(p)` says whether a stored post is from someone trusted, and
    /// `incoming_protected` says the same of the new post. Unprotected
    /// (unvouched) posts may fill at most half of the store and are always
    /// evicted first, so a swarm of throwaway keys can never push out posts
    /// from people you trust. Returns false if the post was not stored.
    pub fn insert_ranked(
        &mut self,
        post: Post,
        hops: u8,
        now: u64,
        incoming_protected: bool,
        protected: impl Fn(&StoredPost) -> bool,
    ) -> bool {
        let id = post.id();
        if self.posts.contains_key(&id) {
            return false;
        }
        let unprotected_cap = (self.capacity / 2).max(1);
        let unprotected_count = self.posts.values().filter(|p| !protected(p)).count();
        let over_unprotected_cap = !incoming_protected && unprotected_count >= unprotected_cap;
        if over_unprotected_cap || self.posts.len() >= self.capacity {
            let unprotected_victim = self
                .posts
                .values()
                .filter(|p| !protected(p))
                .min_by_key(|p| p.post.expires_at)
                .map(|p| p.id);
            let victim = match unprotected_victim {
                Some(v) => v,
                None if incoming_protected => match self.posts.values().min_by_key(|p| p.post.expires_at) {
                    Some(p) => p.id,
                    None => return false,
                },
                None => return false,
            };
            self.posts.remove(&victim);
        }
        self.posts.insert(id, StoredPost { id, post, received_at: now, hops });
        true
    }

    /// Deletes everything that has expired ("melted"). Returns how many.
    pub fn prune(&mut self, now: u64) -> usize {
        let before = self.posts.len();
        self.posts.retain(|_, p| p.post.expires_at > now);
        before - self.posts.len()
    }

    /// Removes every post by an author (used when flagging a key).
    pub fn remove_author(&mut self, who: &KeyId) -> usize {
        let before = self.posts.len();
        self.posts.retain(|_, p| p.post.author.sign_pk != *who);
        before - self.posts.len()
    }

    /// Newest first. Ties broken by id so every phone shows the same order.
    pub fn timeline(&self, filter: &TimelineFilter) -> Vec<&StoredPost> {
        let mut out: Vec<&StoredPost> = self
            .posts
            .values()
            .filter(|p| filter.authors.is_none_or(|a| a.contains(&p.post.author.sign_pk)))
            .filter(|p| filter.kind.is_none_or(|k| p.post.body.kind == k))
            .collect();
        out.sort_by(|a, b| b.post.created_at.cmp(&a.post.created_at).then(a.id.cmp(&b.id)));
        out
    }

    /// Replies to a post, oldest first (conversation order).
    pub fn replies(&self, to: &PostId) -> Vec<&StoredPost> {
        let mut out: Vec<&StoredPost> =
            self.posts.values().filter(|p| p.post.body.reply_to.as_ref() == Some(to)).collect();
        out.sort_by(|a, b| a.post.created_at.cmp(&b.post.created_at).then(a.id.cmp(&b.id)));
        out
    }
}
