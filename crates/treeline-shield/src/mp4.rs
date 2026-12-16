//! MP4 video: reading, writing, and Shield's strict check.
//!
//! - [`read`] understands ordinary MP4/MOV files from phones and cameras
//!   (for the transcoder, which rebuilds them).
//! - [`write`] produces Treeline's one clean layout: `ftyp`, `moov` (first, so
//!   playback can start before the end arrives), `mdat`. Nothing else: no
//!   location, no camera tags, no hidden data.
//! - [`inspect_and_rebuild`] is what every phone and computer runs on a
//!   video, sent or received: it accepts only that clean shape (H.264
//!   Constrained Baseline at up to 1280x720, Opus sound, up to 5 minutes),
//!   checks every frame's structure, and writes the file out again from the
//!   frames alone, so anything hidden in the gaps is dropped.

use std::io::{Read, Seek, SeekFrom};

/// Longest video: 5 minutes.
pub const MAX_VIDEO_MS: u64 = 5 * 60 * 1_000;
/// Largest frame size, either way round (landscape 1280x720 or portrait 720x1280).
pub const MAX_LONG_SIDE: u32 = 1280;
pub const MAX_SHORT_SIDE: u32 = 720;
/// Frames per second, at most.
pub const MAX_FPS: f64 = 30.5;
/// Limits that stop a crafted file from using huge amounts of memory.
const MAX_SAMPLES: usize = 400_000;
const MAX_DEPTH: usize = 12;
const MAX_MOOV: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoProblem {
    /// Not an MP4/MOV file, or its structure is broken.
    Malformed(&'static str),
    /// Valid, but not something Treeline carries.
    Unsupported(String),
    TooLong { seconds: u64 },
    TooBig { width: u32, height: u32 },
    /// The video uses HEVC/H.265 ("High Efficiency" on iPhones).
    Hevc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Codec {
    /// H.264 with its `avcC` configuration record.
    Avc(Vec<u8>),
    Hevc,
    /// AAC with its AudioSpecificConfig.
    Aac(Vec<u8>),
    /// Opus with its `dOps` box contents.
    Opus(Vec<u8>),
    Other([u8; 4]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub offset: u64,
    pub size: u32,
    /// Decode time, in the track's timescale.
    pub dts: u64,
    /// Presentation time minus decode time.
    pub cts_offset: i64,
    pub sync: bool,
}

#[derive(Debug, Clone)]
pub struct Track {
    pub id: u32,
    pub handler: [u8; 4],
    pub timescale: u32,
    pub duration: u64,
    pub width: u32,
    pub height: u32,
    /// Rotation from the track matrix: 0, 90, 180 or 270 degrees clockwise.
    pub rotation: u16,
    pub identity_matrix: bool,
    pub channels: u16,
    pub sample_rate: u32,
    pub codec: Codec,
    pub samples: Vec<Sample>,
    /// Timing of each sample in units of the timescale (stts deltas).
    pub deltas: Vec<u32>,
}

impl Track {
    pub fn is_video(&self) -> bool {
        &self.handler == b"vide"
    }
    pub fn is_audio(&self) -> bool {
        &self.handler == b"soun"
    }
    pub fn duration_ms(&self) -> u64 {
        if self.timescale == 0 { 0 } else { self.duration * 1000 / self.timescale as u64 }
    }
}

#[derive(Debug, Clone)]
pub struct Movie {
    pub brand: [u8; 4],
    pub tracks: Vec<Track>,
    /// Top-level and moov box types seen (for the strict check).
    pub top_boxes: Vec<[u8; 4]>,
    pub moov_boxes: Vec<[u8; 4]>,
    pub file_len: u64,
}

// ---------- Reading ----------

struct BoxHdr {
    kind: [u8; 4],
    /// Start of contents.
    start: u64,
    /// End of the box.
    end: u64,
}

fn be16(b: &[u8], o: usize) -> Result<u16, VideoProblem> {
    b.get(o..o + 2).map(|s| u16::from_be_bytes([s[0], s[1]])).ok_or(VideoProblem::Malformed("short box"))
}
fn be32(b: &[u8], o: usize) -> Result<u32, VideoProblem> {
    b.get(o..o + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]])).ok_or(VideoProblem::Malformed("short box"))
}
fn be64(b: &[u8], o: usize) -> Result<u64, VideoProblem> {
    b.get(o..o + 8).map(|s| u64::from_be_bytes(s.try_into().unwrap_or([0; 8]))).ok_or(VideoProblem::Malformed("short box"))
}

/// Boxes inside a byte slice (for everything inside `moov`).
/// A box's four-letter type and its contents.
type Child<'a> = ([u8; 4], &'a [u8]);

fn children(b: &[u8]) -> Result<Vec<Child<'_>>, VideoProblem> {
    let mut out = Vec::new();
    let mut o = 0usize;
    while o < b.len() {
        if b.len() - o < 8 {
            return Err(VideoProblem::Malformed("trailing bytes in a box"));
        }
        let mut size = be32(b, o)? as u64;
        let kind: [u8; 4] = b[o + 4..o + 8].try_into().unwrap_or([0; 4]);
        let mut hdr = 8u64;
        if size == 1 {
            size = be64(b, o + 8)?;
            hdr = 16;
        } else if size == 0 {
            size = (b.len() - o) as u64;
        }
        if size < hdr || (o as u64).checked_add(size).is_none_or(|end| end > b.len() as u64) {
            return Err(VideoProblem::Malformed("box size out of range"));
        }
        out.push((kind, &b[o + hdr as usize..o + size as usize]));
        o += size as usize;
    }
    Ok(out)
}

