//! Text that lives in annotations rather than in the page: free-text
//! annotations (typewriter text and callouts) and the values of form fields
//! (text fields, combo and list boxes, check boxes and radio buttons).
//!
//! The value is stored where viewers and form tools read it (/Contents and
//! /RC; /V, /I and /AS) and a new appearance is drawn with an installed font
//! embedded as a subset, so the edit looks the same in every viewer without
//! relying on the viewer to regenerate it. Borders, backgrounds and callout
//! lines of the old appearance are kept.

use std::path::Path;

use anyhow::{anyhow, bail, Context};
use lopdf::content::Content;
use lopdf::{Dictionary, Object, ObjectId, Stream, StringFormat};

use super::fonts::{deref, fallback_pieces, fallback_text, obj_num, pieces_advance, Ctx, Piece};

/// What kind of annotation text is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotKind {
    /// Free-text annotation (a text box or callout drawn over the page).
    FreeText,
    TextField,
    ComboBox,
    ListBox,
    CheckBox,
    RadioButton,
}

/// Text of an annotation or form field on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotItem {
    pub page: usize,
    /// Index of the annotation in the page's annotations (identifies it in
    /// [`super::TextEdit::AnnotationText`]).
    pub annot: usize,
    pub kind: AnnotKind,
    /// Full name of the form field (empty for free text).
    pub name: String,
    /// The text, or the field's value (for check boxes and radio buttons:
    /// the state, "Off" when not selected).
    pub value: String,
    /// Choices of combo and list boxes (shown text).
    pub options: Vec<String>,
    /// For check boxes and radio buttons: the state that selects this widget.
    pub on_state: Option<String>,
    /// Box on the displayed page, as fractions of its size.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub multiline: bool,
    pub read_only: bool,
    pub max_len: Option<usize>,
    pub font: String,
    /// 0 = automatic size.
    pub size: f32,
    pub color: [u8; 3],
}

// Field flags.
const READ_ONLY: i64 = 1;
const MULTILINE: i64 = 1 << 12;
const PASSWORD: i64 = 1 << 13;
const RADIO: i64 = 1 << 15;
const PUSHBUTTON: i64 = 1 << 16;
const COMBO: i64 = 1 << 17;
const EDIT: i64 = 1 << 18;
const COMB: i64 = 1 << 24;

/// Decodes a PDF text string (UTF-16 with a byte order mark, UTF-8 with
/// one, or PDFDocEncoding, read as Latin-1).
pub(crate) fn decode_text(b: &[u8]) -> String {
    if b.len() >= 2 && b[0] == 0xFE && b[1] == 0xFF {
        let u: Vec<u16> = b[2..].chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&u);
    }
    if b.len() >= 2 && b[0] == 0xFF && b[1] == 0xFE {
        let u: Vec<u16> = b[2..].chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&u);
    }
    if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&b[3..]).into_owned();
    }
    b.iter().map(|c| *c as char).collect()
}

/// A PDF text string: plain when ASCII, UTF-16 otherwise.
pub(crate) fn text_string(s: &str) -> Object {
    if s.chars().all(|c| (c as u32) < 0x7F && (c >= ' ' || c == '\n' || c == '\r' || c == '\t')) {
        return Object::String(s.as_bytes().to_vec(), StringFormat::Literal);
    }
    let mut b = vec![0xFE, 0xFF];
    for u in s.encode_utf16() {
        b.extend_from_slice(&u.to_be_bytes());
    }
    Object::String(b, StringFormat::Hexadecimal)
}

fn get_text(doc: &lopdf::Document, d: &Dictionary, key: &[u8]) -> Option<String> {
    match deref(doc, d.get(key).ok()?) {
        Object::String(b, _) => Some(decode_text(b)),
        Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
        Object::Stream(s) => Some(decode_text(&s.decompressed_content().unwrap_or_else(|_| s.content.clone()))),
        _ => None,
    }
}

/// The default appearance string: font resource, size and colour.
#[derive(Clone, Debug, PartialEq)]
struct Da {
    font: Vec<u8>,
    size: f64,
    color: [f64; 3],
}

fn parse_da(da: &str) -> Da {
    let mut out = Da { font: b"Helv".to_vec(), size: 0.0, color: [0.0; 3] };
    let mut stack: Vec<String> = Vec::new();
    for tok in da.split_whitespace() {
        let num = |s: &String| s.parse::<f64>().unwrap_or(0.0);
        match tok {
            "Tf" if stack.len() >= 2 => {
                let n = stack.len();
                out.font = stack[n - 2].trim_start_matches('/').as_bytes().to_vec();
                out.size = num(&stack[n - 1]);
            }
            "g" if !stack.is_empty() => {
                let v = num(stack.last().unwrap());
                out.color = [v; 3];
            }
            "rg" if stack.len() >= 3 => {
                let n = stack.len();
                out.color = [num(&stack[n - 3]), num(&stack[n - 2]), num(&stack[n - 1])];
            }
            "k" if stack.len() >= 4 => {
                let n = stack.len();
                let k = num(&stack[n - 1]);
                out.color = [(1.0 - num(&stack[n - 4])) * (1.0 - k), (1.0 - num(&stack[n - 3])) * (1.0 - k), (1.0 - num(&stack[n - 2])) * (1.0 - k)];
            }
            _ => {
                stack.push(tok.to_string());
                continue;
            }
        }
        stack.clear();
    }
    out
}

