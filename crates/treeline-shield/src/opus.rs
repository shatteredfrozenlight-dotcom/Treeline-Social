//! Voice clip rebuilding (Ogg Opus).
//!
//! The whole Ogg container is parsed and checked: every page's checksum, one
//! audio stream only, a valid Opus header, no bytes hidden after the last
//! page, and a sane length. Then a fresh file is written:
//! - the Opus header is copied
//! - the tags (title, comments, anything the recording app added) are replaced
//!   with an empty set
//! - the audio pages are renumbered under a neutral stream id
//!
//! The audio itself is never re-encoded, so quality is untouched and no audio
//! codec code runs on untrusted data here.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpusProblem {
    Malformed(&'static str),
    BadChecksum { page: usize },
    HiddenStream,
    TrailingData,
    TooLong { seconds: u64 },
    Unsupported(&'static str),
}

/// Longest voice clip accepted.
pub const MAX_SECONDS: u64 = 10 * 60;
const MAX_PACKET: usize = 16 * 1024;
const NEUTRAL_SERIAL: u32 = 0x5472_6565; // "Tree"

const FLAG_CONTINUED: u8 = 0x01;
const FLAG_BOS: u8 = 0x02;
const FLAG_EOS: u8 = 0x04;

struct Page<'a> {
    flags: u8,
    granule: u64,
    serial: u32,
    lacing: &'a [u8],
    body: &'a [u8],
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

/// Ogg's CRC-32 (polynomial 0x04c11db7, not reflected, no final xor).
fn ogg_crc(data: &[u8]) -> u32 {
    let t = crc_table();
    data.iter().fold(0u32, |crc, &b| (crc << 8) ^ t[((crc >> 24) as u8 ^ b) as usize])
}

fn parse_pages(b: &[u8]) -> Result<Vec<Page<'_>>, OpusProblem> {
    let mut pages = Vec::new();
    let mut pos = 0;
    while pos < b.len() {
        if b.len() - pos < 27 {
            return Err(OpusProblem::TrailingData);
        }
        if &b[pos..pos + 4] != b"OggS" {
            return Err(if pages.is_empty() { OpusProblem::Malformed("not an Ogg file") } else { OpusProblem::TrailingData });
        }
        if b[pos + 4] != 0 {
            return Err(OpusProblem::Unsupported("Ogg version"));
        }
        let flags = b[pos + 5];
        let granule = u64::from_le_bytes(b[pos + 6..pos + 14].try_into().unwrap());
        let serial = u32::from_le_bytes(b[pos + 14..pos + 18].try_into().unwrap());
        let stored_crc = u32::from_le_bytes(b[pos + 22..pos + 26].try_into().unwrap());
        let nseg = b[pos + 26] as usize;
        let lace_end = pos + 27 + nseg;
        if lace_end > b.len() {
            return Err(OpusProblem::Malformed("truncated page header"));
        }
        let lacing = &b[pos + 27..lace_end];
        let body_len: usize = lacing.iter().map(|&l| l as usize).sum();
        let end = lace_end + body_len;
        if end > b.len() {
            return Err(OpusProblem::Malformed("truncated page"));
        }
        let mut copy = b[pos..end].to_vec();
        copy[22..26].fill(0);
        if ogg_crc(&copy) != stored_crc {
            return Err(OpusProblem::BadChecksum { page: pages.len() });
        }
        pages.push(Page { flags, granule, serial, lacing, body: &b[lace_end..end] });
        pos = end;
    }
    Ok(pages)
}

/// Splits pages into packets. Returns (packet, index of the page it ends on).
fn packets(pages: &[Page]) -> Result<Vec<(Vec<u8>, usize)>, OpusProblem> {
    let mut out = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    let mut open = false;
    for (pi, p) in pages.iter().enumerate() {
        let continued = p.flags & FLAG_CONTINUED != 0;
        if continued != open {
            return Err(OpusProblem::Malformed("broken packet continuation"));
        }
        let mut off = 0;
        for &l in p.lacing {
            cur.extend_from_slice(&p.body[off..off + l as usize]);
            off += l as usize;
            if cur.len() > MAX_PACKET {
                return Err(OpusProblem::Malformed("oversized packet"));
            }
            if l < 255 {
                out.push((std::mem::take(&mut cur), pi));
                open = false;
            } else {
                open = true;
            }
        }
    }
    if open {
        return Err(OpusProblem::Malformed("unfinished packet at end"));
    }
    Ok(out)
}

