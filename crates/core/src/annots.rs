//! Document navigation and interactive content: the outline (bookmarks),
//! link destinations, review annotations and form fields.

use pdfium_render::prelude::*;

use crate::extract::PageTransform;
use crate::model::*;

/// One entry of the PDF outline.
#[derive(Clone, Debug)]
pub struct OutlineEntry {
    pub title: String,
    /// 0 = top level.
    pub level: usize,
    pub page: usize,
    /// Target position on the page (points from the top), if given.
    pub y: Option<f32>,
}

/// Page index and (x, y) position (in that page's top-down coordinates) of a destination.
pub fn dest_target(document: &PdfDocument, dest: &PdfDestination) -> Option<(usize, Option<f32>, Option<f32>)> {
    let page = dest.page_index().ok()? as usize;
    let (x, y) = match dest.view_settings().ok()? {
        PdfDestinationViewSettings::SpecificCoordinatesAndZoom(x, y, _) => (x.map(|v| v.value), y.map(|v| v.value)),
        PdfDestinationViewSettings::FitPageHorizontallyToWindow(y) | PdfDestinationViewSettings::FitBoundsHorizontallyToWindow(y) => (None, y.map(|v| v.value)),
        PdfDestinationViewSettings::FitPageToRectangle(r) => (Some(r.left().value), Some(r.top().value)),
        _ => (None, None),
    };
    if y.is_none() && x.is_none() {
        return Some((page, None, None));
    }
    let target = document.pages().get(page as i32).ok()?;
    let tf = PageTransform::for_text(&target);
    let (px, py) = tf.point(x.unwrap_or(0.0), y.unwrap_or(0.0));
    Some((page, x.map(|_| px), y.map(|_| py)))
}

/// Encodes a link target for later resolution (after layout).
pub fn dest_link(page: usize, x: Option<f32>, y: Option<f32>) -> String {
    format!("#dest:{page}:{}:{}", x.map(|v| format!("{v:.1}")).unwrap_or_default(), y.map(|v| format!("{v:.1}")).unwrap_or_default())
}

/// Parses a link produced by [`dest_link`].
pub fn parse_dest_link(link: &str) -> Option<(usize, Option<f32>, Option<f32>)> {
    let rest = link.strip_prefix("#dest:")?;
    let mut it = rest.split(':');
    let page = it.next()?.parse().ok()?;
    let x = it.next().and_then(|v| v.parse().ok());
    let y = it.next().and_then(|v| v.parse().ok());
    Some((page, x, y))
}

/// The document outline, flattened in order.
pub fn outline(document: &PdfDocument) -> Vec<OutlineEntry> {
    fn walk(document: &PdfDocument, bm: PdfBookmark, level: usize, out: &mut Vec<OutlineEntry>, budget: &mut usize) {
        let mut cur = Some(bm);
        while let Some(b) = cur {
            if *budget == 0 {
                return;
            }
            *budget -= 1;
            let target = match b.destination() {
                Some(d) => dest_target(document, &d),
                None => b.action().and_then(|a| a.as_local_destination_action().and_then(|l| l.destination().ok()).and_then(|d| dest_target(document, &d))),
            };
            if let (Some(title), Some(target)) = (b.title(), target) {
                {
                    let (page, _, y) = target;
                    let title = title.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
                    if !title.is_empty() {
                        out.push(OutlineEntry { title, level, page, y });
                    }
                }
            }
            if let Some(child) = b.first_child() {
                if level < 8 {
                    walk(document, child, level + 1, out, budget);
                }
            }
            cur = b.next_sibling();
        }
    }
    let mut out = Vec::new();
    let mut budget = 5000;
    if let Some(root) = document.bookmarks().root() {
        walk(document, root, 0, &mut out, &mut budget);
    }
    out
}

