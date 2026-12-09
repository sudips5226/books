//! PDF/UA-1 (ISO 14289-1), the standard for accessible PDF: checking a
//! document against the requirements a program can test, and marking it as
//! conforming once it passes.
//!
//! [`check_pdfua`] builds on [`accessibility`](super::accessibility)
//! (tags, title, language, alternative text, headings, untagged text) and
//! adds what PDF/UA asks beyond it: the metadata stream with the title and
//! the PDF/UA identification, the "tagged" mark, standard structure types
//! (or a role map to them) and their nesting in lists and tables, notes with
//! ids, annotations in the structure under the right tag with a description,
//! form fields with a name for screen readers, embedded fonts whose text can
//! be turned into Unicode, permission for assistive technology in encrypted
//! files, named optional content configurations and file specifications with
//! both file names. What still needs a person (is the reading order right,
//! does the alternative text describe the picture, is a heading really a
//! heading) cannot be checked by a program and is not.
//!
//! [`mark_pdfua`] fixes what can be fixed without a person (the marks and
//! settings, the metadata, the tab order, note ids, fonts not embedded:
//! installed fonts with the same letter widths are embedded in their place)
//! and, if nothing is then left, writes the document with the PDF/UA-1
//! identification in its metadata.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{anyhow, Context};
use lopdf::{Dictionary, Object, ObjectId, Stream};

use super::access::{as_list, info_title, set_display_title, text_of, walk_tree};
use super::annots::text_string;
use super::fonts::{deref, embed_simple_font};
use super::{conform, load_lopdf, save_incremental, tags, Severity};

/// Structure types of PDF 1.7 (the standard PDF/UA-1 refers to).
pub const STANDARD_TYPES: &[&str] = &[
    "Document", "Part", "Art", "Sect", "Div", "BlockQuote", "Caption", "TOC", "TOCI", "Index", "NonStruct", "Private", "P", "H", "H1", "H2", "H3", "H4", "H5", "H6", "L", "LI", "Lbl", "LBody",
    "Table", "TR", "TH", "TD", "THead", "TBody", "TFoot", "Span", "Quote", "Note", "Reference", "BibEntry", "Code", "Link", "Annot", "Ruby", "RB", "RT", "RP", "Warichu", "WT", "WP", "Figure",
    "Formula", "Form",
];

/// A requirement of PDF/UA that the document does not meet.
#[derive(Clone, Debug)]
pub struct UaIssue {
    pub severity: Severity,
    /// What it is about: "tagged", "marked", "suspects", "metadata",
    /// "title", "xmp-title", "display-title", "lang", "untagged", "alt",
    /// "heading", "table-header", "tab-order", "structure-type",
    /// "remapped", "nesting", "note-id", "annot-tagged", "annot-tag",
    /// "annot-alt", "field-name", "font-embedded", "font-unicode",
    /// "encryption", "ocg-name" or "filespec".
    pub code: &'static str,
    pub message: String,
    pub page: Option<usize>,
    /// The structure element (as [`StructElem::id`](super::StructElem)).
    pub elem: Option<usize>,
    /// [`mark_pdfua`] fixes it by itself.
    pub fixable: bool,
}

/// The result of checking a document against PDF/UA-1.
#[derive(Clone, Debug, Default)]
pub struct UaReport {
    /// The document's metadata says it conforms to PDF/UA-1.
    pub claimed: bool,
    pub issues: Vec<UaIssue>,
    /// What [`mark_pdfua`] fixed.
    pub fixed: Vec<String>,
}

impl UaReport {
    pub fn errors(&self) -> usize {
        self.issues.iter().filter(|i| i.severity == Severity::Error).count()
    }

    /// No requirement a program can check is broken.
    pub fn passes(&self) -> bool {
        self.errors() == 0
    }

    /// Errors left once [`mark_pdfua`] has fixed what it can.
    pub fn left_for_people(&self) -> usize {
        self.issues.iter().filter(|i| i.severity == Severity::Error && !i.fixable).count()
    }

