//! A save file from builds 18-20 (before reactions) still loads.

use treeline_core::identity::{Identity, KeyKind};
use treeline_core::node::{CarriedV1, NodeConfig};
use treeline_core::policy::RelayPolicy;
use treeline_core::post::PostBody;
use treeline_net::service::{SavedMesh, Service};

#[test]
fn old_save_files_still_load() {
    let cfg = NodeConfig { policy: RelayPolicy { min_pow_bits: 4, ..RelayPolicy::default() }, ..NodeConfig::default() };
    let mut a = Service::new(Identity::generate(KeyKind::Human, 1_700_000_000), cfg);
    a.publish(PostBody::story("from build 20"), 1_700_000_000, 86_400).unwrap();
    let now = a.saved_state().carried;
    let old = CarriedV1 { posts: now.posts, cards: now.cards, vouches: now.vouches };
    let envelopes: Vec<(treeline_chat::seal::Envelope, u8)> = vec![];
    let bytes = postcard::to_allocvec(&(1u32, old, envelopes)).unwrap();
    let saved = SavedMesh::decode(&bytes).expect("read the old format");
    let mut b = Service::new(Identity::generate(KeyKind::Human, 1_700_000_000), cfg);
    assert_eq!(b.restore(saved, 1_700_000_100), 1);
    assert!(SavedMesh::decode(b"not a save file").is_none());
}
