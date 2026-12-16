//! PDF inspection.
//!
//! PDFs can carry JavaScript, launch programs, embed other files, or submit
//! forms to the internet. This module looks through the whole document,
//! including compressed object streams (the usual hiding place), and refuses
//! any PDF that contains one of those features.
//!
//! Names are decoded before comparing (`/J#61vaScript` is `/JavaScript`), and
//! decompression is capped so a "zip bomb" PDF can't exhaust memory.
//!
//! This build *inspects* PDFs; it doesn't rebuild them yet. Rebuilding (render
//! each page to pixels, then write a new PDF, the way Dangerzone does) needs a
//! PDF renderer and is planned for a later build.

use std::io::Read;

use flate2::read::ZlibDecoder;

/// Names that mean "this PDF can do something", not just display.
const ACTIVE_NAMES: &[(&str, &str)] = &[
    ("JavaScript", "JavaScript code"),
    ("JS", "JavaScript code"),
    ("Launch", "an action that launches programs"),
    ("EmbeddedFile", "an embedded file"),
    ("EmbeddedFiles", "embedded files"),
    ("RichMedia", "embedded Flash or rich media"),
    ("XFA", "an XFA form, which can run scripts"),
    ("SubmitForm", "a form that sends data to the internet"),
    ("ImportData", "an action that imports outside data"),
    ("GoToR", "a link that opens another file"),
    ("GoToE", "a link into an embedded file"),
    ("JBIG2Decode", "JBIG2 image data, a format behind known phone exploits"),
];

const ALLOWED_OBJSTM_FILTERS: &[&str] = &["FlateDecode", "Fl"];
/// Total bytes we'll inflate from one PDF.
pub const MAX_INFLATED: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfProblem {
    NotPdf,
    ActiveContent(&'static str),
    Encrypted,
    CannotInspect(&'static str),
    DecompressionBomb,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PdfReport {
    /// Web links found (allowed, but the app shows them before opening).
    pub links: usize,
    pub streams_inspected: usize,
}

fn is_delim(c: u8) -> bool {
    c.is_ascii_whitespace() || b"/[]<>(){}%".contains(&c)
}

/// Every PDF name in `data`, with `#xx` escapes decoded.
fn names(data: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'/' {
            let start = i + 1;
            let mut j = start;
            while j < data.len() && !is_delim(data[j]) {
                j += 1;
            }
            let raw = &data[start..j];
            let mut decoded = Vec::with_capacity(raw.len());
            let mut k = 0;
            while k < raw.len() {
                if raw[k] == b'#'
                    && k + 2 < raw.len()
                    && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&raw[k + 1..k + 3]).unwrap_or("zz"), 16)
                {
                    decoded.push(v);
                    k += 3;
                    continue;
                }
                decoded.push(raw[k]);
                k += 1;
            }
            out.push(String::from_utf8_lossy(&decoded).into_owned());
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from >= hay.len() {
        return None;
    }
    hay[from..].windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

fn check_names(data: &[u8], report: &mut PdfReport) -> Result<(), PdfProblem> {
    let mut prev = String::new();
    for n in names(data) {
        if n == "Encrypt" {
            return Err(PdfProblem::Encrypted);
        }
        // A link is a "/S /URI" action (the /URI key that follows is its target).
        if n == "URI" && prev == "S" {
            report.links += 1;
        }
        if let Some((_, what)) = ACTIVE_NAMES.iter().find(|(name, _)| *name == n) {
            return Err(PdfProblem::ActiveContent(what));
        }
        prev = n;
    }
    Ok(())
}

pub fn inspect(b: &[u8]) -> Result<PdfReport, PdfProblem> {
    if !(b.starts_with(b"%PDF-1.") || b.starts_with(b"%PDF-2.")) {
        return Err(PdfProblem::NotPdf);
    }
    let mut report = PdfReport::default();
    check_names(b, &mut report)?;

    let mut inflated_total = 0usize;
    let mut pos = 0;
    while let Some(s) = find(b, b"stream", pos) {
        // Skip the "endstream" keyword itself.
        if s >= 3 && &b[s - 3..s] == b"end" {
            pos = s + 6;
            continue;
        }
        let mut data_start = s + 6;
        if b.get(data_start) == Some(&b'\r') {
            data_start += 1;
        }
        if b.get(data_start) == Some(&b'\n') {
            data_start += 1;
        }
        let Some(end) = find(b, b"endstream", data_start) else { break };

        // The stream's dictionary: from the last "obj" before it.
        let window_start = s.saturating_sub(4096);
        let window = &b[window_start..s];
        let dict = match rfind(window, b"obj") {
            Some(o) => &window[o..],
            None => window,
        };
        let dict_names = names(dict);
        let is_objstm = dict_names.iter().any(|n| n == "ObjStm");
        let filters: Vec<&String> = dict_names
            .iter()
            .filter(|n| n.ends_with("Decode") || matches!(n.as_str(), "Fl" | "LZW" | "AHx" | "A85" | "RL" | "CCF" | "DCT" | "Crypt"))
            .collect();
        if is_objstm && !filters.iter().all(|f| ALLOWED_OBJSTM_FILTERS.contains(&f.as_str())) {
            return Err(PdfProblem::CannotInspect("a hidden object stream uses an encoding Treeline can't open"));
        }
        if filters.iter().any(|f| f.as_str() == "Crypt") {
            return Err(PdfProblem::Encrypted);
        }

        let data = &b[data_start..end];
        let is_flate = filters.iter().any(|f| matches!(f.as_str(), "FlateDecode" | "Fl"));
        if is_flate {
            let budget = MAX_INFLATED - inflated_total;
            let mut out = Vec::new();
            let read = ZlibDecoder::new(data).take(budget as u64 + 1).read_to_end(&mut out);
            match read {
                Ok(n) if n > budget => return Err(PdfProblem::DecompressionBomb),
                Ok(n) => {
                    inflated_total += n;
                    check_names(&out, &mut report)?;
                    report.streams_inspected += 1;
                }
                Err(_) if is_objstm => {
                    return Err(PdfProblem::CannotInspect("a hidden object stream is damaged"));
                }
                Err(_) => {} // a damaged image or font stream: nothing executable in it
            }
        } else if is_objstm {
            check_names(data, &mut report)?;
            report.streams_inspected += 1;
        }
        pos = end + 9;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_escaped_names() {
        assert_eq!(names(b"<< /J#61vaScript (x) /Type/Page >>"), vec!["JavaScript", "Type", "Page"]);
    }
}