    pub fn report(&self) -> String {
        let mut s = String::new();
        for f in &self.fixed {
            s.push_str(&format!("fixed: {f}\n"));
        }
        if self.passes() {
            s.push_str(if self.claimed { "PDF/UA-1: passes the checks (and is marked as PDF/UA-1)\n" } else { "PDF/UA-1: passes the checks (not marked as PDF/UA-1)\n" });
        } else {
            let fixable = self.errors() - self.left_for_people();
            s.push_str(&format!(
                "PDF/UA-1: {} problem{}{}{}\n",
                self.errors(),
                if self.errors() == 1 { "" } else { "s" },
                if fixable > 0 { format!(", {fixable} fixed by --pdfua") } else { String::new() },
                if self.claimed { " (the document claims PDF/UA-1)" } else { "" }
            ));
        }
        for i in &self.issues {
            let at = i.page.map(|p| format!("page {}: ", p + 1)).unwrap_or_default();
            let mark = match (i.severity, i.fixable) {
                (Severity::Error, true) => "✗ (fixable)",
                (Severity::Error, false) => "✗",
                _ => "!",
            };
            s.push_str(&format!("{mark} {at}{}\n", i.message));
        }
        s.push_str("Not checked (needs a person): the reading order, whether alternative text describes the picture, whether tags say what the content is, colour and contrast\n");
        s
    }
}

/// The value of an XMP property, as attribute or element.
fn xmp_has(x: &str, name: &str) -> Option<String> {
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

fn xmp_title(x: &str) -> Option<String> {
    let t = x.find("<dc:title")?;
    let li = x[t..].find("<rdf:li").map(|i| t + i)?;
    let open_end = x[li..].find('>').map(|i| li + i + 1)?;
    let close = x[open_end..].find("</rdf:li>").map(|i| open_end + i)?;
    Some(x[open_end..close].trim().to_string()).filter(|t| !t.is_empty())
}

/// The resources a page uses (inherited from its parents when it has none).
fn page_resources(doc: &lopdf::Document, page: ObjectId) -> Option<Dictionary> {
    let mut id = Some(page);
    for _ in 0..32 {
        let d = doc.get_dictionary(id?).ok()?;
        if let Ok(r) = d.get(b"Resources") {
            return deref(doc, r).as_dict().ok().cloned();
        }
        id = d.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
    }
    None
}

/// The fonts in the resources of the pages, their forms and the
/// appearances of their annotations: (font object, first page).
fn fonts_in_use(doc: &lopdf::Document, page_ids: &[ObjectId]) -> Vec<(ObjectId, usize)> {
    let mut out: Vec<(ObjectId, usize)> = Vec::new();
    let mut seen_fonts = HashSet::new();
    let mut seen_res = HashSet::new();
    for (p, &pid) in page_ids.iter().enumerate() {
        let mut stack: Vec<Dictionary> = page_resources(doc, pid).into_iter().collect();
        let annots = doc.get_dictionary(pid).ok().and_then(|d| d.get(b"Annots").ok()).map(|o| as_list(doc, o)).unwrap_or_default();
        for a in annots {
            let Some(ap) = deref(doc, &a).as_dict().ok().and_then(|d| d.get(b"AP").ok()).and_then(|o| deref(doc, o).as_dict().ok()) else { continue };
            for (_, v) in ap.iter() {
                let streams: Vec<&Object> = match deref(doc, v) {
                    Object::Dictionary(states) => states.iter().map(|(_, s)| s).collect(),
                    _ => vec![v],
                };
                for s in streams {
                    if let Ok(Object::Reference(id)) = Ok::<&Object, ()>(s) {
                        if !seen_res.insert(*id) {
                            continue;
                        }
                    }
                    if let Some(r) = deref(doc, s).as_stream().ok().and_then(|st| st.dict.get(b"Resources").ok()).and_then(|r| deref(doc, r).as_dict().ok()) {
                        stack.push(r.clone());
                    }
                }
            }
        }
        let mut guard = 0;
        while let Some(res) = stack.pop() {
            guard += 1;
            if guard > 10_000 {
                break;
            }
            if let Some(fonts) = res.get(b"Font").ok().and_then(|o| deref(doc, o).as_dict().ok()) {
                for (_, f) in fonts.iter() {
                    if let Ok(id) = f.as_reference() {
                        if seen_fonts.insert(id) {
                            out.push((id, p));
                        }
                    }
                }
            }
            if let Some(xs) = res.get(b"XObject").ok().and_then(|o| deref(doc, o).as_dict().ok()) {
                for (_, x) in xs.iter() {
                    let Ok(id) = x.as_reference() else { continue };
                    if !seen_res.insert(id) {
                        continue;
                    }
                    let Ok(st) = doc.get_object(id).and_then(|o| o.as_stream()) else { continue };
                    if st.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) != Some(b"Form".as_slice()) {
                        continue;
                    }
                    if let Some(r) = st.dict.get(b"Resources").ok().and_then(|r| deref(doc, r).as_dict().ok()) {
                        stack.push(r.clone());
                    }
                }
            }
        }
    }
    out
}

