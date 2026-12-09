//! Robustness: damaged PDFs must give errors, never panics.
//!
//! `mutate` damages a PDF the way real files are damaged and the way an
//! attacker would: flipped bytes, cuts, numbers and names swapped for others,
//! references pointed at the wrong object (or at their own, making cycles)
//! and content-stream operators changed. It works best on a decompressed
//! copy (`decompressed`), where the content streams are plain text.
//! `exercise` runs the library's reading, conversion and editing functions on
//! a file and returns the panics; errors are what a damaged file should give.
//! `tests/robustness.rs` runs a few hundred cases on the fixtures and the
//! `fuzz` example runs for as long as it is given.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

/// A small seeded random number generator (xorshift64*), so a case can be
/// replayed from its seed.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// A number below `n` (0 when `n` is 0).
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next_u64() % n as u64) as usize }
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// The PDF with its streams decompressed (content streams become text
/// `mutate` can change token by token), or `None` if lopdf cannot read it.
pub fn decompressed(pdf: &[u8]) -> Option<Vec<u8>> {
    let mut doc = lopdf::Document::load_mem(pdf).ok()?;
    doc.decompress();
    let mut out = Vec::new();
    doc.save_to(&mut out).ok()?;
    Some(out)
}

const NUMBERS: &[&str] = &["0", "-1", "1", "-0.0", "99999999", "4294967296", "1e9", "0.0000001", "-2147483648", "65535", "3.4e38", "NaN"];
const NAMES: &[&str] = &[
    "Page", "Pages", "Font", "XObject", "Type0", "Type3", "Length", "Kids", "Parent", "Contents", "Resources", "Annots", "StructTreeRoot", "K", "Filter",
    "FlateDecode", "DCTDecode", "LZWDecode", "Subtype", "Image", "Form", "Widths", "FirstChar", "LastChar", "ToUnicode", "W", "DescendantFonts", "Encoding",
    "Differences", "MediaBox", "CropBox", "Rotate", "BBox", "Matrix", "MCID", "StructParents", "ParentTree", "Nums", "AcroForm", "Fields", "AP", "N", "Rect",
    "QuadPoints", "Outlines", "First", "Next", "Dest", "ColorSpace", "Indexed", "ICCBased", "DecodeParms", "Predictor", "Columns", "BitsPerComponent",
];
const OPERATORS: &[&str] = &[
    "Tj", "TJ", "Tf", "Td", "TD", "Tm", "T*", "Tc", "Tw", "Tz", "TL", "Ts", "Tr", "cm", "Do", "BT", "ET", "q", "Q", "re", "BDC", "BMC", "EMC", "'", "\"",
    "m", "l", "c", "h", "f", "S", "n", "W", "gs", "sh", "BI", "ID", "EI", "d0", "d1", "rg", "RG", "k", "cs", "scn",
];
const JUNK: &[&str] = &[
    " ( ", " ) ", " [ ", " ] ", " << ", " >> ", " < ", " > ", " endobj ", " stream\n", "\nendstream ", " obj ", " R ", " % ", " /", " \\", " 0 0 R ",
    " BT ", " ET ", " q ", " Q ", " <FFFE> ", " (\\377\\376) ", " -1 0 obj ", " trailer ",
];

/// A copy of `pdf` with one to three kinds of damage.
pub fn mutate(pdf: &[u8], rng: &mut Rng) -> Vec<u8> {
    let mut b = pdf.to_vec();
    for _ in 0..1 + rng.below(3) {
        mutate_once(&mut b, rng);
        if b.is_empty() {
            break;
        }
    }
    b
}