/// A field's attribute, inherited from its ancestors.
fn inherited<'a>(doc: &'a lopdf::Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    let mut cur = d;
    for _ in 0..32 {
        if let Ok(v) = cur.get(key) {
            return Some(deref(doc, v));
        }
        cur = deref(doc, cur.get(b"Parent").ok()?).as_dict().ok()?;
    }
    None
}

/// The field a widget belongs to (the nearest ancestor with a name, or the
/// widget itself when it is the field) and its full name.
fn field_of(doc: &lopdf::Document, widget: ObjectId) -> (ObjectId, String) {
    let mut id = widget;
    let mut field = None;
    let mut names = Vec::new();
    for _ in 0..32 {
        let Ok(d) = doc.get_dictionary(id) else { break };
        if d.has(b"T") {
            field.get_or_insert(id);
            names.push(get_text(doc, d, b"T").unwrap_or_default());
        }
        match d.get(b"Parent").and_then(|o| o.as_reference()) {
            Ok(p) => id = p,
            Err(_) => break,
        }
    }
    names.reverse();
    (field.unwrap_or(widget), names.join("."))
}

/// The widgets of a field (its kids without names, or the field itself).
fn widgets_of(doc: &lopdf::Document, field: ObjectId) -> Vec<ObjectId> {
    let Ok(d) = doc.get_dictionary(field) else { return Vec::new() };
    match d.get(b"Kids").map(|o| deref(doc, o)).and_then(|o| o.as_array()) {
        Ok(kids) => kids.iter().filter_map(|k| k.as_reference().ok()).filter(|k| doc.get_dictionary(*k).is_ok_and(|kd| !kd.has(b"T"))).collect(),
        Err(_) => vec![field],
    }
}

fn acroform(doc: &lopdf::Document) -> Option<&Dictionary> {
    deref(doc, doc.catalog().ok()?.get(b"AcroForm").ok()?).as_dict().ok()
}

fn rect_of(doc: &lopdf::Document, d: &Dictionary) -> Option<[f64; 4]> {
    let a = deref(doc, d.get(b"Rect").ok()?).as_array().ok()?;
    let v: Vec<f64> = a.iter().filter_map(|o| obj_num(doc, o)).collect();
    (v.len() == 4).then(|| [v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])])
}

/// The page's annotations (object ids, in order).
fn page_annots(doc: &lopdf::Document, page_id: ObjectId) -> Vec<Option<ObjectId>> {
    let Some(a) = doc.get_dictionary(page_id).ok().and_then(|p| p.get(b"Annots").ok()).map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()) else { return Vec::new() };
    a.iter().map(|o| o.as_reference().ok()).collect()
}

/// A rectangle (PDF user space) as fractions of the displayed page.
fn display_rect(doc: &lopdf::Document, page_id: ObjectId, r: [f64; 4]) -> (f32, f32, f32, f32) {
    let page = doc.get_dictionary(page_id).ok();
    let boxed = |k: &[u8]| -> Option<[f64; 4]> {
        let mut cur = page?;
        for _ in 0..32 {
            if let Ok(b) = cur.get(k) {
                let v: Vec<f64> = deref(doc, b).as_array().ok()?.iter().filter_map(|o| obj_num(doc, o)).collect();
                return (v.len() == 4).then(|| [v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])]);
            }
            cur = deref(doc, cur.get(b"Parent").ok()?).as_dict().ok()?;
        }
        None
    };
    let c = boxed(b"CropBox").or_else(|| boxed(b"MediaBox")).unwrap_or([0.0, 0.0, 612.0, 792.0]);
    let rot = page.and_then(|p| inherited(doc, p, b"Rotate")).and_then(|o| o.as_i64().ok()).unwrap_or(0).rem_euclid(360);
    let (w, h) = (c[2] - c[0], c[3] - c[1]);
    let map = |x: f64, y: f64| -> (f64, f64) {
        match rot {
            90 => ((y - c[1]) / h, (x - c[0]) / w),
            180 => ((c[2] - x) / w, (y - c[1]) / h),
            270 => ((c[3] - y) / h, (c[2] - x) / w),
            _ => ((x - c[0]) / w, (c[3] - y) / h),
        }
    };
    let (a, b) = (map(r[0], r[1]), map(r[2], r[3]));
    (a.0.min(b.0) as f32, a.1.min(b.1) as f32, (a.0 - b.0).abs() as f32, (a.1 - b.1).abs() as f32)
}

fn default_appearance(doc: &lopdf::Document, d: &Dictionary) -> Da {
    let da = inherited(doc, d, b"DA").and_then(|o| o.as_str().ok()).map(|s| String::from_utf8_lossy(s).into_owned()).or_else(|| {
        acroform(doc)?.get(b"DA").ok().map(|o| deref(doc, o)).and_then(|o| o.as_str().ok()).map(|s| String::from_utf8_lossy(s).into_owned())
    });
    parse_da(&da.unwrap_or_else(|| "/Helv 0 Tf 0 g".into()))
}

/// On-states of a check box or radio button widget (its normal appearances other than Off).
fn on_states(doc: &lopdf::Document, w: &Dictionary) -> Vec<String> {
    let Some(n) = w.get(b"AP").ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()).and_then(|ap| ap.get(b"N").ok()).map(|o| deref(doc, o)) else { return Vec::new() };
    match n {
        Object::Dictionary(d) => d.iter().map(|(k, _)| String::from_utf8_lossy(k).into_owned()).filter(|k| k != "Off").collect(),
        _ => Vec::new(),
    }
}

