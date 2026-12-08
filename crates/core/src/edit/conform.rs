//! What an edited PDF has to stay: PDF/A (archival) files keep their
//! conformance, and digitally signed files are recognised so that the user
//! can be told the signatures will not cover the edits.

use std::path::Path;

use anyhow::Context;
use lopdf::{Object, Stream};

use super::fonts::deref;

/// Things about a PDF that matter before editing it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocumentStatus {
    /// Tagged PDF (logical structure for accessibility).
    pub tagged: bool,
    /// PDF/A conformance claimed by the file, e.g. "PDF/A-2b".
    pub pdfa: Option<String>,
    /// Signed signature fields (their names).
    pub signatures: Vec<String>,
}

/// Reads the status of a PDF.
pub fn document_status(input: &Path, password: Option<&str>) -> anyhow::Result<DocumentStatus> {
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let doc = super::load_lopdf(&bytes, password)?;
    Ok(status_of(&doc))
}

pub(crate) fn status_of(doc: &lopdf::Document) -> DocumentStatus {
    DocumentStatus { tagged: super::tags::is_tagged(doc), pdfa: pdfa_of(doc).map(|(p, c)| format!("PDF/A-{p}{}", c.to_lowercase())), signatures: signatures(doc) }
}

/// The document's XMP metadata, as text.
pub(super) fn xmp(doc: &lopdf::Document) -> Option<String> {
    let id = doc.catalog().ok()?.get(b"Metadata").ok()?.as_reference().ok()?;
    let s = doc.get_object(id).ok()?.as_stream().ok()?;
    let data = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
    Some(String::from_utf8_lossy(&data).into_owned())
}

/// Value of an XMP property written as an attribute (`pdfaid:part="2"`) or an element.
fn xmp_value(x: &str, name: &str) -> Option<String> {
    if let Some(i) = x.find(&format!("{name}=")) {
        let rest = &x[i + name.len() + 1..];
        let q = rest.chars().next()?;
        let rest = &rest[1..];
        return Some(rest[..rest.find(q)?].trim().to_string());
    }
    let i = x.find(&format!("<{name}>"))?;
    let rest = &x[i + name.len() + 2..];
    Some(rest[..rest.find('<')?].trim().to_string())
}

/// PDF/A part and conformance level ("1", "B").
pub(crate) fn pdfa_of(doc: &lopdf::Document) -> Option<(String, String)> {
    let x = xmp(doc)?;
    let part = xmp_value(&x, "pdfaid:part")?;
    let conf = xmp_value(&x, "pdfaid:conformance").unwrap_or_default();
    Some((part, conf.to_uppercase()))
}

/// Names of the signature fields that hold a signature.
fn signatures(doc: &lopdf::Document) -> Vec<String> {
    let mut out = Vec::new();
    let Some(form) = doc.catalog().ok().and_then(|c| c.get(b"AcroForm").ok()).map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()) else { return out };
    let Some(fields) = form.get(b"Fields").ok().map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()) else { return out };
    let mut stack: Vec<(Object, String, Option<Vec<u8>>)> = fields.iter().map(|f| (f.clone(), String::new(), None)).collect();
    let mut guard = 0;
    while let Some((f, parent, ft_parent)) = stack.pop() {
        guard += 1;
        if guard > 10000 {
            break;
        }
        let Ok(d) = deref(doc, &f).as_dict() else { continue };
        let name = d.get(b"T").ok().and_then(|t| t.as_str().ok()).map(|t| String::from_utf8_lossy(t).into_owned()).unwrap_or_default();
        let full = match (parent.is_empty(), name.is_empty()) {
            (true, _) => name.clone(),
            (false, true) => parent.clone(),
            (false, false) => format!("{parent}.{name}"),
        };
        let ft = d.get(b"FT").ok().and_then(|o| o.as_name().ok()).map(|n| n.to_vec()).or(ft_parent);
        if ft.as_deref() == Some(b"Sig") && d.has(b"V") {
            out.push(if full.is_empty() { "Signature".into() } else { full.clone() });
        }
        if let Ok(kids) = d.get(b"Kids").map(|o| deref(doc, o)).and_then(|o| o.as_array()) {
            stack.extend(kids.iter().map(|k| (k.clone(), full.clone(), ft.clone())));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Days since 1970-01-01 → (year, month, day).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Now, as a PDF date and as an XMP date (UTC).
pub(crate) fn now() -> (String, String) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    let (hh, mm, ss) = (t / 3600, t / 60 % 60, t % 60);
    (format!("D:{y:04}{m:02}{d:02}{hh:02}{mm:02}{ss:02}Z"), format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z"))
}

/// Replaces the value of an XMP date property (attribute or element form).
fn set_xmp_value(x: &mut String, name: &str, value: &str) -> bool {
    if let Some(i) = x.find(&format!("{name}=")) {
        let start = i + name.len() + 2;
        let q = x[i + name.len() + 1..].chars().next().unwrap_or('"');
        if let Some(len) = x[start..].find(q) {
            x.replace_range(start..start + len, value);
            return true;
        }
    }
    if let Some(i) = x.find(&format!("<{name}>")) {
        let start = i + name.len() + 2;
        if let Some(len) = x[start..].find('<') {
            x.replace_range(start..start + len, value);
            return true;
        }
    }
    false
}

/// Records the modification: the document information's ModDate and the
/// XMP metadata dates agree (PDF/A requires it); the metadata stream stays
/// unfiltered.
pub(crate) fn touch(doc: &mut lopdf::Document) {
    let (pdf_date, xmp_date) = now();
    if let Ok(Object::Reference(info)) = doc.trailer.get(b"Info").cloned() {
        if let Ok(d) = doc.get_dictionary_mut(info) {
            d.set("ModDate", Object::string_literal(pdf_date));
        }
    }
    let Some(id) = doc.catalog().ok().and_then(|c| c.get(b"Metadata").ok()).and_then(|o| o.as_reference().ok()) else { return };
    let Some(mut x) = xmp(doc) else { return };
    let a = set_xmp_value(&mut x, "xmp:ModifyDate", &xmp_date);
    let b = set_xmp_value(&mut x, "xmp:MetadataDate", &xmp_date);
    if !(a || b) {
        return;
    }
    let Ok(old) = doc.get_object(id).and_then(|o| o.as_stream()) else { return };
    let mut dict = old.dict.clone();
    dict.remove(b"Filter");
    dict.remove(b"DecodeParms");
    let mut s = Stream::new(dict, x.into_bytes());
    s.allows_compression = false;
    doc.objects.insert(id, Object::Stream(s));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_xmp() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_454), (2026, 1, 1));
        let mut x = r#"<rdf:Description pdfaid:part="2" pdfaid:conformance="B" xmp:ModifyDate="2020-01-01T00:00:00Z"/><xmp:MetadataDate>2020</xmp:MetadataDate>"#.to_string();
        assert_eq!(xmp_value(&x, "pdfaid:part").as_deref(), Some("2"));
        assert_eq!(xmp_value(&x, "xmp:MetadataDate").as_deref(), Some("2020"));
        assert!(set_xmp_value(&mut x, "xmp:ModifyDate", "2026-12-07T00:00:00Z"));
        assert!(set_xmp_value(&mut x, "xmp:MetadataDate", "2026-12-07T00:00:00Z"));
        assert!(x.contains(r#"xmp:ModifyDate="2026-12-07T00:00:00Z""#) && x.contains("<xmp:MetadataDate>2026-12-07T00:00:00Z<"), "{x}");
    }
}
