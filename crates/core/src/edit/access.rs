//! Accessibility: what a screen reader gets from a PDF, and fixing it.
//!
//! [`accessibility`] reads the document's title, language and logical
//! structure (its tags, each with its text and where it is on the page),
//! and checks for the usual problems: no tags, no title or language,
//! pictures without alternative text, skipped heading levels, text left out
//! of the tags, links without a description. [`apply_access`] sets the
//! title and language, changes what a tag is (paragraph, heading, table
//! cell …), sets alternative text and changes the reading order.
//! [`auto_tag`] tags an untagged PDF: paragraphs, headings, lists, tables,
//! captions, pictures and links, with page headers, footers and drawings
//! marked as artifacts.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{anyhow, bail, Context};
use lopdf::{Dictionary, Object, ObjectId, Stream};
use pdfium_render::prelude::*;

use super::annots::{decode_text, text_string};
use super::fonts::deref;
use super::{analyse, conform, content, disp_rect, load_lopdf, save_incremental, tables, tags, Analysis, Out, PagePlan, Part, Session};

/// A structure element (tag).
#[derive(Clone, Debug, Default)]
pub struct StructElem {
    /// Its number: elements in document order (as [`accessibility`] reads them).
    pub id: usize,
    pub parent: Option<usize>,
    pub depth: usize,
    /// The tag as written, and the standard role it stands for (through the RoleMap).
    pub tag: String,
    pub role: String,
    pub alt: Option<String>,
    pub actual_text: Option<String>,
    pub lang: Option<String>,
    /// A block: what is read as one piece (a paragraph, heading, list item,
    /// table cell, picture …), in reading order on its page. Containers
    /// (Document, Sect, Table, L …) and inline tags (Span, Link …) are not.
    pub block: bool,
    /// Where its content is (with that of its inline tags): one box per page
    /// (0-based), as fractions of the displayed page, origin top-left.
    pub boxes: Vec<(usize, [f32; 4])>,
    pub text: String,
}

