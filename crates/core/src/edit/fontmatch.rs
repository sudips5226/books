//! Choosing the installed font that looks most like a font of the PDF, for
//! letters the PDF's font does not have: the widths of its letters (fonts
//! with the same proportions set text to the same length), its weight,
//! x-height and cap height, and whether it is italic, serif or monospaced.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use super::fonts::{deref, obj_num, Ctx, FontMeta};

/// Letters compared by width.
const SAMPLE: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// What a font looks like, as far as can be told from its metrics.
#[derive(Clone, Debug, Default)]
pub(crate) struct FontSig {
    /// Advance widths (em) of sample characters.
    pub widths: HashMap<char, f64>,
    pub weight: Option<f64>,
    pub x_height: Option<f64>,
    pub cap_height: Option<f64>,
    pub italic: bool,
    pub serif: Option<bool>,
    pub mono: bool,
}

impl FontSig {
    /// How different `other` looks (0 = the same; lower is closer).
    pub fn distance(&self, other: &FontSig) -> f64 {
        let mut d = 0.0;
        let common: Vec<(f64, f64)> = self.widths.iter().filter_map(|(c, w)| other.widths.get(c).map(|v| (*w, *v))).filter(|(a, _)| *a > 0.0).collect();
        if common.len() >= 5 {
            let mean: f64 = common.iter().map(|(a, b)| (a - b).abs() / a.max(0.1)).sum::<f64>() / common.len() as f64;
            d += 4.0 * mean;
        } else {
            d += 0.4;
        }
        if let (Some(a), Some(b)) = (self.weight, other.weight) {
            d += (a - b).abs() / 400.0;
        }
        if let (Some(a), Some(b)) = (self.x_height, other.x_height) {
            d += (a - b).abs() / 0.1 * 0.3;
        }
        if let (Some(a), Some(b)) = (self.cap_height, other.cap_height) {
            d += (a - b).abs() / 0.1 * 0.2;
        }
        if let (Some(a), Some(b)) = (self.serif, other.serif) {
            if a != b {
                d += 0.6;
            }
        }
        if self.mono != other.mono {
            d += 1.0;
        }
        if self.italic != other.italic {
            d += 0.4;
        }
        d
    }
}

/// Weight from a font descriptor's vertical stem width.
fn weight_of_stem(stem: f64) -> f64 {
    match stem {
        s if s < 60.0 => 300.0,
        s if s < 100.0 => 400.0,
        s if s < 125.0 => 500.0,
        s if s < 145.0 => 600.0,
        _ => 700.0,
    }
}

/// The signature of a font of the PDF.
pub(crate) fn sig_of_meta(ctx: &mut Ctx, doc: &lopdf::Document, meta: &FontMeta) -> FontSig {
    let mut sig = FontSig { italic: meta.italic, ..Default::default() };
    // Widths of characters the font is known to draw.
    let learned = ctx.learned.get(&meta.key).map(|l| l.codes.clone()).unwrap_or_default();
    for c in SAMPLE.chars() {
        let code = learned.get(&c).cloned().or_else(|| super::fonts::encode_simple(doc, meta, c));
        if let Some(code) = code {
            if let Some(w) = meta.widths.get(&super::fonts::code_value(&code)) {
                if *w > 0.0 {
                    sig.widths.insert(c, *w);
                }
            }
        }
    }
    // The font descriptor (of the descendant font for composite fonts).
    let fd = meta
        .dict
        .get(b"FontDescriptor")
        .ok()
        .or_else(|| {
            let d = deref(doc, meta.dict.get(b"DescendantFonts").ok()?).as_array().ok()?.first()?;
            deref(doc, d).as_dict().ok()?.get(b"FontDescriptor").ok()
        })
        .map(|o| deref(doc, o))
        .and_then(|o| o.as_dict().ok());
    if let Some(fd) = fd {
        let num = |k: &[u8]| fd.get(k).ok().and_then(|o| obj_num(doc, o));
        let flags = num(b"Flags").unwrap_or(0.0) as i64;
        sig.mono = flags & 1 != 0;
        sig.serif = Some(flags & 2 != 0);
        sig.italic |= flags & 64 != 0 || num(b"ItalicAngle").is_some_and(|a| a.abs() > 3.0);
        sig.weight = num(b"FontWeight").or_else(|| num(b"StemV").map(weight_of_stem));
        sig.x_height = num(b"XHeight").filter(|v| *v > 0.0).map(|v| v / 1000.0);
        sig.cap_height = num(b"CapHeight").filter(|v| *v > 0.0).map(|v| v / 1000.0);
    }
    if meta.bold && sig.weight.is_none_or(|w| w < 600.0) {
        sig.weight = Some(700.0);
    }
    // An embedded TrueType/OpenType program knows better.
    if let Some(face) = meta.program.as_ref().and_then(|p| ttf_parser::Face::parse(p, 0).ok()) {
        let upem = face.units_per_em() as f64;
        sig.weight = Some(face.weight().to_number() as f64);
        sig.x_height = face.x_height().map(|v| v as f64 / upem).or(sig.x_height);
        sig.cap_height = face.capital_height().map(|v| v as f64 / upem).or(sig.cap_height);
    }
    if sig.serif.is_none() || meta.dict.get(b"FontDescriptor").is_err() {
        match crate::fonts::generic_of(if meta.family.is_empty() { &meta.base } else { &meta.family }) {
            crate::model::Generic::Serif => sig.serif = Some(true),
            crate::model::Generic::Sans => sig.serif = Some(false),
            crate::model::Generic::Mono => sig.mono = true,
            _ => {}
        }
    }
    sig
}

