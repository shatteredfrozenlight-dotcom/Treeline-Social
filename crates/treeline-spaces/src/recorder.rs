//! Recording a Space to a standard Ogg Opus file.
//!
//! The platform app mixes the speakers it's playing and encodes the mix with
//! its own Opus encoder; each encoded packet goes in here. The result is an
//! ordinary `.opus` file any player opens, and it passes Shield's checks, so
//! the host can share it afterwards as a voice post.

/// Samples (at 48 kHz) in one Opus packet, read from its TOC byte (RFC 6716 §3.1).
pub fn opus_packet_samples(packet: &[u8]) -> Option<u32> {
    let toc = *packet.first()?;
    let config = toc >> 3;
    // Frame length in units of 0.5 ms (2.5 ms CELT frames need the half).
    let half_ms: u32 = match config {
        0..=11 => [20, 40, 80, 120][(config % 4) as usize],
        12..=15 => [20, 40][(config % 2) as usize],
        _ => [5, 10, 20, 40][(config % 4) as usize],
    };
    let frames = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => (*packet.get(1)? & 0x3f) as u32,
    };
    let samples = frames * half_ms * 24; // 48 samples per ms = 24 per half-ms
    (samples > 0 && samples <= 5_760).then_some(samples) // at most 120 ms
}

fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    for (i, slot) in t.iter_mut().enumerate() {
        let mut r = (i as u32) << 24;
        for _ in 0..8 {
            r = if r & 0x8000_0000 != 0 { (r << 1) ^ 0x04c1_1db7 } else { r << 1 };
        }
        *slot = r;
    }
    t
}

pub struct OggOpusWriter {
    out: Vec<u8>,
    crc: [u32; 256],
    serial: u32,
    seq: u32,
    granule: u64,
    pre_skip: u16,
    finished: bool,
    pending: Option<Vec<u8>>,
}

impl OggOpusWriter {
    /// `channels` is 1 (mono, the norm for Spaces) or 2.
    pub fn new(channels: u8) -> Self {
        let mut w = OggOpusWriter {
            out: Vec::new(),
            crc: crc_table(),
            serial: 0x5370_6163, // "Spac"
            seq: 0,
            granule: 0,
            pre_skip: 312,
            finished: false,
            pending: None,
        };
        let mut head = b"OpusHead".to_vec();
        head.push(1);
        head.push(channels.clamp(1, 2));
        head.extend_from_slice(&w.pre_skip.to_le_bytes());
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&0u16.to_le_bytes());
        head.push(0);
        w.page(0x02, 0, &head);
        let mut tags = b"OpusTags".to_vec();
        tags.extend_from_slice(&8u32.to_le_bytes());
        tags.extend_from_slice(b"Treeline");
        tags.extend_from_slice(&0u32.to_le_bytes());
        w.page(0, 0, &tags);
        w
    }

    fn page(&mut self, flags: u8, granule: u64, packet: &[u8]) {
        let mut lacing = Vec::new();
        let mut n = packet.len();
        while n >= 255 {
            lacing.push(255u8);
            n -= 255;
        }
        lacing.push(n as u8);
        let start = self.out.len();
        self.out.extend_from_slice(b"OggS");
        self.out.push(0);
        self.out.push(flags);
        self.out.extend_from_slice(&granule.to_le_bytes());
        self.out.extend_from_slice(&self.serial.to_le_bytes());
        self.out.extend_from_slice(&self.seq.to_le_bytes());
        self.out.extend_from_slice(&[0, 0, 0, 0]);
        self.out.push(lacing.len() as u8);
        self.out.extend_from_slice(&lacing);
        self.out.extend_from_slice(packet);
        let crc = self.out[start..].iter().fold(0u32, |c, &b| (c << 8) ^ self.crc[((c >> 24) as u8 ^ b) as usize]);
        self.out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
        self.seq += 1;
    }

    /// Adds one encoded Opus packet. Packets that aren't valid Opus are skipped.
    pub fn push(&mut self, packet: &[u8]) -> bool {
        if self.finished || packet.len() > 1_275 * 3 {
            return false;
        }
        let Some(samples) = opus_packet_samples(packet) else { return false };
        // Write the previous packet now that we know it isn't the last.
        if let Some(prev) = self.pending.take() {
            let g = self.granule;
            self.page(0, g, &prev);
        }
        self.granule += samples as u64;
        self.pending = Some(packet.to_vec());
        true
    }

    /// Length so far, in milliseconds.
    pub fn duration_ms(&self) -> u64 {
        self.granule.saturating_sub(self.pre_skip as u64) / 48
    }

    /// Closes the file and returns its bytes.
    pub fn finish(mut self) -> Vec<u8> {
        if let Some(last) = self.pending.take() {
            let g = self.granule;
            self.page(0x04, g, &last);
        }
        self.finished = true;
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toc_sample_counts() {
        assert_eq!(opus_packet_samples(&[0b0000_1000]), Some(960)); // SILK 20 ms
        assert_eq!(opus_packet_samples(&[0b1111_1000]), Some(960)); // CELT 20 ms
        assert_eq!(opus_packet_samples(&[0b1110_0001]), Some(240)); // CELT 2.5 ms x2
        assert_eq!(opus_packet_samples(&[0b1110_1001]), Some(480)); // CELT 5 ms x2
        assert_eq!(opus_packet_samples(&[0b0001_1011, 3]), None); // 3 x 60 ms is over the 120 ms limit
        assert_eq!(opus_packet_samples(&[0b0001_1011, 2]), Some(5_760)); // 2 x 60 ms
        assert_eq!(opus_packet_samples(&[]), None);
    }
}
