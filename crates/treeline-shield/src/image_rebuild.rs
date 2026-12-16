//! Photo rebuilding.
//!
//! An image is decoded to raw pixels with memory-safe Rust decoders, then a
//! brand-new file is written from those pixels. Anything that isn't pixels
//! (hidden payloads, appended archives, scripts in comments, EXIF data
//! including GPS location, camera serial numbers) doesn't survive. The EXIF
//! orientation is applied to the pixels first, so photos stay the right way up.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits};

use crate::sniff::SafeKind;

/// Largest width or height accepted (stops "decompression bomb" images).
pub const MAX_DIMENSION: u32 = 12_000;
/// Largest total pixel count accepted.
pub const MAX_PIXELS: u64 = 50_000_000;
/// Photos are scaled down to this on the long side: plenty for a phone, and
/// it keeps Wi-Fi Direct transfers quick.
pub const OUTPUT_MAX_SIDE: u32 = 2_560;
pub const JPEG_QUALITY: u8 = 85;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageProblem {
    TooLarge { width: u32, height: u32 },
    Undecodable(String),
}

pub struct RebuiltImage {
    pub bytes: Vec<u8>,
    pub kind: SafeKind,
    pub width: u32,
    pub height: u32,
}

fn format_for(kind: SafeKind) -> Option<ImageFormat> {
    Some(match kind {
        SafeKind::Jpeg => ImageFormat::Jpeg,
        SafeKind::Png => ImageFormat::Png,
        SafeKind::Webp => ImageFormat::WebP,
        SafeKind::Gif => ImageFormat::Gif,
        _ => return None,
    })
}

pub fn rebuild(bytes: &[u8], kind: SafeKind) -> Result<RebuiltImage, ImageProblem> {
    let format = format_for(kind).ok_or_else(|| ImageProblem::Undecodable("not an image".into()))?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);

    let mut decoder = reader.into_decoder().map_err(|e| ImageProblem::Undecodable(e.to_string()))?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || w > MAX_DIMENSION || h > MAX_DIMENSION || (w as u64) * (h as u64) > MAX_PIXELS {
        return Err(ImageProblem::TooLarge { width: w, height: h });
    }
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| ImageProblem::Undecodable(e.to_string()))?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    if img.width().max(img.height()) > OUTPUT_MAX_SIDE {
        img = img.resize(OUTPUT_MAX_SIDE, OUTPUT_MAX_SIDE, FilterType::Triangle);
    }

    let (width, height) = (img.width(), img.height());
    let mut out = Vec::new();
    let out_kind = if img.color().has_alpha() {
        let rgba = img.to_rgba8();
        PngEncoder::new(&mut out)
            .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
            .map_err(|e| ImageProblem::Undecodable(e.to_string()))?;
        SafeKind::Png
    } else {
        let rgb = img.to_rgb8();
        JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
            .write_image(&rgb, width, height, image::ExtendedColorType::Rgb8)
            .map_err(|e| ImageProblem::Undecodable(e.to_string()))?;
        SafeKind::Jpeg
    };
    Ok(RebuiltImage { bytes: out, kind: out_kind, width, height })
}

/// Side of a picture badge, in pixels.
pub const BADGE_SIDE: u32 = 128;

/// A square, small picture badge from an already-rebuilt image: centre
/// crop, shrink to [`BADGE_SIDE`], then the smallest encoding that fits in
/// `max_bytes` (PNG if it has see-through parts and fits, else JPEG at
/// falling quality).
pub fn badge(bytes: &[u8], kind: SafeKind, max_bytes: usize) -> Result<RebuiltImage, ImageProblem> {
    let format = format_for(kind).ok_or_else(|| ImageProblem::Undecodable("not an image".into()))?;
    let img = image::load_from_memory_with_format(bytes, format).map_err(|e| ImageProblem::Undecodable(e.to_string()))?;
    let side = img.width().min(img.height());
    if side == 0 {
        return Err(ImageProblem::TooLarge { width: img.width(), height: img.height() });
    }
    let x = (img.width() - side) / 2;
    let y = (img.height() - side) / 2;
    let sq = img.crop_imm(x, y, side, side).resize_exact(BADGE_SIDE, BADGE_SIDE, FilterType::Lanczos3);
    let n = BADGE_SIDE;
    if sq.color().has_alpha() {
        let rgba = sq.to_rgba8();
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&rgba, n, n, image::ExtendedColorType::Rgba8)
            .map_err(|e| ImageProblem::Undecodable(e.to_string()))?;
        if out.len() <= max_bytes {
            return Ok(RebuiltImage { bytes: out, kind: SafeKind::Png, width: n, height: n });
        }
    }
    // No see-through parts left: lay it on white, then JPEG.
    let rgba = sq.to_rgba8();
    let mut rgb = image::RgbImage::new(n, n);
    for (p, q) in rgb.pixels_mut().zip(rgba.pixels()) {
        let a = q[3] as u32;
        for c in 0..3 {
            p[c] = ((q[c] as u32 * a + 255 * (255 - a)) / 255) as u8;
        }
    }
    for quality in [85u8, 75, 65, 55, 45, 35] {
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, quality)
            .write_image(&rgb, n, n, image::ExtendedColorType::Rgb8)
            .map_err(|e| ImageProblem::Undecodable(e.to_string()))?;
        if out.len() <= max_bytes {
            return Ok(RebuiltImage { bytes: out, kind: SafeKind::Jpeg, width: n, height: n });
        }
    }
    Err(ImageProblem::Undecodable("couldn't make the picture small enough".into()))
}