/// Choices of a choice field: (export value, shown text).
fn options(doc: &lopdf::Document, d: &Dictionary) -> Vec<(String, String)> {
    let Some(opt) = inherited(doc, d, b"Opt").and_then(|o| o.as_array().ok()) else { return Vec::new() };
    opt.iter()
        .filter_map(|o| match deref(doc, o) {
            Object::Array(pair) if pair.len() == 2 => {
                let t = |o: &Object| match deref(doc, o) {
                    Object::String(b, _) => Some(decode_text(b)),
                    _ => None,
                };
                Some((t(&pair[0])?, t(&pair[1])?))
            }
            Object::String(b, _) => {
                let s = decode_text(b);
                Some((s.clone(), s))
            }
            _ => None,
        })
        .collect()
}

fn value_text(doc: &lopdf::Document, d: &Dictionary) -> String {
    match inherited(doc, d, b"V") {
        Some(Object::String(b, _)) => decode_text(b),
        Some(Object::Name(n)) => String::from_utf8_lossy(n).into_owned(),
        Some(Object::Array(a)) => a.iter().filter_map(|o| o.as_str().ok()).map(decode_text).collect::<Vec<_>>().join("\n"),
        Some(Object::Stream(s)) => decode_text(&s.decompressed_content().unwrap_or_else(|_| s.content.clone())),
        _ => String::new(),
    }
}

/// The text of a page's annotations and form fields.
pub(crate) fn items_of(doc: &lopdf::Document, page: usize, page_id: ObjectId) -> Vec<AnnotItem> {
    let mut out = Vec::new();
    for (i, id) in page_annots(doc, page_id).into_iter().enumerate() {
        let Some(id) = id else { continue };
        let Ok(d) = doc.get_dictionary(id) else { continue };
        let Some(rect) = rect_of(doc, d) else { continue };
        let subtype = d.get(b"Subtype").and_then(|o| o.as_name()).unwrap_or(b"");
        let da = default_appearance(doc, d);
        let (x, y, w, h) = display_rect(doc, page_id, rect);
        let color = da.color.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
        let mut item = AnnotItem {
            page,
            annot: i,
            kind: AnnotKind::FreeText,
            name: String::new(),
            value: String::new(),
            options: Vec::new(),
            on_state: None,
            x,
            y,
            w,
            h,
            multiline: true,
            read_only: false,
            max_len: None,
            font: String::from_utf8_lossy(&da.font).into_owned(),
            size: da.size as f32,
            color,
        };
        match subtype {
            b"FreeText" => {
                item.value = get_text(doc, d, b"Contents").unwrap_or_default();
                item.read_only = d.get(b"F").ok().and_then(|o| o.as_i64().ok()).is_some_and(|f| f & (64 | 128) != 0);
            }
            b"Widget" => {
                let Some(ft) = inherited(doc, d, b"FT").and_then(|o| o.as_name().ok()) else { continue };
                let ff = inherited(doc, d, b"Ff").and_then(|o| o.as_i64().ok()).unwrap_or(0);
                item.kind = match ft {
                    b"Tx" => AnnotKind::TextField,
                    b"Ch" if ff & COMBO != 0 => AnnotKind::ComboBox,
                    b"Ch" => AnnotKind::ListBox,
                    b"Btn" if ff & PUSHBUTTON != 0 => continue,
                    b"Btn" if ff & RADIO != 0 => AnnotKind::RadioButton,
                    b"Btn" => AnnotKind::CheckBox,
                    _ => continue,
                };
                item.name = field_of(doc, id).1;
                item.read_only = ff & READ_ONLY != 0;
                item.multiline = ft == b"Tx" && ff & MULTILINE != 0;
                item.max_len = inherited(doc, d, b"MaxLen").and_then(|o| o.as_i64().ok()).map(|v| v.max(0) as usize);
                item.options = options(doc, d).into_iter().map(|o| o.1).collect();
                item.value = value_text(doc, d);
                if matches!(item.kind, AnnotKind::CheckBox | AnnotKind::RadioButton) {
                    item.on_state = on_states(doc, d).into_iter().next();
                    if item.value.is_empty() {
                        item.value = "Off".into();
                    }
                }
            }
            _ => continue,
        }
        out.push(item);
    }
    out
}