fn find<'a>(boxes: &[([u8; 4], &'a [u8])], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes.iter().find(|(k, _)| k == kind).map(|(_, b)| *b)
}

/// Top-level boxes of a file, read with seeks (no need to load the media).
fn top_level<R: Read + Seek>(r: &mut R, len: u64) -> Result<Vec<BoxHdr>, VideoProblem> {
    let mut out = Vec::new();
    let mut pos = 0u64;
    while pos < len {
        if len - pos < 8 {
            return Err(VideoProblem::Malformed("trailing bytes after the last box"));
        }
        let mut h = [0u8; 16];
        r.seek(SeekFrom::Start(pos)).map_err(|_| VideoProblem::Malformed("can't read"))?;
        let n = (len - pos).min(16) as usize;
        r.read_exact(&mut h[..n]).map_err(|_| VideoProblem::Malformed("can't read"))?;
        let mut size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        let kind: [u8; 4] = h[4..8].try_into().unwrap_or([0; 4]);
        let mut hdr = 8;
        if size == 1 {
            if n < 16 {
                return Err(VideoProblem::Malformed("short box"));
            }
            size = u64::from_be_bytes(h[8..16].try_into().unwrap_or([0; 8]));
            hdr = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < hdr || pos.checked_add(size).is_none_or(|end| end > len) {
            return Err(VideoProblem::Malformed("box size out of range"));
        }
        out.push(BoxHdr { kind, start: pos + hdr, end: pos + size });
        pos += size;
        if out.len() > 10_000 {
            return Err(VideoProblem::Malformed("too many boxes"));
        }
    }
    Ok(out)
}

fn parse_matrix(m: &[u8]) -> (u16, bool) {
    let v = |i: usize| i32::from_be_bytes(m[i * 4..i * 4 + 4].try_into().unwrap_or([0; 4]));
    let (a, b, c, d) = (v(0), v(1), v(3), v(4));
    let one = 0x10000;
    let identity = a == one && b == 0 && c == 0 && d == one && v(2) == 0 && v(5) == 0 && v(6) == 0 && v(7) == 0 && v(8) == 0x4000_0000;
    let rot = if a == 0 && b == one && c == -one && d == 0 {
        90
    } else if a == -one && d == -one {
        180
    } else if a == 0 && b == -one && c == one && d == 0 {
        270
    } else {
        0
    };
    (rot, identity)
}

fn parse_trak(t: &[u8], depth: usize) -> Result<Option<Track>, VideoProblem> {
    if depth > MAX_DEPTH {
        return Err(VideoProblem::Malformed("nested too deep"));
    }
    let tb = children(t)?;
    let tkhd = find(&tb, b"tkhd").ok_or(VideoProblem::Malformed("track without header"))?;
    let v = *tkhd.first().ok_or(VideoProblem::Malformed("short box"))?;
    let (id, mat_off) = if v == 1 { (be32(tkhd, 20)?, 52usize) } else { (be32(tkhd, 12)?, 40usize) };
    let matrix = tkhd.get(mat_off..mat_off + 36).ok_or(VideoProblem::Malformed("short track header"))?;
    let (rotation, identity_matrix) = parse_matrix(matrix);
    let width = be32(tkhd, mat_off + 36)? >> 16;
    let height = be32(tkhd, mat_off + 40)? >> 16;

    let mdia = children(find(&tb, b"mdia").ok_or(VideoProblem::Malformed("track without media"))?)?;
    let mdhd = find(&mdia, b"mdhd").ok_or(VideoProblem::Malformed("no media header"))?;
    let (timescale, duration) = if mdhd.first() == Some(&1) { (be32(mdhd, 20)?, be64(mdhd, 24)?) } else { (be32(mdhd, 12)?, be32(mdhd, 16)? as u64) };
    let hdlr = find(&mdia, b"hdlr").ok_or(VideoProblem::Malformed("no handler"))?;
    let handler: [u8; 4] = hdlr.get(8..12).and_then(|s| s.try_into().ok()).ok_or(VideoProblem::Malformed("short handler"))?;
    let minf = children(find(&mdia, b"minf").ok_or(VideoProblem::Malformed("no media info"))?)?;
    let stbl = children(find(&minf, b"stbl").ok_or(VideoProblem::Malformed("no sample table"))?)?;

    // Sample description.
    let stsd = find(&stbl, b"stsd").ok_or(VideoProblem::Malformed("no sample description"))?;
    if be32(stsd, 4)? != 1 {
        return Err(VideoProblem::Unsupported("tracks with several formats".into()));
    }
    let entries = children(stsd.get(8..).ok_or(VideoProblem::Malformed("short stsd"))?)?;
    let (fourcc, entry) = entries.first().copied().ok_or(VideoProblem::Malformed("empty stsd"))?;
    let (mut channels, mut sample_rate) = (0u16, 0u32);
    let codec = match &fourcc {
        b"avc1" | b"avc3" => {
            let inner = children(entry.get(78..).ok_or(VideoProblem::Malformed("short video entry"))?)?;
            Codec::Avc(find(&inner, b"avcC").ok_or(VideoProblem::Malformed("H.264 without avcC"))?.to_vec())
        }
        b"hvc1" | b"hev1" => Codec::Hevc,
        b"mp4a" | b"Opus" => {
            let ver = be16(entry, 8)?;
            channels = be16(entry, 16)?;
            sample_rate = be32(entry, 24)? >> 16;
            let skip = match ver { 1 => 28 + 16, 2 => 28 + 36, _ => 28 };
            let inner = children(entry.get(skip..).ok_or(VideoProblem::Malformed("short audio entry"))?)?;
            if &fourcc == b"Opus" {
                Codec::Opus(find(&inner, b"dOps").ok_or(VideoProblem::Malformed("Opus without dOps"))?.to_vec())
            } else {
                match find(&inner, b"esds").and_then(asc_from_esds) {
                    Some(asc) => Codec::Aac(asc),
                    None => Codec::Other(fourcc),
                }
            }
        }
        other => Codec::Other(*other),
    };
    if !matches!(&handler, b"vide" | b"soun") {
        return Ok(None); // timecode, text and other tracks are ignored
    }

    // Timing.
    let stts = find(&stbl, b"stts").ok_or(VideoProblem::Malformed("no timing table"))?;
    let n = be32(stts, 4)? as usize;
    let mut deltas = Vec::new();
    for i in 0..n {
        let count = be32(stts, 8 + i * 8)? as usize;
        let delta = be32(stts, 12 + i * 8)?;
        if deltas.len() + count > MAX_SAMPLES {
            return Err(VideoProblem::Malformed("too many frames"));
        }
        deltas.extend(std::iter::repeat_n(delta, count));
    }
    // Sizes.
    let sizes: Vec<u32> = if let Some(stsz) = find(&stbl, b"stsz") {
        let fixed = be32(stsz, 4)?;
        let count = be32(stsz, 8)? as usize;
        if count > MAX_SAMPLES {
            return Err(VideoProblem::Malformed("too many frames"));
        }
        if fixed != 0 { vec![fixed; count] } else { (0..count).map(|i| be32(stsz, 12 + i * 4)).collect::<Result<_, _>>()? }
    } else {
        return Err(VideoProblem::Unsupported("compact sample sizes".into()));
    };
    if sizes.len() != deltas.len() {
        return Err(VideoProblem::Malformed("timing and size tables disagree"));
    }
    // Chunk offsets.
    let offsets: Vec<u64> = if let Some(stco) = find(&stbl, b"stco") {
        let c = be32(stco, 4)? as usize;
        if c > MAX_SAMPLES {
            return Err(VideoProblem::Malformed("too many chunks"));
        }
        (0..c).map(|i| be32(stco, 8 + i * 4).map(|v| v as u64)).collect::<Result<_, _>>()?
    } else if let Some(co64) = find(&stbl, b"co64") {
        let c = be32(co64, 4)? as usize;
        if c > MAX_SAMPLES {
            return Err(VideoProblem::Malformed("too many chunks"));
        }
        (0..c).map(|i| be64(co64, 8 + i * 8)).collect::<Result<_, _>>()?
    } else {
        return Err(VideoProblem::Malformed("no chunk offsets"));
    };
    // Samples per chunk.
    let stsc = find(&stbl, b"stsc").ok_or(VideoProblem::Malformed("no chunk table"))?;
    let entries_n = be32(stsc, 4)? as usize;
    let mut runs = Vec::new();
    for i in 0..entries_n {
        let first = be32(stsc, 8 + i * 12)? as usize;
        let per = be32(stsc, 12 + i * 12)? as usize;
        if first == 0 || per == 0 || per > MAX_SAMPLES {
            return Err(VideoProblem::Malformed("bad chunk table"));
        }
        runs.push((first, per));
    }
    let mut samples = Vec::with_capacity(sizes.len());
    let mut si = 0usize;
    for (ci, &off) in offsets.iter().enumerate() {
        let chunk = ci + 1;
        let per = runs.iter().rev().find(|(f, _)| *f <= chunk).map(|(_, p)| *p).ok_or(VideoProblem::Malformed("bad chunk table"))?;
        let mut o = off;
        for _ in 0..per {
            if si >= sizes.len() {
                break;
            }
            samples.push(Sample { offset: o, size: sizes[si], dts: 0, cts_offset: 0, sync: true });
            o = o.checked_add(sizes[si] as u64).ok_or(VideoProblem::Malformed("offset overflow"))?;
            si += 1;
        }
    }
    if samples.len() != sizes.len() {
        return Err(VideoProblem::Malformed("chunk table doesn't cover every frame"));
    }
    let mut t = 0u64;
    for (s, d) in samples.iter_mut().zip(&deltas) {
        s.dts = t;
        t += *d as u64;
    }
    if let Some(ctts) = find(&stbl, b"ctts") {
        let v1 = ctts.first() == Some(&1);
        let n = be32(ctts, 4)? as usize;
        let mut i = 0usize;
        for e in 0..n {
            let count = be32(ctts, 8 + e * 8)? as usize;
            let raw = be32(ctts, 12 + e * 8)?;
            let off = if v1 { raw as i32 as i64 } else { raw as i64 };
            for _ in 0..count {
                if i < samples.len() {
                    samples[i].cts_offset = off;
                }
                i += 1;
            }
        }
    }
    if let Some(stss) = find(&stbl, b"stss") {
        for s in samples.iter_mut() {
            s.sync = false;
        }
        let n = be32(stss, 4)? as usize;
        for i in 0..n {
            let idx = be32(stss, 8 + i * 4)? as usize;
            if idx == 0 || idx > samples.len() {
                return Err(VideoProblem::Malformed("bad key-frame table"));
            }
            samples[idx - 1].sync = true;
        }
    }
    Ok(Some(Track { id, handler, timescale, duration, width, height, rotation, identity_matrix, channels, sample_rate, codec, samples, deltas }))
}

/// The AudioSpecificConfig inside an `esds` box.
fn asc_from_esds(esds: &[u8]) -> Option<Vec<u8>> {
    // Walk the descriptors looking for DecoderSpecificInfo (tag 5).
    let b = esds.get(4..)?;
    let mut i = 0usize;
    while i < b.len() {
        let tag = b[i];
        i += 1;
        let mut len = 0usize;
        for _ in 0..4 {
            let c = *b.get(i)?;
            i += 1;
            len = (len << 7) | (c & 0x7f) as usize;
            if c & 0x80 == 0 {
                break;
            }
        }
        match tag {
            3 => {
                i += 3; // ES_ID, flags (no optional fields in practice)
            }
            4 => {
                i += 13; // objectType, streamType, buffer size, bitrates
            }
            5 => return b.get(i..i + len).map(|s| s.to_vec()),
            _ => i += len,
        }
    }
    None
}

/// Reads a movie's structure. Media bytes stay in the file; samples point at them.
pub fn read<R: Read + Seek>(r: &mut R) -> Result<Movie, VideoProblem> {
    let len = r.seek(SeekFrom::End(0)).map_err(|_| VideoProblem::Malformed("can't read"))?;
    let tops = top_level(r, len)?;
    let first = tops.first().ok_or(VideoProblem::Malformed("empty file"))?;
    if &first.kind != b"ftyp" {
        return Err(VideoProblem::Malformed("not an MP4 (no ftyp first)"));
    }
    let mut brand = [0u8; 4];
    r.seek(SeekFrom::Start(first.start)).map_err(|_| VideoProblem::Malformed("can't read"))?;
    r.read_exact(&mut brand).map_err(|_| VideoProblem::Malformed("short ftyp"))?;
    let moovs: Vec<&BoxHdr> = tops.iter().filter(|b| &b.kind == b"moov").collect();
    if moovs.len() != 1 {
        return Err(VideoProblem::Malformed("needs exactly one moov"));
    }
    let m = moovs[0];
    if m.end - m.start > MAX_MOOV {
        return Err(VideoProblem::Malformed("index too large"));
    }
    if tops.iter().any(|b| &b.kind == b"moof") {
        return Err(VideoProblem::Unsupported("fragmented (streaming) MP4".into()));
    }
    let mut moov = vec![0u8; (m.end - m.start) as usize];
    r.seek(SeekFrom::Start(m.start)).map_err(|_| VideoProblem::Malformed("can't read"))?;
    r.read_exact(&mut moov).map_err(|_| VideoProblem::Malformed("short moov"))?;
    let mb = children(&moov)?;
    let mut tracks = Vec::new();
    for (k, body) in &mb {
        if k == b"trak"
            && let Some(t) = parse_trak(body, 1)?
        {
            tracks.push(t);
        }
    }
    for t in &tracks {
        for s in &t.samples {
            if s.offset.checked_add(s.size as u64).is_none_or(|end| end > len) {
                return Err(VideoProblem::Malformed("frame points past the end of the file"));
            }
        }
    }
    Ok(Movie { brand, tracks, top_boxes: tops.iter().map(|b| b.kind).collect(), moov_boxes: mb.iter().map(|(k, _)| *k).collect(), file_len: len })
}

/// One sample's bytes.
pub fn sample_bytes<R: Read + Seek>(r: &mut R, s: &Sample) -> Result<Vec<u8>, VideoProblem> {
    let mut v = vec![0u8; s.size as usize];
    r.seek(SeekFrom::Start(s.offset)).map_err(|_| VideoProblem::Malformed("can't read"))?;
    r.read_exact(&mut v).map_err(|_| VideoProblem::Malformed("short frame"))?;
    Ok(v)
}

// ---------- H.264 configuration ----------

/// What's in an `avcC` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvcConfig {
    pub profile: u8,
    pub constraints: u8,
    pub level: u8,
    pub length_size: usize,
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
}