/// PDF date ("D:20240131123000+01'00'") to ISO 8601.
pub fn pdf_date(s: &str) -> Option<String> {
    let d: String = s.trim().trim_start_matches("D:").chars().take_while(|c| c.is_ascii_digit()).collect();
    if d.len() < 8 {
        return None;
    }
    let part = |a: usize, b: usize, def: &str| d.get(a..b).unwrap_or(def).to_string();
    Some(format!("{}-{}-{}T{}:{}:{}Z", part(0, 4, "2000"), part(4, 6, "01"), part(6, 8, "01"), part(8, 10, "00"), part(10, 12, "00"), part(12, 14, "00")))
}

fn clean(s: Option<String>) -> String {
    s.unwrap_or_default().replace('\r', "\n").trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string()
}

/// What the PDF file says about an annotation that PDFium does not report
/// safely: its colours and, for free text, its text style and frame.
#[derive(Clone, Debug, Default)]
pub struct AnnotDetail {
    pub subtype: String,
    /// /C: the mark's colour (the background of a free-text box).
    pub color: Option<Rgb>,
    /// /IC: the interior (background) colour.
    pub interior: Option<Rgb>,
    /// Text style of a free-text box from /DS and /DA.
    pub font: Option<String>,
    pub size: Option<f32>,
    pub text_color: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    /// Border colour from /DA (`RG`) and width from /BS or /Border.
    pub border_color: Option<Rgb>,
    pub border_width: Option<f32>,
    /// /Q or `text-align`: 0 left, 1 centre, 2 right.
    pub align: u8,
    /// A callout (with a leader line) or another intent not drawn as a plain box.
    pub callout: bool,
}

/// The annotations of every page in the order of its /Annots array (the
/// order PDFium lists them in).
pub fn read_details(path: &std::path::Path, password: Option<&str>) -> Option<Vec<Vec<AnnotDetail>>> {
    use lopdf::{Document, Object};
    // Objects are read as they are asked for when the file allows it (not
    // the whole file: only pages and their annotations are looked at).
    enum Source {
        Heads(Box<crate::edit::lazy::Heads>),
        Whole(Box<Document>),
    }
    let mut source = match crate::edit::lazy::Heads::open(path, password) {
        Some(h) => Source::Heads(Box::new(h)),
        None => {
            let bytes = std::fs::read(path).ok()?;
            Source::Whole(Box::new(match password {
                Some(p) => Document::load_mem_with_options(&bytes, lopdf::LoadOptions::with_password(p)).ok()?,
                None => Document::load_mem(&bytes).ok()?,
            }))
        }
    };
    let pages: Vec<lopdf::ObjectId> = match &source {
        Source::Heads(h) => h.pages().to_vec(),
        Source::Whole(doc) => doc.get_pages().into_values().collect(),
    };
    let source = std::cell::RefCell::new(&mut source);
    let get = |id: lopdf::ObjectId| -> Option<Object> {
        match &mut **source.borrow_mut() {
            Source::Heads(h) => h.get(id),
            Source::Whole(doc) => doc.get_object(id).ok().cloned(),
        }
    };
    let deref = |o: &'_ Object| -> Option<Object> {
        match o {
            Object::Reference(id) => get(*id),
            o => Some(o.clone()),
        }
    };
    let color = |o: Option<Object>| -> Option<Rgb> {
        let a = o?.as_array().ok()?.iter().filter_map(|v| v.as_float().ok().or_else(|| v.as_i64().ok().map(|i| i as f32))).collect::<Vec<f32>>();
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        match a.as_slice() {
            [g] => Some(Rgb(c(*g), c(*g), c(*g))),
            [r, g, b] => Some(Rgb(c(*r), c(*g), c(*b))),
            [cy, m, y, k] => Some(Rgb(c((1.0 - cy) * (1.0 - k)), c((1.0 - m) * (1.0 - k)), c((1.0 - y) * (1.0 - k)))),
            _ => None,
        }
    };
    let mut out = Vec::new();
    for page_id in pages {
        let mut list = Vec::new();
        let annots = get(page_id).and_then(|p| p.as_dict().ok().and_then(|p| p.get(b"Annots").ok()).and_then(&deref));
        for a in annots.as_ref().and_then(|a| a.as_array().ok()).into_iter().flatten() {
            let Some(Object::Dictionary(d)) = deref(a) else {
                list.push(AnnotDetail::default());
                continue;
            };
            let get = |k: &[u8]| d.get(k).ok().and_then(&deref);
            let text = |k: &[u8]| get(k).and_then(|o| o.as_str().ok().map(pdf_text));
            let mut det = AnnotDetail {
                subtype: get(b"Subtype").and_then(|o| o.as_name().ok().map(|n| String::from_utf8_lossy(n).into_owned())).unwrap_or_default(),
                color: color(get(b"C")),
                interior: color(get(b"IC")),
                ..Default::default()
            };
            if det.subtype == "FreeText" {
                if let Some(da) = text(b"DA") {
                    default_appearance(&da, &mut det);
                }
                if let Some(ds) = text(b"DS") {
                    default_style(&ds, &mut det);
                }
                det.align = get(b"Q").and_then(|o| o.as_i64().ok()).map(|q| q.clamp(0, 2) as u8).unwrap_or(det.align);
                let bs = get(b"BS").and_then(|o| o.as_dict().ok().and_then(|b| b.get(b"W").ok().and_then(|w| w.as_float().ok().or_else(|| w.as_i64().ok().map(|i| i as f32)))));
                let border = get(b"Border").and_then(|o| o.as_array().ok().and_then(|a| a.get(2).and_then(|w| w.as_float().ok().or_else(|| w.as_i64().ok().map(|i| i as f32)))));
                det.border_width = bs.or(border);
                let intent = get(b"IT").and_then(|o| o.as_name().ok().map(|n| n.to_vec()));
                det.callout = get(b"CL").is_some() || intent.as_deref() == Some(b"FreeTextCallout".as_slice());
            }
            list.push(det);
        }
        out.push(list);
    }
    Some(out)
}

