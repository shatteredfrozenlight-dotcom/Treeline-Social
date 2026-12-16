//! File name checks: hidden characters, dangerous extensions, and names that
//! don't match what the file really is.

use crate::sniff::SafeKind;

pub const MAX_NAME_CHARS: usize = 120;

/// Extensions that are refused whatever the file contains: programs, scripts,
/// installers, shortcuts, archives, disk images and macro-capable documents.
const BLOCKED_EXTENSIONS: &[&str] = &[
    // Windows programs, installers and scripts
    "exe", "dll", "com", "scr", "pif", "cpl", "sys", "drv", "ocx", "msi", "msix", "msp", "mst", "appx",
    "appxbundle", "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "wsc", "hta",
    "lnk", "url", "scf", "reg", "inf", "chm", "msc", "gadget", "application", "xll",
    // Cross-platform code
    "jar", "class", "py", "pyw", "pyc", "rb", "pl", "php", "lua", "wasm",
    // Android, Linux, macOS
    "apk", "xapk", "apks", "aab", "dex", "sh", "bash", "zsh", "fish", "ksh", "csh", "run", "bin", "elf", "so",
    "appimage", "desktop", "deb", "rpm", "snap", "flatpak", "app", "command", "pkg", "dylib", "kext",
    // Web content that can run scripts
    "html", "htm", "xhtml", "mht", "mhtml", "svg", "svgz", "xml", "xsl",
    // Office documents (macros, embedded objects) and RTF
    "doc", "docm", "dot", "dotm", "xls", "xlsm", "xlsb", "xlt", "xltm", "xlam", "ppt", "pptm", "pot", "potm",
    "ppam", "ppsm", "sldm", "docx", "xlsx", "pptx", "rtf", "odt", "ods", "odp", "one",
    // Archives and disk images
    "zip", "rar", "7z", "tar", "gz", "tgz", "xz", "bz2", "zst", "cab", "arj", "lzh", "iso", "img", "dmg",
    "vhd", "vhdx", "vmdk",
    // Spreadsheet formula injection
    "csv", "tsv",
];

/// Characters that can disguise a name, like the right-to-left override that
/// makes `photo\u{202e}gpj.exe` display as `photoexe.jpg`.
fn is_disguising_char(c: char) -> bool {
    matches!(c,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200b}'..='\u{200f}' |
        '\u{061c}' | '\u{feff}' | '\u{2028}' | '\u{2029}' | '\u{180e}')
        || c.is_control()
}

/// The extensions a file of each kind may be named with.
fn allowed_extensions(kind: SafeKind) -> &'static [&'static str] {
    match kind {
        SafeKind::Jpeg => &["jpg", "jpeg"],
        SafeKind::Png => &["png"],
        SafeKind::Webp => &["webp"],
        SafeKind::Gif => &["gif"],
        SafeKind::OggOpus => &["opus", "ogg", "oga"],
        SafeKind::Pdf => &["pdf"],
        SafeKind::Text => &["txt", "md", "text"],
        SafeKind::Mp4 => &["mp4", "m4v", "mov"],
    }
}

/// The extension a cleaned file is saved with.
pub fn canonical_extension(kind: SafeKind) -> &'static str {
    match kind {
        SafeKind::Jpeg => "jpg",
        SafeKind::Png | SafeKind::Gif => "png", // GIFs are rebuilt as still PNGs
        SafeKind::Webp => "png",                // re-encoded as PNG to keep transparency
        SafeKind::OggOpus => "opus",
        SafeKind::Pdf => "pdf",
        SafeKind::Text => "txt",
        SafeKind::Mp4 => "mp4",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameProblem {
    HiddenCharacters,
    BadCharacters,
    TooLong,
    BlockedExtension(String),
    /// The name claims one type, the bytes are another.
    Mismatch { claimed: String },
}

fn extension(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// Every dot-separated part after the first, lowercased: `a.pdf.exe` → [pdf, exe].
fn all_extensions(name: &str) -> Vec<String> {
    name.split('.').skip(1).map(|e| e.trim().to_ascii_lowercase()).collect()
}

/// Checks a name against the detected kind of the file.
pub fn check_name(name: &str, kind: SafeKind) -> Result<(), NameProblem> {
    if name.chars().any(is_disguising_char) {
        return Err(NameProblem::HiddenCharacters);
    }
    if name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Err(NameProblem::BadCharacters);
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(NameProblem::TooLong);
    }
    // Any dangerous extension anywhere in the name ("invoice.exe.pdf" too):
    // some systems and people read the first one.
    for ext in all_extensions(name) {
        if BLOCKED_EXTENSIONS.contains(&ext.as_str()) {
            return Err(NameProblem::BlockedExtension(ext));
        }
    }
    if let Some(ext) = extension(name)
        && !allowed_extensions(kind).contains(&ext.as_str())
    {
        return Err(NameProblem::Mismatch { claimed: ext });
    }
    Ok(())
}

/// A safe name for the rebuilt file: the original stem (trimmed, no dots)
/// plus the canonical extension.
pub fn clean_name(name: &str, kind: SafeKind) -> String {
    let stem = name.split('.').next().unwrap_or("").trim();
    let stem: String = stem.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).take(80).collect();
    let stem = if stem.trim().is_empty() { "file".to_string() } else { stem.trim().to_string() };
    format!("{stem}.{}", canonical_extension(kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_tricks_are_caught() {
        assert_eq!(check_name("photo\u{202e}gpj.exe", SafeKind::Jpeg), Err(NameProblem::HiddenCharacters));
        assert_eq!(check_name("invoice.pdf.exe", SafeKind::Pdf), Err(NameProblem::BlockedExtension("exe".into())));
        assert_eq!(check_name("invoice.exe.pdf", SafeKind::Pdf), Err(NameProblem::BlockedExtension("exe".into())));
        assert_eq!(check_name("run.BAT", SafeKind::Text), Err(NameProblem::BlockedExtension("bat".into())));
        assert_eq!(check_name("lake.png", SafeKind::Jpeg), Err(NameProblem::Mismatch { claimed: "png".into() }));
        assert_eq!(check_name("../../etc/passwd", SafeKind::Text), Err(NameProblem::BadCharacters));
        assert!(check_name("Lake at dawn.JPG", SafeKind::Jpeg).is_ok());
        assert!(check_name("trail notes", SafeKind::Text).is_ok());
        assert_eq!(clean_name("Lake at dawn!!.jpeg", SafeKind::Jpeg), "Lake at dawn.jpg");
        assert_eq!(clean_name(".hidden", SafeKind::Text), "file.txt");
    }
}