/// Whether a font has its program embedded, and whether its text can be
/// turned into Unicode.
fn font_state(doc: &lopdf::Document, d: &Dictionary) -> (bool, bool) {
    let name = |d: &Dictionary, k: &[u8]| d.get(k).ok().map(|o| deref(doc, o)).and_then(|o| o.as_name().ok()).map(|n| n.to_vec());
    let has_program = |d: &Dictionary| {
        d.get(b"FontDescriptor").ok().and_then(|o| deref(doc, o).as_dict().ok()).is_some_and(|fd| fd.has(b"FontFile") || fd.has(b"FontFile2") || fd.has(b"FontFile3"))
    };
    match name(d, b"Subtype").as_deref() {
        Some(b"Type3") => (true, true),
        Some(b"Type0") => {
            let desc = d.get(b"DescendantFonts").ok().and_then(|a| deref(doc, a).as_array().ok()).and_then(|a| a.first()).and_then(|o| deref(doc, o).as_dict().ok());
            let embedded = desc.is_some_and(has_program);
            // Identity CMaps say nothing of the characters: a ToUnicode map must.
            let identity = matches!(name(d, b"Encoding").as_deref(), Some(b"Identity-H") | Some(b"Identity-V")) || matches!(d.get(b"Encoding").map(|o| deref(doc, o)), Ok(Object::Stream(_)));
            (embedded, d.has(b"ToUnicode") || !identity)
        }
        _ => (has_program(d), true),
    }
}

/// Checks `input` against the requirements of PDF/UA-1 a program can test.
pub fn check_pdfua(input: &Path, password: Option<&str>, pdfium_path: Option<&Path>) -> anyhow::Result<UaReport> {
    let info = super::accessibility(input, password, pdfium_path)?;
    pdfua_report(input, password, &info, pdfium_path)
}