fn mutate_once(b: &mut Vec<u8>, rng: &mut Rng) {
    if b.is_empty() {
        return;
    }
    let len = b.len();
    match rng.below(10) {
        // A few flipped bytes.
        0 => {
            for _ in 0..1 + rng.below(16) {
                let i = rng.below(len);
                b[i] ^= 1 << rng.below(8);
            }
        }
        // Cut off.
        1 => b.truncate(rng.below(len)),
        // A piece removed.
        2 => {
            let at = rng.below(len);
            let n = 1 + rng.below((len - at).min(4096));
            b.drain(at..at + n);
        }
        // A piece repeated.
        3 => {
            let at = rng.below(len);
            let n = 1 + rng.below((len - at).min(4096));
            let piece = b[at..at + n].to_vec();
            let to = rng.below(len);
            b.splice(to..to, piece);
        }
        // A number swapped for an odd one.
        4 => {
            if let Some((s, e)) = find_token(b, rng, |t| t.iter().all(|c| c.is_ascii_digit() || *c == b'.' || *c == b'-') && t.iter().any(u8::is_ascii_digit)) {
                b.splice(s..e, rng.pick(NUMBERS).bytes());
            }
        }
        // A name swapped for another.
        5 => {
            if let Some((s, e)) = find_token(b, rng, |t| t.len() > 1 && t[0] == b'/') {
                let name = format!("/{}", rng.pick(NAMES));
                b.splice(s..e, name.bytes());
            }
        }
        // A reference pointed elsewhere: at a nearby object, a missing one or
        // the object it is in (a cycle).
        6 => {
            if let Some(at) = find_bytes(b, rng, b" 0 R") {
                let start = b[..at].iter().rposition(|c| !c.is_ascii_digit()).map_or(0, |p| p + 1);
                if start < at {
                    let own = b[..start].windows(6).rposition(|w| w == b" 0 obj").and_then(|p| {
                        let s = b[..p].iter().rposition(|c| !c.is_ascii_digit()).map_or(0, |q| q + 1);
                        std::str::from_utf8(&b[s..p]).ok().map(str::to_string)
                    });
                    let to = match rng.below(3) {
                        0 => own.unwrap_or_else(|| "1".into()),
                        1 => "99999".into(),
                        _ => (1 + rng.below(40)).to_string(),
                    };
                    b.splice(start..at, to.bytes());
                }
            }
        }
        // A content-stream operator swapped for another, or removed.
        7 => {
            if let Some((s, e)) = find_token(b, rng, |t| OPERATORS.iter().any(|o| o.as_bytes() == t)) {
                let to = if rng.below(4) == 0 { "" } else { rng.pick(OPERATORS) };
                b.splice(s..e, to.bytes());
            }
        }
        // Syntax dropped in somewhere.
        8 => {
            let at = rng.below(len);
            b.splice(at..at, rng.pick(JUNK).bytes());
        }
        // A string or array opened or closed where it should not be.
        _ => {
            let pat: &[u8] = if rng.below(2) == 0 { b")" } else { b"]" };
            if let Some(at) = find_bytes(b, rng, pat) {
                b.remove(at);
            }
        }
    }
}

fn is_delim(c: u8) -> bool {
    c.is_ascii_whitespace() || b"()<>[]{}/%".contains(&c)
}

/// A token (delimited like PDF syntax) satisfying `want`, searching from a
/// random place and wrapping round.
fn find_token(b: &[u8], rng: &mut Rng, want: impl Fn(&[u8]) -> bool) -> Option<(usize, usize)> {
    let len = b.len();
    let start = rng.below(len);
    let mut i = start;
    let mut seen = 0;
    while seen < len {
        // Token starts: after a delimiter (a name starts at its slash).
        if (i == 0 || is_delim(b[i - 1]) || b[i] == b'/') && !b[i].is_ascii_whitespace() {
            let mut e = i + 1;
            while e < len && !is_delim(b[e]) {
                e += 1;
            }
            if want(&b[i..e]) {
                return Some((i, e));
            }
        }
        i = (i + 1) % len;
        seen += 1;
    }
    None
}

fn find_bytes(b: &[u8], rng: &mut Rng, pat: &[u8]) -> Option<usize> {
    if b.len() < pat.len() {
        return None;
    }
    let start = rng.below(b.len() - pat.len() + 1);
    let hit = |range: std::ops::Range<usize>| range.into_iter().find(|&i| &b[i..i + pat.len()] == pat);
    hit(start..b.len() - pat.len() + 1).or_else(|| hit(0..start))
}

/// A panic: which function, and its message.
#[derive(Debug, Clone)]
pub struct Failure {
    pub function: &'static str,
    pub message: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} panicked: {}", self.function, self.message)
    }
}

/// How much `exercise` runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// Reading: information, text, comments, links, form fields,
    /// accessibility, the PDF/UA check, signatures, search and one replacement.
    Quick,
    /// Also converting the first two pages, the edit trials, tagging, marking PDF/UA, adding a form field, shrinking and
    /// comparing with the original.
    Thorough,
}

/// What `exercise` found.
#[derive(Debug, Default)]
pub struct Outcome {
    pub failures: Vec<Failure>,
    /// Calls made, and how many returned a result rather than an error: a
    /// case that only gives errors never reached the deeper code.
    pub calls: usize,
    pub succeeded: usize,
}