/// A PDF text string (UTF-16 with a byte order mark, or PDFDocEncoding read as Latin-1).
fn pdf_text(b: &[u8]) -> String {
    if b.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = b[2..].as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
        String::from_utf16_lossy(&units)
    } else {
        b.iter().map(|&c| c as char).collect()
    }
}

/// Reads `/Helv 12 Tf 0 0 1 rg 1 0 0 RG` (a default appearance string).
fn default_appearance(da: &str, det: &mut AnnotDetail) {
    let toks: Vec<&str> = da.split_whitespace().collect();
    let num = |t: &str| t.parse::<f32>().ok();
    let rgb = |v: &[f32]| {
        let c = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
        match v {
            [g] => Some(Rgb(c(*g), c(*g), c(*g))),
            [r, g, b] => Some(Rgb(c(*r), c(*g), c(*b))),
            [cy, m, y, k] => Some(Rgb(c((1.0 - cy) * (1.0 - k)), c((1.0 - m) * (1.0 - k)), c((1.0 - y) * (1.0 - k)))),
            _ => None,
        }
    };
    for (i, t) in toks.iter().enumerate() {
        let args = |n: usize| -> Option<Vec<f32>> { (i >= n).then(|| toks[i - n..i].iter().filter_map(|t| num(t)).collect::<Vec<f32>>()).filter(|v| v.len() == n) };
        match *t {
            "Tf" if i >= 2 => {
                det.size = num(toks[i - 1]).filter(|s| *s > 0.0).or(det.size);
                det.font = Some(toks[i - 2].trim_start_matches('/').to_string());
            }
            "rg" => det.text_color = args(3).and_then(|v| rgb(&v)).or(det.text_color),
            "g" => det.text_color = args(1).and_then(|v| rgb(&v)).or(det.text_color),
            "k" => det.text_color = args(4).and_then(|v| rgb(&v)).or(det.text_color),
            "RG" => det.border_color = args(3).and_then(|v| rgb(&v)).or(det.border_color),
            "G" => det.border_color = args(1).and_then(|v| rgb(&v)).or(det.border_color),
            _ => {}
        }
    }
}