impl StructElem {
    pub fn page(&self) -> Option<usize> {
        self.boxes.first().map(|b| b.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// A problem for readers who rely on assistive technology.
#[derive(Clone, Debug)]
pub struct AccessIssue {
    pub severity: Severity,
    /// What kind of problem it is: "tagged", "marked", "title",
    /// "display-title", "lang", "alt", "heading", "table-header",
    /// "untagged", "tab-order" or "link-untagged".
    pub code: &'static str,
    pub message: String,
    pub page: Option<usize>,
    /// The element it is about ([`StructElem::id`]).
    pub elem: Option<usize>,
}

/// What a screen reader gets from a document.
#[derive(Clone, Debug, Default)]
pub struct AccessInfo {
    pub pages: usize,
    pub tagged: bool,
    pub title: String,
    /// Viewers show the title (not the file name) in their title bar.
    pub display_title: bool,
    pub lang: String,
    pub elements: Vec<StructElem>,
    pub issues: Vec<AccessIssue>,
}

impl AccessInfo {
    pub fn errors(&self) -> usize {
        self.issues.iter().filter(|i| i.severity == Severity::Error).count()
    }

    /// The issues as text.
    pub fn report(&self) -> String {
        let mut s = format!(
            "Title: {}\nLanguage: {}\nTagged: {}\n{} tag{}\n",
            if self.title.is_empty() { "(none)" } else { &self.title },
            if self.lang.is_empty() { "(none)" } else { &self.lang },
            if self.tagged { "yes" } else { "no" },
            self.elements.len(),
            if self.elements.len() == 1 { "" } else { "s" }
        );
        if self.issues.is_empty() {
            s.push_str("No problems found\n");
        }
        for i in &self.issues {
            let at = i.page.map(|p| format!("page {}: ", p + 1)).unwrap_or_default();
            s.push_str(&format!("{} {at}{}\n", if i.severity == Severity::Error { "✗" } else { "!" }, i.message));
        }
        s
    }
}

/// Standard structure roles (PDF 1.7), offered when changing what a tag is.
pub const ROLES: &[&str] = &[
    "P", "H", "H1", "H2", "H3", "H4", "H5", "H6", "Title", "Caption", "Figure", "Formula", "Table", "TR", "TH", "TD", "THead", "TBody", "TFoot", "L", "LI", "Lbl", "LBody", "BlockQuote",
    "Quote", "Note", "Code", "Index", "TOC", "TOCI", "Document", "Part", "Art", "Sect", "Div", "NonStruct", "Span", "Link", "Annot", "Reference", "BibEntry", "Form",
];

/// A change to the accessibility of a document.
#[derive(Clone, Debug)]
pub enum AccessChange {
    /// The document's title (shown by viewers in their title bar).
    Title(String),
    /// The document's language, e.g. "en-US" (empty to remove it).
    Language(String),
    /// Makes element `elem` ([`StructElem::id`]) a `role` (one of [`ROLES`]).
    Role { elem: usize, role: String },
    /// Alternative text of element `elem` (a picture, formula …); empty removes it.
    Alt { elem: usize, text: String },
    /// Moves element `elem` right before (or after) element `target` in the
    /// reading order (into `target`'s parent).
    Move { elem: usize, target: usize, after: bool },
}

/// A structure element as walked: object, parent, depth, kids, content.
pub(super) struct Node {
    pub(super) obj: ObjectId,
    pub(super) parent: Option<usize>,
    depth: usize,
    pub(super) children: Vec<usize>,
    /// Marked content (page, form XObject it is in, id) and annotations
    /// (page, object) it holds directly.
    mcids: Vec<(usize, Option<ObjectId>, i64)>,
    pub(super) objrs: Vec<(usize, ObjectId)>,
}

fn page_index(doc: &lopdf::Document) -> HashMap<ObjectId, usize> {
    doc.get_pages().into_iter().map(|(n, id)| (id, n as usize - 1)).collect()
}

/// An array's items, or the object itself.
pub(super) fn as_list(doc: &lopdf::Document, o: &Object) -> Vec<Object> {
    match deref(doc, o) {
        Object::Array(a) => a.clone(),
        _ => vec![o.clone()],
    }
}

/// The structure elements in document order.
pub(super) fn walk_tree(doc: &lopdf::Document) -> Vec<Node> {
    let mut out = Vec::new();
    let Some(root) = tags::struct_root_id(doc) else { return out };
    let pages = page_index(doc);
    let mut seen = HashSet::new();
    if let Some(k) = doc.get_dictionary(root).ok().and_then(|d| d.get(b"K").ok()).cloned() {
        for o in as_list(doc, &k) {
            if let Ok(id) = o.as_reference() {
                visit(doc, id, None, 0, None, &pages, &mut seen, &mut out);
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn visit(doc: &lopdf::Document, id: ObjectId, parent: Option<usize>, depth: usize, inherited: Option<usize>, pages: &HashMap<ObjectId, usize>, seen: &mut HashSet<ObjectId>, out: &mut Vec<Node>) {
    if depth > 64 || !seen.insert(id) {
        return;
    }
    let Ok(d) = doc.get_dictionary(id) else { return };
    if !d.has(b"S") {
        return;
    }
    let page_of = |d: &Dictionary| d.get(b"Pg").ok().and_then(|o| o.as_reference().ok()).and_then(|p| pages.get(&p).copied());
    let pg = page_of(d).or(inherited);
    let me = out.len();
    out.push(Node { obj: id, parent, depth, children: Vec::new(), mcids: Vec::new(), objrs: Vec::new() });
    if let Some(p) = parent {
        out[p].children.push(me);
    }
    let Ok(k) = d.get(b"K") else { return };
    for kid in as_list(doc, k) {
        let content = |kd: &Dictionary, out: &mut Vec<Node>| {
            let pg = page_of(kd).or(pg);
            if let (Some(m), Some(p)) = (kd.get(b"MCID").ok().and_then(|o| o.as_i64().ok()), pg) {
                let stm = kd.get(b"Stm").ok().and_then(|o| o.as_reference().ok());
                out[me].mcids.push((p, stm, m));
            } else if let (Some(o), Some(p)) = (kd.get(b"Obj").ok().and_then(|o| o.as_reference().ok()), pg) {
                out[me].objrs.push((p, o));
            }
        };
        match &kid {
            Object::Integer(m) => {
                if let Some(p) = pg {
                    out[me].mcids.push((p, None, *m));
                }
            }
            Object::Reference(r) => match doc.get_dictionary(*r) {
                Ok(kd) if kd.has(b"S") => visit(doc, *r, Some(me), depth + 1, pg, pages, seen, out),
                Ok(kd) => content(kd, out),
                Err(_) => {}
            },
            Object::Dictionary(kd) => content(kd, out),
            _ => {}
        }
    }
}

/// The marked content in force at each operator: the innermost
/// marked-content id, and whether it is inside an artifact.
fn marked_state(bytes: &[u8], ops: &[content::Op]) -> Vec<(Option<i64>, bool)> {
    let mut stack: Vec<(Option<i64>, bool)> = Vec::new();
    let mut out = Vec::with_capacity(ops.len());
    for op in ops {
        let top = stack.last().copied().unwrap_or((None, false));
        match op.name.as_slice() {
            b"BMC" | b"BDC" => {
                let (tag, props) = content::marked_parts(bytes, op);
                let mcid = props.as_deref().and_then(content::props_mcid);
                stack.push((mcid.or(top.0), top.1 || tag == "Artifact"));
                out.push(*stack.last().expect("just pushed"));
            }
            b"EMC" => {
                out.push(top);
                stack.pop();
            }
            _ => out.push(top),
        }
    }
    out
}

/// The text and boxes of each marked-content id on a page, and the number
/// of text runs that are neither tagged nor artifacts.
type ContentMap = HashMap<(Option<ObjectId>, i64), (Vec<[f32; 4]>, String)>;
type PageContent = (ContentMap, usize);

fn page_content(s: &mut Session, page: usize) -> anyhow::Result<PageContent> {
    let ppage = s.pdoc.pages().get(page as PdfPageIndex)?;
    let a = analyse(&ppage)?;
    let mut plan = PagePlan { page, page_id: s.page_ids[page], containers: Vec::new() };
    let c = s.container(&mut plan, &a.po, &[])?;
    let top = a.po.containers.iter().find(|ci| ci.path.is_empty());
    // Forms on the page holding text: their own marked content, and that around their Do.
    let mut forms: HashMap<usize, (usize, Option<usize>)> = HashMap::new();
    for (rank, f) in top.map(|ci| ci.forms.clone()).unwrap_or_default().into_iter().enumerate() {
        if !a.runs.iter().any(|g| a.po.objs[g[0]].path.len() >= 2 && a.po.objs[g[0]].path[0] == f) {
            continue;
        }
        if let Ok(ci) = s.container(&mut plan, &a.po, &[f]) {
            forms.insert(f, (ci, plan.containers[c].scan.form_dos.get(rank).copied()));
        }
    }
    let states: HashMap<usize, Vec<(Option<i64>, bool)>> = std::iter::once(c).chain(forms.values().map(|v| v.0)).map(|ci| (ci, marked_state(&plan.containers[ci].content, &plan.containers[ci].scan.ops))).collect();
    let (pw, ph) = (a.tf.width().max(1.0) as f64, a.tf.height().max(1.0) as f64);
    let mut map: ContentMap = HashMap::new();
    let mut untagged = 0;
    for (r, g) in a.runs.iter().enumerate() {
        let text = a.texts[r].trim();
        if text.is_empty() {
            continue;
        }
        // The marked content of the run's first object: in its form, else around the form.
        let (key, artifact) = match a.po.objs[g[0]].path.as_slice() {
            [k] => {
                let cp = &plan.containers[c];
                let Some(si) = cp.show_of(*k) else { continue };
                let Some(&(m, art)) = states[&c].get(cp.scan.shows[si].op) else { continue };
                (m.map(|m| (None, m)), art)
            }
            [f, k] => {
                let Some(&(ci, do_op)) = forms.get(f) else { continue };
                let cp = &plan.containers[ci];
                let Some(si) = cp.show_of(*k) else { continue };
                let Some(&(m, art)) = states[&ci].get(cp.scan.shows[si].op) else { continue };
                let outer = do_op.and_then(|o| states[&c].get(o)).copied().unwrap_or((None, false));
                (m.map(|m| (cp.xobject, m)).or(outer.0.map(|m| (None, m))), art || outer.1)
            }
            // Deeper: the marked content around the inner form's Do in the
            // outer form, else around the outer form's Do on the page.
            [f, g, _, ..] => {
                let Some(&(ci, do_op)) = forms.get(f) else { continue };
                let cp = &plan.containers[ci];
                let rank = a.po.containers.iter().find(|x| x.path.as_slice() == [*f]).and_then(|x| x.forms.iter().position(|y| y == g));
                let inner = rank.and_then(|r| cp.scan.form_dos.get(r)).and_then(|o| states[&ci].get(*o)).copied().unwrap_or((None, false));
                let outer = do_op.and_then(|o| states[&c].get(o)).copied().unwrap_or((None, false));
                (inner.0.map(|m| (cp.xobject, m)).or(outer.0.map(|m| (None, m))), inner.1 || outer.1)
            }
            _ => continue,
        };
        if artifact {
            continue;
        }
        let Some(key) = key else {
            untagged += 1;
            continue;
        };
        let geo = &a.geoms[r];
        let e = map.entry(key).or_default();
        e.0.push([(geo.left / pw) as f32, (geo.top / ph) as f32, ((geo.right - geo.left) / pw) as f32, ((geo.bottom - geo.top) / ph) as f32]);
        if !e.1.is_empty() {
            e.1.push(' ');
        }
        e.1.push_str(text);
    }
    if let Some(ci) = top {
        let cp = &plan.containers[c];
        for (k, idx) in ci.images.iter().enumerate() {
            let Some(&op) = cp.scan.image_ops.get(k) else { break };
            let Some(img) = a.po.images.iter().find(|i| i.path.as_slice() == [*idx]) else { continue };
            if let Some(&(Some(m), false)) = states[&c].get(op) {
                let r = disp_rect(&a.tf, img.rect);
                map.entry((None, m)).or_default().0.push([(r.0 / pw) as f32, (r.1 / ph) as f32, ((r.2 - r.0) / pw) as f32, ((r.3 - r.1) / ph) as f32]);
            }
        }
    }
    Ok((map, untagged))
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
    let (x1, y1) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
    [x0, y0, x1 - x0, y1 - y0]
}

pub(super) fn text_of(doc: &lopdf::Document, d: &Dictionary, key: &[u8]) -> Option<String> {
    match d.get(key).ok().map(|o| deref(doc, o)) {
        Some(Object::String(b, _)) => Some(decode_text(b)),
        _ => None,
    }
}

pub(super) fn info_title(doc: &lopdf::Document) -> String {
    let info = doc.trailer.get(b"Info").ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok());
    info.and_then(|d| text_of(doc, d, b"Title")).map(|t| t.trim().to_string()).unwrap_or_default()
}

/// Reads what a screen reader gets from `input` and checks it.
pub fn accessibility(input: &Path, password: Option<&str>, pdfium_path: Option<&Path>) -> anyhow::Result<AccessInfo> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let doc = load_lopdf(&bytes, password)?;
    let pdoc = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    let catalog = doc.catalog()?.clone();
    let tagged = tags::is_tagged(&doc);
    let lang = text_of(&doc, &catalog, b"Lang").map(|l| l.trim().to_string()).unwrap_or_default();
    let prefs = catalog.get(b"ViewerPreferences").ok().map(|o| deref(&doc, o)).and_then(|o| o.as_dict().ok());
    let display_title = prefs.and_then(|p| p.get(b"DisplayDocTitle").ok()).and_then(|o| o.as_bool().ok()).unwrap_or(false);
    let marked = catalog.get(b"MarkInfo").ok().map(|o| deref(&doc, o)).and_then(|o| o.as_dict().ok()).and_then(|m| m.get(b"Marked").ok()).and_then(|o| o.as_bool().ok()).unwrap_or(false);
    let title = info_title(&doc);
    let nodes = walk_tree(&doc);
    let role_map = tags::struct_root_id(&doc).and_then(|r| doc.get_dictionary(r).ok()).and_then(|r| r.get(b"RoleMap").ok()).map(|o| deref(&doc, o)).and_then(|o| o.as_dict().ok());

    let mut s = Session::new(&pdoc, doc.clone())?;
    let pages = s.page_ids.len();
    let mut contents = Vec::with_capacity(pages);
    let mut untagged = vec![0; pages];
    if tagged {
        for (p, u) in untagged.iter_mut().enumerate() {
            let (map, n) = page_content(&mut s, p).unwrap_or_default();
            contents.push(map);
            *u = n;
        }
    }

    let mut elements: Vec<StructElem> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let d = doc.get_dictionary(n.obj).ok();
            let tag = d.and_then(|d| d.get(b"S").ok()).and_then(|o| o.as_name().ok()).map(|n| String::from_utf8_lossy(n).into_owned()).unwrap_or_default();
            let role = d.and_then(|d| tags::role_of(&doc, role_map, d)).unwrap_or_else(|| tag.clone());
            StructElem {
                id: i,
                parent: n.parent,
                depth: n.depth,
                tag,
                role,
                alt: d.and_then(|d| text_of(&doc, d, b"Alt")),
                actual_text: d.and_then(|d| text_of(&doc, d, b"ActualText")),
                lang: d.and_then(|d| text_of(&doc, d, b"Lang")),
                ..Default::default()
            }
        })
        .collect();
    // Content: an element's own and that of its inline tags.
    let inline = |i: usize| tags::INLINE.contains(&elements[i].role.as_str());
    let inline_flags: Vec<bool> = (0..nodes.len()).map(inline).collect();
    for i in 0..nodes.len() {
        let mut mcids: Vec<(usize, Option<ObjectId>, i64)> = Vec::new();
        let mut stack = vec![i];
        while let Some(k) = stack.pop() {
            mcids.extend(nodes[k].mcids.iter().copied());
            stack.extend(nodes[k].children.iter().rev().filter(|c| inline_flags[**c]));
        }
        let e = &mut elements[i];
        for (p, stm, m) in mcids {
            let Some((rects, text)) = contents.get(p).and_then(|c| c.get(&(stm, m))) else { continue };
            for r in rects {
                match e.boxes.iter_mut().find(|b| b.0 == p) {
                    Some(b) => b.1 = union(b.1, *r),
                    None => e.boxes.push((p, *r)),
                }
            }
            if !text.is_empty() {
                if !e.text.is_empty() {
                    e.text.push(' ');
                }
                e.text.push_str(text);
            }
        }
        e.block = !inline_flags[i] && (!e.boxes.is_empty() || matches!(e.role.as_str(), "Figure" | "Formula"));
    }

    let mut issues = Vec::new();
    let mut issue = |severity, code, message: String, page, elem| issues.push(AccessIssue { severity, code, message, page, elem });
    if !tagged {
        issue(Severity::Error, "tagged", "The document is not tagged: screen readers cannot tell headings, paragraphs, lists, tables and pictures apart, nor the order to read them in".into(), None, None);
    } else if !marked {
        issue(Severity::Warning, "marked", "The document does not say that it is tagged (MarkInfo)".into(), None, None);
    }
    if title.is_empty() {
        issue(Severity::Error, "title", "The document has no title".into(), None, None);
    } else if !display_title {
        issue(Severity::Warning, "display-title", "Viewers show the file name instead of the title".into(), None, None);
    }
    if lang.is_empty() {
        issue(Severity::Error, "lang", "No language is set, so screen readers may read the text with the wrong voice".into(), None, None);
    }
    for e in &elements {
        if matches!(e.role.as_str(), "Figure" | "Formula") && e.alt.as_deref().unwrap_or("").trim().is_empty() && e.actual_text.as_deref().unwrap_or("").trim().is_empty() {
            let what = if e.role == "Figure" { "A picture" } else { "A formula" };
            issue(Severity::Error, "alt", format!("{what} has no alternative text"), e.page(), Some(e.id));
        }
    }
    let mut last = 1;
    for e in &elements {
        let Some(level) = e.role.strip_prefix('H').and_then(|n| n.parse::<usize>().ok()) else { continue };
        if level > last + 1 {
            issue(Severity::Warning, "heading", format!("Heading level skipped: H{level} after H{last}"), e.page(), Some(e.id));
        }
        last = level;
    }
    for e in elements.iter().filter(|e| e.role == "Table") {
        let mut has_th = false;
        let mut stack = nodes[e.id].children.clone();
        while let Some(k) = stack.pop() {
            has_th |= elements[k].role == "TH";
            stack.extend(nodes[k].children.iter().copied());
        }
        if !has_th {
            issue(Severity::Warning, "table-header", "A table has no header cells (TH)".into(), e.page(), Some(e.id));
        }
    }
    let tagged_annots: HashSet<ObjectId> = nodes.iter().flat_map(|n| n.objrs.iter().map(|o| o.1)).collect();
    for (p, &page_id) in s.page_ids.iter().enumerate() {
        if untagged[p] > 0 {
            issue(Severity::Warning, "untagged", format!("{} line{} of text {} not in the tags", untagged[p], if untagged[p] == 1 { "" } else { "s" }, if untagged[p] == 1 { "is" } else { "are" }), Some(p), None);
        }
        let Ok(pd) = doc.get_dictionary(page_id) else { continue };
        let annots: Vec<ObjectId> = pd.get(b"Annots").ok().map(|o| as_list(&doc, o)).unwrap_or_default().iter().filter_map(|o| o.as_reference().ok()).collect();
        let is_link = |id: &ObjectId| doc.get_dictionary(*id).ok().and_then(|d| d.get(b"Subtype").ok()).and_then(|o| o.as_name().ok()) == Some(b"Link".as_slice());
        if tagged && !annots.is_empty() && pd.get(b"Tabs").ok().and_then(|o| o.as_name().ok()) != Some(b"S") {
            issue(Severity::Warning, "tab-order", "The tab order does not follow the tags".into(), Some(p), None);
        }
        let bare = annots.iter().filter(|id| is_link(id) && !tagged_annots.contains(id)).count();
        if tagged && bare > 0 {
            issue(Severity::Warning, "link-untagged", format!("{bare} link{} not in the tags", if bare == 1 { " is" } else { "s are" }), Some(p), None);
        }
    }
    Ok(AccessInfo { pages, tagged, title, display_title, lang, elements, issues })
}

/// The element's parent object (/P).
fn parent_of(doc: &lopdf::Document, e: ObjectId) -> anyhow::Result<ObjectId> {
    doc.get_dictionary(e)?.get(b"P")?.as_reference().map_err(|_| anyhow!("a tag without a parent"))
}

/// The kids of a structure node (its /K as a list).
fn kids_of(doc: &lopdf::Document, node: ObjectId) -> Vec<Object> {
    doc.get_dictionary(node).ok().and_then(|d| d.get(b"K").ok()).map(|k| as_list(doc, k)).unwrap_or_default()
}

fn set_kids(doc: &mut lopdf::Document, node: ObjectId, kids: Vec<Object>) -> anyhow::Result<()> {
    let d = doc.get_dictionary_mut(node)?;
    if kids.is_empty() {
        d.remove(b"K");
    } else {
        d.set("K", Object::Array(kids));
    }
    Ok(())
}

fn move_elem(doc: &mut lopdf::Document, e: ObjectId, target: ObjectId, after: bool) -> anyhow::Result<()> {
    if e == target {
        return Ok(());
    }
    let to = parent_of(doc, target)?;
    // Not into itself.
    let mut up = Some(to);
    for _ in 0..64 {
        let Some(u) = up else { break };
        if u == e {
            bail!("a tag cannot be moved into itself");
        }
        up = doc.get_dictionary(u).ok().and_then(|d| d.get(b"P").ok()).and_then(|o| o.as_reference().ok());
    }
    let from = parent_of(doc, e)?;
    let is = |o: &Object, id: ObjectId| matches!(o, Object::Reference(r) if *r == id);
    let kids: Vec<Object> = kids_of(doc, from).into_iter().filter(|k| !is(k, e)).collect();
    set_kids(doc, from, kids)?;
    let mut kids = kids_of(doc, to);
    let at = kids.iter().position(|k| is(k, target)).map(|i| i + usize::from(after)).unwrap_or(kids.len());
    kids.insert(at, Object::Reference(e));
    set_kids(doc, to, kids)?;
    doc.get_dictionary_mut(e)?.set("P", to);
    Ok(())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Sets the title in the XMP metadata too (dc:title), where it has one.
fn set_xmp_title(doc: &mut lopdf::Document, title: &str) {
    let Some(id) = doc.catalog().ok().and_then(|c| c.get(b"Metadata").ok()).and_then(|o| o.as_reference().ok()) else { return };
    let Some(mut x) = conform::xmp(doc) else { return };
    let Some(t) = x.find("<dc:title") else { return };
    let Some(li) = x[t..].find("<rdf:li").map(|i| t + i) else { return };
    let Some(open_end) = x[li..].find('>').map(|i| li + i + 1) else { return };
    let Some(close) = x[open_end..].find("</rdf:li>").map(|i| open_end + i) else { return };
    x.replace_range(open_end..close, &xml_escape(title));
    let Ok(old) = doc.get_object(id).and_then(|o| o.as_stream()) else { return };
    let mut dict = old.dict.clone();
    dict.remove(b"Filter");
    dict.remove(b"DecodeParms");
    let mut s = Stream::new(dict, x.into_bytes());
    s.allows_compression = false;
    doc.objects.insert(id, Object::Stream(s));
}

/// The catalog's viewer preferences, made inline.
pub(super) fn set_display_title(doc: &mut lopdf::Document) -> anyhow::Result<()> {
    let mut prefs = doc.catalog()?.get(b"ViewerPreferences").ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()).cloned().unwrap_or_default();
    prefs.set("DisplayDocTitle", true);
    doc.catalog_mut()?.set("ViewerPreferences", prefs);
    Ok(())
}

pub(super) fn set_title(doc: &mut lopdf::Document, title: &str) -> anyhow::Result<()> {
    let info = match doc.trailer.get(b"Info").ok().and_then(|o| o.as_reference().ok()) {
        Some(id) => id,
        None => {
            let id = doc.add_object(Dictionary::new());
            doc.trailer.set("Info", id);
            id
        }
    };
    let d = doc.get_dictionary_mut(info)?;
    if title.trim().is_empty() {
        d.remove(b"Title");
    } else {
        d.set("Title", text_string(title.trim()));
    }
    set_xmp_title(doc, title.trim());
    if !title.trim().is_empty() {
        set_display_title(doc)?;
    }
    Ok(())
}

/// Applies `changes` to `input` and writes the result to `output`.
pub fn apply_access(input: &Path, password: Option<&str>, changes: &[AccessChange], output: &Path) -> anyhow::Result<()> {
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let prev = load_lopdf(&bytes, password)?;
    let mut doc = prev.clone();
    // Element numbers are those of the document as read.
    let nodes = walk_tree(&prev);
    let obj = |i: usize| nodes.get(i).map(|n| n.obj).ok_or_else(|| anyhow!("tag {i} does not exist"));
    for c in changes {
        match c {
            AccessChange::Title(t) => set_title(&mut doc, t)?,
            AccessChange::Language(l) => {
                let cat = doc.catalog_mut()?;
                if l.trim().is_empty() {
                    cat.remove(b"Lang");
                } else {
                    cat.set("Lang", text_string(l.trim()));
                }
            }
            AccessChange::Role { elem, role } => {
                if !ROLES.contains(&role.as_str()) {
                    bail!("{role} is not a standard tag");
                }
                doc.get_dictionary_mut(obj(*elem)?)?.set("S", Object::Name(role.as_bytes().to_vec()));
            }
            AccessChange::Alt { elem, text } => {
                let d = doc.get_dictionary_mut(obj(*elem)?)?;
                if text.trim().is_empty() {
                    d.remove(b"Alt");
                } else {
                    d.set("Alt", text_string(text.trim()));
                }
            }
            AccessChange::Move { elem, target, after } => move_elem(&mut doc, obj(*elem)?, obj(*target)?, *after)?,
        }
    }
    conform::touch(&mut doc);
    save_incremental(bytes, prev, doc, output)
}

/// What [`auto_tag`] tagged.
#[derive(Clone, Debug, Default)]
pub struct AutoTagReport {
    pub paragraphs: usize,
    pub headings: usize,
    pub lists: usize,
    pub tables: usize,
    pub figures: usize,
    pub links: usize,
    pub artifacts: usize,
    /// Text runs that could not be tagged (inside form XObjects, or content that could not be followed).
    pub skipped: usize,
}

/// Marked content: the form XObject it is in (none for the page's own content) and its id.
type Id = (Option<ObjectId>, i64);

/// A table cell: role, marked content and box.
type Cell = (String, Vec<Id>, [f32; 4]);

/// A tag made for a page.
enum NewTag {
    /// A block with its marked content (role, ids, box).
    Leaf(String, Vec<Id>, [f32; 4]),
    /// List items: label ids, body ids, box.
    List(Vec<(Vec<Id>, Vec<Id>, [f32; 4])>),
    /// Rows of cells (role, ids, box).
    Table(Vec<Vec<Cell>>),
}

/// A page's tags, its links (box, index in /Annots) and the forms tagged inside.
type PageTags = (usize, Vec<NewTag>, Vec<([f32; 4], usize)>, Vec<ObjectId>);

/// Marked content added to one content stream (the page's or a form's).
struct Marking {
    stm: Option<ObjectId>,
    state: Vec<(Option<i64>, bool)>,
    used: HashSet<usize>,
    next: i64,
    /// Text to insert at byte offsets.
    inserts: Vec<(usize, String)>,
}

impl Marking {
    fn new(cp: &super::CPlan, form: bool) -> Self {
        let state = marked_state(&cp.content, &cp.scan.ops);
        let known = cp.scan.ops.iter().filter(|o| o.name == b"BDC").filter_map(|o| content::marked_parts(&cp.content, o).1.as_deref().and_then(content::props_mcid)).max().unwrap_or(-1);
        Marking { stm: if form { cp.xobject } else { None }, state, used: HashSet::new(), next: known + 1, inserts: Vec::new() }
    }

    /// Wraps operator `op` in marked content: `tag` with a new id (returned),
    /// or an artifact. Nothing when it is done already or in an artifact.
    fn wrap(&mut self, cp: &super::CPlan, op: usize, tag: &str, artifact: bool) -> Option<Id> {
        if self.state.get(op).is_none_or(|s| s.1) || !self.used.insert(op) {
            return None;
        }
        let (start, end) = (cp.scan.ops[op].start, cp.scan.ops[op].end);
        self.inserts.push((end, "EMC".into()));
        if artifact {
            self.inserts.push((start, "/Artifact BMC".into()));
            return None;
        }
        let id = self.next;
        self.next += 1;
        self.inserts.push((start, format!("/{tag} <</MCID {id}>> BDC")));
        Some((self.stm, id))
    }
}

/// `content` with `inserts` put in (at byte offsets, in the order given at the same offset).
fn insert_all(content: &[u8], mut inserts: Vec<(usize, String)>) -> Vec<u8> {
    let mut order: Vec<usize> = (0..inserts.len()).collect();
    order.sort_by_key(|i| inserts[*i].0);
    let mut out = Vec::with_capacity(content.len() + inserts.len() * 24);
    let mut pos = 0;
    for i in order {
        let (at, text) = std::mem::take(&mut inserts[i]);
        let at = at.min(content.len());
        out.extend_from_slice(&content[pos.min(at)..at]);
        pos = pos.max(at);
        out.push(b' ');
        out.extend_from_slice(text.as_bytes());
        out.push(b' ');
    }
    out.extend_from_slice(&content[pos..]);
    out
}

/// List markers.
fn is_label(t: &str) -> bool {
    let t = t.trim();
    if matches!(t, "•" | "◦" | "▪" | "▫" | "■" | "□" | "●" | "○" | "‣" | "⁃" | "–" | "-" | "*" | "·" | "✓" | "✔" | "➢" | "►" | "") {
        return !t.is_empty();
    }
    let core = t.trim_end_matches(['.', ')']);
    core.len() < t.len() && !core.is_empty() && core.len() <= 4 && (core.chars().all(|c| c.is_ascii_digit()) || (core.chars().count() == 1 && core.chars().all(|c| c.is_ascii_alphabetic())) || core.chars().all(|c| "ivxlcIVXLC".contains(c)))
}

/// A paragraph that starts with a list marker: the marker's length in chars.
fn starts_with_label(t: &str) -> bool {
    let t = t.trim_start();
    let first = t.split_whitespace().next().unwrap_or("");
    first.len() < t.len() && is_label(first)
}

/// Page numbers ("12", "Page 3", "3 of 10", "- 4 -").
fn is_page_number(t: &str) -> bool {
    let t = t.trim().trim_matches(['-', '–', '—', ' ']).to_lowercase();
    let t = t.strip_prefix("page").map(str::trim).unwrap_or(&t);
    let parts: Vec<&str> = t.split(|c: char| c == '/' || c.is_whitespace()).filter(|p| !p.is_empty() && *p != "of").collect();
    !parts.is_empty() && parts.len() <= 2 && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit()) || p.chars().all(|c| "ivxlcdm".contains(c)))
}

/// Text in the page margins without its digits, for spotting running headers and footers.
fn running_key(t: &str) -> String {
    t.chars().filter(|c| !c.is_ascii_digit() && !c.is_whitespace()).collect::<String>().to_lowercase()
}

/// A page's analysis, paragraphs, tables and the paragraphs in its margins.
type PageFacts = (Analysis, Vec<ParaFacts>, Vec<tables::TableInfo>, Vec<usize>);

struct ParaFacts {
    runs: Vec<usize>,
    size: i32,
    bold: bool,
    lines: usize,
    text: String,
    rect: [f32; 4],
}

/// Tags an untagged PDF (paragraphs, headings, lists, tables, captions,
/// pictures and links; page headers and footers, page numbers, drawings and
/// tiny pictures become artifacts) and sets its language when `language`
/// is given. Text inside form XObjects is left as it is.
pub fn auto_tag(input: &Path, password: Option<&str>, language: Option<&str>, output: &Path, pdfium_path: Option<&Path>) -> anyhow::Result<AutoTagReport> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let pdoc = pdfium.load_pdf_from_file(input, password).map_err(|e| anyhow!("could not open {}: {e}", input.display()))?;
    let prev = load_lopdf(&bytes, password)?;
    if tags::is_tagged(&prev) {
        bail!("the document is already tagged");
    }
    let mut s = Session::new(&pdoc, prev.clone())?;
    let pages = s.page_ids.len().min(pdoc.pages().len() as usize);
    let mut report = AutoTagReport::default();