/// The text of the annotations and form fields of a page (0-based), or of
/// every page.
pub fn annotation_texts(input: &Path, password: Option<&str>, page: Option<usize>) -> anyhow::Result<Vec<AnnotItem>> {
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let doc = super::load_lopdf(&bytes, password)?;
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let mut out = Vec::new();
    for (i, id) in pages.iter().enumerate() {
        if page.is_none_or(|p| p == i) {
            out.extend(items_of(&doc, i, *id));
        }
    }
    if let Some(p) = page {
        if p >= pages.len() {
            bail!("page {} does not exist", p + 1);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Appearances
// ---------------------------------------------------------------------------

/// An appearance to write once the fonts are embedded.
pub(crate) struct PendingAp {
    annot: ObjectId,
    bbox: [f64; 4],
    matrix: Option<Vec<Object>>,
    resources: Dictionary,
    /// Drawing kept from the old appearance, or a new background and border.
    keep: Vec<u8>,
    /// Text is in a /Tx marked-content sequence (variable text of fields).
    marked: bool,
    clip: [f64; 4],
    fb: usize,
    size: f64,
    color: [f64; 3],
    /// Highlighted rows (list boxes): rectangles.
    highlights: Vec<[f64; 4]>,
    lines: Vec<(f64, f64, Vec<Piece>)>,
    /// Appearance state the stream is for (check boxes keep theirs).
    state: Option<Vec<u8>>,
}

fn fmt(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() {
        "0".into()
    } else {
        s.to_string()
    }
}

/// Writes the appearances (after the fallback fonts are embedded).
pub(crate) fn write_pending(doc: &mut lopdf::Document, ctx: &Ctx, pending: Vec<PendingAp>) -> anyhow::Result<()> {
    for p in pending {
        let fb = &ctx.fallbacks[p.fb];
        let font_id = fb.id.ok_or_else(|| anyhow!("font was not embedded"))?;
        let mut res = p.resources.clone();
        let mut fonts = res.get(b"Font").ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()).cloned().unwrap_or_default();
        let mut n = 0;
        let name = loop {
            let name = format!("P2WA{n}");
            match fonts.get(name.as_bytes()) {
                Ok(Object::Reference(r)) if *r == font_id => break name,
                Ok(_) => n += 1,
                Err(_) => {
                    fonts.set(name.clone(), Object::Reference(font_id));
                    break name;
                }
            }
        };
        res.set("Font", Object::Dictionary(fonts));
        let mut c = String::from_utf8_lossy(&p.keep).into_owned();
        if !c.is_empty() && !c.ends_with('\n') {
            c.push('\n');
        }
        if p.marked {
            c.push_str("/Tx BMC\n");
        }
        c.push_str(&format!("q {} {} {} {} re W n\n", fmt(p.clip[0]), fmt(p.clip[1]), fmt(p.clip[2] - p.clip[0]), fmt(p.clip[3] - p.clip[1])));
        for h in &p.highlights {
            c.push_str(&format!("0.6 0.75 0.86 rg {} {} {} {} re f\n", fmt(h[0]), fmt(h[1]), fmt(h[2] - h[0]), fmt(h[3] - h[1])));
        }
        c.push_str(&format!("BT /{name} {} Tf {} {} {} rg\n", fmt(p.size), fmt(p.color[0]), fmt(p.color[1]), fmt(p.color[2])));
        for (x, y, pieces) in &p.lines {
            c.push_str(&format!("1 0 0 1 {} {} Tm [", fmt(*x), fmt(*y)));
            for piece in pieces {
                match piece {
                    Piece::Glyph { code, em, adv, .. } => {
                        let g = u16::from_be_bytes([code[0], code[1]]);
                        let n = fb.map.get(&g).copied().unwrap_or(0);
                        c.push_str(&format!("<{n:04X}>"));
                        let post = adv - em;
                        if post.abs() > 1e-6 {
                            c.push_str(&fmt(-post * 1000.0));
                        }
                    }
                    Piece::Gap(em) => c.push_str(&format!(" {} ", fmt(-em * 1000.0))),
                }
            }
            c.push_str("] TJ\n");
        }
        c.push_str("ET Q\n");
        if p.marked {
            c.push_str("EMC\n");
        }
        let mut dict = Dictionary::new();
        dict.set("Type", Object::Name(b"XObject".to_vec()));
        dict.set("Subtype", Object::Name(b"Form".to_vec()));
        dict.set("BBox", Object::Array(p.bbox.iter().map(|v| Object::Real(*v as f32)).collect()));
        if let Some(m) = p.matrix {
            dict.set("Matrix", Object::Array(m));
        }
        dict.set("Resources", Object::Dictionary(res));
        let mut stream = Stream::new(dict, c.into_bytes());
        let _ = stream.compress();
        let ap_id = doc.add_object(stream);
        let annot = doc.get_dictionary_mut(p.annot)?;
        let mut ap = match annot.get(b"AP") {
            Ok(Object::Dictionary(d)) => d.clone(),
            _ => Dictionary::new(),
        };
        match &p.state {
            Some(state) => {
                let mut n = match ap.get(b"N") {
                    Ok(Object::Dictionary(d)) => d.clone(),
                    _ => Dictionary::new(),
                };
                n.set(state.clone(), Object::Reference(ap_id));
                ap.set("N", Object::Dictionary(n));
            }
            None => ap.set("N", Object::Reference(ap_id)),
        }
        // Rollover and down appearances would show the old text.
        ap.remove(b"R");
        ap.remove(b"D");
        annot.set("AP", Object::Dictionary(ap));
    }
    Ok(())
}

/// An appearance frame: BBox, Matrix, resources, and drawing kept from it.
type Frame = ([f64; 4], Option<Vec<Object>>, Dictionary, Vec<u8>);

/// The old normal appearance, its content without its text.
fn old_appearance(doc: &lopdf::Document, d: &Dictionary) -> Option<Frame> {
    let n = deref(doc, deref(doc, d.get(b"AP").ok()?).as_dict().ok()?.get(b"N").ok()?).as_stream().ok()?;
    let bbox: Vec<f64> = deref(doc, n.dict.get(b"BBox").ok()?).as_array().ok()?.iter().filter_map(|o| obj_num(doc, o)).collect();
    if bbox.len() != 4 {
        return None;
    }
    let matrix = n.dict.get(b"Matrix").ok().map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()).cloned();
    let res = n.dict.get(b"Resources").ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()).cloned().unwrap_or_default();
    let data = n.decompressed_content().unwrap_or_else(|_| n.content.clone());
    let content = Content::decode(&data).ok()?;
    // Drop the text objects and the variable-text sequence; keep the rest.
    let mut kept = Vec::new();
    let mut in_text = false;
    let mut tx_depth: Option<usize> = None;
    let mut depth = 0usize;
    for op in content.operations {
        match op.operator.as_str() {
            "BT" => {
                in_text = true;
                continue;
            }
            "ET" => {
                in_text = false;
                continue;
            }
            "BMC" | "BDC" => {
                depth += 1;
                if op.operands.first().and_then(|o| o.as_name().ok()) == Some(b"Tx") && tx_depth.is_none() {
                    tx_depth = Some(depth);
                    continue;
                }
            }
            "EMC" => {
                let closing = tx_depth == Some(depth);
                depth = depth.saturating_sub(1);
                if closing {
                    tx_depth = None;
                    continue;
                }
            }
            _ => {}
        }
        if in_text || tx_depth.is_some() {
            continue;
        }
        kept.push(op);
    }
    let bytes = Content { operations: kept }.encode().ok()?;
    let b = [bbox[0].min(bbox[2]), bbox[1].min(bbox[3]), bbox[0].max(bbox[2]), bbox[1].max(bbox[3])];
    Some((b, matrix, res, bytes))
}

