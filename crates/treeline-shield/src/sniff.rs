//! Content-based file type detection.
//!
//! Treeline never trusts a file's name. This looks at the bytes themselves and
//! answers one of three things: it's one of the few types we allow, it's a
//! known-dangerous type (programs, scripts, archives, macro documents), or we
//! don't know what it is (which is also refused).

/// File types Treeline will carry, after rebuilding them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SafeKind {
    Jpeg,
    Png,
    Webp,
    Gif,
    OggOpus,
    Pdf,
    Text,
    /// MP4 video (accepted only in Treeline's own format, see `mp4`).
    Mp4,
}

impl SafeKind {
    pub fn label(self) -> &'static str {
        match self {
            SafeKind::Jpeg => "JPEG photo",
            SafeKind::Png => "PNG image",
            SafeKind::Webp => "WebP image",
            SafeKind::Gif => "GIF image",
            SafeKind::OggOpus => "Opus voice clip",
            SafeKind::Pdf => "PDF document",
            SafeKind::Text => "plain text",
            SafeKind::Mp4 => "MP4 video",
        }
    }

    pub fn is_image(self) -> bool {
        matches!(self, SafeKind::Jpeg | SafeKind::Png | SafeKind::Webp | SafeKind::Gif)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detected {
    Safe(SafeKind),
    /// A known-dangerous type, with a human description.
    Dangerous(&'static str),
    Unknown,
}

fn starts(b: &[u8], magic: &[u8]) -> bool {
    b.len() >= magic.len() && &b[..magic.len()] == magic
}

fn at(b: &[u8], offset: usize, magic: &[u8]) -> bool {
    b.len() >= offset + magic.len() && &b[offset..offset + magic.len()] == magic
}

/// Text-y prefixes that mean "this is code", checked case-insensitively after
/// skipping a UTF-8 BOM and leading whitespace.
const CODE_PREFIXES: &[(&str, &str)] = &[
    ("#!", "a script (shebang)"),
    ("<!doctype html", "a web page (HTML)"),
    ("<html", "a web page (HTML)"),
    ("<script", "a web script (HTML)"),
    ("<svg", "an SVG image, which can contain scripts"),
    ("<?xml", "an XML document, which can contain scripts"),
    ("<?php", "a PHP script"),
    ("{\\rtf", "an RTF document"),
    ("@echo", "a Windows batch script"),
    ("<job", "a Windows script file"),
    ("<package", "a Windows script file"),
    ("[internetshortcut]", "an internet shortcut"),
];

/// Identifies a file from its bytes.
pub fn detect(b: &[u8]) -> Detected {
    use Detected::*;
    use SafeKind::*;

    // --- Programs and executable code ---
    if starts(b, b"MZ") {
        return Dangerous("a Windows program (EXE/DLL)");
    }
    if starts(b, b"\x7fELF") {
        return Dangerous("a Linux or Android program (ELF)");
    }
    for m in [&b"\xfe\xed\xfa\xce"[..], b"\xfe\xed\xfa\xcf", b"\xce\xfa\xed\xfe", b"\xcf\xfa\xed\xfe"] {
        if starts(b, m) {
            return Dangerous("a macOS program (Mach-O)");
        }
    }
    if starts(b, b"\xca\xfe\xba\xbe") {
        return Dangerous("a Java class or macOS universal program");
    }
    if starts(b, b"dex\n") {
        return Dangerous("Android app code (DEX)");
    }
    if starts(b, b"\0asm") {
        return Dangerous("WebAssembly code");
    }
    if starts(b, b"L\0\0\0\x01\x14\x02\0") {
        return Dangerous("a Windows shortcut (LNK)");
    }
    if starts(b, b"MSCF") {
        return Dangerous("a Windows cabinet installer (CAB)");
    }

    // --- Archives and containers (can hide anything) ---
    if starts(b, b"PK\x03\x04") || starts(b, b"PK\x05\x06") || starts(b, b"PK\x07\x08") {
        return Dangerous("a ZIP-based file (ZIP, APK, JAR, or Office document)");
    }
    if starts(b, b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
        return Dangerous("an old-style Office document or MSI installer, which can hold macros");
    }
    if starts(b, b"Rar!\x1a\x07") {
        return Dangerous("a RAR archive");
    }
    if starts(b, b"7z\xbc\xaf\x27\x1c") {
        return Dangerous("a 7-Zip archive");
    }
    if starts(b, b"\x1f\x8b") {
        return Dangerous("a gzip archive");
    }
    if starts(b, b"\xfd7zXZ\0") {
        return Dangerous("an XZ archive");
    }
    if starts(b, b"BZh") {
        return Dangerous("a bzip2 archive");
    }
    if starts(b, b"\x28\xb5\x2f\xfd") {
        return Dangerous("a Zstandard archive");
    }
    if at(b, 257, b"ustar") {
        return Dangerous("a TAR archive");
    }
    if at(b, 0x8001, b"CD001") {
        return Dangerous("a disk image (ISO)");
    }
    if b.len() >= 512 && &b[b.len() - 512..b.len() - 508] == b"koly" {
        return Dangerous("a macOS disk image (DMG)");
    }
    if starts(b, b"vhdxfile") || starts(b, b"conectix") {
        return Dangerous("a virtual disk image (VHD)");
    }

    // --- Allowed types ---
    if starts(b, b"\xff\xd8\xff") {
        return Safe(Jpeg);
    }
    if starts(b, b"\x89PNG\r\n\x1a\n") {
        return Safe(Png);
    }
    if starts(b, b"RIFF") && at(b, 8, b"WEBP") {
        return Safe(Webp);
    }
    if starts(b, b"GIF87a") || starts(b, b"GIF89a") {
        return Safe(Gif);
    }
    if starts(b, b"OggS") {
        return if at(b, 28, b"OpusHead") { Safe(OggOpus) } else { Dangerous("an Ogg file that isn't an Opus voice clip") };
    }
    if starts(b, b"%PDF-") {
        return Safe(Pdf);
    }
    if at(b, 4, b"ftyp") {
        return Safe(Mp4);
    }

    // --- Text ---
    if let Ok(s) = std::str::from_utf8(b) {
        if s.contains('\0') {
            return Unknown;
        }
        let head: String = s
            .trim_start_matches('\u{feff}')
            .trim_start()
            .chars()
            .take(32)
            .flat_map(char::to_lowercase)
            .collect();
        for (prefix, what) in CODE_PREFIXES {
            if head.starts_with(prefix) {
                return Dangerous(what);
            }
        }
        return Safe(Text);
    }
    Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_common_types() {
        assert_eq!(detect(b"MZ\x90\0rest"), Detected::Dangerous("a Windows program (EXE/DLL)"));
        assert!(matches!(detect(b"\x7fELF\x02\x01"), Detected::Dangerous(_)));
        assert!(matches!(detect(b"PK\x03\x04...."), Detected::Dangerous(_)));
        assert!(matches!(detect(b"  #!/bin/sh\nrm -rf ~"), Detected::Dangerous(_)));
        assert!(matches!(detect("\u{feff}<HTML><body>".as_bytes()), Detected::Dangerous(_)));
        assert!(matches!(detect(b"<svg onload=alert(1)>"), Detected::Dangerous(_)));
        assert_eq!(detect(b"\xff\xd8\xff\xe0"), Detected::Safe(SafeKind::Jpeg));
        assert_eq!(detect(b"%PDF-1.7"), Detected::Safe(SafeKind::Pdf));
        assert_eq!(detect("Trail notes: washout past the 2nd bridge.".as_bytes()), Detected::Safe(SafeKind::Text));
        assert_eq!(detect(b"\x00\x01\x02\xff\xfe"), Detected::Unknown);
    }
}