pub fn parse_avcc(b: &[u8]) -> Result<AvcConfig, VideoProblem> {
    let bad = VideoProblem::Malformed("bad H.264 configuration");
    if b.len() < 7 || b[0] != 1 {
        return Err(bad);
    }
    let length_size = (b[4] & 3) as usize + 1;
    let mut i = 5usize;
    let nsps = (b[i] & 0x1f) as usize;
    i += 1;
    let mut sps = Vec::new();
    for _ in 0..nsps {
        let l = be16(b, i)? as usize;
        sps.push(b.get(i + 2..i + 2 + l).ok_or(bad.clone())?.to_vec());
        i += 2 + l;
    }
    let npps = *b.get(i).ok_or(bad.clone())? as usize;
    i += 1;
    let mut pps = Vec::new();
    for _ in 0..npps {
        let l = be16(b, i)? as usize;
        pps.push(b.get(i + 2..i + 2 + l).ok_or(bad.clone())?.to_vec());
        i += 2 + l;
    }
    Ok(AvcConfig { profile: b[1], constraints: b[2], level: b[3], length_size, sps, pps })
}

pub fn build_avcc(sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let mut v = vec![1, sps.get(1).copied().unwrap_or(66), sps.get(2).copied().unwrap_or(0xc0), sps.get(3).copied().unwrap_or(31), 0xff, 0xe1];
    v.extend((sps.len() as u16).to_be_bytes());
    v.extend(sps);
    v.push(1);
    v.extend((pps.len() as u16).to_be_bytes());
    v.extend(pps);
    v
}