/// The font a default appearance names: (family, PostScript name, bold, italic, serif, mono).
fn da_font(doc: &lopdf::Document, res: &Dictionary, name: &[u8]) -> (String, String, bool, bool, bool, bool) {
    let lookup = |r: &Dictionary| -> Option<String> {
        let f = deref(doc, deref(doc, r.get(b"Font").ok()?).as_dict().ok()?.get(name).ok()?).as_dict().ok()?;
        f.get(b"BaseFont").ok()?.as_name().ok().map(|b| String::from_utf8_lossy(b).into_owned())
    };
    let base = lookup(res)
        .or_else(|| lookup(deref(doc, acroform(doc)?.get(b"DR").ok()?).as_dict().ok()?))
        .unwrap_or_else(|| match name {
            b"TiRo" => "Times-Roman".into(),
            b"Cour" => "Courier".into(),
            _ => "Helvetica".into(),
        });
    let info = crate::fonts::analyse_font_name(&base);
    let generic = crate::fonts::generic_of(&info.family);
    let serif = matches!(generic, crate::model::Generic::Serif);
    let mono = matches!(generic, crate::model::Generic::Mono);
    (info.family, base, info.bold, info.italic, serif, mono)
}

/// Font metrics of a fallback font (ascent, descent; em).
fn metrics(ctx: &Ctx, fb: usize) -> (f64, f64) {
    ctx.fallbacks[fb]
        .font
        .face()
        .map(|f| {
            let upem = f.units_per_em() as f64;
            (f.ascender() as f64 / upem, f.descender() as f64 / upem)
        })
        .unwrap_or((0.8, -0.2))
}

/// Breaks text into lines no wider than `width` (at `size`); explicit line breaks are kept.
fn wrap(ctx: &mut Ctx, fb: usize, text: &str, size: f64, width: f64) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let para = para.trim_end_matches('\r');
        let mut line = String::new();
        for word in para.split(' ') {
            let cand = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            let w = pieces_advance(&fallback_pieces(ctx, fb, &cand), size, 0.0, 0.0, 1.0);
            if w > width && !line.is_empty() {
                out.push(std::mem::take(&mut line));
                line = word.to_string();
            } else {
                line = cand;
            }
        }
        out.push(line);
    }
    out
}

fn line_width(ctx: &mut Ctx, fb: usize, s: &str, size: f64) -> f64 {
    pieces_advance(&fallback_pieces(ctx, fb, s), size, 0.0, 0.0, 1.0)
}

/// Lays out `text` in `area` (form space): returns the size used and the
/// lines with their origins.
#[allow(clippy::too_many_arguments)]
fn lay_out(ctx: &mut Ctx, fb: usize, text: &str, size: f64, area: [f64; 4], align: i64, multiline: bool, comb: Option<usize>) -> (f64, Vec<(f64, f64, Vec<Piece>)>) {
    let (asc, desc) = metrics(ctx, fb);
    let (w, h) = (area[2] - area[0], area[3] - area[1]);
    let auto = size <= 0.0;
    let mut size = if auto { 12.0 } else { size };
    if let Some(cells) = comb.filter(|c| *c > 0) {
        // One character per cell, centred.
        let cell = w / cells as f64;
        if auto {
            size = size.min(h / (asc - desc)).min(cell * 1.2).max(2.0);
        }
        let y = area[1] + (h - (asc - desc) * size) / 2.0 - desc * size;
        let mut lines = Vec::new();
        for (i, ch) in text.chars().take(cells).enumerate() {
            let s = ch.to_string();
            let cw = line_width(ctx, fb, &s, size);
            lines.push((area[0] + cell * (i as f64 + 0.5) - cw / 2.0, y, fallback_pieces(ctx, fb, &s)));
        }
        return (size, lines);
    }
    let x_of = |lw: f64| match align {
        1 => area[0] + (w - lw) / 2.0,
        2 => area[2] - lw,
        _ => area[0],
    };
    if !multiline {
        let line = text.replace(['\n', '\r'], " ");
        if auto {
            size = size.min(h / (asc - desc));
            let lw = line_width(ctx, fb, &line, size);
            if lw > w && lw > 0.0 {
                size *= w / lw;
            }
            size = size.max(2.0);
        }
        let lw = line_width(ctx, fb, &line, size);
        let y = area[1] + (h - (asc - desc) * size) / 2.0 - desc * size;
        return (size, vec![(x_of(lw), y, fallback_pieces(ctx, fb, &line))]);
    }
    let lines = loop {
        let lines = wrap(ctx, fb, text, size, w);
        let fits = lines.len() as f64 * size * 1.15 <= h + 1e-6;
        if !auto || fits || size <= 4.0 {
            break lines;
        }
        size = (size - 0.5).max(4.0);
    };
    let pitch = size * 1.15;
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let lw = line_width(ctx, fb, l, size);
        let y = area[3] - asc * size - i as f64 * pitch;
        out.push((x_of(lw), y, fallback_pieces(ctx, fb, l)));
    }
    (size, out)
}

