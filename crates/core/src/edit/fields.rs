//! Creating form fields: text boxes, check boxes, radio buttons, combo and
//! list boxes, and empty signature fields to be signed later.
//!
//! A field is a widget annotation in the page's /Annots and the form's
//! /Fields, with a name, a description for screen readers (/TU), a border
//! and background (/MK) and an appearance. Text and choice fields get theirs
//! the way filling them does (an installed font standing in for Helvetica,
//! embedded as a subset), check boxes and radio buttons are drawn as shapes
//! (no font needed), and a tagged file gets each widget tagged as a Form.

use std::path::Path;

use anyhow::{anyhow, bail, Context};
use lopdf::{Dictionary, Object, ObjectId, Stream};

use super::annots::{decode_text, text_string};
use super::fonts::deref;
use super::links::Geometry;
use super::{conform, load_lopdf, tags, TextEdit};

/// What kind of field to make.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FieldKind {
    #[default]
    Text,
    CheckBox,
    /// One button of a group: buttons with the same name are one choice.
    Radio,
    ComboBox,
    ListBox,
    /// A place for a digital signature, signed later.
    Signature,
}

impl FieldKind {
    pub fn parse(s: &str) -> Option<FieldKind> {
        Some(match s.trim().to_lowercase().as_str() {
            "text" | "textbox" | "text-box" => FieldKind::Text,
            "check" | "checkbox" | "check-box" => FieldKind::CheckBox,
            "radio" | "radiobutton" | "radio-button" => FieldKind::Radio,
            "combo" | "combobox" | "combo-box" | "dropdown" | "drop-down" => FieldKind::ComboBox,
            "list" | "listbox" | "list-box" => FieldKind::ListBox,
            "signature" | "sign" | "sig" => FieldKind::Signature,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            FieldKind::Text => "text",
            FieldKind::CheckBox => "check",
            FieldKind::Radio => "radio",
            FieldKind::ComboBox => "combo",
            FieldKind::ListBox => "list",
            FieldKind::Signature => "signature",
        }
    }
}

/// A field to add.
#[derive(Clone, Debug, Default)]
pub struct NewField {
    pub kind: FieldKind,
    /// Its name (for radio buttons: the group's). Unique in the form;
    /// empty: the next free one of Text1, Check1, Radio1, Choice1, List1, Signature1.
    pub name: String,
    /// Page (0-based) and box (x, y, w, h as fractions of the displayed
    /// page, from its top left).
    pub page: usize,
    pub rect: [f32; 4],
    /// What a screen reader says of it (default: the name).
    pub tooltip: String,
    /// The value it starts with: text, the chosen option, or for check boxes
    /// and radio buttons anything but "" / "Off" to start selected.
    pub value: String,
    /// Choices of combo and list boxes.
    pub options: Vec<String>,
    /// Check boxes and radio buttons: the value when selected (default
    /// "Yes", or for radio buttons "1", "2" … in the group's order).
    pub export: String,
    pub multiline: bool,
    pub max_len: Option<usize>,
    pub required: bool,
    pub read_only: bool,
    /// Combo boxes: other text can be typed too.
    pub editable: bool,
    /// Text size in points; 0 fits the box.
    pub font_size: f32,
}

const READ_ONLY: i64 = 1;
const REQUIRED: i64 = 1 << 1;
const MULTILINE: i64 = 1 << 12;
const NO_TOGGLE_OFF: i64 = 1 << 14;
const RADIO: i64 = 1 << 15;
const COMBO: i64 = 1 << 17;
const EDIT: i64 = 1 << 18;

/// The full names of the form's fields, with their objects and kinds.
pub(crate) fn form_fields(doc: &lopdf::Document) -> Vec<(String, ObjectId, Vec<u8>, i64)> {
    let mut out = Vec::new();
    let Some(form) = doc.catalog().ok().and_then(|c| c.get(b"AcroForm").ok()).map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()) else { return out };
    let Some(fields) = form.get(b"Fields").ok().map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()) else { return out };
    let mut stack: Vec<(ObjectId, String, Vec<u8>, i64)> = fields.iter().rev().filter_map(|f| f.as_reference().ok()).map(|id| (id, String::new(), Vec::new(), 0)).collect();
    let mut seen = std::collections::HashSet::new();
    while let Some((id, parent, ft_parent, ff_parent)) = stack.pop() {
        if !seen.insert(id) || seen.len() > 50_000 {
            continue;
        }
        let Ok(d) = doc.get_dictionary(id) else { continue };
        let name = d.get(b"T").ok().and_then(|t| t.as_str().ok()).map(decode_text);
        let full = match (&name, parent.is_empty()) {
            (Some(n), true) => n.clone(),
            (Some(n), false) => format!("{parent}.{n}"),
            (None, _) => parent.clone(),
        };
        let ft = d.get(b"FT").ok().and_then(|o| o.as_name().ok()).map(|n| n.to_vec()).unwrap_or(ft_parent);
        let ff = d.get(b"Ff").ok().and_then(|o| o.as_i64().ok()).unwrap_or(ff_parent);
        if name.is_some() {
            out.push((full.clone(), id, ft.clone(), ff));
        }
        if let Ok(kids) = d.get(b"Kids").map(|o| deref(doc, o)).and_then(|o| o.as_array()) {
            stack.extend(kids.iter().rev().filter_map(|k| k.as_reference().ok()).map(|k| (k, full.clone(), ft.clone(), ff)));
        }
    }
    out
}