/// Removes emulation-prevention bytes (00 00 03) from a NAL unit's payload.
fn unescape(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

struct Bits<'a> {
    b: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.b.get(self.pos / 8)?;
        let v = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Some(v as u32)
    }
    fn bits(&mut self, n: u32) -> Option<u32> {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | self.bit()?;
        }
        Some(v)
    }
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some(((1u64 << zeros) - 1 + self.bits(zeros)? as u64) as u32)
    }
    fn se(&mut self) -> Option<i32> {
        let k = self.ue()?;
        Some(if k % 2 == 1 { (k as i32 + 1) / 2 } else { -(k as i32 / 2) })
    }
}

/// The parts of a Constrained Baseline SPS that matter here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpsInfo {
    pub profile: u8,
    pub level: u8,
    pub width: u32,
    pub height: u32,
    pub progressive: bool,
}

/// Parses an SPS (Baseline/Main; High-profile extras are refused here).
pub fn parse_sps(nal: &[u8]) -> Option<SpsInfo> {
    let raw = unescape(nal);
    if raw.first()? & 0x1f != 7 {
        return None;
    }
    let mut b = Bits { b: &raw[1..], pos: 0 };
    let profile = b.bits(8)? as u8;
    let _constraints = b.bits(8)?;
    let level = b.bits(8)? as u8;
    let _id = b.ue()?;
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        return None; // High-family: not Treeline's format
    }
    let _log2_max_frame_num = b.ue()?;
    let poc_type = b.ue()?;
    if poc_type == 0 {
        b.ue()?;
    } else if poc_type == 1 {
        b.bit()?;
        b.se()?;
        b.se()?;
        let n = b.ue()?;
        if n > 255 {
            return None;
        }
        for _ in 0..n {
            b.se()?;
        }
    }
    let _refs = b.ue()?;
    b.bit()?;
    let w_mbs = b.ue()? + 1;
    let h_map = b.ue()? + 1;
    let frame_mbs_only = b.bit()? == 1;
    if !frame_mbs_only {
        b.bit()?;
    }
    b.bit()?; // direct_8x8
    let (mut cl, mut cr, mut ct, mut cb) = (0, 0, 0, 0);
    if b.bit()? == 1 {
        cl = b.ue()?;
        cr = b.ue()?;
        ct = b.ue()?;
        cb = b.ue()?;
    }
    let height_mul = if frame_mbs_only { 1 } else { 2 };
    let width = (w_mbs * 16).checked_sub((cl + cr) * 2)?;
    let height = (h_map * 16 * height_mul).checked_sub((ct + cb) * 2 * height_mul)?;
    Some(SpsInfo { profile, level, width, height, progressive: frame_mbs_only })
}

