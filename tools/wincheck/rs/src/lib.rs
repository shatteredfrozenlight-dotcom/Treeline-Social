//! Signature stand-in for rand 0.8 (check harness only).
pub trait Rng { fn gen_range(&mut self, r: std::ops::Range<usize>) -> usize { r.start } }
pub struct ThreadRng;
impl Rng for ThreadRng {}
pub fn thread_rng() -> ThreadRng { ThreadRng }
