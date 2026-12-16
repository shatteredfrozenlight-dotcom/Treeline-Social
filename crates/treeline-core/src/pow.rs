//! Proof-of-work.
//!
//! Every public post must carry a nonce that makes its id start with a number
//! of zero bits. At the default difficulty a person writing a story pays well
//! under a second of phone CPU; a script pumping out hundreds of posts an hour
//! pays for every single one.

/// Default difficulty for public posts, in leading zero bits.
/// About 260k hashes on average: a fraction of a second on a modern phone.
pub const DEFAULT_POST_BITS: u8 = 18;

/// Highest difficulty a client will mine. Anything above this would take
/// hours or never finish.
pub const MAX_POST_BITS: u8 = 32;

/// Counts leading zero bits of a hash.
pub fn leading_zero_bits(hash: &[u8; 32]) -> u8 {
    let mut bits = 0u32;
    for byte in hash {
        if *byte == 0 {
            bits += 8;
        } else {
            bits += byte.leading_zeros();
            break;
        }
    }
    bits.min(255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_bits() {
        let mut h = [0xffu8; 32];
        assert_eq!(leading_zero_bits(&h), 0);
        h[0] = 0;
        h[1] = 0b0001_0000;
        assert_eq!(leading_zero_bits(&h), 11);
        assert_eq!(leading_zero_bits(&[0u8; 32]), 255);
    }
}
