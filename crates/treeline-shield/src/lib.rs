//! # Treeline Shield
//!
//! Treeline's own file safety checker. Every photo, voice clip and file is
//! checked **on the sender's phone before it is sent**, and checked again
//! **on the receiver's phone before it is shown**. The second check matters
//! because a modified app could skip the first.
//!
//! Shield is entirely self-contained. It uses no operating-system antivirus
//! (no Microsoft Defender/AMSI, no Google Play Protect), no ClamAV, and no
//! cloud lookups. Nothing about your files ever leaves the device to be
//! checked.
//!
//! ## The pipeline
//!
//! 1. **Size:** nothing over 25 MB.
//! 2. **What is it really?** The type comes from the bytes, never the name.
//!    Programs, scripts, installers, shortcuts, archives, disk images, Office
//!    documents and web pages are refused outright, and so is anything
//!    unrecognised.
//! 3. **Name tricks:** hidden right-to-left characters, double extensions
//!    (`invoice.pdf.exe`), and names that don't match the contents are refused.
//! 4. **Signatures:** Treeline's own rules look for hidden programs, appended
//!    archives, web-shell code and known-bad files. Signed rule updates travel
//!    over the mesh.
//! 5. **Rebuild:** photos are re-drawn from pixels (also stripping GPS
//!    location and camera data), voice clips are re-packaged with their tags
//!    removed, text is cleaned of disguising characters, and PDFs are inspected
//!    for scripts, launch actions and embedded files.
//! 6. **Re-check** the rebuilt file against the signatures.

pub mod apk;
pub mod image_rebuild;
pub mod mp4;
pub mod names;
pub mod opus;
pub mod pdf;
pub mod rules;
pub mod sniff;

use sha2::{Digest, Sha256};
use thiserror::Error;
use treeline_core::post::{MediaKind, MediaRef, MAX_MEDIA_BYTES, MAX_VIDEO_BYTES};