/// Runs the library on `input` and returns the panics. `original` (the file
/// it was made from) is compared with it when thorough; `work` holds the
/// files written.
pub fn exercise(input: &Path, original: Option<&Path>, work: &Path, pdfium: Option<&Path>, depth: Depth) -> Outcome {
    use crate::edit;
    let mut outcome = Outcome::default();
    let mut run = |function: &'static str, f: &mut dyn FnMut() -> bool| {
        outcome.calls += 1;
        match catch_unwind(AssertUnwindSafe(f)) {
            Ok(ok) => outcome.succeeded += usize::from(ok),
            Err(p) => {
                let message = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "(no message)".into());
                outcome.failures.push(Failure { function, message });
            }
        }
    };
    let _ = std::fs::create_dir_all(work);
    let out = |name: &str| work.join(name);
    let mut pages = 1;
    run("inspect", &mut || {
        let info = crate::inspect(input, None, pdfium);
        pages = info.as_ref().map(|i| i.pages).unwrap_or(1).clamp(1, 3);
        info.is_ok()
    });
    for p in 0..pages {
        run("text_items", &mut || is_ok(edit::text_items(input, None, p, pdfium)));
        run("page_text", &mut || is_ok(edit::page_text(input, None, p, pdfium)));
        run("page_links", &mut || is_ok(edit::page_links(input, None, p)));
    }
    run("page_comments", &mut || is_ok(edit::page_comments(input, None, None)));
    run("annotation_texts", &mut || is_ok(edit::annotation_texts(input, None, None)));
    run("document_status", &mut || is_ok(edit::document_status(input, None)));
    run("accessibility", &mut || is_ok(edit::accessibility(input, None, pdfium)));
    run("check_pdfua", &mut || is_ok(edit::check_pdfua(input, None, pdfium)));
    run("verify_signatures", &mut || is_ok(edit::verify_signatures(input, None)));
    run("find_text", &mut || is_ok(edit::find_text(input, None, "e", edit::FindOptions::default(), pdfium)));
    run("find_replace", &mut || is_ok(edit::find_replace(input, None, "e", "E!", edit::FindOptions::default(), &out("replaced.pdf"), pdfium)));
    run("compact", &mut || is_ok(edit::compact(input, None, &out("compact.pdf"), pdfium)));
    if depth == Depth::Thorough {
        run("convert", &mut || {
            let opts = crate::ConvertOptions { pages: Some("1-2".into()), pdfium_path: pdfium.map(Path::to_path_buf), ..Default::default() };
            is_ok(crate::convert(input, &out("converted.docx"), &opts, None, &mut |_| {}))
        });
        run("edit_trials", &mut || is_ok(edit::edit_trials(input, None, &out("trials"), pdfium)));
        run("auto_tag", &mut || is_ok(edit::auto_tag(input, None, Some("en"), &out("tagged.pdf"), pdfium)));
        run("mark_pdfua", &mut || is_ok(edit::mark_pdfua(input, None, &out("ua.pdf"), pdfium)));
        run("shrink_pdf", &mut || is_ok(edit::shrink_pdf(input, None, &out("small.pdf"), &edit::ShrinkOptions::STRONG, pdfium)));
        run("add_form_fields", &mut || {
            let f = edit::NewField { kind: edit::FieldKind::Text, rect: [0.1, 0.1, 0.3, 0.04], value: "x".into(), ..Default::default() };
            is_ok(edit::add_form_fields(input, None, &[f], &out("fields.pdf"), pdfium))
        });
        if let Some(o) = original {
            run("compare_pdfs", &mut || is_ok(edit::compare_pdfs(o, None, input, None, pdfium)));
        }
    }
    outcome
}

fn is_ok<T, E>(r: Result<T, E>) -> bool {
    r.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutations_are_repeatable_and_change_the_file() {
        let pdf = b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj\n4 0 obj << /Length 30 >> stream\nBT /F1 12 Tf 72 720 Td (Hi) Tj ET\nendstream endobj\n";
        let mut changed = 0;
        for seed in 0..200 {
            let a = mutate(pdf, &mut Rng::new(seed));
            assert_eq!(a, mutate(pdf, &mut Rng::new(seed)), "seed {seed}");
            changed += usize::from(a != pdf);
        }
        assert!(changed > 180, "{changed} of 200 changed");
    }

    #[test]
    fn tokens_are_found_whole() {
        let b = b"<< /Type /Page /Count 12 >> BT (x) Tj ET";
        let mut rng = Rng::new(1);
        let (s, e) = find_token(b, &mut rng, |t| t == b"Tj").unwrap();
        assert_eq!(&b[s..e], b"Tj");
        let (s, e) = find_token(b, &mut rng, |t| t.iter().all(u8::is_ascii_digit)).unwrap();
        assert_eq!(&b[s..e], b"12");
        let (s, e) = find_token(b, &mut rng, |t| t == b"/Page").unwrap();
        assert_eq!(&b[s..e], b"/Page");
    }
}