/// Splits a length-prefixed (MP4-style) sample into NAL units.
pub fn split_nals(sample: &[u8], length_size: usize) -> Option<Vec<&[u8]>> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < sample.len() {
        let mut l = 0usize;
        for k in 0..length_size {
            l = (l << 8) | *sample.get(i + k)? as usize;
        }
        i += length_size;
        if l == 0 || i + l > sample.len() {
            return None;
        }
        out.push(&sample[i..i + l]);
        i += l;
    }
    Some(out)
}

// ---------- Writing ----------

/// A track to write: codec config, timescale, and samples in decode order.
pub struct OutTrack {
    pub video: Option<(u32, u32, Vec<u8>)>, // width, height, avcC
    pub opus: Option<(u16, Vec<u8>)>,       // channels, dOps
    pub timescale: u32,
    /// (bytes, duration in timescale, cts offset, sync)
    pub samples: Vec<(Vec<u8>, u32, i64, bool)>,
}

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 8);
    v.extend(((body.len() + 8) as u32).to_be_bytes());
    v.extend(kind);
    v.extend(body);
    v
}

fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = vec![version];
    b.extend(&flags.to_be_bytes()[1..]);
    b.extend(body);
    bx(kind, &b)
}

const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

fn matrix() -> Vec<u8> {
    MATRIX.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn track_box(id: u32, t: &OutTrack, offsets: &[u32], movie_ms: u64) -> Vec<u8> {
    let dur: u64 = t.samples.iter().map(|s| s.1 as u64).sum();
    let is_video = t.video.is_some();
    // tkhd
    let mut th = Vec::new();
    th.extend(0u32.to_be_bytes()); // created
    th.extend(0u32.to_be_bytes()); // modified
    th.extend(id.to_be_bytes());
    th.extend(0u32.to_be_bytes());
    th.extend((movie_ms as u32).to_be_bytes());
    th.extend([0u8; 8]);
    th.extend(0u16.to_be_bytes()); // layer
    th.extend(0u16.to_be_bytes()); // group
    th.extend((if is_video { 0u16 } else { 0x0100 }).to_be_bytes());
    th.extend(0u16.to_be_bytes());
    th.extend(matrix());
    let (w, h) = t.video.as_ref().map(|v| (v.0, v.1)).unwrap_or((0, 0));
    th.extend((w << 16).to_be_bytes());
    th.extend((h << 16).to_be_bytes());
    let tkhd = full(b"tkhd", 0, 3, &th);
    // mdhd
    let mut md = Vec::new();
    md.extend([0u8; 8]);
    md.extend(t.timescale.to_be_bytes());
    md.extend((dur as u32).to_be_bytes());
    md.extend(0x55c4u16.to_be_bytes()); // "und"
    md.extend(0u16.to_be_bytes());
    let mdhd = full(b"mdhd", 0, 0, &md);
    let mut hd = vec![0u8; 4];
    hd.extend(if is_video { b"vide" } else { b"soun" });
    hd.extend([0u8; 12]);
    hd.extend(if is_video { &b"Video\0"[..] } else { &b"Sound\0"[..] });
    let hdlr = full(b"hdlr", 0, 0, &hd);
    let xmhd = if is_video { full(b"vmhd", 0, 1, &[0u8; 8]) } else { full(b"smhd", 0, 0, &[0u8; 4]) };
    let dref = full(b"dref", 0, 0, &[&1u32.to_be_bytes()[..], &full(b"url ", 0, 1, &[])].concat());
    let dinf = bx(b"dinf", &dref);
    // stsd
    let entry = if let Some((w, h, avcc)) = &t.video {
        let mut e = vec![0u8; 6];
        e.extend(1u16.to_be_bytes()); // data ref index
        e.extend([0u8; 16]);
        e.extend((*w as u16).to_be_bytes());
        e.extend((*h as u16).to_be_bytes());
        e.extend(0x0048_0000u32.to_be_bytes());
        e.extend(0x0048_0000u32.to_be_bytes());
        e.extend(0u32.to_be_bytes());
        e.extend(1u16.to_be_bytes()); // frame count
        e.extend([0u8; 32]); // compressor name
        e.extend(0x0018u16.to_be_bytes());
        e.extend((-1i16).to_be_bytes());
        e.extend(bx(b"avcC", avcc));
        bx(b"avc1", &e)
    } else {
        let (ch, dops) = t.opus.clone().unwrap_or((1, vec![]));
        let mut e = vec![0u8; 6];
        e.extend(1u16.to_be_bytes());
        e.extend([0u8; 8]);
        e.extend(ch.to_be_bytes());
        e.extend(16u16.to_be_bytes());
        e.extend([0u8; 4]);
        e.extend((48_000u32 << 16).to_be_bytes());
        e.extend(bx(b"dOps", &dops));
        bx(b"Opus", &e)
    };
    let stsd = full(b"stsd", 0, 0, &[&1u32.to_be_bytes()[..], &entry].concat());
    // stts (run-length)
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for s in &t.samples {
        match runs.last_mut() {
            Some((c, d)) if *d == s.1 => *c += 1,
            _ => runs.push((1, s.1)),
        }
    }
    let mut st = (runs.len() as u32).to_be_bytes().to_vec();
    for (c, d) in &runs {
        st.extend(c.to_be_bytes());
        st.extend(d.to_be_bytes());
    }
    let stts = full(b"stts", 0, 0, &st);
    let ctts = if t.samples.iter().any(|s| s.2 != 0) {
        let mut runs: Vec<(u32, i64)> = Vec::new();
        for s in &t.samples {
            match runs.last_mut() {
                Some((c, o)) if *o == s.2 => *c += 1,
                _ => runs.push((1, s.2)),
            }
        }
        let mut b = (runs.len() as u32).to_be_bytes().to_vec();
        for (c, o) in &runs {
            b.extend(c.to_be_bytes());
            b.extend((*o as i32).to_be_bytes());
        }
        full(b"ctts", 1, 0, &b)
    } else {
        vec![]
    };
    let stss = if is_video && t.samples.iter().any(|s| !s.3) {
        let syncs: Vec<u32> = t.samples.iter().enumerate().filter(|(_, s)| s.3).map(|(i, _)| i as u32 + 1).collect();
        let mut b = (syncs.len() as u32).to_be_bytes().to_vec();
        for s in syncs {
            b.extend(s.to_be_bytes());
        }
        full(b"stss", 0, 0, &b)
    } else {
        vec![]
    };
    let stsc = full(b"stsc", 0, 0, &[1u32, 1, 1, 1].iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<_>>());
    let mut sz = 0u32.to_be_bytes().to_vec();
    sz.extend((t.samples.len() as u32).to_be_bytes());
    for s in &t.samples {
        sz.extend((s.0.len() as u32).to_be_bytes());
    }
    let stsz = full(b"stsz", 0, 0, &sz);
    let mut co = (offsets.len() as u32).to_be_bytes().to_vec();
    for o in offsets {
        co.extend(o.to_be_bytes());
    }
    let stco = full(b"stco", 0, 0, &co);
    let stbl = bx(b"stbl", &[stsd, stts, ctts, stss, stsc, stsz, stco].concat());
    let minf = bx(b"minf", &[xmhd, dinf, stbl].concat());
    let mdia = bx(b"mdia", &[mdhd, hdlr, minf].concat());
    bx(b"trak", &[tkhd, mdia].concat())
}

/// Writes Treeline's clean MP4: `ftyp`, `moov`, `mdat`. Samples from the two
/// tracks are interleaved by time so playback can start early.
pub fn write(video: &OutTrack, audio: Option<&OutTrack>) -> Vec<u8> {
    let mut ft = b"isom".to_vec();
    ft.extend(512u32.to_be_bytes());
    for b in [b"isom", b"iso2", b"avc1", b"mp41"] {
        ft.extend(b);
    }
    let ftyp = bx(b"ftyp", &ft);
    let tracks: Vec<&OutTrack> = std::iter::once(video).chain(audio).collect();
    // Interleave by decode time.
    let mut order: Vec<(f64, usize, usize)> = Vec::new();
    for (ti, t) in tracks.iter().enumerate() {
        let mut time = 0u64;
        for (si, s) in t.samples.iter().enumerate() {
            order.push((time as f64 / t.timescale.max(1) as f64, ti, si));
            time += s.1 as u64;
        }
    }
    order.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let movie_ms = tracks
        .iter()
        .map(|t| t.samples.iter().map(|s| s.1 as u64).sum::<u64>() * 1000 / t.timescale.max(1) as u64)
        .max()
        .unwrap_or(0);
    let build_moov = |offsets: &[Vec<u32>]| {
        let mut mv = Vec::new();
        mv.extend([0u8; 8]);
        mv.extend(1000u32.to_be_bytes());
        mv.extend((movie_ms as u32).to_be_bytes());
        mv.extend(0x0001_0000u32.to_be_bytes()); // rate
        mv.extend(0x0100u16.to_be_bytes()); // volume
        mv.extend([0u8; 10]);
        mv.extend(matrix());
        mv.extend([0u8; 24]);
        mv.extend((tracks.len() as u32 + 1).to_be_bytes());
        let mvhd = full(b"mvhd", 0, 0, &mv);
        let traks: Vec<u8> = tracks.iter().enumerate().flat_map(|(i, t)| track_box(i as u32 + 1, t, &offsets[i], movie_ms)).collect();
        bx(b"moov", &[mvhd, traks].concat())
    };
    // First pass for the moov size, then real offsets.
    let zero: Vec<Vec<u32>> = tracks.iter().map(|t| vec![0; t.samples.len()]).collect();
    let moov_len = build_moov(&zero).len();
    let mut offsets: Vec<Vec<u32>> = zero;
    let mut pos = (ftyp.len() + moov_len + 8) as u32;
    for &(_, ti, si) in &order {
        offsets[ti][si] = pos;
        pos += tracks[ti].samples[si].0.len() as u32;
    }
    let moov = build_moov(&offsets);
    let mdat_len: usize = order.iter().map(|&(_, ti, si)| tracks[ti].samples[si].0.len()).sum();
    let mut out = Vec::with_capacity(ftyp.len() + moov.len() + 8 + mdat_len);
    out.extend(ftyp);
    out.extend(moov);
    out.extend(((mdat_len + 8) as u32).to_be_bytes());
    out.extend(b"mdat");
    for &(_, ti, si) in &order {
        out.extend(&tracks[ti].samples[si].0);
    }
    out
}

/// Builds a `dOps` box body for an Opus track.
pub fn build_dops(channels: u8, pre_skip: u16, input_rate: u32) -> Vec<u8> {
    let mut v = vec![0u8, channels];
    v.extend(pre_skip.to_be_bytes());
    v.extend(input_rate.to_be_bytes());
    v.extend(0i16.to_be_bytes());
    v.push(0); // mapping family 0 (mono/stereo)
    v
}

// ---------- The strict check ----------

/// What a checked video is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: usize,
    pub has_sound: bool,
}