/// Reads a default style string (CSS): `font: italic bold 12pt Helvetica;
/// text-align:left; color:#1F3A93`.
fn default_style(ds: &str, det: &mut AnnotDetail) {
    for decl in ds.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        let size = |t: &str| t.strip_suffix("pt").or_else(|| t.strip_suffix("px")).unwrap_or(t).parse::<f32>().ok().filter(|s| *s > 0.0);
        match k.as_str() {
            "font" => {
                // Style and weight words, then the size, then the family.
                let mut words = v.split_whitespace().peekable();
                while let Some(w) = words.peek() {
                    match w.to_ascii_lowercase().as_str() {
                        "italic" | "oblique" => det.italic = true,
                        "bold" => det.bold = true,
                        "normal" => {}
                        _ => break,
                    }
                    words.next();
                }
                if let Some(s) = words.peek().and_then(|w| size(w)) {
                    det.size = Some(s);
                    words.next();
                }
                let family: Vec<&str> = words.collect();
                if !family.is_empty() {
                    det.font = Some(family.join(" ").split(',').next().unwrap_or("").trim_matches(['\'', '"']).to_string());
                }
            }
            "font-size" => det.size = size(v).or(det.size),
            "font-family" => det.font = Some(v.split(',').next().unwrap_or("").trim_matches(['\'', '"', ' ']).to_string()),
            "font-weight" => det.bold = v.eq_ignore_ascii_case("bold") || v.parse::<u32>().is_ok_and(|w| w >= 600),
            "font-style" => det.italic = v.eq_ignore_ascii_case("italic") || v.eq_ignore_ascii_case("oblique"),
            "color" => det.text_color = parse_hex(v).or(det.text_color),
            "text-align" => {
                det.align = match v.to_ascii_lowercase().as_str() {
                    "center" => 1,
                    "right" => 2,
                    _ => 0,
                }
            }
            _ => {}
        }
    }
}

fn parse_hex(v: &str) -> Option<Rgb> {
    let h = v.trim().strip_prefix('#')?;
    let n = u32::from_str_radix(h, 16).ok()?;
    match h.len() {
        6 => Some(Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)),
        3 => Some(Rgb(((n >> 8) & 15) as u8 * 17, ((n >> 4) & 15) as u8 * 17, (n & 15) as u8 * 17)),
        _ => None,
    }
}

/// The Word font for an annotation's font name (`Helv`, `TiRo`, `Cour` are
/// the AcroForm abbreviations).
fn annotation_font(name: Option<&str>) -> String {
    match name.unwrap_or("Helvetica") {
        "Helv" | "" => "Arial".into(),
        "TiRo" => "Times New Roman".into(),
        "Cour" => "Courier New".into(),
        n => crate::fonts::analyse_font_name(n).family,
    }
}

/// What the page's annotations contributed: rectangles to draw as overlays.
pub struct AnnotationResult {
    /// Graphic annotations (ink, shapes, stamps …) to rasterise as overlays.
    pub overlays: Vec<Rect>,
}