    // The pages' paragraphs and tables, and the body text size.
    let mut analyses: Vec<PageFacts> = Vec::new();
    let mut chars_by_size: HashMap<i32, usize> = HashMap::new();
    let mut margins: HashMap<String, HashSet<usize>> = HashMap::new();
    for p in 0..pages {
        let ppage = pdoc.pages().get(p as PdfPageIndex)?;
        let a = analyse(&ppage)?;
        let pt = a.page_text();
        let tabs = tables::find_tables(&pdoc, &ppage, p, &a, &pt);
        let run_of_item: Vec<usize> = (0..a.runs.len()).filter(|r| !a.texts[*r].trim().is_empty()).collect();
        let (pw, ph) = (a.tf.width().max(1.0) as f64, a.tf.height().max(1.0) as f64);
        let facts: Vec<ParaFacts> = a
            .paras
            .iter()
            .map(|para| {
                let runs: Vec<usize> = para.lines.iter().flat_map(|l| a.lines[*l].runs.iter().copied()).collect();
                let size = runs.iter().map(|r| (a.geoms[*r].size * 2.0).round() as i32).max().unwrap_or(0);
                let bold = runs.iter().filter(|r| !a.texts[**r].trim().is_empty()).all(|r| {
                    let o = &a.po.objs[a.runs[*r][0]];
                    o.bold_flag || o.fill_stroke
                });
                let rect = [(para.left / pw) as f32, (para.top / ph) as f32, ((para.right - para.left) / pw) as f32, ((para.bottom - para.top) / ph) as f32];
                ParaFacts { runs, size, bold, lines: para.lines.len(), text: para.text.trim().to_string(), rect }
            })
            .collect();
        for f in &facts {
            *chars_by_size.entry(f.size).or_default() += f.text.chars().filter(|c| !c.is_whitespace()).count();
            if f.lines == 1 && (f.rect[1] < 0.1 || f.rect[1] + f.rect[3] > 0.9) {
                margins.entry(running_key(&f.text)).or_default().insert(p);
            }
        }
        analyses.push((a, facts, tabs, run_of_item));
    }
    let body = chars_by_size.iter().max_by_key(|(size, n)| (**n, -**size)).map(|(s, _)| *s).unwrap_or(20);
    let looks_heading = |f: &ParaFacts| f.lines <= 3 && f.text.chars().count() <= 200 && f.text.chars().any(char::is_alphabetic);
    let mut heading_sizes: Vec<i32> = analyses.iter().flat_map(|x| x.1.iter()).filter(|f| looks_heading(f) && f.size as f32 >= body as f32 * 1.15).map(|f| f.size).collect();
    heading_sizes.sort_unstable_by(|a, b| b.cmp(a));
    heading_sizes.dedup();
    heading_sizes.truncate(5);
    let running = |text: &str| pages >= 2 && margins.get(&running_key(text)).is_some_and(|ps| ps.len() >= 2 && ps.len() * 2 >= pages && !running_key(text).is_empty());