/// The form dictionary (made when there is none), changed by `f`.
pub(crate) fn with_form<R>(doc: &mut lopdf::Document, f: impl FnOnce(&mut lopdf::Document, &mut Dictionary) -> R) -> anyhow::Result<R> {
    let cat = doc.catalog()?.clone();
    match cat.get(b"AcroForm").ok().cloned() {
        Some(Object::Reference(fid)) => {
            let mut form = doc.get_dictionary(fid)?.clone();
            let r = f(doc, &mut form);
            *doc.get_dictionary_mut(fid)? = form;
            Ok(r)
        }
        Some(Object::Dictionary(mut form)) => {
            let r = f(doc, &mut form);
            doc.catalog_mut()?.set("AcroForm", form);
            Ok(r)
        }
        _ => {
            let mut form = Dictionary::new();
            form.set("Fields", Object::Array(Vec::new()));
            let r = f(doc, &mut form);
            let fid = doc.add_object(form);
            doc.catalog_mut()?.set("AcroForm", fid);
            Ok(r)
        }
    }
}

/// Adds `id` to the form's top-level fields.
pub(crate) fn add_to_fields(doc: &mut lopdf::Document, form: &mut Dictionary, id: ObjectId) {
    match form.get_mut(b"Fields") {
        Ok(Object::Array(a)) => {
            if !a.iter().any(|x| x.as_reference().ok() == Some(id)) {
                a.push(Object::Reference(id));
            }
        }
        Ok(Object::Reference(r)) => {
            let r = *r;
            if let Ok(Object::Array(a)) = doc.get_object_mut(r) {
                if !a.iter().any(|x| x.as_reference().ok() == Some(id)) {
                    a.push(Object::Reference(id));
                }
            }
        }
        _ => form.set("Fields", Object::Array(vec![Object::Reference(id)])),
    }
}

/// Adds widget `w` to the page's annotations (and tags it in a tagged file).
pub(crate) fn add_to_page(doc: &mut lopdf::Document, page_id: ObjectId, w: ObjectId) -> anyhow::Result<()> {
    let pd = doc.get_dictionary_mut(page_id)?;
    match pd.get(b"Annots").ok().cloned() {
        Some(Object::Reference(r)) => {
            if let Ok(Object::Array(a)) = doc.get_object_mut(r) {
                a.push(Object::Reference(w));
            }
        }
        Some(Object::Array(mut a)) => {
            a.push(Object::Reference(w));
            pd.set("Annots", Object::Array(a));
        }
        _ => pd.set("Annots", Object::Array(vec![Object::Reference(w)])),
    }
    if tags::is_tagged(doc) {
        doc.get_dictionary_mut(page_id)?.set("Tabs", Object::Name(b"S".to_vec()));
        tags::add_annot(doc, page_id, w, "Form");
    }
    Ok(())
}