fn fits(w: u32, h: u32) -> bool {
    let (long, short) = if w >= h { (w, h) } else { (h, w) };
    long <= MAX_LONG_SIDE && short <= MAX_SHORT_SIDE && w >= 16 && h >= 16
}

/// Accepts only Treeline's video format and writes it out fresh.
pub fn inspect_and_rebuild(bytes: &[u8]) -> Result<(Vec<u8>, VideoInfo), VideoProblem> {
    let mut cur = std::io::Cursor::new(bytes);
    let movie = read(&mut cur)?;
    // Only the boxes Treeline writes. (Anything else is ignored by players
    // but could carry data; it's dropped by the rebuild anyway, but a file
    // that has it wasn't made by a Treeline app.)
    if movie.top_boxes.iter().any(|k| !matches!(k, b"ftyp" | b"moov" | b"mdat" | b"free")) {
        return Err(VideoProblem::Unsupported("extra sections in the file".into()));
    }
    let videos: Vec<&Track> = movie.tracks.iter().filter(|t| t.is_video()).collect();
    let audios: Vec<&Track> = movie.tracks.iter().filter(|t| t.is_audio()).collect();
    if videos.len() != 1 || audios.len() > 1 {
        return Err(VideoProblem::Unsupported("one picture track and at most one sound track".into()));
    }
    let v = videos[0];
    let avcc = match &v.codec {
        Codec::Avc(a) => a,
        Codec::Hevc => return Err(VideoProblem::Hevc),
        _ => return Err(VideoProblem::Unsupported("picture format other than H.264".into())),
    };
    let cfg = parse_avcc(avcc)?;
    if cfg.profile != 66 || cfg.level > 31 || cfg.length_size != 4 || cfg.sps.len() != 1 || cfg.pps.len() != 1 {
        return Err(VideoProblem::Unsupported("not Treeline's H.264 format (Constrained Baseline, level 3.1)".into()));
    }
    if cfg.sps[0].len() > 128 || cfg.pps[0].len() > 64 || cfg.pps[0].first().map(|b| b & 0x1f) != Some(8) {
        return Err(VideoProblem::Malformed("bad H.264 parameter sets"));
    }
    let sps = parse_sps(&cfg.sps[0]).ok_or(VideoProblem::Malformed("unreadable H.264 parameters"))?;
    if sps.profile != 66 || !sps.progressive {
        return Err(VideoProblem::Unsupported("interlaced or non-baseline H.264".into()));
    }
    if !fits(sps.width, sps.height) {
        return Err(VideoProblem::TooBig { width: sps.width, height: sps.height });
    }
    if sps.width != v.width || sps.height != v.height || !v.identity_matrix {
        return Err(VideoProblem::Malformed("picture size or rotation doesn't match"));
    }
    let dur_ms = v.duration_ms();
    if dur_ms > MAX_VIDEO_MS + 500 {
        return Err(VideoProblem::TooLong { seconds: dur_ms / 1000 });
    }
    if v.samples.is_empty() || !v.samples[0].sync {
        return Err(VideoProblem::Malformed("video must start with a key frame"));
    }
    let fps = v.samples.len() as f64 / (dur_ms.max(1) as f64 / 1000.0);
    if fps > MAX_FPS && v.samples.len() > 2 {
        return Err(VideoProblem::Unsupported(format!("{fps:.0} frames per second (30 at most)")));
    }
    if v.timescale == 0 || v.deltas.contains(&0) {
        return Err(VideoProblem::Malformed("bad frame timing"));
    }

    // Every frame: well-formed NAL units, picture slices (and their
    // timing/supplemental info) only. Parameter sets live in avcC.
    let mut vs = Vec::with_capacity(v.samples.len());
    for (i, s) in v.samples.iter().enumerate() {
        let data = &bytes[s.offset as usize..(s.offset + s.size as u64) as usize];
        let nals = split_nals(data, 4).ok_or(VideoProblem::Malformed("broken frame"))?;
        let mut picture = false;
        for n in &nals {
            let h = n[0];
            if h & 0x80 != 0 {
                return Err(VideoProblem::Malformed("broken frame"));
            }
            match h & 0x1f {
                1 | 5 => picture = true,
                6 | 9 => {}
                t => return Err(VideoProblem::Unsupported(format!("unexpected data in a frame (type {t})"))),
            }
            if (h & 0x1f == 5) != s.sync && h & 0x1f != 6 && h & 0x1f != 9 {
                return Err(VideoProblem::Malformed("key-frame marks don't match the frames"));
            }
        }
        if !picture {
            return Err(VideoProblem::Malformed("a frame with no picture"));
        }
        vs.push((data.to_vec(), v.deltas[i], s.cts_offset, s.sync));
    }
    let video = OutTrack { video: Some((v.width, v.height, avcc.clone())), opus: None, timescale: v.timescale, samples: vs };

    let audio = match audios.first() {
        None => None,
        Some(a) => {
            let dops = match &a.codec {
                Codec::Opus(d) => d,
                _ => return Err(VideoProblem::Unsupported("sound format other than Opus".into())),
            };
            if dops.len() != 11 || dops[0] != 0 || !(1..=2).contains(&dops[1]) || dops[10] != 0 || a.timescale != 48_000 {
                return Err(VideoProblem::Unsupported("Opus settings".into()));
            }
            if a.duration_ms() > MAX_VIDEO_MS + 1_000 {
                return Err(VideoProblem::TooLong { seconds: a.duration_ms() / 1000 });
            }
            let mut out = Vec::with_capacity(a.samples.len());
            for (i, s) in a.samples.iter().enumerate() {
                let data = &bytes[s.offset as usize..(s.offset + s.size as u64) as usize];
                let samples = crate::opus_toc_samples(data).ok_or(VideoProblem::Malformed("broken sound packet"))?;
                if data.len() > 1_275 * 3 || samples != a.deltas[i] {
                    return Err(VideoProblem::Malformed("sound packet timing"));
                }
                out.push((data.to_vec(), a.deltas[i], 0, true));
            }
            Some(OutTrack { video: None, opus: Some((dops[1] as u16, dops.clone())), timescale: 48_000, samples: out })
        }
    };
    let rebuilt = write(&video, audio.as_ref());
    let info = VideoInfo { width: v.width, height: v.height, duration_ms: dur_ms, frames: v.samples.len(), has_sound: audio.is_some() };
    Ok((rebuilt, info))
}