fn sig_of_face(face: &ttf_parser::Face, family: &str) -> FontSig {
    let upem = face.units_per_em() as f64;
    let mut widths = HashMap::new();
    for c in SAMPLE.chars() {
        if let Some(g) = face.glyph_index(c) {
            if let Some(a) = face.glyph_hor_advance(g) {
                widths.insert(c, a as f64 / upem);
            }
        }
    }
    let serif = match crate::fonts::generic_of(family) {
        crate::model::Generic::Serif => Some(true),
        crate::model::Generic::Sans => Some(false),
        _ => None,
    };
    FontSig {
        widths,
        weight: Some(face.weight().to_number() as f64),
        x_height: face.x_height().map(|v| v as f64 / upem),
        cap_height: face.capital_height().map(|v| v as f64 / upem),
        italic: face.is_italic(),
        serif,
        mono: face.is_monospaced(),
    }
}

/// An installed face: family, bold, italic, signature.
type FaceSig = (String, bool, bool, FontSig);

/// Signatures of the installed faces (family, bold, italic), computed once.
fn installed_sigs() -> &'static Mutex<Vec<FaceSig>> {
    static SIGS: OnceLock<Mutex<Vec<FaceSig>>> = OnceLock::new();
    SIGS.get_or_init(|| {
        let mut out = Vec::new();
        type Names = Vec<(String, bool, bool)>;
        let mut files: HashMap<(PathBuf, u32), Names> = HashMap::new();
        for (family, bold, italic, path, index) in crate::metrics::installed_faces() {
            files.entry((path, index)).or_default().push((family, bold, italic));
        }
        for ((path, index), names) in files {
            // Big fonts (CJK) are not candidates for Latin text and slow to read.
            if std::fs::metadata(&path).map(|m| m.len() > 16 << 20).unwrap_or(true) {
                continue;
            }
            let Ok(data) = std::fs::read(&path) else { continue };
            let Ok(face) = ttf_parser::Face::parse(&data, index) else { continue };
            for (family, bold, italic) in names {
                let sig = sig_of_face(&face, &family);
                out.push((family, bold, italic, sig));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Mutex::new(out)
    })
}

/// Installed families ranked by how close they look to `like` in the
/// requested style (closest first), with their distance.
pub(crate) fn ranked(like: &FontSig, bold: bool, italic: bool) -> Vec<(String, f64)> {
    let mut want = like.clone();
    want.italic = italic || like.italic;
    if bold && want.weight.is_none_or(|w| w < 600.0) {
        want.weight = Some(700.0);
    }
    let Ok(sigs) = installed_sigs().lock() else { return Vec::new() };
    let mut best: HashMap<&str, f64> = HashMap::new();
    for (family, b, i, sig) in sigs.iter() {
        // Faces of the requested style only, when the family has them.
        if *b != bold || *i != italic {
            continue;
        }
        let d = want.distance(sig);
        let e = best.entry(family.as_str()).or_insert(f64::MAX);
        *e = e.min(d);
    }
    if best.is_empty() {
        for (family, _, _, sig) in sigs.iter() {
            let d = want.distance(sig);
            let e = best.entry(family.as_str()).or_insert(f64::MAX);
            *e = e.min(d);
        }
    }
    let mut v: Vec<(String, f64)> = best.into_iter().map(|(f, d)| (f.to_string(), d)).collect();
    v.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_prefers_same_proportions() {
        let narrow = FontSig { widths: SAMPLE.chars().map(|c| (c, 0.5)).collect(), weight: Some(400.0), ..Default::default() };
        let same = FontSig { widths: SAMPLE.chars().map(|c| (c, 0.51)).collect(), weight: Some(400.0), ..Default::default() };
        let wide = FontSig { widths: SAMPLE.chars().map(|c| (c, 0.7)).collect(), weight: Some(400.0), ..Default::default() };
        let bold = FontSig { weight: Some(700.0), ..same.clone() };
        assert!(narrow.distance(&same) < narrow.distance(&wide));
        assert!(narrow.distance(&same) < narrow.distance(&bold));
    }

    #[test]
    fn helvetica_widths_pick_a_metric_clone() {
        // Helvetica's widths (a, b, c … in em) match Liberation Sans / Arimo, not a serif.
        let helv: &[(char, f64)] = &[('a', 0.556), ('b', 0.556), ('c', 0.5), ('e', 0.556), ('i', 0.222), ('l', 0.222), ('m', 0.833), ('o', 0.556), ('s', 0.5), ('t', 0.278), ('w', 0.722), ('A', 0.667), ('M', 0.833), ('W', 0.944)];
        let like = FontSig { widths: helv.iter().copied().collect(), weight: Some(400.0), serif: Some(false), ..Default::default() };
        let r = ranked(&like, false, false);
        if r.iter().any(|(f, _)| f == "Liberation Sans") {
            let top: Vec<&str> = r.iter().take(3).map(|(f, _)| f.as_str()).collect();
            assert!(top.iter().any(|f| f.contains("Liberation Sans") || f.contains("Arimo") || f.contains("Arial")), "{top:?}");
        }
    }
}
