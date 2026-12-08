//! Comments (review annotations): sticky notes, highlights, underlines,
//! strike-outs and squiggles, with replies and review states. They are
//! listed, added, answered, marked, recoloured and removed, and the whole
//! document's comments can be summarised as text.

use std::path::Path;

use anyhow::{anyhow, bail, Context};
use lopdf::{dictionary, Dictionary, Object, ObjectId, Stream};

use super::annots::{decode_text, text_string};
use super::content::fmt;
use super::fonts::{deref, obj_num};
use super::links::{annots_array, edit_annots, push_annot, rect, Geometry};

/// What a comment is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentKind {
    /// A sticky note.
    Note,
    Highlight,
    Underline,
    StrikeOut,
    Squiggly,
    /// A text box drawn on the page.
    FreeText,
    /// A box, ellipse, line, polygon or freehand drawing.
    Drawing,
    /// A rubber stamp.
    Stamp,
    /// Another kind of markup (sound, file attachment, caret…).
    Other,
}

/// Markup laid over text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkupKind {
    Highlight,
    Underline,
    StrikeOut,
    Squiggly,
}

/// A review state set on a comment (the "Review" state model).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewState {
    None,
    Accepted,
    Rejected,
    Cancelled,
    Completed,
}

impl ReviewState {
    fn name(self) -> &'static str {
        match self {
            ReviewState::None => "None",
            ReviewState::Accepted => "Accepted",
            ReviewState::Rejected => "Rejected",
            ReviewState::Cancelled => "Cancelled",
            ReviewState::Completed => "Completed",
        }
    }

    fn parse(b: &[u8]) -> ReviewState {
        match b {
            b"Accepted" => ReviewState::Accepted,
            b"Rejected" => ReviewState::Rejected,
            b"Cancelled" => ReviewState::Cancelled,
            b"Completed" => ReviewState::Completed,
            _ => ReviewState::None,
        }
    }
}

/// A comment on a page.
#[derive(Clone, Debug)]
pub struct CommentItem {
    pub page: usize,
    /// Index in the page's annotations.
    pub annot: usize,
    pub kind: CommentKind,
    pub author: String,
    pub text: String,
    /// When it was last changed (`YYYY-MM-DD HH:MM`), if it says.
    pub modified: String,
    /// Box as fractions of the displayed page (0..1, origin top-left).
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub color: Option<[u8; 3]>,
    /// The comment this one answers (its index in the page's annotations).
    pub reply_to: Option<usize>,
    /// The latest review state set on it, and by whom.
    pub state: Option<(ReviewState, String)>,
}

/// A change to the comments of a page. Boxes and points are fractions of
/// the displayed page (origin top-left).
#[derive(Clone, Debug)]
pub enum CommentChange {
    /// A sticky note with its top-left corner at (x, y).
    Note { x: f32, y: f32, text: String, author: String, color: [u8; 3] },
    /// Markup over text: one box per line.
    Markup { kind: MarkupKind, boxes: Vec<[f32; 4]>, text: String, author: String, color: [u8; 3] },
    /// An answer to comment `annot`.
    Reply { annot: usize, text: String, author: String },
    /// New text for comment `annot`.
    Text { annot: usize, text: String },
    /// Sets a review state on comment `annot`.
    State { annot: usize, state: ReviewState, author: String },
    /// Recolours comment `annot` (notes and markup over text).
    Color { annot: usize, color: [u8; 3] },
    /// Removes comment `annot` with its answers, states and pop-up.
    Delete { annot: usize },
}

fn kind_of(subtype: &[u8]) -> Option<CommentKind> {
    Some(match subtype {
        b"Text" => CommentKind::Note,
        b"Highlight" => CommentKind::Highlight,
        b"Underline" => CommentKind::Underline,
        b"StrikeOut" => CommentKind::StrikeOut,
        b"Squiggly" => CommentKind::Squiggly,
        b"FreeText" => CommentKind::FreeText,
        b"Square" | b"Circle" | b"Line" | b"Polygon" | b"PolyLine" | b"Ink" => CommentKind::Drawing,
        b"Stamp" => CommentKind::Stamp,
        b"Caret" | b"FileAttachment" | b"Sound" => CommentKind::Other,
        _ => return None,
    })
}