fn color_ops(doc: &lopdf::Document, o: Option<&Object>, stroke: bool) -> Option<String> {
    let v: Vec<f64> = deref(doc, o?).as_array().ok()?.iter().filter_map(|x| obj_num(doc, x)).collect();
    let s = v.iter().map(|x| fmt(*x)).collect::<Vec<_>>().join(" ");
    Some(match (v.len(), stroke) {
        (1, false) => format!("{s} g"),
        (1, true) => format!("{s} G"),
        (3, false) => format!("{s} rg"),
        (3, true) => format!("{s} RG"),
        (4, false) => format!("{s} k"),
        (4, true) => format!("{s} K"),
        _ => return None,
    })
}

/// Border width of an annotation (BS /W or Border, default 1).
fn border_width(doc: &lopdf::Document, d: &Dictionary) -> f64 {
    if let Some(bs) = d.get(b"BS").ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()) {
        return bs.get(b"W").ok().and_then(|o| obj_num(doc, o)).unwrap_or(1.0);
    }
    if let Some(b) = d.get(b"Border").ok().map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()) {
        return b.get(2).and_then(|o| obj_num(doc, o)).unwrap_or(1.0);
    }
    1.0
}

/// A widget's new appearance frame: BBox, Matrix, and background/border drawing.
fn widget_frame(doc: &lopdf::Document, d: &Dictionary, rect: [f64; 4]) -> ([f64; 4], Option<Vec<Object>>, Vec<u8>, f64) {
    let mk = d.get(b"MK").ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok());
    let rot = mk.and_then(|m| m.get(b"R").ok()).and_then(|o| o.as_i64().ok()).unwrap_or(0).rem_euclid(360);
    let (w, h) = (rect[2] - rect[0], rect[3] - rect[1]);
    let (bw, bh) = if rot == 90 || rot == 270 { (h, w) } else { (w, h) };
    let matrix = match rot {
        90 => Some([0.0, 1.0, -1.0, 0.0, bh, 0.0]),
        180 => Some([-1.0, 0.0, 0.0, -1.0, bw, bh]),
        270 => Some([0.0, -1.0, 1.0, 0.0, 0.0, bw]),
        _ => None,
    }
    .map(|m| m.iter().map(|v| Object::Real(*v as f32)).collect());
    let mut keep = String::new();
    if let Some(bg) = color_ops(doc, mk.and_then(|m| m.get(b"BG").ok()), false) {
        keep.push_str(&format!("q {bg} 0 0 {} {} re f Q\n", fmt(bw), fmt(bh)));
    }
    let border = if mk.is_some_and(|m| m.has(b"BC")) { border_width(doc, d) } else { 0.0 };
    if border > 0.0 {
        if let Some(bc) = color_ops(doc, mk.and_then(|m| m.get(b"BC").ok()), true) {
            let underline = d.get(b"BS").ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()).and_then(|bs| bs.get(b"S").ok()).and_then(|o| o.as_name().ok()) == Some(b"U");
            if underline {
                keep.push_str(&format!("q {bc} {} w 0 {} m {} {} l S Q\n", fmt(border), fmt(border / 2.0), fmt(bw), fmt(border / 2.0)));
            } else {
                keep.push_str(&format!("q {bc} {} w {} {} {} {} re S Q\n", fmt(border), fmt(border / 2.0), fmt(border / 2.0), fmt(bw - border), fmt(bh - border)));
            }
        }
    }
    ([0.0, 0.0, bw, bh], matrix, keep.into_bytes(), border)
}

/// Sets the text of annotation `index` of a page: a free-text annotation's
/// text or a form field's value.
pub(crate) fn set_text(doc: &mut lopdf::Document, ctx: &mut Ctx, page: usize, page_id: ObjectId, index: usize, text: &str, pending: &mut Vec<PendingAp>) -> anyhow::Result<()> {
    let id = page_annots(doc, page_id).get(index).copied().flatten().ok_or_else(|| anyhow!("annotation {} not found", index + 1))?;
    let d = doc.get_dictionary(id)?.clone();
    match d.get(b"Subtype").and_then(|o| o.as_name()).unwrap_or(b"") {
        b"FreeText" => free_text(doc, ctx, page, id, &d, text, pending),
        b"Widget" => field_value(doc, ctx, page, id, text, pending),
        other => bail!("annotation {} ({}) has no editable text", index + 1, String::from_utf8_lossy(other)),
    }
}