    let mut page_tags: Vec<PageTags> = Vec::new();
    let mut done_forms: HashSet<ObjectId> = HashSet::new();
    for (p, (a, facts, tabs, run_of_item)) in analyses.iter().enumerate() {
        let mut plan = PagePlan { page: p, page_id: s.page_ids[p], containers: Vec::new() };
        let c = s.container(&mut plan, &a.po, &[])?;
        // Forms on the page that hold text are tagged inside (each once).
        let mut form_cont: HashMap<usize, usize> = HashMap::new();
        // Each form's XObject, to tell its later showings.
        let mut form_x: HashMap<usize, Option<ObjectId>> = HashMap::new();
        for f in a.po.containers.iter().find(|ci| ci.path.is_empty()).map(|ci| ci.forms.clone()).unwrap_or_default() {
            let has_text = a.runs.iter().enumerate().any(|(r, g)| a.po.objs[g[0]].path.len() == 2 && a.po.objs[g[0]].path[0] == f && !a.texts[r].trim().is_empty());
            if !has_text {
                continue;
            }
            if let Ok(ci) = s.container(&mut plan, &a.po, &[f]) {
                form_x.insert(f, plan.containers[ci].xobject);
                if plan.containers[ci].scan_error.is_none() && plan.containers[ci].xobject.is_some_and(|x| done_forms.insert(x)) {
                    form_cont.insert(f, ci);
                }
            }
        }
        let conts = &plan.containers;
        let mut markings: HashMap<usize, Marking> = std::iter::once(c).chain(form_cont.values().copied()).map(|ci| (ci, Marking::new(&conts[ci], ci != c))).collect();
        // The operator that marks a piece of text: its own text-showing one,
        // or, where the text cannot be marked inside its form, the Do that
        // shows the form, which then goes whole into the tag: forms inside
        // forms (in the outer form, rewritten anyway) and forms whose
        // content is tagged inside already (shown earlier). Those are
        // repeats of tagged content, so artifacts (the bool).
        let forms_in = |holder: &[usize]| a.po.containers.iter().find(|x| x.path.as_slice() == holder).map(|x| x.forms.clone()).unwrap_or_default();
        let (top_forms, mut inner_forms) = (forms_in(&[]), HashMap::new());
        for f in form_cont.keys() {
            inner_forms.insert(*f, forms_in(&[*f]));
        }
        let target = |path: &[usize]| -> Option<(usize, usize, bool)> {
            let (ci, forms, form) = match path {
                [k] => {
                    let si = conts[c].show_of(*k)?;
                    return Some((c, conts[c].scan.shows[si].op, false));
                }
                [f, k] if form_cont.contains_key(f) => {
                    let ci = form_cont[f];
                    let si = conts[ci].show_of(*k)?;
                    return Some((ci, conts[ci].scan.shows[si].op, false));
                }
                [f, g, ..] if form_cont.contains_key(f) => (form_cont[f], &inner_forms[f], *g),
                [f, ..] => (c, &top_forms, *f),
                [] => return None,
            };
            let rank = forms.iter().position(|x| *x == form)?;
            let op = *conts[ci].scan.form_dos.get(rank)?;
            let repeat = ci == c && form_x.get(&form).copied().flatten().is_some_and(|x| done_forms.contains(&x));
            Some((ci, op, repeat))
        };
        // Marks the text of `runs` with `tag`: the ids given (none for artifacts).
        let mut mark = |runs: &[usize], tag: &str, artifact: bool| -> Vec<Id> {
            let mut ids = Vec::new();
            for r in runs {
                if a.texts[*r].trim().is_empty() {
                    continue;
                }
                for g in &a.runs[*r] {
                    let Some((ci, op, repeat)) = target(&a.po.objs[*g].path) else { continue };
                    let Some(m) = markings.get_mut(&ci) else { continue };
                    if let Some(id) = m.wrap(&conts[ci], op, tag, artifact || repeat) {
                        ids.push(id);
                    }
                }
            }
            ids
        };
        // Tables: their paragraphs go in their cells.
        let mut para_of_run = vec![usize::MAX; a.runs.len()];
        for (i, f) in facts.iter().enumerate() {
            for r in &f.runs {
                para_of_run[*r] = i;
            }
        }
        let mut table_of_para: HashMap<usize, usize> = HashMap::new();
        for (t, tab) in tabs.iter().enumerate() {
            for cell in &tab.cells {
                for item in &cell.items {
                    if let Some(&r) = run_of_item.get(*item) {
                        if para_of_run[r] != usize::MAX {
                            table_of_para.entry(para_of_run[r]).or_insert(t);
                        }
                    }
                }
            }
        }
        let mut tags_here: Vec<NewTag> = Vec::new();
        let mut tops: Vec<f32> = Vec::new();
        let mut done_tables: HashSet<usize> = HashSet::new();
        // A chart drawn with lines and boxes: its short labels (axis values,
        // legends) lying among the shapes are one figure.
        let (pw, ph) = (a.tf.width().max(1.0) as f64, a.tf.height().max(1.0) as f64);
        let frac = |r: (f64, f64, f64, f64)| [(r.0 / pw) as f32, (r.1 / ph) as f32, ((r.2 - r.0) / pw) as f32, ((r.3 - r.1) / ph) as f32];
        let shapes: Vec<[f32; 4]> = a.po.shapes.iter().map(|sh| frac(disp_rect(&a.tf, sh.rect))).collect();
        let small: Vec<usize> = (0..facts.len())
            .filter(|i| !table_of_para.contains_key(i) && facts[*i].lines == 1 && facts[*i].text.chars().count() <= 6 && !is_label(&facts[*i].text) && facts[*i].rect[1] > 0.08 && facts[*i].rect[1] + facts[*i].rect[3] < 0.92)
            .collect();
        let short: Vec<usize> = small
            .iter()
            .copied()
            .filter(|i| {
                let r = facts[*i].rect;
                shapes.iter().any(|b| r[0] < b[0] + b[2] + 0.03 && b[0] < r[0] + r[2] + 0.03 && r[1] < b[1] + b[3] + 0.03 && b[1] < r[1] + r[3] + 0.03)
            })
            .collect();
        let mut chart: Option<(HashSet<usize>, [f32; 4])> = None;
        if short.len() >= 4 {
            // Grown by what touches it: the drawing's shapes and the labels along its edges.
            let touches = |b: &[f32; 4], u: &[f32; 4]| b[0] < u[0] + u[2] + 0.02 && u[0] < b[0] + b[2] + 0.02 && b[1] < u[1] + u[3] + 0.02 && u[1] < b[1] + b[3] + 0.02;
            let mut members: HashSet<usize> = short.iter().copied().collect();
            let mut u = short.iter().map(|i| facts[*i].rect).reduce(union).expect("labels");
            let mut used_shapes = 0;
            for _ in 0..4 {
                let grown_by: Vec<[f32; 4]> = shapes.iter().filter(|b| touches(b, &u) && b[2] < 0.9 && b[3] < 0.9).copied().collect();
                used_shapes = grown_by.len();
                u = grown_by.into_iter().fold(u, union);
                for i in &small {
                    if touches(&facts[*i].rect, &u) && members.insert(*i) {
                        u = union(u, facts[*i].rect);
                    }
                }
            }
            if used_shapes >= 3 {
                chart = Some((members, u));
            }
        }
        let mut chart_done = false;
        let mut list: Vec<(Vec<Id>, Vec<Id>, [f32; 4])> = Vec::new();
        let mut label: Option<(Vec<usize>, [f32; 4])> = None;
        let flush_list = |list: &mut Vec<(Vec<Id>, Vec<Id>, [f32; 4])>, tags_here: &mut Vec<NewTag>, tops: &mut Vec<f32>, report: &mut AutoTagReport| {
            if !list.is_empty() {
                tops.push(list[0].2[1]);
                tags_here.push(NewTag::List(std::mem::take(list)));
                report.lists += 1;
            }
        };
        for (i, f) in facts.iter().enumerate() {
            if let Some(&t) = table_of_para.get(&i) {
                if !done_tables.insert(t) {
                    continue;
                }
                flush_list(&mut list, &mut tags_here, &mut tops, &mut report);
                let tab = &tabs[t];
                let mut rows: Vec<Vec<Cell>> = vec![Vec::new(); tab.rows.max(1)];
                let header = tab.rows > 1
                    && tab.cells.iter().filter(|c| c.row == 0 && !c.items.is_empty()).all(|c| c.items.iter().filter_map(|it| run_of_item.get(*it)).all(|r| {
                        let o = &a.po.objs[a.runs[*r][0]];
                        o.bold_flag || o.fill_stroke
                    }));
                for cell in &tab.cells {
                    let runs: Vec<usize> = cell.items.iter().filter_map(|it| run_of_item.get(*it).copied()).collect();
                    let role = if header && cell.row == 0 { "TH" } else { "TD" };
                    let ids = mark(&runs, role, false);
                    if let Some(row) = rows.get_mut(cell.row) {
                        row.push((role.to_string(), ids, [cell.x, cell.y, cell.w, cell.h]));
                    }
                }
                // Text of the table's paragraphs outside its cells.
                for (j, g) in facts.iter().enumerate() {
                    if table_of_para.get(&j) == Some(&t) {
                        let rest: Vec<usize> = g.runs.clone();
                        let ids = mark(&rest, "P", false);
                        if !ids.is_empty() {
                            if let Some(row) = rows.last_mut() {
                                row.push(("TD".into(), ids, g.rect));
                            }
                        }
                    }
                }
                tops.push(tab.y);
                tags_here.push(NewTag::Table(rows));
                report.tables += 1;
                continue;
            }
            if let Some((labels, rect)) = chart.as_ref().filter(|c| c.0.contains(&i)) {
                if !std::mem::replace(&mut chart_done, true) {
                    flush_list(&mut list, &mut tags_here, &mut tops, &mut report);
                    let mut runs: Vec<usize> = labels.iter().flat_map(|j| facts[*j].runs.iter().copied()).collect();
                    runs.sort_unstable();
                    let ids = mark(&runs, "Figure", false);
                    tops.push(rect[1]);
                    tags_here.push(NewTag::Leaf("Figure".into(), ids, *rect));
                    report.figures += 1;
                }
                continue;
            }
            let margin = f.rect[1] < 0.1 || f.rect[1] + f.rect[3] > 0.9;
            if margin && f.lines <= 2 && (is_page_number(&f.text) || running(&f.text)) {
                mark(&f.runs, "Artifact", true);
                report.artifacts += 1;
                continue;
            }
            // A marker on its own: the label of the next paragraph.
            if is_label(&f.text) {
                if let Some((runs, r)) = label.take() {
                    flush_list(&mut list, &mut tags_here, &mut tops, &mut report);
                    let ids = mark(&runs, "P", false);
                    tops.push(r[1]);
                    tags_here.push(NewTag::Leaf("P".into(), ids, r));
                }
                label = Some((f.runs.clone(), f.rect));
                continue;
            }
            let caption = {
                let w = f.text.split_whitespace().next().unwrap_or("").to_lowercase();
                matches!(w.as_str(), "figure" | "fig." | "table" | "chart" | "image" | "abbildung" | "tabelle" | "tableau") && f.lines <= 3
            };
            let level = if !looks_heading(f) || caption {
                None
            } else if let Some(k) = heading_sizes.iter().position(|s| *s == f.size) {
                Some(k + 1)
            } else if f.bold && f.lines == 1 && f.size >= body && f.text.chars().count() <= 100 && !f.text.ends_with(['.', ',', ';', ':']) {
                Some((heading_sizes.len() + 1).min(6))
            } else {
                None
            };
            // The marker before it: a list item's label, or part of a numbered heading.
            let mut lead: Vec<usize> = Vec::new();
            let mut rect = f.rect;
            if let Some((runs, r)) = label.take() {
                let near = (r[1] < f.rect[1] + f.rect[3]) && (f.rect[1] < r[1] + r[3] + 0.02);
                if near && level.is_none() && !caption {
                    let lbl = mark(&runs, "Lbl", false);
                    let body_ids = mark(&f.runs, "LBody", false);
                    list.push((lbl, body_ids, union(r, f.rect)));
                    continue;
                }
                if near {
                    lead = runs;
                    rect = union(r, f.rect);
                } else {
                    flush_list(&mut list, &mut tags_here, &mut tops, &mut report);
                    let ids = mark(&runs, "P", false);
                    tops.push(r[1]);
                    tags_here.push(NewTag::Leaf("P".into(), ids, r));
                }
            }
            // Numbered or bulleted paragraphs that are not headings: list items.
            if level.is_none() && !caption && starts_with_label(&f.text) {
                let ids = mark(&f.runs, "LBody", false);
                list.push((Vec::new(), ids, f.rect));
                continue;
            }
            flush_list(&mut list, &mut tags_here, &mut tops, &mut report);
            let role = match level {
                Some(l) => format!("H{l}"),
                None if caption => "Caption".into(),
                None => "P".into(),
            };
            let mut ids = mark(&lead, &role, false);
            ids.extend(mark(&f.runs, &role, false));
            if ids.is_empty() {
                continue;
            }
            if level.is_some() {
                report.headings += 1;
            } else {
                report.paragraphs += 1;
            }
            tops.push(rect[1]);
            tags_here.push(NewTag::Leaf(role, ids, rect));
        }
        if let Some((runs, r)) = label.take() {
            flush_list(&mut list, &mut tags_here, &mut tops, &mut report);
            let ids = mark(&runs, "P", false);
            tops.push(r[1]);
            tags_here.push(NewTag::Leaf("P".into(), ids, r));
        }
        flush_list(&mut list, &mut tags_here, &mut tops, &mut report);
        // Pictures: in the reading order by where they are; tiny ones are decoration.
        if let Some(ci) = a.po.containers.iter().find(|ci| ci.path.is_empty()) {
            let cp = &conts[c];
            for (k, idx) in ci.images.iter().enumerate() {
                let Some(&op) = cp.scan.image_ops.get(k) else { break };
                let Some(img) = a.po.images.iter().find(|i| i.path.as_slice() == [*idx]) else { continue };
                let r = disp_rect(&a.tf, img.rect);
                let rect = [(r.0 / pw) as f32, (r.1 / ph) as f32, ((r.2 - r.0) / pw) as f32, ((r.3 - r.1) / ph) as f32];
                let tiny = rect[2] < 0.02 || rect[3] < 0.02;
                let Some(m) = markings.get_mut(&c) else { break };
                if m.state.get(op).is_some_and(|s| s.0.is_some()) {
                    continue;
                }
                let Some(id) = m.wrap(cp, op, "Figure", tiny) else {
                    if tiny {
                        report.artifacts += 1;
                    }
                    continue;
                };
                let at = tops.iter().position(|t| *t > rect[1]).unwrap_or(tops.len());
                tops.insert(at, rect[1]);
                tags_here.insert(at, NewTag::Leaf("Figure".into(), vec![id], rect));
                report.figures += 1;
            }
        }
        // Drawings (lines, boxes, backgrounds) are artifacts.
        for (ci, m) in markings.iter_mut() {
            let cp = &conts[*ci];
            let op_at: HashMap<usize, usize> = cp.scan.ops.iter().enumerate().map(|(i, o)| (o.start, i)).collect();
            for paint in content::scan_paths(&cp.scan.ops, cp.matrix) {
                let Some(first) = paint.subpaths.first() else { continue };
                let marked = op_at.get(&paint.paint.0).and_then(|i| m.state.get(*i)).is_none_or(|s| s.0.is_some() || s.1);
                if paint.clip || marked {
                    continue;
                }
                m.inserts.push((first.0, "/Artifact BMC".into()));
                m.inserts.push((paint.paint.1, "EMC".into()));
            }
        }
        // Text under no tag and no artifact.
        report.skipped += a
            .runs
            .iter()
            .enumerate()
            .filter(|(r, gs)| {
                !a.texts[*r].trim().is_empty()
                    && !gs.iter().any(|g| target(&a.po.objs[*g].path).is_some_and(|(ci, op, _)| markings.get(&ci).is_some_and(|m| m.used.contains(&op) || m.state.get(op).is_some_and(|st| st.0.is_some() || st.1))))
            })
            .count();
        // The page's content is rewritten when the plan is finished; forms in place.
        let mut form_streams = Vec::new();
        for (ci, m) in markings {
            if m.inserts.is_empty() {
                continue;
            }
            if ci == c {
                plan.containers[c].splices.extend(m.inserts.into_iter().map(|(at, t)| (at, at, Out::Parts(vec![Part::Raw(t)]))));
                continue;
            }
            let cp = &plan.containers[ci];
            let Some(x) = cp.xobject else { continue };
            let bytes = insert_all(&cp.content, m.inserts);
            let mut dict = s.doc.get_object(x)?.as_stream()?.dict.clone();
            dict.remove(b"Filter");
            dict.remove(b"DecodeParms");
            dict.remove(b"Length");
            let mut stream = Stream::new(dict, bytes);
            let _ = stream.compress();
            s.doc.objects.insert(x, Object::Stream(stream));
            form_streams.push(x);
        }
        // Link annotations, with their boxes.
        let page_id = s.page_ids[p];
        let links: Vec<([f32; 4], usize)> = s
            .doc
            .get_dictionary(page_id)
            .ok()
            .and_then(|d| d.get(b"Annots").ok())
            .map(|o| as_list(&s.doc, o))
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter_map(|(i, o)| {
                let d = s.doc.get_dictionary(o.as_reference().ok()?).ok()?;
                (d.get(b"Subtype").ok()?.as_name().ok()? == b"Link").then_some(())?;
                let r: Vec<f64> = d.get(b"Rect").ok()?.as_array().ok()?.iter().filter_map(|v| v.as_float().ok().map(f64::from).or_else(|| v.as_i64().ok().map(|i| i as f64))).collect();
                let [x0, y0, x1, y1] = r[..] else { return None };
                let q = disp_rect(&a.tf, [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]);
                Some(([(q.0 / pw) as f32, (q.1 / ph) as f32, ((q.2 - q.0) / pw) as f32, ((q.3 - q.1) / ph) as f32], i))
            })
            .collect();
        s.plans.push(plan);
        page_tags.push((p, tags_here, links, form_streams));
    }
    let (mut doc, _) = s.finish()?;
    report.links = build_tree(&mut doc, &page_tags)?;
    if let Some(l) = language.map(str::trim).filter(|l| !l.is_empty()) {
        doc.catalog_mut()?.set("Lang", text_string(l));
    }
    if !info_title(&doc).is_empty() {
        set_display_title(&mut doc)?;
    }
    conform::touch(&mut doc);
    save_incremental(bytes, prev, doc, output)?;
    drop(pdoc);
    pdfium.load_pdf_from_file(output, password).map_err(|e| anyhow!("the tagged PDF could not be read back ({e})"))?;
    Ok(report)
}