fn text_of(doc: &lopdf::Document, d: &Dictionary, key: &[u8]) -> Option<String> {
    match deref(doc, d.get(key).ok()?) {
        Object::String(b, _) => Some(decode_text(b)),
        _ => None,
    }
}

/// "D:20261207101500Z" → "2026-12-07 10:15".
fn pdf_date(s: &str) -> String {
    let d: String = s.trim_start_matches("D:").chars().take_while(|c| c.is_ascii_digit()).collect();
    match d.len() {
        n if n >= 12 => format!("{}-{}-{} {}:{}", &d[0..4], &d[4..6], &d[6..8], &d[8..10], &d[10..12]),
        n if n >= 8 => format!("{}-{}-{}", &d[0..4], &d[4..6], &d[6..8]),
        _ => String::new(),
    }
}

fn color_of(doc: &lopdf::Document, d: &Dictionary) -> Option<[u8; 3]> {
    let a = deref(doc, d.get(b"C").ok()?).as_array().ok()?;
    let v: Vec<f64> = a.iter().filter_map(|o| obj_num(doc, o)).collect();
    let b = |x: f64| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    match v.len() {
        1 => Some([b(v[0]); 3]),
        3 => Some([b(v[0]), b(v[1]), b(v[2])]),
        4 => Some([b((1.0 - v[0]) * (1.0 - v[3])), b((1.0 - v[1]) * (1.0 - v[3])), b((1.0 - v[2]) * (1.0 - v[3]))]),
        _ => None,
    }
}

/// The comments of a page (from 0), or of every page.
pub fn page_comments(input: &Path, password: Option<&str>, page: Option<usize>) -> anyhow::Result<Vec<CommentItem>> {
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let doc = super::load_lopdf(&bytes, password)?;
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    if let Some(p) = page {
        if p >= pages.len() {
            bail!("page {} does not exist", p + 1);
        }
    }
    let mut out = Vec::new();
    for (i, id) in pages.iter().enumerate() {
        if page.is_none_or(|p| p == i) {
            out.extend(comments_of(&doc, i, *id));
        }
    }
    Ok(out)
}

pub(crate) fn comments_of(doc: &lopdf::Document, page: usize, page_id: ObjectId) -> Vec<CommentItem> {
    let Some(annots) = annots_array(doc, page_id) else { return Vec::new() };
    let geo = Geometry::of(doc, page_id);
    let index_of = |o: &Object| -> Option<usize> {
        let id = o.as_reference().ok()?;
        annots.iter().position(|a| a.as_reference().ok() == Some(id))
    };
    let mut out: Vec<CommentItem> = Vec::new();
    let mut states: Vec<(usize, ReviewState, String)> = Vec::new();
    for (i, o) in annots.iter().enumerate() {
        let Ok(d) = deref(doc, o).as_dict() else { continue };
        let Some(kind) = d.get(b"Subtype").ok().and_then(|s| s.as_name().ok()).and_then(kind_of) else { continue };
        let reply_to = d.get(b"IRT").ok().and_then(index_of);
        let author = text_of(doc, d, b"T").unwrap_or_default();
        let modified = text_of(doc, d, b"M").or_else(|| text_of(doc, d, b"CreationDate")).map(|s| pdf_date(&s)).unwrap_or_default();
        // A review state is kept as an answer with /State; it is folded into
        // the comment it is set on.
        if let (Some(parent), Some(state)) = (reply_to, d.get(b"State").ok().and_then(|s| deref(doc, s).as_name().ok().map(<[u8]>::to_vec))) {
            let model = d.get(b"StateModel").ok().and_then(|s| deref(doc, s).as_name().ok()).unwrap_or(b"Review");
            if model == b"Review" {
                states.push((parent, ReviewState::parse(&state), author));
            }
            continue;
        }
        let Some(r) = rect(doc, d) else { continue };
        let (x, y, w, h) = geo.to_display(r);
        let text = text_of(doc, d, b"Contents").unwrap_or_default();
        out.push(CommentItem { page, annot: i, kind, author, text, modified, x, y, w, h, color: color_of(doc, d), reply_to, state: None });
    }
    // The latest state (the last in the page's list) wins.
    for (parent, state, author) in states {
        if let Some(c) = out.iter_mut().find(|c| c.annot == parent) {
            c.state = Some((state, author));
        }
    }
    out
}