fn free_text(doc: &mut lopdf::Document, ctx: &mut Ctx, page: usize, id: ObjectId, d: &Dictionary, text: &str, pending: &mut Vec<PendingAp>) -> anyhow::Result<()> {
    let rect = rect_of(doc, d).ok_or_else(|| anyhow!("the annotation has no rectangle"))?;
    let da = default_appearance(doc, d);
    let old = old_appearance(doc, d);
    let (bbox, matrix, res, keep) = match &old {
        Some((b, m, r, k)) => (*b, m.clone(), r.clone(), k.clone()),
        None => ([0.0, 0.0, rect[2] - rect[0], rect[3] - rect[1]], None, Dictionary::new(), Vec::new()),
    };
    // The text area: the rectangle less the callout (/RD), the border and some padding.
    let sx = (bbox[2] - bbox[0]) / (rect[2] - rect[0]).max(1e-6);
    let sy = (bbox[3] - bbox[1]) / (rect[3] - rect[1]).max(1e-6);
    let rd: Vec<f64> = d.get(b"RD").ok().map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()).map(|a| a.iter().filter_map(|o| obj_num(doc, o)).collect()).unwrap_or_default();
    let rd = if rd.len() == 4 { [rd[0], rd[1], rd[2], rd[3]] } else { [0.0; 4] };
    let pad = border_width(doc, d) + 2.0;
    let area = [bbox[0] + (rd[0] + pad) * sx, bbox[1] + (rd[3] + pad) * sy, bbox[2] - (rd[2] + pad) * sx, bbox[3] - (rd[1] + pad) * sy];
    let (family, base, bold, italic, serif, mono) = da_font(doc, &res, &da.font);
    let probe = if text.trim().is_empty() { "a" } else { text };
    let (fb, _) = fallback_text(ctx, page, None, &family, &base, bold, italic, serif, mono, probe, None)?;
    let align = d.get(b"Q").ok().and_then(|o| o.as_i64().ok()).unwrap_or(0);
    let (size, lines) = lay_out(ctx, fb, text, if da.size > 0.0 { da.size } else { 12.0 }, area, align, true, None);
    let annot = doc.get_dictionary_mut(id)?;
    annot.set("Contents", text_string(text));
    if annot.has(b"RC") {
        let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let body: String = text.split('\n').map(|l| format!("<p>{}</p>", esc(l))).collect();
        let rc = format!(
            "<?xml version=\"1.0\"?><body xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xfa:APIVersion=\"Acrobat:11.0.0\" xfa:spec=\"2.0.2\" style=\"font-size:{}pt;color:#{:02x}{:02x}{:02x}\">{body}</body>",
            fmt(size),
            (da.color[0] * 255.0) as u8,
            (da.color[1] * 255.0) as u8,
            (da.color[2] * 255.0) as u8
        );
        annot.set("RC", text_string(&rc));
    }
    annot.set("M", Object::string_literal(super::conform::now().0));
    pending.push(PendingAp { annot: id, bbox, matrix, resources: res, keep, marked: false, clip: bbox, fb, size, color: da.color, highlights: Vec::new(), lines, state: None });
    Ok(())
}