/// [`check_pdfua`] given what [`accessibility`](super::accessibility) read
/// from `input` (so it is not read twice).
pub fn pdfua_report(input: &Path, password: Option<&str>, info: &super::AccessInfo, pdfium_path: Option<&Path>) -> anyhow::Result<UaReport> {
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let doc = load_lopdf(&bytes, password)?;
    let mut issues = Vec::new();
    let mut add = |severity, code, message: String, page, elem, fixable| issues.push(UaIssue { severity, code, message, page, elem, fixable });

    // What the accessibility check found, as PDF/UA sees it.
    for i in &info.issues {
        let (severity, fixable, message) = match i.code {
            "marked" => (Severity::Error, true, "The document is not marked as tagged (MarkInfo)".to_string()),
            "display-title" => (Severity::Error, true, "Viewers must show the title, not the file name (DisplayDocTitle)".to_string()),
            "heading" => (Severity::Error, false, i.message.clone()),
            "untagged" => (Severity::Error, false, format!("{}: tag it or mark it as an artifact", i.message)),
            "tab-order" => (Severity::Error, true, i.message.clone()),
            "tagged" => (Severity::Error, false, format!("{} (Add tags, or --auto-tag, tags it)", i.message)),
            // The annotation checks below cover links.
            "link-untagged" => continue,
            _ => (i.severity, false, i.message.clone()),
        };
        add(severity, i.code, message, i.page, i.elem, fixable);
    }

    let catalog = doc.catalog()?.clone();
    let mark_info = catalog.get(b"MarkInfo").ok().map(|o| deref(&doc, o)).and_then(|o| o.as_dict().ok());
    if mark_info.and_then(|m| m.get(b"Suspects").ok()).and_then(|o| o.as_bool().ok()) == Some(true) {
        add(Severity::Error, "suspects", "The document says its tags may be wrong (Suspects)".into(), None, None, false);
    }
    let title = info_title(&doc);
    let xmp = conform::xmp(&doc);
    let claimed = xmp.as_deref().and_then(|x| xmp_has(x, "pdfuaid:part")).as_deref() == Some("1");
    match &xmp {
        None => add(Severity::Error, "metadata", "The document has no XMP metadata (where the title and the PDF/UA identification go)".into(), None, None, true),
        // (No title at all is reported once, above.)
        Some(x) if xmp_title(x).is_none() && !title.is_empty() => add(Severity::Error, "xmp-title", "The metadata has no title (dc:title)".into(), None, None, true),
        _ => {}
    }

    // Structure types, role map and nesting.
    let nodes = walk_tree(&doc);
    let role_map = tags::struct_root_id(&doc).and_then(|r| doc.get_dictionary(r).ok()).and_then(|r| r.get(b"RoleMap").ok()).map(|o| deref(&doc, o)).and_then(|o| o.as_dict().ok()).cloned();
    let mut roles = Vec::with_capacity(nodes.len());
    let mut reported_types = HashSet::new();
    for (i, n) in nodes.iter().enumerate() {
        let d = doc.get_dictionary(n.obj).ok();
        let tag = d.and_then(|d| d.get(b"S").ok()).and_then(|o| o.as_name().ok()).map(|n| String::from_utf8_lossy(n).into_owned()).unwrap_or_default();
        let role = d.and_then(|d| tags::role_of(&doc, role_map.as_ref(), d)).unwrap_or_else(|| tag.clone());
        let page = info.elements.get(i).and_then(|e| e.page());
        let standard = STANDARD_TYPES.contains(&tag.as_str());
        if standard && role != tag && reported_types.insert(tag.clone()) {
            add(Severity::Error, "remapped", format!("The standard tag {tag} is mapped to {role} in the role map"), page, Some(i), false);
        } else if !standard && !STANDARD_TYPES.contains(&role.as_str()) && reported_types.insert(tag.clone()) {
            add(Severity::Error, "structure-type", format!("The tag {tag} is not a standard tag and the role map does not say which one it stands for"), page, Some(i), false);
        }
        if role == "Note" && d.is_some_and(|d| !d.has(b"ID")) {
            add(Severity::Error, "note-id", "A note (Note tag) has no ID".into(), page, Some(i), true);
        }
        roles.push(role);
    }
    let mut bad_nesting = 0;
    let mut first_bad = None;
    for (i, n) in nodes.iter().enumerate() {
        let parent = n.parent.map(|p| roles[p].as_str());
        let allowed: &[&str] = match roles[i].as_str() {
            "LI" => &["L"],
            "Lbl" | "LBody" => &["LI"],
            "TR" => &["Table", "THead", "TBody", "TFoot"],
            "TH" | "TD" => &["TR"],
            "THead" | "TBody" | "TFoot" => &["Table"],
            "TOCI" => &["TOC"],
            _ => continue,
        };
        // Lbl is also a list label outside lists (e.g. in a TOCI or a note).
        if roles[i] == "Lbl" && parent.is_some_and(|p| p != "L") {
            continue;
        }
        if !parent.is_some_and(|p| allowed.contains(&p)) {
            bad_nesting += 1;
            first_bad.get_or_insert((i, format!("{} is inside {} (not {})", roles[i], parent.unwrap_or("nothing"), allowed.join(" or "))));
        }
    }
    if let Some((i, what)) = first_bad {
        let more = if bad_nesting > 1 { format!(" ({bad_nesting} such tags)") } else { String::new() };
        add(Severity::Error, "nesting", format!("Lists and tables must be tagged in their structure: {what}{more}"), info.elements.get(i).and_then(|e| e.page()), Some(i), false);
    }

    // Annotations.
    let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let mut annot_elem: HashMap<ObjectId, usize> = HashMap::new();
    for (i, n) in nodes.iter().enumerate() {
        for (_, o) in &n.objrs {
            annot_elem.insert(*o, i);
        }
    }
    for (p, &pid) in page_ids.iter().enumerate() {
        let annots = doc.get_dictionary(pid).ok().and_then(|d| d.get(b"Annots").ok()).map(|o| as_list(&doc, o)).unwrap_or_default();
        let (mut untagged, mut wrong, mut undescribed, mut unnamed) = (0, 0, 0, 0);
        for a in annots {
            let Ok(id) = a.as_reference() else { continue };
            let Ok(d) = doc.get_dictionary(id) else { continue };
            let sub = d.get(b"Subtype").ok().and_then(|o| o.as_name().ok()).unwrap_or(b"");
            let hidden = d.get(b"F").ok().and_then(|o| o.as_i64().ok()).is_some_and(|f| f & 2 != 0);
            if hidden || matches!(sub, b"Popup" | b"PrinterMark") {
                continue;
            }
            let want = match sub {
                b"Link" => "Link",
                b"Widget" => "Form",
                _ => "Annot",
            };
            match annot_elem.get(&id) {
                None => untagged += 1,
                Some(&e) if roles[e] != want => wrong += 1,
                _ => {}
            }
            if sub == b"Widget" {
                // The field's name for screen readers (TU), on it or a parent.
                let mut f = Some(d);
                let mut named = false;
                for _ in 0..16 {
                    let Some(fd) = f else { break };
                    if text_of(&doc, fd, b"TU").is_some_and(|t| !t.trim().is_empty()) {
                        named = true;
                        break;
                    }
                    f = fd.get(b"Parent").ok().and_then(|o| o.as_reference().ok()).and_then(|r| doc.get_dictionary(r).ok());
                }
                unnamed += usize::from(!named);
            } else {
                let contents = text_of(&doc, d, b"Contents").is_some_and(|t| !t.trim().is_empty());
                let alt = annot_elem.get(&id).and_then(|e| doc.get_dictionary(nodes[*e].obj).ok()).and_then(|ed| text_of(&doc, ed, b"Alt")).is_some_and(|t| !t.trim().is_empty());
                undescribed += usize::from(!contents && !alt);
            }
        }
        let plural = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
        if untagged > 0 {
            add(Severity::Error, "annot-tagged", format!("{} not in the tags", plural(untagged, "annotation is", "annotations are")), Some(p), None, false);
        }
        if wrong > 0 {
            add(Severity::Error, "annot-tag", format!("{} under the wrong tag (links belong in Link, form fields in Form, other annotations in Annot)", plural(wrong, "annotation is", "annotations are")), Some(p), None, false);
        }
        if undescribed > 0 {
            add(Severity::Error, "annot-alt", format!("{} no description (Contents)", plural(undescribed, "annotation has", "annotations have")), Some(p), None, false);
        }
        if unnamed > 0 {
            add(Severity::Error, "field-name", format!("{} no name for screen readers (TU)", plural(unnamed, "form field has", "form fields have")), Some(p), None, false);
        }
    }

    // Fonts.
    for (id, p) in fonts_in_use(&doc, &page_ids) {
        let Ok(d) = doc.get_dictionary(id) else { continue };
        let (embedded, unicode) = font_state(&doc, d);
        let base = d.get(b"BaseFont").ok().and_then(|o| o.as_name().ok()).map(|n| String::from_utf8_lossy(n).into_owned()).unwrap_or_else(|| "a font".into());
        let base = super::fonts::strip_subset(&base).to_string();
        if !embedded {
            let simple = d.get(b"Subtype").ok().and_then(|o| o.as_name().ok()).is_some_and(|s| s != b"Type0");
            let lower = base.to_ascii_lowercase();
            let fixable = simple && !lower.starts_with("symbol") && !lower.starts_with("zapfdingbats");
            add(Severity::Error, "font-embedded", format!("The font {base} is not embedded"), Some(p), None, fixable);
        }
        if !unicode {
            add(Severity::Error, "font-unicode", format!("The text in the font {base} cannot be turned into Unicode (no ToUnicode map)"), Some(p), None, false);
        }
    }

    // Encryption must leave assistive technology the text.
    if let Ok(pdfium) = crate::load_pdfium(pdfium_path) {
        if let Ok(pdoc) = pdfium.load_pdf_from_file(input, password) {
            if matches!(pdoc.permissions().can_extract_text_and_graphics(), Ok(false)) {
                add(Severity::Error, "encryption", "The encryption does not let assistive technology read the text".into(), None, None, false);
            }
        }
    }

    // Optional content configurations need names.
    if let Some(oc) = catalog.get(b"OCProperties").ok().map(|o| deref(&doc, o)).and_then(|o| o.as_dict().ok()) {
        let mut configs: Vec<&Object> = oc.get(b"D").into_iter().collect();
        if let Ok(c) = oc.get(b"Configs").map(|o| deref(&doc, o)).and_then(|o| o.as_array()) {
            configs.extend(c.iter());
        }
        let unnamed = configs.iter().filter(|c| deref(&doc, c).as_dict().ok().is_some_and(|d| text_of(&doc, d, b"Name").is_none_or(|n| n.trim().is_empty()))).count();
        if unnamed > 0 {
            add(Severity::Error, "ocg-name", format!("{unnamed} layer configuration{} no name", if unnamed == 1 { " has" } else { "s have" }), None, None, true);
        }
    }

    // File specifications need F and UF.
    let mut specs = 0;
    for o in doc.objects.values() {
        let Ok(d) = o.as_dict() else { continue };
        if d.get(b"Type").ok().and_then(|t| t.as_name().ok()) == Some(b"Filespec".as_slice()) && !(d.has(b"F") && d.has(b"UF")) {
            specs += 1;
        }
    }
    if specs > 0 {
        add(Severity::Error, "filespec", format!("{specs} attached file{} lack{} a file name (F and UF)", if specs == 1 { "" } else { "s" }, if specs == 1 { "s" } else { "" }), None, None, true);
    }

    issues.sort_by_key(|i| (i.severity != Severity::Error, i.page.map_or(0, |p| p + 1)));
    Ok(UaReport { claimed, issues, fixed: Vec::new() })
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

const PDFUA_NS: &str = "http://www.aiim.org/pdfua/ns/id/";

/// The PDF/A extension schema that describes the pdfuaid properties (PDF/A
/// accepts metadata only in schemas it knows or that are described).
const PDFUA_SCHEMA: &str = "<rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>PDF/UA Universal Accessibility Schema</pdfaSchema:schema>\
<pdfaSchema:namespaceURI>http://www.aiim.org/pdfua/ns/id/</pdfaSchema:namespaceURI><pdfaSchema:prefix>pdfuaid</pdfaSchema:prefix>\
<pdfaSchema:property><rdf:Seq><rdf:li rdf:parseType=\"Resource\"><pdfaProperty:name>part</pdfaProperty:name><pdfaProperty:valueType>Integer</pdfaProperty:valueType>\
<pdfaProperty:category>internal</pdfaProperty:category><pdfaProperty:description>Indicates, which part of ISO 14289 standard is followed</pdfaProperty:description>\
</rdf:li></rdf:Seq></pdfaSchema:property></rdf:li>";

/// The metadata with the title and the PDF/UA-1 identification (made when
/// there is none).
fn pdfua_xmp(existing: Option<String>, title: &str, pdfa: bool) -> String {
    let (_, now) = conform::now();
    let mut x = existing.unwrap_or_else(|| {
        format!(
            "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
             <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"><xmp:ModifyDate>{now}</xmp:ModifyDate><xmp:MetadataDate>{now}</xmp:MetadataDate></rdf:Description>\n\
             </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>"
        )
    });
    let mut add = String::new();
    if xmp_title(&x).is_none() && !title.is_empty() {
        if x.contains("<dc:title") {
            // An empty title: replaced below by inserting the text.
            if let Some(t) = x.find("<dc:title") {
                if let Some(end) = x[t..].find("</dc:title>").map(|e| t + e + "</dc:title>".len()) {
                    x.replace_range(t..end, &format!("<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>", xml_escape(title)));
                }
            }
        } else {
            add.push_str(&format!(
                "<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title></rdf:Description>\n",
                xml_escape(title)
            ));
        }
    }
    match xmp_has(&x, "pdfuaid:part") {
        Some(v) if v == "1" => {}
        Some(v) => {
            x = x.replacen(&format!("pdfuaid:part=\"{v}\""), "pdfuaid:part=\"1\"", 1).replacen(&format!("<pdfuaid:part>{v}</pdfuaid:part>"), "<pdfuaid:part>1</pdfuaid:part>", 1);
        }
        None => add.push_str(&format!("<rdf:Description rdf:about=\"\" xmlns:pdfuaid=\"{PDFUA_NS}\"><pdfuaid:part>1</pdfuaid:part></rdf:Description>\n")),
    }
    if pdfa && !x.contains(&format!("<pdfaSchema:namespaceURI>{PDFUA_NS}")) {
        match x.find("<pdfaExtension:schemas>").and_then(|i| x[i..].find("<rdf:Bag>").map(|b| i + b + "<rdf:Bag>".len())) {
            Some(at) => x.insert_str(at, PDFUA_SCHEMA),
            None => add.push_str(&format!(
                "<rdf:Description rdf:about=\"\" xmlns:pdfaExtension=\"http://www.aiim.org/pdfa/ns/extension/\" xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema#\" \
                 xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property#\"><pdfaExtension:schemas><rdf:Bag>{PDFUA_SCHEMA}</rdf:Bag></pdfaExtension:schemas></rdf:Description>\n"
            )),
        }
    }
    if let Some(end) = x.rfind("</rdf:RDF>") {
        x.insert_str(end, &add);
    }
    x
}

/// Fixes what PDF/UA-1 asks that needs no person and, if the document then
/// passes [`check_pdfua`], writes it to `output` marked as PDF/UA-1. When
/// problems are left (pictures without alternative text, untagged text …)
/// nothing is written: the report lists them, with `claimed` false.
pub fn mark_pdfua(input: &Path, password: Option<&str>, output: &Path, pdfium_path: Option<&Path>) -> anyhow::Result<UaReport> {
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let prev = load_lopdf(&bytes, password)?;
    let mut doc = prev.clone();
    let mut fixed = Vec::new();
    if !tags::is_tagged(&doc) {
        // Nothing to mark: the report says what is missing.
        let mut r = check_pdfua(input, password, pdfium_path)?;
        r.claimed = false;
        return Ok(r);
    }

    // The marks and settings.
    let cat = doc.catalog()?.clone();
    let mut mark = cat.get(b"MarkInfo").ok().map(|o| deref(&doc, o)).and_then(|o| o.as_dict().ok()).cloned().unwrap_or_default();
    if mark.get(b"Marked").ok().and_then(|o| o.as_bool().ok()) != Some(true) {
        mark.set("Marked", true);
        fixed.push("marked as tagged".to_string());
    }
    doc.catalog_mut()?.set("MarkInfo", mark);
    let title = info_title(&doc);
    let prefs = cat.get(b"ViewerPreferences").ok().map(|o| deref(&doc, o)).and_then(|o| o.as_dict().ok());
    if prefs.and_then(|p| p.get(b"DisplayDocTitle").ok()).and_then(|o| o.as_bool().ok()) != Some(true) {
        set_display_title(&mut doc)?;
        fixed.push("viewers show the title".to_string());
    }
    let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let mut tabs = 0;
    for pid in &page_ids {
        let d = doc.get_dictionary_mut(*pid)?;
        if d.has(b"Annots") && d.get(b"Tabs").ok().and_then(|o| o.as_name().ok()) != Some(b"S".as_slice()) {
            d.set("Tabs", Object::Name(b"S".to_vec()));
            tabs += 1;
        }
    }
    if tabs > 0 {
        fixed.push(format!("tab order follows the tags on {tabs} page{}", if tabs == 1 { "" } else { "s" }));
    }

    // Note ids.
    let role_map = tags::struct_root_id(&doc).and_then(|r| doc.get_dictionary(r).ok()).and_then(|r| r.get(b"RoleMap").ok()).map(|o| deref(&doc, o)).and_then(|o| o.as_dict().ok()).cloned();
    let notes: Vec<ObjectId> = walk_tree(&doc)
        .iter()
        .filter(|n| doc.get_dictionary(n.obj).ok().is_some_and(|d| !d.has(b"ID") && tags::role_of(&doc, role_map.as_ref(), d).as_deref() == Some("Note")))
        .map(|n| n.obj)
        .collect();
    for (k, id) in notes.iter().enumerate() {
        doc.get_dictionary_mut(*id)?.set("ID", Object::string_literal(format!("note-{}-{}", id.0, k + 1)));
    }
    if !notes.is_empty() {
        fixed.push(format!("{} note{} given an ID", notes.len(), if notes.len() == 1 { "" } else { "s" }));
    }

    // Layer configurations and attached files.
    if let Some(oc_ref) = cat.get(b"OCProperties").ok().cloned() {
        let mut oc = deref(&doc, &oc_ref).as_dict().cloned().unwrap_or_default();
        let mut named = 0;
        let mut name_config = |doc: &mut lopdf::Document, c: &Object, n: usize| -> Option<Object> {
            match c {
                Object::Reference(r) => {
                    let d = doc.get_dictionary_mut(*r).ok()?;
                    if !d.has(b"Name") {
                        d.set("Name", text_string(&format!("Layers {n}")));
                        named += 1;
                    }
                    None
                }
                Object::Dictionary(d) if !d.has(b"Name") => {
                    let mut d = d.clone();
                    d.set("Name", text_string(&format!("Layers {n}")));
                    named += 1;
                    Some(Object::Dictionary(d))
                }
                _ => None,
            }
        };
        if let Ok(d) = oc.get(b"D").cloned() {
            if let Some(n) = name_config(&mut doc, &d, 1) {
                oc.set("D", n);
            }
        }
        if let Ok(Object::Array(cs)) = oc.get(b"Configs").cloned() {
            let cs: Vec<Object> = cs.iter().enumerate().map(|(i, c)| name_config(&mut doc, c, i + 2).unwrap_or_else(|| c.clone())).collect();
            oc.set("Configs", Object::Array(cs));
        }
        match oc_ref {
            Object::Reference(r) => {
                doc.objects.insert(r, Object::Dictionary(oc));
            }
            _ => doc.catalog_mut()?.set("OCProperties", oc),
        }
        if named > 0 {
            fixed.push(format!("{named} layer configuration{} named", if named == 1 { "" } else { "s" }));
        }
    }
    let specs: Vec<ObjectId> = doc
        .objects
        .iter()
        .filter(|(_, o)| o.as_dict().ok().is_some_and(|d| d.get(b"Type").ok().and_then(|t| t.as_name().ok()) == Some(b"Filespec".as_slice()) && (d.has(b"F") != d.has(b"UF"))))
        .map(|(id, _)| *id)
        .collect();
    for id in &specs {
        let d = doc.get_dictionary_mut(*id)?;
        match (d.get(b"F").ok().cloned(), d.get(b"UF").ok().cloned()) {
            (Some(f), None) => d.set("UF", f),
            (None, Some(uf)) => d.set("F", uf),
            _ => {}
        }
    }
    if !specs.is_empty() {
        fixed.push(format!("{} attached file name{} completed", specs.len(), if specs.len() == 1 { "" } else { "s" }));
    }

    // Fonts without a program.
    let mut embedded: Vec<String> = Vec::new();
    for (id, _) in fonts_in_use(&doc, &page_ids) {
        let Ok(d) = doc.get_dictionary(id) else { continue };
        if font_state(&doc, d).0 || d.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(b"Type0".as_slice()) {
            continue;
        }
        let base = d.get(b"BaseFont").ok().and_then(|o| o.as_name().ok()).map(|n| String::from_utf8_lossy(n).into_owned()).unwrap_or_default();
        if let Ok(family) = embed_simple_font(&mut doc, id) {
            embedded.push(format!("{base} ({family})"));
        }
    }
    if !embedded.is_empty() {
        embedded.sort();
        embedded.dedup();
        fixed.push(format!("embedded {}", embedded.join(", ")));
    }

    // The metadata.
    let pdfa = conform::pdfa_of(&doc).is_some();
    let had = conform::xmp(&doc);
    let x = pdfua_xmp(had.clone(), &title, pdfa);
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"Metadata".to_vec()));
    dict.set("Subtype", Object::Name(b"XML".to_vec()));
    let meta_id = doc.catalog().ok().and_then(|c| c.get(b"Metadata").ok()).and_then(|o| o.as_reference().ok());
    if let Some(id) = meta_id {
        if let Ok(old) = doc.get_object(id).and_then(|o| o.as_stream()) {
            dict = old.dict.clone();
            dict.remove(b"Filter");
            dict.remove(b"DecodeParms");
        }
    }
    let mut s = Stream::new(dict, x.into_bytes());
    s.allows_compression = false;
    match meta_id {
        Some(id) => {
            doc.objects.insert(id, Object::Stream(s));
        }
        None => {
            let id = doc.add_object(s);
            doc.catalog_mut()?.set("Metadata", id);
            fixed.push("metadata added".to_string());
        }
    }
    if had.as_deref().and_then(xmp_title).is_none() && !title.is_empty() {
        fixed.push("title written in the metadata".to_string());
    }
    conform::touch(&mut doc);

    let dir = output.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let tmp = dir.join(format!(".{}.pdfua.tmp", output.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
    save_incremental(bytes, prev, doc, &tmp)?;
    let mut report = check_pdfua(&tmp, password, pdfium_path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    report.fixed = fixed;
    if report.passes() {
        std::fs::rename(&tmp, output).map_err(|e| anyhow!("could not write {}: {e}", output.display()))?;
    } else {
        let _ = std::fs::remove_file(&tmp);
        report.claimed = false;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_gets_title_and_identification() {
        let x = pdfua_xmp(None, "Q3 & more", false);
        assert_eq!(xmp_title(&x).as_deref(), Some("Q3 &amp; more"));
        assert_eq!(xmp_has(&x, "pdfuaid:part").as_deref(), Some("1"));
        assert!(!x.contains("pdfaExtension"));
        // An existing PDF/A packet: the schema is described, once.
        let a = "<x:xmpmeta><rdf:RDF><rdf:Description pdfaid:part=\"2\" pdfaid:conformance=\"B\"/>\
                 <rdf:Description><pdfaExtension:schemas><rdf:Bag></rdf:Bag></pdfaExtension:schemas></rdf:Description></rdf:RDF></x:xmpmeta>";
        let x = pdfua_xmp(Some(a.to_string()), "T", true);
        assert_eq!(x.matches("pdfaSchema:namespaceURI>http://www.aiim.org/pdfua").count(), 1, "{x}");
        assert_eq!(xmp_has(&x, "pdfuaid:part").as_deref(), Some("1"));
        let again = pdfua_xmp(Some(x.clone()), "T", true);
        assert_eq!(again.matches("pdfuaid:part").count(), x.matches("pdfuaid:part").count());
        assert_eq!(again.matches("pdfaSchema:namespaceURI>http://www.aiim.org/pdfua").count(), 1);
    }
}