/// A summary of the document's comments: page by page, each with its kind,
/// author, date, state, text and answers.
pub fn comment_summary(input: &Path, password: Option<&str>) -> anyhow::Result<String> {
    let all = page_comments(input, password, None)?;
    let mut s = String::new();
    let mut last_page = usize::MAX;
    let name = |k: CommentKind| match k {
        CommentKind::Note => "Note",
        CommentKind::Highlight => "Highlight",
        CommentKind::Underline => "Underline",
        CommentKind::StrikeOut => "Strike-out",
        CommentKind::Squiggly => "Squiggle",
        CommentKind::FreeText => "Text box",
        CommentKind::Drawing => "Drawing",
        CommentKind::Stamp => "Stamp",
        CommentKind::Other => "Comment",
    };
    let who = |c: &CommentItem| {
        let mut w = if c.author.is_empty() { "Unknown".to_string() } else { c.author.clone() };
        if !c.modified.is_empty() {
            w += &format!(", {}", c.modified);
        }
        w
    };
    fn answers(s: &mut String, all: &[CommentItem], c: &CommentItem, depth: usize, who: &dyn Fn(&CommentItem) -> String) {
        for r in all.iter().filter(|r| r.page == c.page && r.reply_to == Some(c.annot)) {
            s.push_str(&format!("{}↳ {}: {}\n", "  ".repeat(depth + 1), who(r), r.text.replace('\n', " ")));
            if depth < 16 {
                answers(s, all, r, depth + 1, who);
            }
        }
    }
    let count = all.iter().filter(|c| c.reply_to.is_none()).count();
    s.push_str(&format!("{count} comment{}\n", if count == 1 { "" } else { "s" }));
    for c in all.iter().filter(|c| c.reply_to.is_none()) {
        if c.page != last_page {
            s.push_str(&format!("\nPage {}\n", c.page + 1));
            last_page = c.page;
        }
        let state = match &c.state {
            Some((st, by)) if *st != ReviewState::None => format!(" [{}{}]", st.name(), if by.is_empty() { String::new() } else { format!(" by {by}") }),
            _ => String::new(),
        };
        s.push_str(&format!("• {} — {}{}\n", name(c.kind), who(c), state));
        if !c.text.trim().is_empty() {
            for l in c.text.lines() {
                s.push_str(&format!("  {l}\n"));
            }
        }
        answers(&mut s, &all, c, 0, &who);
    }
    Ok(s)
}

fn rgb(c: [u8; 3]) -> Vec<Object> {
    c.iter().map(|v| Object::Real(*v as f32 / 255.0)).collect()
}

fn reals(v: &[f64]) -> Vec<Object> {
    v.iter().map(|x| Object::Real(*x as f32)).collect()
}

fn unique_name() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("pdf2word-{t:x}-{}", N.fetch_add(1, Ordering::Relaxed))
}

/// Fields every comment has.
fn base(subtype: &str, r: [f64; 4], page_id: ObjectId, author: &str, text: &str) -> Dictionary {
    let now = super::conform::now().0;
    dictionary! {
        "Type" => "Annot",
        "Subtype" => subtype,
        "Rect" => reals(&r),
        "P" => page_id,
        "F" => 4,
        "T" => text_string(author),
        "Contents" => text_string(text),
        "M" => Object::string_literal(now.clone()),
        "CreationDate" => Object::string_literal(now),
        "NM" => text_string(&unique_name()),
    }
}

fn form(doc: &mut lopdf::Document, bbox: [f64; 4], resources: Dictionary, content: String) -> ObjectId {
    doc.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => reals(&bbox), "Resources" => resources },
        content.into_bytes(),
    ))
}