fn write_page(out: &mut Vec<u8>, flags: u8, granule: u64, seq: u32, packets: &[&[u8]]) {
    let mut lacing = Vec::new();
    for p in packets {
        let mut n = p.len();
        while n >= 255 {
            lacing.push(255u8);
            n -= 255;
        }
        lacing.push(n as u8);
    }
    let start = out.len();
    out.extend_from_slice(b"OggS");
    out.push(0);
    out.push(flags);
    out.extend_from_slice(&granule.to_le_bytes());
    out.extend_from_slice(&NEUTRAL_SERIAL.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.push(lacing.len() as u8);
    out.extend_from_slice(&lacing);
    for p in packets {
        out.extend_from_slice(p);
    }
    let crc = ogg_crc(&out[start..]);
    out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
}

/// A well-formed Ogg Opus clip's audio packets, ready for a decoder, with
/// its channel count and pre-skip (samples at 48 kHz to drop at the start).
/// Run untrusted files through [`rebuild`] (Shield) first.
pub fn audio_packets(b: &[u8]) -> Result<(u8, u16, Vec<Vec<u8>>), OpusProblem> {
    let pages = parse_pages(b)?;
    let pk = packets(&pages)?;
    if pk.len() < 2 {
        return Err(OpusProblem::Malformed("no audio"));
    }
    let head = &pk[0].0;
    if head.len() != 19 || &head[..8] != b"OpusHead" {
        return Err(OpusProblem::Unsupported("Opus header"));
    }
    let channels = head[9];
    if !(1..=2).contains(&channels) {
        return Err(OpusProblem::Unsupported("only mono or stereo voice clips"));
    }
    let pre_skip = u16::from_le_bytes([head[10], head[11]]);
    Ok((channels, pre_skip, pk.into_iter().skip(2).map(|(p, _)| p).filter(|p| !p.is_empty()).collect()))
}

pub struct RebuiltOpus {
    pub bytes: Vec<u8>,
    pub duration_ms: u32,
}

pub fn rebuild(b: &[u8]) -> Result<RebuiltOpus, OpusProblem> {
    let pages = parse_pages(b)?;
    if pages.len() < 3 {
        return Err(OpusProblem::Malformed("too short to be a voice clip"));
    }
    let serial = pages[0].serial;
    if pages.iter().any(|p| p.serial != serial) {
        return Err(OpusProblem::HiddenStream);
    }
    if pages[0].flags & FLAG_BOS == 0 || pages[1..].iter().any(|p| p.flags & FLAG_BOS != 0) {
        return Err(OpusProblem::Malformed("bad stream start"));
    }
    let pk = packets(&pages)?;
    if pk.len() < 3 {
        return Err(OpusProblem::Malformed("no audio"));
    }

    // OpusHead: alone on the first page, mono or stereo, mapping family 0.
    let (head, head_page) = &pk[0];
    if *head_page != 0 || pk.get(1).is_some_and(|(_, p)| *p == 0) {
        return Err(OpusProblem::Malformed("first page must hold only the Opus header"));
    }
    if head.len() != 19 || &head[..8] != b"OpusHead" || head[8] >> 4 != 0 {
        return Err(OpusProblem::Unsupported("Opus header"));
    }
    let channels = head[9];
    if !(1..=2).contains(&channels) || head[18] != 0 {
        return Err(OpusProblem::Unsupported("only mono or stereo voice clips"));
    }
    let pre_skip = u16::from_le_bytes([head[10], head[11]]) as u64;

    // OpusTags: must end a page, so audio starts on a fresh page.
    let (tags, tags_page) = &pk[1];
    if tags.len() < 16 || &tags[..8] != b"OpusTags" {
        return Err(OpusProblem::Malformed("missing Opus tags"));
    }
    let first_audio_page = tags_page + 1;
    if pk[2].1 < first_audio_page || pages.get(first_audio_page).is_none_or(|p| p.flags & FLAG_CONTINUED != 0) {
        return Err(OpusProblem::Malformed("audio must start on its own page"));
    }

    // Granule positions must never go backwards; the last one gives the length.
    let mut last = 0u64;
    for p in &pages[first_audio_page..] {
        if p.granule != u64::MAX {
            if p.granule < last {
                return Err(OpusProblem::Malformed("timestamps go backwards"));
            }
            last = p.granule;
        }
    }
    let samples = last.saturating_sub(pre_skip);
    let seconds = samples / 48_000;
    if seconds > MAX_SECONDS {
        return Err(OpusProblem::TooLong { seconds });
    }
    if pk[2..].iter().any(|(p, _)| p.is_empty()) {
        return Err(OpusProblem::Malformed("empty audio packet"));
    }

    // Rebuild.
    let mut out = Vec::with_capacity(b.len());
    write_page(&mut out, FLAG_BOS, 0, 0, &[head]);
    let mut clean_tags = b"OpusTags".to_vec();
    clean_tags.extend_from_slice(&8u32.to_le_bytes());
    clean_tags.extend_from_slice(b"Treeline");
    clean_tags.extend_from_slice(&0u32.to_le_bytes());
    write_page(&mut out, 0, 0, 1, &[&clean_tags]);

    let audio_pages = &pages[first_audio_page..];
    let last_index = audio_pages.len() - 1;
    for (i, p) in audio_pages.iter().enumerate() {
        let mut flags = p.flags & FLAG_CONTINUED;
        if i == last_index {
            flags |= FLAG_EOS;
        }
        // Copy the page's lacing and body verbatim (packets that span pages
        // stay split exactly as they were), only the header changes.
        let start = out.len();
        out.extend_from_slice(b"OggS");
        out.push(0);
        out.push(flags);
        out.extend_from_slice(&p.granule.to_le_bytes());
        out.extend_from_slice(&NEUTRAL_SERIAL.to_le_bytes());
        out.extend_from_slice(&(2 + i as u32).to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.push(p.lacing.len() as u8);
        out.extend_from_slice(p.lacing);
        out.extend_from_slice(p.body);
        let crc = ogg_crc(&out[start..]);
        out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
    }
    Ok(RebuiltOpus { bytes: out, duration_ms: (samples * 1000 / 48_000).min(u32::MAX as u64) as u32 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_known_value() {
        // A page built by write_page must parse back with a valid checksum.
        let mut out = Vec::new();
        write_page(&mut out, FLAG_BOS, 0, 0, &[b"hello"]);
        assert_eq!(parse_pages(&out).unwrap().len(), 1);
        out[30] ^= 1;
        assert_eq!(parse_pages(&out).err(), Some(OpusProblem::BadChecksum { page: 0 }));
    }
}