fn field_value(doc: &mut lopdf::Document, ctx: &mut Ctx, page: usize, widget: ObjectId, text: &str, pending: &mut Vec<PendingAp>) -> anyhow::Result<()> {
    let (field, name) = field_of(doc, widget);
    let wd = doc.get_dictionary(widget)?.clone();
    let ft = inherited(doc, &wd, b"FT").and_then(|o| o.as_name().ok()).map(|n| n.to_vec()).unwrap_or_default();
    let ff = inherited(doc, &wd, b"Ff").and_then(|o| o.as_i64().ok()).unwrap_or(0);
    if ff & READ_ONLY != 0 {
        bail!("the form field “{name}” is read-only");
    }
    let widgets = widgets_of(doc, field);
    match ft.as_slice() {
        b"Btn" => {
            if ff & PUSHBUTTON != 0 {
                bail!("“{name}” is a button, it has no value");
            }
            let states: Vec<Vec<String>> = widgets.iter().map(|w| doc.get_dictionary(*w).map(|d| on_states(doc, d)).unwrap_or_default()).collect();
            let all: Vec<&String> = states.iter().flatten().collect();
            let t = text.trim();
            let off = ["", "off", "false", "no", "0", "unchecked"].contains(&t.to_lowercase().as_str());
            let on = ["on", "true", "yes", "1", "checked"].contains(&t.to_lowercase().as_str());
            let state = if off {
                "Off".to_string()
            } else if let Some(s) = all.iter().find(|s| s.as_str() == t) {
                s.to_string()
            } else if on && !all.is_empty() {
                // Selecting the widget that was named: its own on-state.
                let k = widgets.iter().position(|w| *w == widget).unwrap_or(0);
                states.get(k).and_then(|s| s.first()).cloned().unwrap_or_else(|| all[0].clone())
            } else {
                bail!("“{name}” can be {}", all.iter().map(|s| format!("“{s}”")).chain(std::iter::once("“Off”".into())).collect::<Vec<_>>().join(", "));
            };
            doc.get_dictionary_mut(field)?.set("V", Object::Name(state.as_bytes().to_vec()));
            for (w, st) in widgets.iter().zip(&states) {
                let as_ = if st.contains(&state) { state.clone() } else { "Off".into() };
                doc.get_dictionary_mut(*w)?.set("AS", Object::Name(as_.into_bytes()));
            }
            Ok(())
        }
        b"Tx" | b"Ch" => {
            let opts = options(doc, &wd);
            let combo = ff & COMBO != 0;
            let (value, shown, index) = if ft == b"Ch" {
                match opts.iter().position(|(e, s)| e == text || s == text) {
                    Some(i) => (opts[i].0.clone(), opts[i].1.clone(), Some(i)),
                    None if combo && ff & EDIT != 0 => (text.to_string(), text.to_string(), None),
                    None => bail!("“{text}” is not one of the choices of “{name}”: {}", opts.iter().map(|o| o.1.clone()).collect::<Vec<_>>().join(", ")),
                }
            } else {
                (text.to_string(), text.to_string(), None)
            };
            if let Some(max) = inherited(doc, &wd, b"MaxLen").and_then(|o| o.as_i64().ok()) {
                if ft == b"Tx" && value.chars().count() as i64 > max {
                    bail!("“{name}” takes at most {max} characters");
                }
            }
            {
                let f = doc.get_dictionary_mut(field)?;
                f.set("V", text_string(&value));
                f.remove(b"RV");
                match index {
                    Some(i) if ft == b"Ch" => f.set("I", Object::Array(vec![Object::Integer(i as i64)])),
                    _ => {
                        f.remove(b"I");
                    }
                }
            }
            let multiline = ft == b"Tx" && ff & MULTILINE != 0;
            let comb = (ft == b"Tx" && ff & COMB != 0 && ff & (MULTILINE | PASSWORD) == 0).then(|| inherited(doc, &wd, b"MaxLen").and_then(|o| o.as_i64().ok()).unwrap_or(0) as usize).filter(|c| *c > 0);
            let shown = if ff & PASSWORD != 0 { "*".repeat(shown.chars().count()) } else { shown };
            let list = ft == b"Ch" && !combo;
            for w in widgets {
                let wd = doc.get_dictionary(w)?.clone();
                let Some(rect) = rect_of(doc, &wd) else { continue };
                let da = default_appearance(doc, &wd);
                let (bbox, matrix, keep, border) = widget_frame(doc, &wd, rect);
                let res = acroform(doc).and_then(|a| a.get(b"DR").ok()).map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()).cloned().unwrap_or_default();
                let (family, base, bold, italic, serif, mono) = da_font(doc, &res, &da.font);
                let probe: String = if list { opts.iter().map(|o| o.1.as_str()).collect::<Vec<_>>().join(" ") } else { shown.clone() };
                let probe = if probe.trim().is_empty() { "a".to_string() } else { probe };
                let (fb, _) = fallback_text(ctx, page, None, &family, &base, bold, italic, serif, mono, &probe, None)?;
                let inset = border.max(0.0) * if border > 0.0 { 2.0 } else { 1.0 } + 1.0;
                let clip = [bbox[0] + border, bbox[1] + border, bbox[2] - border, bbox[3] - border];
                let area = [bbox[0] + inset + 1.0, bbox[1] + inset, bbox[2] - inset - 1.0, bbox[3] - inset];
                let align = inherited(doc, &wd, b"Q").and_then(|o| o.as_i64().ok()).unwrap_or(0);
                let (size, lines, highlights) = if list {
                    // A list box: the choices from the top one shown, the chosen one highlighted.
                    let size = if da.size > 0.0 { da.size } else { 12.0 };
                    let (asc, _) = metrics(ctx, fb);
                    let top = inherited(doc, &wd, b"TI").and_then(|o| o.as_i64().ok()).unwrap_or(0).max(0) as usize;
                    let top = match index {
                        Some(i) if i < top => i,
                        _ => top,
                    };
                    let pitch = size * 1.15;
                    let mut lines = Vec::new();
                    let mut hl = Vec::new();
                    for (k, (_, s)) in opts.iter().enumerate().skip(top) {
                        let row = (k - top) as f64;
                        let y_top = area[3] - row * pitch;
                        if y_top - pitch < area[1] - pitch {
                            break;
                        }
                        if Some(k) == index {
                            hl.push([clip[0], y_top - pitch, clip[2], y_top]);
                        }
                        lines.push((area[0], y_top - asc * size, fallback_pieces(ctx, fb, s)));
                    }
                    (size, lines, hl)
                } else {
                    let (s, l) = lay_out(ctx, fb, &shown, da.size, area, align, multiline, comb);
                    (s, l, Vec::new())
                };
                pending.push(PendingAp { annot: w, bbox, matrix, resources: Dictionary::new(), keep, marked: true, clip, fb, size, color: da.color, highlights, lines, state: None });
            }
            // XFA data would show the old value in viewers that read it.
            let has_xfa = acroform(doc).is_some_and(|a| a.has(b"XFA"));
            if has_xfa {
                if let Some(af) = doc.catalog().ok().and_then(|c| c.get(b"AcroForm").ok()).and_then(|o| o.as_reference().ok()) {
                    doc.get_dictionary_mut(af)?.remove(b"XFA");
                } else if let Ok(cat) = doc.catalog_mut() {
                    if let Ok(Object::Dictionary(af)) = cat.get_mut(b"AcroForm") {
                        af.remove(b"XFA");
                    }
                }
                ctx.note("The form's XFA data was removed so that viewers show the new field values.".into());
            }
            Ok(())
        }
        b"Sig" => bail!("“{name}” is a signature field"),
        _ => bail!("“{name}” is not a form field with a value"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_appearance_strings() {
        assert_eq!(parse_da("/Helv 12 Tf 0 g"), Da { font: b"Helv".to_vec(), size: 12.0, color: [0.0; 3] });
        assert_eq!(parse_da("1 0 0 rg /F1 0 Tf"), Da { font: b"F1".to_vec(), size: 0.0, color: [1.0, 0.0, 0.0] });
        assert_eq!(parse_da("/Cour 9 Tf 0 0 0 1 k").color, [0.0; 3]);
    }

    #[test]
    fn text_strings_round_trip() {
        for s in ["plain", "Grüße", "日本語"] {
            let Object::String(b, _) = text_string(s) else { panic!() };
            assert_eq!(decode_text(&b), s);
        }
    }
}