/// Draws a note's or markup's appearance from its dictionary.
fn draw(doc: &mut lopdf::Document, id: ObjectId) -> anyhow::Result<()> {
    let d = doc.get_dictionary(id)?.clone();
    let subtype = d.get(b"Subtype").and_then(|s| s.as_name()).unwrap_or(b"").to_vec();
    let r = rect(doc, &d).ok_or_else(|| anyhow!("the comment has no box"))?;
    let c = color_of(doc, &d).unwrap_or([255, 210, 0]);
    let col = format!("{} {} {}", fmt(c[0] as f64 / 255.0), fmt(c[1] as f64 / 255.0), fmt(c[2] as f64 / 255.0));
    let (content, resources) = match subtype.as_slice() {
        b"Text" => {
            // A note: a coloured sheet with lines of writing, kept upright.
            let (w, h) = (r[2] - r[0], r[3] - r[1]);
            let mut s = format!("{col} rg 0.25 0.25 0.25 RG 0.8 w 1 1 {} {} re B ", fmt(w - 2.0), fmt(h - 2.0));
            for k in 1..4 {
                let y = h - 2.0 - k as f64 * (h - 4.0) / 4.0;
                s += &format!("4 {y:.2} m {} {y:.2} l S ", fmt(w - 4.0));
            }
            (s, Dictionary::new())
        }
        b"Highlight" | b"Underline" | b"StrikeOut" | b"Squiggly" => {
            let q: Vec<f64> = d.get(b"QuadPoints").ok().map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()).map(|a| a.iter().filter_map(|o| obj_num(doc, o)).collect()).unwrap_or_default();
            let mut s = String::new();
            let mut res = Dictionary::new();
            if subtype == b"Highlight" {
                s += &format!("/H gs {col} rg ");
                res.set("ExtGState", dictionary! { "H" => dictionary! { "Type" => "ExtGState", "BM" => "Multiply" } });
            } else {
                s += &format!("{col} RG ");
            }
            for p in q.as_chunks::<8>().0 {
                // Upper left, upper right, lower left, lower right.
                let (ul, ur, ll, lr) = ((p[0], p[1]), (p[2], p[3]), (p[4], p[5]), (p[6], p[7]));
                let at = |a: (f64, f64), b: (f64, f64), t: f64| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                let height = ((ul.0 - ll.0).powi(2) + (ul.1 - ll.1).powi(2)).sqrt();
                match subtype.as_slice() {
                    b"Highlight" => s += &format!("{} {} m {} {} l {} {} l {} {} l h f ", fmt(ll.0), fmt(ll.1), fmt(lr.0), fmt(lr.1), fmt(ur.0), fmt(ur.1), fmt(ul.0), fmt(ul.1)),
                    b"Underline" | b"StrikeOut" => {
                        let t = if subtype == b"Underline" { 0.1 } else { 0.45 };
                        let (a, b) = (at(ll, ul, t), at(lr, ur, t));
                        s += &format!("{} w {} {} m {} {} l S ", fmt((height * 0.07).max(0.5)), fmt(a.0), fmt(a.1), fmt(b.0), fmt(b.1));
                    }
                    _ => {
                        // A wave along the bottom.
                        let len = ((lr.0 - ll.0).powi(2) + (lr.1 - ll.1).powi(2)).sqrt();
                        let step = (height * 0.18).max(1.5);
                        let n = (len / step).ceil().max(1.0) as usize;
                        s += &format!("{} w ", fmt((height * 0.05).max(0.4)));
                        for k in 0..=n {
                            let base = at(ll, lr, k as f64 / n as f64);
                            let up = if k % 2 == 0 { 0.02 } else { 0.12 };
                            let p = (base.0 + (ul.0 - ll.0) * up, base.1 + (ul.1 - ll.1) * up);
                            s += &format!("{} {} {} ", fmt(p.0), fmt(p.1), if k == 0 { "m" } else { "l" });
                        }
                        s += "S ";
                    }
                }
            }
            (s, res)
        }
        _ => return Ok(()),
    };
    // Notes are drawn in their own box; markup in page space.
    let bbox = if subtype == b"Text" { [0.0, 0.0, r[2] - r[0], r[3] - r[1]] } else { r };
    let ap = form(doc, bbox, resources, content);
    doc.get_dictionary_mut(id)?.set("AP", dictionary! { "N" => ap });
    Ok(())
}