/// The fonts fields name in their /DA: Helvetica and, for the check marks
/// viewers draw themselves, ZapfDingbats.
fn default_resources(doc: &mut lopdf::Document, form: &mut Dictionary) {
    let mut dr = form.get(b"DR").ok().map(|o| deref(doc, o).clone()).and_then(|o| o.as_dict().ok().cloned()).unwrap_or_default();
    let mut fonts = dr.get(b"Font").ok().map(|o| deref(doc, o).clone()).and_then(|o| o.as_dict().ok().cloned()).unwrap_or_default();
    for (key, base, enc) in [("Helv", "Helvetica", true), ("ZaDb", "ZapfDingbats", false)] {
        if fonts.has(key.as_bytes()) {
            continue;
        }
        let mut f = Dictionary::new();
        f.set("Type", Object::Name(b"Font".to_vec()));
        f.set("Subtype", Object::Name(b"Type1".to_vec()));
        f.set("BaseFont", Object::Name(base.as_bytes().to_vec()));
        if enc {
            f.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
        }
        fonts.set(key, doc.add_object(f));
    }
    dr.set("Font", fonts);
    form.set("DR", dr);
    if !form.has(b"DA") {
        form.set("DA", Object::string_literal("/Helv 0 Tf 0 g"));
    }
}

fn n(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.to_string() }
}

/// A form XObject of `w` × `h` drawing `ops`.
fn xobject(doc: &mut lopdf::Document, w: f64, h: f64, ops: String) -> ObjectId {
    let mut d = Dictionary::new();
    d.set("Type", Object::Name(b"XObject".to_vec()));
    d.set("Subtype", Object::Name(b"Form".to_vec()));
    d.set("BBox", Object::Array(vec![0.into(), 0.into(), Object::Real(w as f32), Object::Real(h as f32)]));
    d.set("Resources", Dictionary::new());
    doc.add_object(Stream::new(d, ops.into_bytes()))
}

/// A circle of radius `r` at (cx, cy), as Bézier curves.
fn circle(cx: f64, cy: f64, r: f64) -> String {
    let k = r * 0.552_284_75;
    format!(
        "{} {} m {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c h",
        n(cx + r), n(cy),
        n(cx + r), n(cy + k), n(cx + k), n(cy + r), n(cx), n(cy + r),
        n(cx - k), n(cy + r), n(cx - r), n(cy + k), n(cx - r), n(cy),
        n(cx - r), n(cy - k), n(cx - k), n(cy - r), n(cx), n(cy - r),
        n(cx + k), n(cy - r), n(cx + r), n(cy - k), n(cx + r), n(cy)
    )
}

const BORDER: &str = "0.45 0.5 0.6 RG";
const BACKGROUND: &str = "1 1 1 rg";
const MARK: &str = "0.1 0.1 0.1 rg";

/// The on and off appearances of a check box or radio button of w × h.
fn button_appearances(doc: &mut lopdf::Document, w: f64, h: f64, radio: bool) -> (ObjectId, ObjectId) {
    let s = w.min(h);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let frame = if radio {
        format!("q {BACKGROUND} {BORDER} 1 w {} B Q\n", circle(cx, cy, s / 2.0 - 0.5))
    } else {
        format!("q {BACKGROUND} {BORDER} 1 w 0.5 0.5 {} {} re B Q\n", n(w - 1.0), n(h - 1.0))
    };
    let mark = if radio {
        format!("q {MARK} {} f Q\n", circle(cx, cy, s * 0.22))
    } else {
        // A tick, as a stroked path.
        let p = |fx: f64, fy: f64| format!("{} {}", n(cx + (fx - 0.5) * s), n(cy + (fy - 0.5) * s));
        format!("q 0.1 0.1 0.1 RG {} w 1 J 1 j {} m {} l {} l S Q\n", n(s * 0.12), p(0.22, 0.52), p(0.42, 0.3), p(0.78, 0.74))
    };
    let on = xobject(doc, w, h, format!("{frame}{mark}"));
    let off = xobject(doc, w, h, frame);
    (on, off)
}