/// Reads review annotations and form fields of a page into `raw`:
/// comments, markup formatting on the glyphs, form controls (as placeholder
/// glyphs) and the areas of graphic annotations.
pub fn extract_annotations(page: &PdfPage, tf: &PageTransform, raw: &mut RawPage, details: Option<&[AnnotDetail]>) -> AnnotationResult {
    let mut overlays = Vec::new();
    for (index, annot) in page.annotations().iter().enumerate() {
        let ty = annot.annotation_type();
        // What lopdf read for the same annotation, if it is the same kind.
        let subtype = match ty {
            PdfPageAnnotationType::Highlight => "Highlight",
            PdfPageAnnotationType::Underline => "Underline",
            PdfPageAnnotationType::Squiggly => "Squiggly",
            PdfPageAnnotationType::Strikeout => "StrikeOut",
            PdfPageAnnotationType::FreeText => "FreeText",
            _ => "",
        };
        let detail = details.and_then(|d| d.get(index)).filter(|d| !subtype.is_empty() && d.subtype == subtype);
        if annot.is_hidden() {
            continue;
        }
        let Ok(bounds) = annot.bounds() else { continue };
        let bbox = tf.rect(&bounds);
        let contents = clean(annot.contents());
        let author = clean(annot.creator());
        let date = annot.modification_date().or_else(|| annot.creation_date()).and_then(|d| pdf_date(&d));
        let comment = |raw: &mut RawPage, bbox: Rect| {
            if !contents.is_empty() {
                raw.comments.push(RawComment { bbox, author: author.clone(), text: contents.clone(), date: date.clone() });
            }
        };
        match ty {
            PdfPageAnnotationType::Link | PdfPageAnnotationType::Popup | PdfPageAnnotationType::Unknown => {}
            // Sticky notes become Word comments (their icon is not drawn).
            PdfPageAnnotationType::Text => comment(raw, bbox),
            PdfPageAnnotationType::Highlight | PdfPageAnnotationType::Underline | PdfPageAnnotationType::Squiggly | PdfPageAnnotationType::Strikeout => {
                let mut quads: Vec<Rect> = annot.attachment_points().iter().map(|q| tf.rect(&q.to_rect())).collect();
                if quads.is_empty() {
                    quads.push(bbox);
                }
                // Not `stroke_color()`: for annotations with appearance streams
                // pdfium-render falls back to a page-object call that crashes
                // PDFium. The colour comes from the file (lopdf) instead.
                let mark_color = detail.and_then(|d| d.color);
                let color = mark_color.unwrap_or(Rgb(255, 255, 0));
                let mut new_styles = Vec::new();
                for (gi, g) in raw.glyphs.iter().enumerate() {
                    if quads.iter().any(|q| q.expand(0.5).contains_point(g.bbox.cx(), g.bbox.cy())) {
                        let mut st = raw.styles[g.style].clone();
                        match ty {
                            PdfPageAnnotationType::Highlight => st.highlight = Some(color),
                            PdfPageAnnotationType::Strikeout => st.strike = true,
                            _ => {
                                st.underline = true;
                                st.underline_color = mark_color.filter(|c| *c != st.color);
                                st.underline_wavy = ty == PdfPageAnnotationType::Squiggly;
                            }
                        }
                        new_styles.push((gi, st));
                    }
                }
                for (gi, st) in new_styles {
                    let id = raw.style_id(st);
                    raw.glyphs[gi].style = id;
                }
                let area = quads.iter().skip(1).fold(quads[0], |a, q| a.union(q));
                comment(raw, area);
            }
            PdfPageAnnotationType::Widget => {
                if !add_form_field(&annot, bbox, raw) {
                    overlays.push(bbox);
                }
            }
            PdfPageAnnotationType::FreeText if detail.is_some_and(|d| !d.callout) && !contents.trim().is_empty() => {
                raw.annotation_boxes.push(free_text_box(&contents, bbox, detail.unwrap()));
            }
            _ => {
                // Ink, shapes, stamps, callouts …: drawn over the page.
                overlays.push(bbox);
                if ty != PdfPageAnnotationType::FreeText {
                    comment(raw, bbox);
                }
            }
        }
    }
    AnnotationResult { overlays }
}

/// A free-text annotation as an editable text box with its frame.
fn free_text_box(text: &str, bbox: Rect, d: &AnnotDetail) -> TextBox {
    let font = annotation_font(d.font.as_deref());
    let style = TextStyle {
        generic: crate::fonts::generic_of(&font),
        font,
        size: d.size.unwrap_or(12.0).clamp(4.0, 72.0),
        bold: d.bold,
        italic: d.italic,
        color: d.text_color.unwrap_or(Rgb::BLACK),
        ..Default::default()
    };
    let mut inlines = Vec::new();
    for (i, line) in text.replace("\r\n", "\n").split(['\r', '\n']).enumerate() {
        if i > 0 {
            inlines.push(Inline::LineBreak);
        }
        if !line.is_empty() {
            inlines.push(Inline::Text { text: line.to_string(), style: style.clone(), link: None, pdf_width: 0.0, pdf_tracking: 0.0 });
        }
    }
    let width = d.border_width.unwrap_or(1.0).max(0.0);
    TextBox {
        inlines,
        cx: bbox.cx(),
        cy: bbox.cy(),
        width: bbox.width(),
        height: bbox.height(),
        fill: d.interior.or(d.color),
        border: (width > 0.0).then(|| (d.border_color.or(d.text_color).unwrap_or(Rgb::BLACK), width)),
        wrap: true,
        inset: width + 2.0,
        align: match d.align {
            1 => Align::Center,
            2 => Align::Right,
            _ => Align::Left,
        },
        annotation: true,
        ..Default::default()
    }
}