use crate::names::NameProblem;
use crate::rules::RuleSet;
use crate::sniff::{Detected, SafeKind};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ShieldError {
    #[error("rule update rejected: {0}")]
    BadRules(&'static str),
}

/// Why a file was refused. `message()` gives the text shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockReason {
    Empty,
    TooLarge { bytes: usize },
    DangerousType(&'static str),
    UnknownType,
    Name(NameProblem),
    Signature { rule_id: String, description: String },
    BrokenImage(String),
    /// A picture badge must be a photo.
    NotAPhoto,
    ImageTooLarge { width: u32, height: u32 },
    BrokenAudio(String),
    AudioTooLong { seconds: u64 },
    PdfActive(&'static str),
    PdfEncrypted,
    PdfUninspectable(&'static str),
    PdfBomb,
    VideoTooLong { seconds: u64 },
    VideoTooBig { width: u32, height: u32 },
    VideoHevc,
    VideoNotPrepared(String),
    BrokenVideo(String),
    /// Incoming only: the bytes aren't the ones the sender signed.
    TamperedInTransit,
}

impl BlockReason {
    pub fn message(&self) -> String {
        use BlockReason::*;
        match self {
            Empty => "This file is empty.".into(),
            TooLarge { bytes } => format!("This file is {:.1} MB. Treeline carries files up to 25 MB.", *bytes as f64 / 1_048_576.0),
            DangerousType(what) => format!("This is {what}. Treeline doesn't send programs, scripts, archives or documents that can run code."),
            UnknownType => "Treeline couldn't tell what kind of file this is, so it won't send it. Photos, voice clips, PDFs and plain text are supported.".into(),
            Name(NameProblem::HiddenCharacters) => "The file name contains hidden characters that can disguise what it is.".into(),
            Name(NameProblem::BadCharacters) => "The file name contains characters that aren't allowed.".into(),
            Name(NameProblem::TooLong) => "The file name is too long.".into(),
            Name(NameProblem::BlockedExtension(ext)) => format!("Files ending in .{ext} can run code, so Treeline won't send them."),
            Name(NameProblem::Mismatch { claimed }) => format!("This file is named .{claimed} but it's something else inside. Disguised files aren't sent."),
            Signature { description, .. } => format!("Shield found {description} inside this file."),
            BrokenImage(_) => "This image is damaged or not a real image.".into(),
            NotAPhoto => "A picture badge has to be a photo or picture (JPEG, PNG, WebP or GIF).".into(),
            ImageTooLarge { width, height } => format!("This image is {width}×{height}, which is too large to be a normal photo."),
            BrokenAudio(_) => "This voice clip is damaged or contains something that isn't audio.".into(),
            AudioTooLong { seconds } => format!("This clip is {} min long. Voice clips can be up to 10 minutes.", seconds / 60),
            PdfActive(what) => format!("This PDF contains {what}. Treeline only sends PDFs that can't run anything."),
            PdfEncrypted => "This PDF is encrypted, so Shield can't check it.".into(),
            PdfUninspectable(why) => format!("Shield can't fully check this PDF: {why}."),
            PdfBomb => "This PDF expands to an enormous size when opened (a \"zip bomb\").".into(),
            VideoTooLong { seconds } => format!("This video is {}:{:02} long. Videos can be up to 5 minutes.", seconds / 60, seconds % 60),
            VideoTooBig { width, height } => format!("This video is {width}×{height}. Videos are sent at up to 720p."),
            VideoHevc => "This video uses HEVC (\"High Efficiency\"), which Treeline can't read yet. On an iPhone, set Camera → Formats → Most Compatible and record again.".into(),
            VideoNotPrepared(why) => format!("This video wasn't prepared by Treeline ({why}). Attach the original and Treeline will shrink and rebuild it."),
            BrokenVideo(_) => "This video is damaged or contains something that isn't video.".into(),
            TamperedInTransit => "This file was changed after the sender signed it.".into(),
        }
    }
}

/// A file that passed, rebuilt and ready to send or show.
#[derive(Debug, Clone)]
pub struct CleanFile {
    pub name: String,
    pub kind: SafeKind,
    pub bytes: Vec<u8>,
    /// Reference to put in the post or message (hash of the rebuilt bytes).
    pub media: MediaRef,
    /// What Shield changed, in plain words ("Removed location data").
    pub changes: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum Verdict {
    Clean(CleanFile),
    Blocked(BlockReason),
}

impl Verdict {
    pub fn is_clean(&self) -> bool {
        matches!(self, Verdict::Clean(_))
    }

    pub fn blocked(&self) -> Option<&BlockReason> {
        match self {
            Verdict::Blocked(r) => Some(r),
            Verdict::Clean(_) => None,
        }
    }
}

/// Text files are capped well below the general limit.
pub const MAX_TEXT_BYTES: usize = 1024 * 1024;

pub struct Shield {
    rules: RuleSet,
}

impl Default for Shield {
    fn default() -> Self {
        Self::new()
    }
}

impl Shield {
    /// A Shield with the built-in rules.
    pub fn new() -> Self {
        Shield { rules: RuleSet::builtin() }
    }

    pub fn rules(&self) -> &RuleSet {
        &self.rules
    }

    pub fn rules_mut(&mut self) -> &mut RuleSet {
        &mut self.rules
    }

    /// Run on the sender's phone when a file is attached. Only a `Clean`
    /// result may be sent, and what's sent is the rebuilt `bytes`.
    pub fn check_outgoing(&self, name: &str, bytes: &[u8]) -> Verdict {
        match self.pipeline(name, bytes) {
            Ok(f) => Verdict::Clean(f),
            Err(r) => Verdict::Blocked(r),
        }
    }

    /// Turns a picture someone picked into their picture badge: the full
    /// pipeline first (type, name, signatures, rebuilt from pixels with
    /// location and camera data removed), then cropped to a square and
    /// shrunk to 128 × 128 so it fits in 16 KB and can cross Bluetooth.
    /// Receivers run [`Shield::check_incoming`] on it like any photo.
    pub fn make_badge_photo(&self, name: &str, bytes: &[u8]) -> Verdict {
        let f = match self.pipeline(name, bytes) {
            Ok(f) => f,
            Err(r) => return Verdict::Blocked(r),
        };
        if f.media.kind != MediaKind::Image {
            return Verdict::Blocked(BlockReason::NotAPhoto);
        }
        let out = match image_rebuild::badge(&f.bytes, f.kind, treeline_core::profile::PHOTO_MAX_BYTES as usize) {
            Ok(b) => b,
            Err(image_rebuild::ImageProblem::TooLarge { width, height }) => return Verdict::Blocked(BlockReason::ImageTooLarge { width, height }),
            Err(image_rebuild::ImageProblem::Undecodable(s)) => return Verdict::Blocked(BlockReason::BrokenImage(s)),
        };
        // The badge is new bytes: check them against the signatures too.
        if let Some(hit) = self.rules.scan(&out.bytes, false) {
            return Verdict::Blocked(BlockReason::Signature { rule_id: hit.rule_id, description: hit.description });
        }
        let media = MediaRef::for_bytes(&out.bytes, MediaKind::Image, None, None);
        let mut changes = f.changes;
        changes.push("Cropped to a square and shrunk to a small badge".into());
        Verdict::Clean(CleanFile { name: String::new(), kind: out.kind, bytes: out.bytes, media, changes })
    }

    /// Run on the receiver's phone before showing or saving a file: confirms
    /// the bytes are the ones the sender signed, then runs the full pipeline
    /// again (the sender's app might have been modified to skip it).
    pub fn check_incoming(&self, expected: &MediaRef, bytes: &[u8]) -> Verdict {
        if !expected.matches(bytes) {
            return Verdict::Blocked(BlockReason::TamperedInTransit);
        }
        let name = expected.name.clone().unwrap_or_default();
        self.check_outgoing(&name, bytes)
    }

    fn pipeline(&self, name: &str, bytes: &[u8]) -> Result<CleanFile, BlockReason> {
        if bytes.is_empty() {
            return Err(BlockReason::Empty);
        }
        let kind = match sniff::detect(bytes) {
            Detected::Safe(k) => k,
            Detected::Dangerous(what) => return Err(BlockReason::DangerousType(what)),
            Detected::Unknown => return Err(BlockReason::UnknownType),
        };
        let cap = if kind == SafeKind::Mp4 { MAX_VIDEO_BYTES } else { MAX_MEDIA_BYTES };
        if bytes.len() > cap as usize {
            return Err(BlockReason::TooLarge { bytes: bytes.len() });
        }
        if !name.is_empty() {
            names::check_name(name, kind).map_err(BlockReason::Name)?;
        }
        let is_text = kind == SafeKind::Text;
        if let Some(hit) = self.rules.scan(bytes, is_text) {
            return Err(BlockReason::Signature { rule_id: hit.rule_id, description: hit.description });
        }

        let mut changes = Vec::new();
        let (out, out_kind, media_kind, duration_ms) = match kind {
            k if k.is_image() => {
                let r = image_rebuild::rebuild(bytes, k).map_err(|e| match e {
                    image_rebuild::ImageProblem::TooLarge { width, height } => BlockReason::ImageTooLarge { width, height },
                    image_rebuild::ImageProblem::Undecodable(s) => BlockReason::BrokenImage(s),
                })?;
                changes.push("Rebuilt the image from its pixels".to_string());
                changes.push("Removed location, camera and other hidden data".to_string());
                (r.bytes, r.kind, MediaKind::Image, None)
            }
            SafeKind::OggOpus => {
                let r = opus::rebuild(bytes).map_err(|e| match e {
                    opus::OpusProblem::TooLong { seconds } => BlockReason::AudioTooLong { seconds },
                    other => BlockReason::BrokenAudio(format!("{other:?}")),
                })?;
                changes.push("Re-packaged the voice clip and removed its tags".to_string());
                (r.bytes, SafeKind::OggOpus, MediaKind::Audio, Some(r.duration_ms))
            }
            SafeKind::Pdf => {
                let report = pdf::inspect(bytes).map_err(|e| match e {
                    pdf::PdfProblem::ActiveContent(w) => BlockReason::PdfActive(w),
                    pdf::PdfProblem::Encrypted => BlockReason::PdfEncrypted,
                    pdf::PdfProblem::CannotInspect(w) => BlockReason::PdfUninspectable(w),
                    pdf::PdfProblem::DecompressionBomb => BlockReason::PdfBomb,
                    pdf::PdfProblem::NotPdf => BlockReason::UnknownType,
                })?;
                changes.push(format!("Checked {} internal streams: no scripts or embedded files", report.streams_inspected));
                if report.links > 0 {
                    changes.push(format!("Contains {} web link(s); you'll be asked before any opens", report.links));
                }
                (bytes.to_vec(), SafeKind::Pdf, MediaKind::File, None)
            }
            SafeKind::Mp4 => {
                let (out, info) = mp4::inspect_and_rebuild(bytes).map_err(|e| match e {
                    mp4::VideoProblem::TooLong { seconds } => BlockReason::VideoTooLong { seconds },
                    mp4::VideoProblem::TooBig { width, height } => BlockReason::VideoTooBig { width, height },
                    mp4::VideoProblem::Hevc => BlockReason::VideoHevc,
                    mp4::VideoProblem::Unsupported(why) => BlockReason::VideoNotPrepared(why),
                    mp4::VideoProblem::Malformed(why) => BlockReason::BrokenVideo(why.to_string()),
                })?;
                changes.push("Rebuilt the video file from its frames: no location, camera tags or hidden data".to_string());
                (out, SafeKind::Mp4, MediaKind::Video, Some(info.duration_ms as u32))
            }
            SafeKind::Text => {
                if bytes.len() > MAX_TEXT_BYTES {
                    return Err(BlockReason::TooLarge { bytes: bytes.len() });
                }
                let s = std::str::from_utf8(bytes).map_err(|_| BlockReason::UnknownType)?;
                let cleaned: String = s
                    .trim_start_matches('\u{feff}')
                    .chars()
                    .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
                    .collect();
                if cleaned.len() != s.len() {
                    changes.push("Removed hidden text-direction characters".to_string());
                }
                (cleaned.into_bytes(), SafeKind::Text, MediaKind::File, None)
            }
            _ => unreachable!("all safe kinds handled"),
        };

        if let Some(hit) = self.rules.scan(&out, out_kind == SafeKind::Text) {
            return Err(BlockReason::Signature { rule_id: hit.rule_id, description: hit.description });
        }

        let clean_name = names::clean_name(if name.is_empty() { "file" } else { name }, out_kind);
        let media = MediaRef {
            hash: Sha256::digest(&out).into(),
            kind: media_kind,
            size: out.len() as u32,
            name: Some(clean_name.clone()),
            duration_ms,
        };
        Ok(CleanFile { name: clean_name, kind: out_kind, bytes: out, media, changes })
    }
}

/// Samples (at 48 kHz) in one Opus packet, read from its TOC byte (RFC 6716 §3.1).
pub fn opus_toc_samples(packet: &[u8]) -> Option<u32> {
    let toc = *packet.first()?;
    let config = toc >> 3;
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
    let samples = frames * half_ms * 24;
    (samples > 0 && samples <= 5_760).then_some(samples)
}