/// Adds `fields` to `input` and writes `output`. Returns their names.
pub fn add_form_fields(input: &Path, password: Option<&str>, fields: &[NewField], output: &Path, pdfium_path: Option<&Path>) -> anyhow::Result<Vec<String>> {
    if fields.is_empty() {
        bail!("no fields to add");
    }
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let prev = load_lopdf(&bytes, password)?;
    let mut doc = prev.clone();
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let mut existing = form_fields(&doc);
    let mut names = Vec::new();
    let mut fill = Vec::new();
    // Read-only text and choice fields: marked once their value is drawn.
    let mut lock_later = Vec::new();
    for f in fields {
        let name = match f.name.trim() {
            "" => {
                let prefix = match f.kind {
                    FieldKind::Text => "Text",
                    FieldKind::CheckBox => "Check",
                    FieldKind::Radio => "Radio",
                    FieldKind::ComboBox => "Choice",
                    FieldKind::ListBox => "List",
                    FieldKind::Signature => "Signature",
                };
                (1..).map(|k| format!("{prefix}{k}")).find(|n| !existing.iter().any(|e| &e.0 == n)).unwrap_or_default()
            }
            n => n.to_string(),
        };
        if name.contains('.') {
            bail!("“{name}”: a field's name cannot contain “.”");
        }
        let page_id = *pages.get(f.page).ok_or_else(|| anyhow!("there is no page {}", f.page + 1))?;
        let group = existing.iter().find(|e| e.0 == name).cloned();
        if let Some(g) = &group {
            if !(f.kind == FieldKind::Radio && g.2 == b"Btn" && g.3 & RADIO != 0) {
                bail!("there is already a field named “{name}”");
            }
        }
        let geo = Geometry::of(&doc, page_id);
        let r = geo.to_user(f.rect);
        let (w, h) = (r[2] - r[0], r[3] - r[1]);
        if w < 4.0 || h < 4.0 {
            bail!("“{name}”: the box is too small");
        }
        // Drawn upright on a turned page.
        let rot = geo.rotation();
        let (bw, bh) = if rot == 90 || rot == 270 { (h, w) } else { (w, h) };
        let tooltip = if f.tooltip.trim().is_empty() { name.clone() } else { f.tooltip.trim().to_string() };

        let mut wd = Dictionary::new();
        wd.set("Type", Object::Name(b"Annot".to_vec()));
        wd.set("Subtype", Object::Name(b"Widget".to_vec()));
        wd.set("Rect", Object::Array(r.iter().map(|v| Object::Real(*v as f32)).collect()));
        wd.set("P", page_id);
        wd.set("F", 4i64);
        let mut mk = Dictionary::new();
        mk.set("BC", Object::Array(vec![Object::Real(0.45), Object::Real(0.5), Object::Real(0.6)]));
        mk.set("BG", Object::Array(vec![1.into(), 1.into(), 1.into()]));
        if rot != 0 {
            mk.set("R", rot);
        }
        let mut bs = Dictionary::new();
        bs.set("W", 1i64);
        bs.set("S", Object::Name(b"S".to_vec()));
        wd.set("BS", bs);

        let mut ff = 0;
        if f.read_only {
            if matches!(f.kind, FieldKind::Text | FieldKind::ComboBox | FieldKind::ListBox) {
                lock_later.push(name.clone());
            } else {
                ff |= READ_ONLY;
            }
        }
        if f.required {
            ff |= REQUIRED;
        }
        let da = |size: f32, font: &str| Object::string_literal(format!("/{font} {} Tf 0 g", n(size as f64)));
        let mut field = Dictionary::new();
        match f.kind {
            FieldKind::Text => {
                field.set("FT", Object::Name(b"Tx".to_vec()));
                if f.multiline {
                    ff |= MULTILINE;
                }
                if let Some(m) = f.max_len {
                    field.set("MaxLen", m as i64);
                }
                field.set("DA", da(f.font_size, "Helv"));
                fill.push((name.clone(), f.value.clone()));
            }
            FieldKind::ComboBox | FieldKind::ListBox => {
                if f.options.is_empty() {
                    bail!("“{name}”: a {} box needs choices", if f.kind == FieldKind::ComboBox { "combo" } else { "list" });
                }
                field.set("FT", Object::Name(b"Ch".to_vec()));
                if f.kind == FieldKind::ComboBox {
                    ff |= COMBO;
                    if f.editable {
                        ff |= EDIT;
                    }
                }
                field.set("Opt", Object::Array(f.options.iter().map(|o| text_string(o)).collect()));
                field.set("DA", da(f.font_size, "Helv"));
                let value = if f.value.is_empty() && f.kind == FieldKind::ComboBox { f.options[0].clone() } else { f.value.clone() };
                if !value.is_empty() {
                    fill.push((name.clone(), value));
                } else {
                    fill.push((name.clone(), String::new()));
                }
            }
            FieldKind::CheckBox | FieldKind::Radio => {
                let radio = f.kind == FieldKind::Radio;
                let export = if !f.export.trim().is_empty() {
                    f.export.trim().to_string()
                } else if radio {
                    let count = group.as_ref().and_then(|g| doc.get_dictionary(g.1).ok()).and_then(|d| d.get(b"Kids").ok()).map(|k| deref(&doc, k)).and_then(|k| k.as_array().ok()).map_or(0, |k| k.len());
                    (count + 1).to_string()
                } else {
                    "Yes".into()
                };
                let export: String = export.chars().map(|c| if c.is_ascii_alphanumeric() || "-_".contains(c) { c } else { '_' }).collect();
                let (on, off) = button_appearances(&mut doc, bw, bh, radio);
                let mut normal = Dictionary::new();
                normal.set(export.as_str(), on);
                normal.set("Off", off);
                let mut ap = Dictionary::new();
                ap.set("N", normal);
                wd.set("AP", ap);
                mk.set("CA", Object::string_literal(if radio { "l" } else { "4" }));
                let selected = !f.value.trim().is_empty() && !f.value.trim().eq_ignore_ascii_case("off");
                wd.set("AS", Object::Name(if selected { export.clone().into_bytes() } else { b"Off".to_vec() }));
                field.set("FT", Object::Name(b"Btn".to_vec()));
                field.set("DA", da(0.0, "ZaDb"));
                if radio {
                    ff |= RADIO | NO_TOGGLE_OFF;
                }
                if selected {
                    field.set("V", Object::Name(export.into_bytes()));
                }
            }
            FieldKind::Signature => {
                field.set("FT", Object::Name(b"Sig".to_vec()));
                let mut ap = Dictionary::new();
                let frame = format!("q 0.97 0.97 1 rg {BORDER} 1 w 0.5 0.5 {} {} re B Q\nq {BORDER} 0.75 w {} {} m {} {} l S Q\n", n(bw - 1.0), n(bh - 1.0), n(bw * 0.06), n(bh * 0.28), n(bw * 0.94), n(bh * 0.28));
                ap.set("N", xobject(&mut doc, bw, bh, frame));
                wd.set("AP", ap);
            }
        }
        wd.set("MK", mk);
        if ff != 0 {
            field.set("Ff", ff);
        }

        let w_id;
        match &group {
            Some(g) => {
                // Another button of an existing radio group.
                if let Some(Object::Name(v)) = field.get(b"V").ok().cloned() {
                    let kids: Vec<ObjectId> = doc.get_dictionary(g.1)?.get(b"Kids").ok().map(|k| deref(&doc, k)).and_then(|k| k.as_array().ok()).map(|a| a.iter().filter_map(|x| x.as_reference().ok()).collect()).unwrap_or_default();
                    for k in kids {
                        doc.get_dictionary_mut(k)?.set("AS", Object::Name(b"Off".to_vec()));
                    }
                    doc.get_dictionary_mut(g.1)?.set("V", Object::Name(v));
                }
                wd.set("Parent", g.1);
                w_id = doc.add_object(wd);
                let gd = doc.get_dictionary_mut(g.1)?;
                match gd.get_mut(b"Kids") {
                    Ok(Object::Array(a)) => a.push(Object::Reference(w_id)),
                    _ => gd.set("Kids", Object::Array(vec![Object::Reference(w_id)])),
                }
            }
            None if f.kind == FieldKind::Radio => {
                // The group, with this button as its first kid.
                field.set("T", text_string(&name));
                field.set("TU", text_string(&tooltip));
                let gid = doc.add_object(field.clone());
                wd.set("Parent", gid);
                w_id = doc.add_object(wd);
                doc.get_dictionary_mut(gid)?.set("Kids", Object::Array(vec![Object::Reference(w_id)]));
                with_form(&mut doc, |doc, form| {
                    add_to_fields(doc, form, gid);
                    default_resources(doc, form);
                })?;
                existing.push((name.clone(), gid, b"Btn".to_vec(), RADIO | NO_TOGGLE_OFF));
            }
            None => {
                // Field and widget in one.
                for (k, v) in field.iter() {
                    wd.set(k.clone(), v.clone());
                }
                wd.set("T", text_string(&name));
                wd.set("TU", text_string(&tooltip));
                w_id = doc.add_object(wd);
                with_form(&mut doc, |doc, form| {
                    add_to_fields(doc, form, w_id);
                    default_resources(doc, form);
                })?;
                let ft = if f.kind == FieldKind::Signature { b"Sig".to_vec() } else { Vec::new() };
                existing.push((name.clone(), w_id, ft, ff));
            }
        }
        // The widget of a radio button describes itself too.
        if f.kind == FieldKind::Radio {
            let export = doc.get_dictionary(w_id)?.get(b"AP").ok().and_then(|a| a.as_dict().ok()).and_then(|a| a.get(b"N").ok()).and_then(|n| n.as_dict().ok()).and_then(|n| n.iter().map(|(k, _)| String::from_utf8_lossy(k).into_owned()).find(|k| k != "Off")).unwrap_or_default();
            let tip = if f.tooltip.trim().is_empty() { format!("{name}: {export}") } else { tooltip.clone() };
            doc.get_dictionary_mut(w_id)?.set("TU", text_string(&tip));
        }
        add_to_page(&mut doc, page_id, w_id)?;
        if f.kind == FieldKind::Signature {
            with_form(&mut doc, |_, form| {
                let flags = form.get(b"SigFlags").ok().and_then(|o| o.as_i64().ok()).unwrap_or(0);
                form.set("SigFlags", flags | 1);
            })?;
        }
        names.push(name);
    }
    conform::touch(&mut doc);

    if fill.is_empty() {
        return super::save_incremental(bytes, prev, doc, output).map(|_| names);
    }
    // Text and choice fields get their appearance as filling them does.
    let tmp = output.with_file_name(format!(".{}-fields.pdf", output.file_stem().unwrap_or_default().to_string_lossy()));
    super::save_incremental(bytes, prev, doc, &tmp)?;
    let result = (|| {
        let items = super::annotation_texts(&tmp, password, None)?;
        let edits: Vec<TextEdit> = fill
            .iter()
            .filter_map(|(name, value)| items.iter().find(|i| &i.name == name).map(|i| TextEdit::AnnotationText { page: i.page, annot: i.annot, text: value.clone() }))
            .collect();
        super::apply_edits(&tmp, password, &edits, output, pdfium_path)
    })();
    let _ = std::fs::remove_file(&tmp);
    result?;
    if !lock_later.is_empty() {
        let bytes = std::fs::read(output)?;
        let prev = load_lopdf(&bytes, password)?;
        let mut doc = prev.clone();
        for (name, id, _, ff) in form_fields(&doc) {
            if lock_later.contains(&name) {
                doc.get_dictionary_mut(id)?.set("Ff", ff | READ_ONLY);
            }
        }
        super::save_incremental(bytes, prev, doc, output)?;
    }
    Ok(names)
}