/// Writes the structure tree for the tags made: a Document element holding
/// each page's tags in order, the parent tree, links as Link elements in
/// the tag they lie over. Returns the number of links tagged.
fn build_tree(doc: &mut lopdf::Document, page_tags: &[PageTags]) -> anyhow::Result<usize> {
    let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let root = doc.new_object_id();
    let top = doc.new_object_id();
    let mut top_kids = Vec::new();
    let mut nums: Vec<(i64, Object)> = Vec::new();
    let mut key = 0i64;
    let mut links_done = 0;
    let elem = |doc: &mut lopdf::Document, id: ObjectId, role: &str, parent: ObjectId, page: ObjectId, k: Vec<Object>| {
        let mut d = Dictionary::new();
        d.set("Type", Object::Name(b"StructElem".to_vec()));
        d.set("S", Object::Name(role.as_bytes().to_vec()));
        d.set("P", parent);
        d.set("Pg", page);
        d.set("K", Object::Array(k));
        doc.objects.insert(id, Object::Dictionary(d));
    };
    for (p, tags_here, links, forms) in page_tags {
        let page = page_ids[*p];
        // Elements by marked-content id, for the page's content and each form's.
        let mut by_mcid: HashMap<Option<ObjectId>, Vec<Object>> = HashMap::new();
        let record = |by_mcid: &mut HashMap<Option<ObjectId>, Vec<Object>>, ids: &[Id], e: ObjectId| {
            for &(stm, m) in ids {
                let a = by_mcid.entry(stm).or_default();
                let m = m as usize;
                if a.len() <= m {
                    a.resize(m + 1, Object::Null);
                }
                a[m] = Object::Reference(e);
            }
        };
        // Leaves with their boxes, for placing links.
        let mut leaves: Vec<(ObjectId, [f32; 4])> = Vec::new();
        // Ids in the page's content as numbers; in forms as references to the form.
        let ints = |ids: &[Id]| {
            ids.iter()
                .map(|(stm, m)| match stm {
                    None => Object::Integer(*m),
                    Some(x) => {
                        let mut d = Dictionary::new();
                        d.set("Type", Object::Name(b"MCR".to_vec()));
                        d.set("Pg", page);
                        d.set("Stm", *x);
                        d.set("MCID", *m);
                        Object::Dictionary(d)
                    }
                })
                .collect::<Vec<_>>()
        };
        for t in tags_here {
            match t {
                NewTag::Leaf(role, ids, rect) => {
                    let id = doc.new_object_id();
                    elem(doc, id, role, top, page, ints(ids));
                    record(&mut by_mcid, ids, id);
                    leaves.push((id, *rect));
                    top_kids.push(Object::Reference(id));
                }
                NewTag::List(items) => {
                    let l = doc.new_object_id();
                    let mut lk = Vec::new();
                    for (lbl, body, rect) in items {
                        let li = doc.new_object_id();
                        let mut k = Vec::new();
                        if !lbl.is_empty() {
                            let e = doc.new_object_id();
                            elem(doc, e, "Lbl", li, page, ints(lbl));
                            record(&mut by_mcid, lbl, e);
                            k.push(Object::Reference(e));
                        }
                        let e = doc.new_object_id();
                        elem(doc, e, "LBody", li, page, ints(body));
                        record(&mut by_mcid, body, e);
                        leaves.push((e, *rect));
                        k.push(Object::Reference(e));
                        elem(doc, li, "LI", l, page, k);
                        lk.push(Object::Reference(li));
                    }
                    elem(doc, l, "L", top, page, lk);
                    top_kids.push(Object::Reference(l));
                }
                NewTag::Table(rows) => {
                    let t = doc.new_object_id();
                    let mut tk = Vec::new();
                    for row in rows.iter().filter(|r| !r.is_empty()) {
                        let tr = doc.new_object_id();
                        let mut rk = Vec::new();
                        for (role, ids, rect) in row {
                            let e = doc.new_object_id();
                            elem(doc, e, role, tr, page, ints(ids));
                            record(&mut by_mcid, ids, e);
                            leaves.push((e, *rect));
                            rk.push(Object::Reference(e));
                        }
                        elem(doc, tr, "TR", t, page, rk);
                        tk.push(Object::Reference(tr));
                    }
                    elem(doc, t, "Table", top, page, tk);
                    top_kids.push(Object::Reference(t));
                }
            }
        }
        let annots: Vec<Object> = doc.get_dictionary(page).ok().and_then(|d| d.get(b"Annots").ok()).map(|o| as_list(doc, o)).unwrap_or_default();
        let sp = key;
        key += 1;
        for (rect, i) in links {
            let Some(annot) = annots.get(*i).and_then(|o| o.as_reference().ok()) else { continue };
            let overlap = |b: &[f32; 4]| ((rect[0] + rect[2]).min(b[0] + b[2]) - rect[0].max(b[0])).max(0.0) * ((rect[1] + rect[3]).min(b[1] + b[3]) - rect[1].max(b[1])).max(0.0);
            let host = leaves.iter().map(|(id, b)| (*id, overlap(b))).filter(|x| x.1 > 0.0).max_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0);
            let link = doc.new_object_id();
            let mut objr = Dictionary::new();
            objr.set("Type", Object::Name(b"OBJR".to_vec()));
            objr.set("Obj", annot);
            objr.set("Pg", page);
            elem(doc, link, "Link", host.unwrap_or(top), page, vec![Object::Dictionary(objr)]);
            match host {
                Some(h) => {
                    if let Ok(Object::Array(k)) = doc.get_dictionary_mut(h).and_then(|d| d.get_mut(b"K")) {
                        k.push(Object::Reference(link));
                    }
                }
                None => top_kids.push(Object::Reference(link)),
            }
            if let Ok(a) = doc.get_dictionary_mut(annot) {
                a.set("StructParent", key);
                if !a.has(b"Contents") {
                    a.set("Contents", text_string("Link"));
                }
            }
            nums.push((key, Object::Reference(link)));
            key += 1;
            links_done += 1;
        }
        let pd = doc.get_dictionary_mut(page)?;
        pd.set("StructParents", sp);
        if !annots.is_empty() {
            pd.set("Tabs", Object::Name(b"S".to_vec()));
        }
        nums.push((sp, Object::Array(by_mcid.remove(&None).unwrap_or_default())));
        for x in forms {
            let Some(arr) = by_mcid.remove(&Some(*x)) else { continue };
            if let Ok(st) = doc.get_object_mut(*x).and_then(|o| o.as_stream_mut()) {
                st.dict.set("StructParents", key);
                nums.push((key, Object::Array(arr)));
                key += 1;
            }
        }
    }
    let mut d = Dictionary::new();
    d.set("Type", Object::Name(b"StructElem".to_vec()));
    d.set("S", Object::Name(b"Document".to_vec()));
    d.set("P", root);
    d.set("K", Object::Array(top_kids));
    doc.objects.insert(top, Object::Dictionary(d));
    let mut tree = Dictionary::new();
    nums.sort_by_key(|n| n.0);
    tree.set("Nums", Object::Array(nums.into_iter().flat_map(|(k, v)| [Object::Integer(k), v]).collect()));
    let tree = doc.add_object(tree);
    let mut r = Dictionary::new();
    r.set("Type", Object::Name(b"StructTreeRoot".to_vec()));
    r.set("K", top);
    r.set("ParentTree", tree);
    r.set("ParentTreeNextKey", key);
    doc.objects.insert(root, Object::Dictionary(r));
    let cat = doc.catalog_mut()?;
    cat.set("StructTreeRoot", root);
    let mut mark = Dictionary::new();
    mark.set("Marked", true);
    cat.set("MarkInfo", mark);
    Ok(links_done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_and_page_numbers() {
        for l in ["•", "1.", "12)", "a)", "iv.", "–"] {
            assert!(is_label(l), "{l}");
        }
        for l in ["Hello", "2024", "a", "1.5", ""] {
            assert!(!is_label(l), "{l}");
        }
        assert!(starts_with_label("• Revenue grew"));
        assert!(starts_with_label("2. Second point"));
        assert!(!starts_with_label("2024 was a good year"));
        for t in ["12", "Page 3", "3 of 10", "- 4 -", "iv", "Page 2/7"] {
            assert!(is_page_number(t), "{t}");
        }
        for t in ["Chapter 3", "Total 12", "Page one"] {
            assert!(!is_page_number(t), "{t}");
        }
        assert_eq!(running_key("Report – page 12"), running_key("Report – page 3"));
    }
}