/// Adds a form field as a placeholder glyph standing where the widget is.
fn add_form_field(annot: &PdfPageAnnotation, bbox: Rect, raw: &mut RawPage) -> bool {
    let Some(field) = annot.as_form_field() else { return false };
    let name = field.name().unwrap_or_default();
    let kind = match field.field_type() {
        PdfFormFieldType::Text => {
            let f = field.as_text_field().unwrap();
            ControlKind::Text { value: f.value().unwrap_or_default(), multiline: f.is_multiline() }
        }
        PdfFormFieldType::Checkbox => ControlKind::Check { checked: field.as_checkbox_field().and_then(|f| f.is_checked().ok()).unwrap_or(false) },
        PdfFormFieldType::RadioButton => ControlKind::Check { checked: field.as_radio_button_field().and_then(|f| f.is_checked().ok()).unwrap_or(false) },
        PdfFormFieldType::ComboBox => {
            let f = field.as_combo_box_field().unwrap();
            ControlKind::Dropdown { items: f.options().iter().filter_map(|o| o.label().cloned()).collect(), value: f.value().unwrap_or_default() }
        }
        PdfFormFieldType::ListBox => {
            let f = field.as_list_box_field().unwrap();
            ControlKind::Dropdown { items: f.options().iter().filter_map(|o| o.label().cloned()).collect(), value: f.value().unwrap_or_default() }
        }
        _ => return false,
    };
    if bbox.width() < 2.0 || bbox.height() < 2.0 {
        return false;
    }
    let index = raw.fields.len();
    let Some(ch) = char::from_u32(CONTROL_BASE + index as u32) else { return false };
    raw.fields.push(FormControl { name: name.trim_matches('\0').to_string(), kind, width: bbox.width() });
    // The placeholder sits on a text line of a sensible size inside the widget.
    let size = (bbox.height() * 0.7).clamp(6.0, 12.0);
    let style = TextStyle { font: "Arial".into(), size, generic: Generic::Sans, ..Default::default() };
    let style = raw.style_id(style);
    let baseline = (bbox.cy() + 0.35 * size).min(bbox.y1);
    raw.glyphs.push(Glyph {
        ch,
        bbox: Rect::new(bbox.x0, baseline - 0.8 * size, bbox.x1, baseline + 0.2 * size),
        baseline,
        style,
        space_before: true,
        link: None,
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_text_styles() {
        let mut d = AnnotDetail::default();
        default_appearance("/Helv 11 Tf 0 0 1 rg 1 0 0 RG", &mut d);
        assert_eq!((d.font.as_deref(), d.size, d.text_color, d.border_color), (Some("Helv"), Some(11.0), Some(Rgb(0, 0, 255)), Some(Rgb(255, 0, 0))));
        default_style("font: italic bold 12pt Helvetica,sans-serif;text-align:center;color:#1F3A93", &mut d);
        assert_eq!((d.font.as_deref(), d.size, d.text_color, d.bold, d.italic, d.align), (Some("Helvetica"), Some(12.0), Some(Rgb(0x1f, 0x3a, 0x93)), true, true, 1));
        assert_eq!(annotation_font(Some("Helv")), "Arial");
        assert_eq!(annotation_font(Some("TiRo")), "Times New Roman");
        assert_eq!(pdf_text(&[0xFE, 0xFF, 0, b'h', 0, b'i']), "hi");
    }

    #[test]
    fn dates_and_links() {
        assert_eq!(pdf_date("D:20240131123005+01'00'").as_deref(), Some("2024-01-31T12:30:05Z"));
        assert_eq!(pdf_date("D:2024").as_deref(), None);
        let l = dest_link(3, None, Some(120.0));
        assert_eq!(parse_dest_link(&l), Some((3, None, Some(120.0))));
    }
}