/// An appearance that draws nothing (answers and states are shown only in
/// comment lists, not on the page).
fn invisible(doc: &mut lopdf::Document, id: ObjectId) -> anyhow::Result<()> {
    let ap = form(doc, [0.0, 0.0, 1.0, 1.0], Dictionary::new(), String::new());
    doc.get_dictionary_mut(id)?.set("AP", dictionary! { "N" => ap });
    Ok(())
}

/// Applies a change to the comments of page `page`.
pub(crate) fn apply(doc: &mut lopdf::Document, pages: &[ObjectId], page: usize, change: &CommentChange, pdfa1: bool) -> anyhow::Result<()> {
    let page_id = *pages.get(page).ok_or_else(|| anyhow!("page {} does not exist", page + 1))?;
    let geo = Geometry::of(doc, page_id);
    let comment_at = |doc: &lopdf::Document, annot: usize| -> anyhow::Result<ObjectId> {
        let a = annots_array(doc, page_id).ok_or_else(|| anyhow!("the page has no comments"))?;
        let o = a.get(annot).ok_or_else(|| anyhow!("comment not found"))?;
        let id = o.as_reference().map_err(|_| anyhow!("this comment cannot be changed (it is not an object of its own)"))?;
        let d = doc.get_dictionary(id)?;
        if d.get(b"Subtype").ok().and_then(|s| s.as_name().ok()).and_then(kind_of).is_none() {
            bail!("annotation {annot} is not a comment");
        }
        Ok(id)
    };
    let touch = |doc: &mut lopdf::Document, id: ObjectId| -> anyhow::Result<()> {
        doc.get_dictionary_mut(id)?.set("M", Object::string_literal(super::conform::now().0));
        Ok(())
    };
    match change {
        CommentChange::Note { x, y, text, author, color } => {
            let (px, py) = geo.point_to_user(*x as f64, *y as f64);
            // Notes keep their size and stay upright, so the box hangs from the
            // point whichever way the page is turned.
            let r = [px, py - 20.0, px + 18.0, py];
            let mut d = base("Text", r, page_id, author, text);
            d.set("C", rgb(*color));
            d.set("Name", "Comment");
            d.set("Open", false);
            d.set("F", 4 | 8 | 16);
            let id = doc.add_object(d);
            draw(doc, id)?;
            let popup = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Popup", "Parent" => id, "Open" => false, "F" => 4 | 2,
                "Rect" => reals(&[r[2] + 4.0, r[3] - 120.0, r[2] + 184.0, r[3]]), "P" => page_id,
            });
            doc.get_dictionary_mut(id)?.set("Popup", popup);
            push_annot(doc, page_id, Object::Reference(id))?;
            push_annot(doc, page_id, Object::Reference(popup))?;
        }
        CommentChange::Markup { kind, boxes, text, author, color } => {
            if boxes.is_empty() {
                bail!("choose the text to mark");
            }
            if *kind == MarkupKind::Highlight && pdfa1 {
                bail!("PDF/A-1 files cannot have see-through highlights; underline the text instead");
            }
            let mut quads = Vec::new();
            let mut r = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
            for b in boxes {
                let (x, y, w, h) = (b[0] as f64, b[1] as f64, b[2] as f64, b[3] as f64);
                for (fx, fy) in [(x, y), (x + w, y), (x, y + h), (x + w, y + h)] {
                    let p = geo.point_to_user(fx, fy);
                    quads.extend([p.0, p.1]);
                    r = [r[0].min(p.0), r[1].min(p.1), r[2].max(p.0), r[3].max(p.1)];
                }
            }
            let subtype = match kind {
                MarkupKind::Highlight => "Highlight",
                MarkupKind::Underline => "Underline",
                MarkupKind::StrikeOut => "StrikeOut",
                MarkupKind::Squiggly => "Squiggly",
            };
            let mut d = base(subtype, [r[0] - 1.0, r[1] - 1.0, r[2] + 1.0, r[3] + 1.0], page_id, author, text);
            d.set("C", rgb(*color));
            d.set("QuadPoints", reals(&quads));
            let id = doc.add_object(d);
            draw(doc, id)?;
            push_annot(doc, page_id, Object::Reference(id))?;
        }
        CommentChange::Reply { annot, text, author } => {
            let parent = comment_at(doc, *annot)?;
            let r = rect(doc, doc.get_dictionary(parent)?).unwrap_or([0.0, 0.0, 18.0, 20.0]);
            let mut d = base("Text", r, page_id, author, text);
            d.set("IRT", parent);
            d.set("RT", "R");
            d.set("F", 4 | 8 | 16);
            let id = doc.add_object(d);
            invisible(doc, id)?;
            push_annot(doc, page_id, Object::Reference(id))?;
        }
        CommentChange::Text { annot, text } => {
            let id = comment_at(doc, *annot)?;
            if doc.get_dictionary(id)?.get(b"Subtype").ok().and_then(|s| s.as_name().ok()) == Some(b"FreeText") {
                bail!("a text box's text is changed where it is drawn (as annotation text)");
            }
            doc.get_dictionary_mut(id)?.set("Contents", text_string(text));
            touch(doc, id)?;
        }
        CommentChange::State { annot, state, author } => {
            let parent = comment_at(doc, *annot)?;
            let r = rect(doc, doc.get_dictionary(parent)?).unwrap_or([0.0, 0.0, 18.0, 20.0]);
            let mut d = base("Text", r, page_id, author, &format!("{} set by {}", state.name(), if author.is_empty() { "someone" } else { author }));
            d.set("IRT", parent);
            d.set("State", state.name());
            d.set("StateModel", "Review");
            d.set("F", 4 | 2 | 8 | 16);
            let id = doc.add_object(d);
            invisible(doc, id)?;
            push_annot(doc, page_id, Object::Reference(id))?;
        }
        CommentChange::Color { annot, color } => {
            let id = comment_at(doc, *annot)?;
            let subtype = doc.get_dictionary(id)?.get(b"Subtype").and_then(|s| s.as_name()).unwrap_or(b"").to_vec();
            if !matches!(subtype.as_slice(), b"Text" | b"Highlight" | b"Underline" | b"StrikeOut" | b"Squiggly") {
                bail!("only notes and marked text can be recoloured");
            }
            doc.get_dictionary_mut(id)?.set("C", rgb(*color));
            touch(doc, id)?;
            let reply = doc.get_dictionary(id)?.has(b"IRT");
            if !reply {
                draw(doc, id)?;
            }
        }
        CommentChange::Delete { annot } => {
            let target = comment_at(doc, *annot)?;
            // The comment, its pop-up, and every answer and state below it.
            let a = annots_array(doc, page_id).unwrap_or_default();
            let ids: Vec<Option<ObjectId>> = a.iter().map(|o| o.as_reference().ok()).collect();
            let parent_of = |id: ObjectId, key: &[u8]| doc.get_dictionary(id).ok().and_then(|d| d.get(key).ok()).and_then(|o| o.as_reference().ok());
            let mut gone = vec![target];
            loop {
                let before = gone.len();
                for id in ids.iter().flatten() {
                    if gone.contains(id) {
                        continue;
                    }
                    let p = parent_of(*id, b"IRT").or_else(|| parent_of(*id, b"Parent").filter(|_| {
                        doc.get_dictionary(*id).ok().and_then(|d| d.get(b"Subtype").ok()).and_then(|s| s.as_name().ok()) == Some(b"Popup")
                    }));
                    if p.is_some_and(|p| gone.contains(&p)) {
                        gone.push(*id);
                    }
                }
                if gone.len() == before {
                    break;
                }
            }
            edit_annots(doc, page_id, |a| a.retain(|o| o.as_reference().map_or(true, |id| !gone.contains(&id))))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_read_from_pdf_strings() {
        assert_eq!(pdf_date("D:20261207101530+01'00'"), "2026-12-07 10:15");
        assert_eq!(pdf_date("D:20261207"), "2026-12-07");
        assert_eq!(pdf_date("yesterday"), "");
    }
}
