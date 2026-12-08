//! Shrinking PDFs: smaller files that look the same.
//!
//! Lossless steps: earlier revisions and objects nothing uses are dropped,
//! identical streams and font dictionaries are kept once, streams are
//! compressed (and old ASCII/LZW encodings undone), page thumbnails and the
//! private data applications leave behind (/PieceInfo) are removed, and the
//! objects are packed into compressed object streams.
//!
//! With a resolution, pictures that have far more pixels than their largest
//! size on a page needs are scaled down to it; photos are stored as JPEG at
//! the given quality, drawings and screenshots (few colours) stay lossless.
//! Pictures whose use cannot be measured (in patterns or annotations) keep
//! their size; those with unusual encodings (1-bit, indexed, CMYK, JPEG
//! 2000, JBIG2, a /Decode array) are left as they are.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::Path;

use anyhow::{anyhow, bail, Context};
use lopdf::content::Content;
use lopdf::{Dictionary, Object, ObjectId, Stream};

use super::fonts::{deref, obj_num};
use super::{conform, load_lopdf};

/// How much to shrink.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShrinkOptions {
    /// Pictures with more than this many pixels per inch where they are
    /// shown largest are scaled down to it (None: pictures are kept).
    pub image_dpi: Option<f32>,
    /// JPEG quality (1–100) for pictures that are scaled down or stored
    /// again, and for photos stored losslessly.
    pub jpeg_quality: u8,
    /// Photos stored losslessly may become JPEG.
    pub lossy: bool,
}

impl ShrinkOptions {
    /// Only lossless steps.
    pub const LOSSLESS: ShrinkOptions = ShrinkOptions { image_dpi: None, jpeg_quality: 85, lossy: false };
    /// Pictures at 150 dpi, JPEG quality 80: for reading on screen and printing at home.
    pub const MEDIUM: ShrinkOptions = ShrinkOptions { image_dpi: Some(150.0), jpeg_quality: 80, lossy: true };
    /// Pictures at 96 dpi, JPEG quality 60: for e-mail.
    pub const STRONG: ShrinkOptions = ShrinkOptions { image_dpi: Some(96.0), jpeg_quality: 60, lossy: true };

    pub fn preset(name: &str) -> Option<ShrinkOptions> {
        Some(match name.trim().to_lowercase().as_str() {
            "lossless" | "light" => Self::LOSSLESS,
            "medium" | "screen" => Self::MEDIUM,
            "strong" | "email" | "e-mail" => Self::STRONG,
            _ => return None,
        })
    }
}

impl Default for ShrinkOptions {
    fn default() -> Self {
        Self::MEDIUM
    }
}

/// What shrinking did.
#[derive(Clone, Debug, Default)]
pub struct ShrinkReport {
    pub before: u64,
    pub after: u64,
    /// Pictures scaled down.
    pub images_scaled: usize,
    /// Pictures stored again (as JPEG, or compressed better) at their size.
    pub images_recompressed: usize,
    /// Streams and dictionaries that were duplicates of others.
    pub duplicates_merged: usize,
    /// Streams compressed (or compressed better).
    pub streams_compressed: usize,
    /// Objects dropped: unused, earlier revisions, thumbnails, private data.
    pub objects_removed: usize,
    pub notes: Vec<String>,
}

impl ShrinkReport {
    pub fn summary(&self) -> String {
        let pct = if self.before > 0 { 100.0 * (1.0 - self.after as f64 / self.before as f64) } else { 0.0 };
        let mut s = format!("{} → {} ({pct:.0}% smaller)", size_text(self.before), size_text(self.after));
        let mut parts = Vec::new();
        if self.images_scaled > 0 {
            parts.push(format!("{} picture{} scaled down", self.images_scaled, plural(self.images_scaled)));
        }
        if self.images_recompressed > 0 {
            parts.push(format!("{} stored more compactly", self.images_recompressed));
        }
        if self.duplicates_merged > 0 {
            parts.push(format!("{} duplicate{} merged", self.duplicates_merged, plural(self.duplicates_merged)));
        }
        if self.streams_compressed > 0 {
            parts.push(format!("{} stream{} compressed", self.streams_compressed, plural(self.streams_compressed)));
        }
        if self.objects_removed > 0 {
            parts.push(format!("{} unused object{} removed", self.objects_removed, plural(self.objects_removed)));
        }
        if !parts.is_empty() {
            s.push_str(": ");
            s.push_str(&parts.join(", "));
        }
        s
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

pub(crate) fn size_text(b: u64) -> String {
    match b {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.0} KB", b as f64 / 1024.0),
        b => format!("{b} bytes"),
    }
}

/// Decoded output beyond this is not attempted (a damaged or hostile stream).
const MAX_DECODED: usize = 512 << 20;

// ---------------------------------------------------------------------------
// Where pictures are shown, and how large
// ---------------------------------------------------------------------------

type Mat = [f64; 6];

fn mul(a: &Mat, b: &Mat) -> Mat {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

/// The largest size (width, height in points) each picture is shown at, and
/// the objects whose /XObject entries were followed to find them.
#[derive(Default)]
struct Uses {
    size: HashMap<ObjectId, (f64, f64)>,
    containers: HashSet<ObjectId>,
    /// The forms being walked (a form that draws itself is not followed).
    forms: Vec<ObjectId>,
}

/// The XObject named `name` in `res` (with the object that holds the entry).
fn xobject(doc: &lopdf::Document, res: &Dictionary, res_owner: ObjectId, name: &[u8]) -> Option<(ObjectId, ObjectId)> {
    let (xd, owner) = match res.get(b"XObject").ok()? {
        Object::Reference(r) => (doc.get_dictionary(*r).ok()?, *r),
        Object::Dictionary(d) => (d, res_owner),
        _ => return None,
    };
    Some((xd.get(name).ok()?.as_reference().ok()?, owner))
}

fn walk(doc: &lopdf::Document, content: &[u8], res: &Dictionary, res_owner: ObjectId, ctm0: Mat, uses: &mut Uses) {
    let Ok(ops) = Content::decode(content) else { return };
    let mut stack = Vec::new();
    let mut ctm = ctm0;
    for op in ops.operations {
        match op.operator.as_str() {
            "q" => stack.push(ctm),
            "Q" => ctm = stack.pop().unwrap_or(ctm0),
            "cm" if op.operands.len() == 6 => {
                let v: Vec<f64> = op.operands.iter().filter_map(|o| obj_num(doc, o)).collect();
                if v.len() == 6 {
                    ctm = mul(&[v[0], v[1], v[2], v[3], v[4], v[5]], &ctm);
                }
            }
            "Do" => {
                let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) else { continue };
                let Some((id, owner)) = xobject(doc, res, res_owner, name) else { continue };
                uses.containers.insert(owner);
                let Ok(s) = doc.get_object(id).and_then(|o| o.as_stream()) else { continue };
                match s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) {
                    Some(b"Image") => {
                        let w = (ctm[0] * ctm[0] + ctm[1] * ctm[1]).sqrt();
                        let h = (ctm[2] * ctm[2] + ctm[3] * ctm[3]).sqrt();
                        let e = uses.size.entry(id).or_insert((0.0, 0.0));
                        *e = (e.0.max(w), e.1.max(h));
                    }
                    Some(b"Form") if uses.forms.len() < 12 && !uses.forms.contains(&id) => {
                        let m: Vec<f64> = s.dict.get(b"Matrix").ok().map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()).map(|a| a.iter().filter_map(|x| obj_num(doc, x)).collect()).unwrap_or_default();
                        let m: Mat = if m.len() == 6 { [m[0], m[1], m[2], m[3], m[4], m[5]] } else { [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] };
                        let (fres, fowner) = match s.dict.get(b"Resources") {
                            Ok(Object::Reference(r)) => match doc.get_dictionary(*r) {
                                Ok(d) => (d, *r),
                                Err(_) => (res, res_owner),
                            },
                            Ok(Object::Dictionary(d)) => (d, id),
                            _ => (res, res_owner),
                        };
                        let Ok(inner) = s.decompressed_content_with_limit(MAX_DECODED).or_else(|_| Ok::<_, lopdf::Error>(s.content.clone())) else { continue };
                        uses.forms.push(id);
                        walk(doc, &inner, fres, fowner, mul(&m, &ctm), uses);
                        uses.forms.pop();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn image_uses(doc: &lopdf::Document) -> Uses {
    let mut uses = Uses::default();
    for (_, page_id) in doc.get_pages() {
        let content = doc.get_page_content(page_id);
        // The page's resources (inherited from the page tree when not its own).
        let mut cur = doc.get_dictionary(page_id).ok();
        let mut owner = page_id;
        let mut res = None;
        for _ in 0..32 {
            let Some(d) = cur else { break };
            match d.get(b"Resources") {
                Ok(Object::Reference(r)) => {
                    res = doc.get_dictionary(*r).ok().map(|x| (x, *r));
                    break;
                }
                Ok(Object::Dictionary(x)) => {
                    res = Some((x, owner));
                    break;
                }
                _ => {}
            }
            let Some(p) = d.get(b"Parent").ok().and_then(|o| o.as_reference().ok()) else { break };
            owner = p;
            cur = doc.get_dictionary(p).ok();
        }
        let Some((res, res_owner)) = res else { continue };
        walk(doc, &content, res, res_owner, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], &mut uses);
    }
    uses
}

/// The objects `o` refers to.
fn refs_in(o: &Object, out: &mut Vec<ObjectId>) {
    match o {
        Object::Reference(r) => out.push(*r),
        Object::Array(a) => a.iter().for_each(|x| refs_in(x, out)),
        Object::Dictionary(d) => d.iter().for_each(|(_, v)| refs_in(v, out)),
        Object::Stream(s) => s.dict.iter().for_each(|(_, v)| refs_in(v, out)),
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------------

/// A picture's samples, if it is one this can read: 8-bit gray or RGB,
/// JPEG or Flate, no /Decode.
fn decode_picture(doc: &lopdf::Document, s: &Stream) -> Option<(image::DynamicImage, bool)> {
    let d = &s.dict;
    if d.get(b"ImageMask").ok().and_then(|o| o.as_bool().ok()) == Some(true) || d.has(b"Decode") {
        return None;
    }
    let comps = match d.get(b"ColorSpace").ok().map(|o| deref(doc, o)) {
        Some(Object::Name(n)) => match n.as_slice() {
            b"DeviceGray" | b"CalGray" | b"G" => 1,
            b"DeviceRGB" | b"CalRGB" | b"RGB" => 3,
            _ => return None,
        },
        Some(Object::Array(a)) => match a.first().and_then(|o| o.as_name().ok()) {
            Some(b"ICCBased") => a.get(1).and_then(|o| o.as_reference().ok()).and_then(|r| doc.get_object(r).ok()).and_then(|o| o.as_stream().ok()).and_then(|s| s.dict.get(b"N").ok()).and_then(|n| n.as_i64().ok()).filter(|n| *n == 1 || *n == 3)? as u32,
            Some(b"CalRGB") => 3,
            Some(b"CalGray") => 1,
            _ => return None,
        },
        // A soft mask: gray without a colour space.
        None => 1,
        _ => return None,
    };
    let w = d.get(b"Width").ok().and_then(|o| o.as_i64().ok()).filter(|w| *w > 0)? as u32;
    let h = d.get(b"Height").ok().and_then(|o| o.as_i64().ok()).filter(|h| *h > 0)? as u32;
    if (w as u64) * (h as u64) * comps as u64 > MAX_DECODED as u64 {
        return None;
    }
    let filters: Vec<Vec<u8>> = match d.get(b"Filter").ok() {
        Some(Object::Name(n)) => vec![n.clone()],
        Some(Object::Array(a)) => a.iter().filter_map(|o| o.as_name().ok().map(|n| n.to_vec())).collect(),
        _ => Vec::new(),
    };
    match filters.as_slice() {
        [f] if f == b"DCTDecode" || f == b"DCT" => {
            let img = image::load_from_memory_with_format(&s.content, image::ImageFormat::Jpeg).ok()?;
            // CMYK JPEGs (and colour counts that disagree) are left alone.
            let n = img.color().channel_count() as u32;
            if n != comps || (img.width(), img.height()) != (w, h) {
                return None;
            }
            Some((img, true))
        }
        _ if filters.iter().all(|f| matches!(f.as_slice(), b"FlateDecode" | b"Fl" | b"LZWDecode" | b"LZW" | b"ASCII85Decode" | b"A85" | b"ASCIIHexDecode" | b"AHx" | b"RunLengthDecode" | b"RL")) => {
            if d.get(b"BitsPerComponent").ok().and_then(|o| o.as_i64().ok()) != Some(8) {
                return None;
            }
            let raw = if filters.is_empty() { s.content.clone() } else { s.decompressed_content_with_limit(MAX_DECODED).ok()? };
            let need = (w * h * comps) as usize;
            if raw.len() < need {
                return None;
            }
            let raw = raw[..need].to_vec();
            let img = if comps == 1 { image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, raw)?) } else { image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, raw)?) };
            Some((img, false))
        }
        _ => None,
    }
}

/// Whether a picture looks like a photo (many colours) rather than a
/// drawing or screenshot, which JPEG would smear.
fn photographic(img: &image::DynamicImage) -> bool {
    if img.width() < 64 || img.height() < 64 {
        return false;
    }
    let rgb = img.to_rgb8();
    let step = ((rgb.width() as u64 * rgb.height() as u64) / 20_000).max(1) as usize;
    let mut colours = HashSet::new();
    for p in rgb.pixels().step_by(step) {
        colours.insert((p.0[0] >> 2, p.0[1] >> 2, p.0[2] >> 2));
        if colours.len() > 1500 {
            return true;
        }
    }
    false
}

/// The picture stored again: its samples, filter and size changed, the rest
/// of its dictionary (colour space, soft mask, intent …) kept.
fn store(s: &Stream, img: &image::DynamicImage, jpeg: Option<u8>) -> anyhow::Result<Stream> {
    let mut d = s.dict.clone();
    d.remove(b"DecodeParms");
    d.remove(b"DP");
    d.remove(b"Length");
    d.set("Width", img.width() as i64);
    d.set("Height", img.height() as i64);
    d.set("BitsPerComponent", 8i64);
    let gray = img.color().channel_count() == 1;
    match jpeg {
        Some(q) => {
            let mut out = Vec::new();
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q.clamp(1, 100));
            if gray {
                img.to_luma8().write_with_encoder(enc)?;
            } else {
                img.to_rgb8().write_with_encoder(enc)?;
            }
            d.set("Filter", Object::Name(b"DCTDecode".to_vec()));
            Ok(Stream::new(d, out).with_compression(false))
        }
        None => {
            d.remove(b"Filter");
            let samples = if gray { img.to_luma8().into_raw() } else { img.to_rgb8().into_raw() };
            let mut st = Stream::new(d, samples);
            st.compress()?;
            Ok(st)
        }
    }
}

fn shrink_pictures(doc: &mut lopdf::Document, opts: &ShrinkOptions, report: &mut ShrinkReport) {
    let uses = image_uses(doc);
    let images: Vec<ObjectId> = doc.objects.iter().filter(|(_, o)| o.as_stream().ok().and_then(|s| s.dict.get(b"Subtype").ok()).and_then(|o| o.as_name().ok()) == Some(b"Image")).map(|(id, _)| *id).collect();
    // Soft masks follow their picture.
    let mut mask_of: HashMap<ObjectId, ObjectId> = HashMap::new();
    for id in &images {
        if let Ok(m) = doc.get_object(*id).and_then(|o| o.as_stream()).and_then(|s| s.dict.get(b"SMask")).and_then(|o| o.as_reference()) {
            mask_of.insert(m, *id);
        }
    }
    // Pictures also used where their size was not measured (patterns,
    // annotations, …): referred to from an object whose /XObject entries
    // were not followed (a picture's own /SMask link aside).
    let image_set: HashSet<ObjectId> = images.iter().copied().collect();
    let mut elsewhere: HashSet<ObjectId> = HashSet::new();
    for (oid, o) in &doc.objects {
        if uses.containers.contains(oid) || image_set.contains(oid) {
            continue;
        }
        let mut refs = Vec::new();
        refs_in(o, &mut refs);
        elsewhere.extend(refs.into_iter().filter(|r| image_set.contains(r)));
    }
    let mut new_size: HashMap<ObjectId, (u32, u32)> = HashMap::new();
    let mut order: Vec<ObjectId> = images.iter().filter(|i| !mask_of.contains_key(i)).copied().collect();
    order.extend(images.iter().filter(|i| mask_of.contains_key(i)).copied());
    for id in order {
        let Ok(s) = doc.get_object(id).and_then(|o| o.as_stream()).cloned() else { continue };
        let Some((img, was_jpeg)) = decode_picture(doc, &s) else { continue };
        let (w, h) = (img.width(), img.height());
        // How many pixels the largest use needs.
        let target = match (mask_of.get(&id), opts.image_dpi) {
            (Some(parent), _) => new_size.get(parent).map(|(pw, ph)| {
                // As much smaller as its picture became.
                let pd = doc.get_object(*parent).and_then(|o| o.as_stream()).ok();
                let ow = pd.and_then(|p| p.dict.get(b"Width").ok()).and_then(|o| o.as_i64().ok()).unwrap_or(*pw as i64).max(1) as f64;
                let f = *pw as f64 / ow;
                let _ = ph;
                ((w as f64 * f).round().max(1.0) as u32, (h as f64 * f).round().max(1.0) as u32)
            }),
            (None, Some(dpi)) => {
                // Only pictures whose every use was measured.
                match uses.size.get(&id).copied() {
                    Some((pw, ph)) if !elsewhere.contains(&id) && pw > 0.0 && ph > 0.0 => {
                        let need = ((pw / 72.0 * dpi as f64).ceil(), (ph / 72.0 * dpi as f64).ceil());
                        let f = (need.0 / w as f64).max(need.1 / h as f64);
                        // Only clearly more than needed (half again).
                        (f < 1.0 / 1.5).then(|| ((w as f64 * f).round().max(1.0) as u32, (h as f64 * f).round().max(1.0) as u32))
                    }
                    _ => None,
                }
            }
            (None, None) => None,
        };
        let scaled = target.map(|(tw, th)| img.resize_exact(tw, th, image::imageops::FilterType::Lanczos3));
        let pic = scaled.as_ref().unwrap_or(&img);
        let is_mask = mask_of.contains_key(&id);
        let jpeg = if is_mask {
            None
        } else if was_jpeg || (opts.lossy && photographic(pic)) {
            Some(opts.jpeg_quality)
        } else {
            None
        };
        // A JPEG kept at its size is stored again only when lossy steps are allowed.
        if scaled.is_none() && was_jpeg && !opts.lossy {
            continue;
        }
        let Ok(new) = store(&s, pic, jpeg) else { continue };
        let old_len = s.content.len();
        if new.content.len() * 10 >= old_len * 9 && scaled.is_none() {
            continue;
        }
        if new.content.len() >= old_len && scaled.is_some() {
            continue;
        }
        if let Some((tw, th)) = target {
            new_size.insert(id, (tw, th));
            report.images_scaled += 1;
        } else {
            report.images_recompressed += 1;
        }
        doc.objects.insert(id, Object::Stream(new));
    }
}

// ---------------------------------------------------------------------------
// Streams, duplicates, leftovers
// ---------------------------------------------------------------------------

/// Streams encoded with old or weak filters, compressed again with Flate.
fn compress_streams(doc: &mut lopdf::Document, report: &mut ShrinkReport) {
    for o in doc.objects.values_mut() {
        let Object::Stream(s) = o else { continue };
        if !s.allows_compression || s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(b"Image") {
            continue;
        }
        // Signatures' byte ranges and XRef/ObjStm are written by the saver.
        if matches!(s.dict.get(b"Type").ok().and_then(|o| o.as_name().ok()), Some(b"XRef" | b"ObjStm")) {
            continue;
        }
        let filters: Vec<Vec<u8>> = match s.dict.get(b"Filter").ok() {
            Some(Object::Name(n)) => vec![n.clone()],
            Some(Object::Array(a)) => a.iter().filter_map(|o| o.as_name().ok().map(|n| n.to_vec())).collect(),
            _ => Vec::new(),
        };
        let generic = filters.iter().all(|f| matches!(f.as_slice(), b"FlateDecode" | b"Fl" | b"LZWDecode" | b"LZW" | b"ASCII85Decode" | b"A85" | b"ASCIIHexDecode" | b"AHx" | b"RunLengthDecode" | b"RL"));
        if !generic || s.dict.has(b"DecodeParms") || s.dict.has(b"DP") {
            continue;
        }
        let old = s.content.len();
        let plain = if filters.is_empty() {
            s.content.clone()
        } else {
            match s.decompressed_content_with_limit(MAX_DECODED) {
                Ok(p) => p,
                Err(_) => continue,
            }
        };
        let mut t = Stream::new(s.dict.clone(), plain);
        t.dict.remove(b"Filter");
        t.dict.remove(b"Length");
        if t.compress().is_err() {
            continue;
        }
        if !t.dict.has(b"Filter") {
            // Too small to gain: kept as it was, or plain when that is smaller.
            if !filters.is_empty() && t.content.len() < old {
                *s = t;
                report.streams_compressed += 1;
            }
            continue;
        }
        if t.content.len() < old {
            *s = t;
            report.streams_compressed += 1;
        }
    }
}

/// A fingerprint of an object's content, for finding duplicates.
fn fingerprint(o: &Object) -> Option<(u64, usize)> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    match o {
        Object::Stream(s) => {
            let mut d = s.dict.clone();
            d.remove(b"Length");
            format!("{d:?}").hash(&mut h);
            s.content.hash(&mut h);
            Some((h.finish(), s.content.len()))
        }
        Object::Dictionary(d) => {
            // Only kinds that can be shared without changing the document's structure.
            let kind = d.get(b"Type").ok().and_then(|o| o.as_name().ok());
            let shareable = matches!(kind, Some(b"Font" | b"FontDescriptor" | b"ExtGState" | b"Encoding")) || (kind.is_none() && d.has(b"Registry") && d.has(b"Ordering"));
            if !shareable {
                return None;
            }
            format!("{d:?}").hash(&mut h);
            Some((h.finish(), 0))
        }
        _ => None,
    }
}

fn replace_refs(o: &mut Object, map: &HashMap<ObjectId, ObjectId>) {
    match o {
        Object::Reference(r) => {
            if let Some(n) = map.get(r) {
                *r = *n;
            }
        }
        Object::Array(a) => a.iter_mut().for_each(|x| replace_refs(x, map)),
        Object::Dictionary(d) => d.iter_mut().for_each(|(_, v)| replace_refs(v, map)),
        Object::Stream(s) => s.dict.iter_mut().for_each(|(_, v)| replace_refs(v, map)),
        _ => {}
    }
}

/// Keeps identical streams and font dictionaries once.
fn merge_duplicates(doc: &mut lopdf::Document, report: &mut ShrinkReport) {
    // Again while merging makes more alike (fonts whose files were merged).
    for _ in 0..4 {
        let mut first: HashMap<(u64, usize), ObjectId> = HashMap::new();
        let mut map: HashMap<ObjectId, ObjectId> = HashMap::new();
        let mut ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
        ids.sort();
        for id in ids {
            let Some(fp) = doc.objects.get(&id).and_then(fingerprint) else { continue };
            match first.get(&fp) {
                // The same fingerprint and the same object (no hash collision).
                Some(keep) if doc.objects.get(keep) == doc.objects.get(&id) || same_stream(doc, *keep, id) => {
                    map.insert(id, *keep);
                }
                Some(_) => {}
                None => {
                    first.insert(fp, id);
                }
            }
        }
        if map.is_empty() {
            break;
        }
        for o in doc.objects.values_mut() {
            replace_refs(o, &map);
        }
        doc.trailer.iter_mut().for_each(|(_, v)| replace_refs(v, &map));
        for id in map.keys() {
            doc.objects.remove(id);
        }
        report.duplicates_merged += map.len();
    }
}

fn same_stream(doc: &lopdf::Document, a: ObjectId, b: ObjectId) -> bool {
    match (doc.objects.get(&a), doc.objects.get(&b)) {
        (Some(Object::Stream(x)), Some(Object::Stream(y))) => {
            let (mut dx, mut dy) = (x.dict.clone(), y.dict.clone());
            dx.remove(b"Length");
            dy.remove(b"Length");
            dx == dy && x.content == y.content
        }
        _ => false,
    }
}

/// Page thumbnails and applications' private data.
fn drop_extras(doc: &mut lopdf::Document, report: &mut ShrinkReport) {
    let mut dropped = 0;
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    for p in pages {
        if let Ok(d) = doc.get_dictionary_mut(p) {
            for k in [&b"Thumb"[..], b"PieceInfo"] {
                if d.remove(k).is_some() {
                    dropped += 1;
                }
            }
        }
    }
    if let Ok(cat) = doc.catalog_mut() {
        if cat.remove(b"PieceInfo").is_some() {
            dropped += 1;
        }
    }
    if dropped > 0 {
        report.notes.push(format!("{dropped} page thumbnail(s) and application data entries were removed"));
    }
}

/// Shrinks `input` into `output`.
pub fn shrink_pdf(input: &Path, password: Option<&str>, output: &Path, opts: &ShrinkOptions, pdfium_path: Option<&Path>) -> anyhow::Result<ShrinkReport> {
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let mut doc = load_lopdf(&bytes, password)?;
    if doc.trailer.has(b"Encrypt") || password.is_some_and(|p| !p.is_empty()) {
        bail!("password-protected PDFs are not shrunk here: the protection would be lost");
    }
    let mut report = ShrinkReport { before: bytes.len() as u64, ..Default::default() };
    let signed = super::fields::form_fields(&doc).iter().filter(|f| f.2 == b"Sig" && doc.get_dictionary(f.1).is_ok_and(|d| d.has(b"V"))).count();
    let count0 = doc.objects.len();

    drop_extras(&mut doc, &mut report);
    doc.prune_objects();
    let pruned = count0.saturating_sub(doc.objects.len());
    // First, so that a picture used twice is sized for its largest use.
    merge_duplicates(&mut doc, &mut report);
    if opts.image_dpi.is_some() || opts.lossy {
        shrink_pictures(&mut doc, opts, &mut report);
    }
    compress_streams(&mut doc, &mut report);
    merge_duplicates(&mut doc, &mut report);
    let before_prune = doc.objects.len();
    doc.prune_objects();
    report.objects_removed = pruned + before_prune.saturating_sub(doc.objects.len());
    doc.renumber_objects();
    conform::touch(&mut doc);

    // PDF/A-1 is PDF 1.4: no object streams.
    let pdfa1 = conform::pdfa_of(&doc).is_some_and(|(part, _)| part == "1");
    let mut out = Vec::new();
    if pdfa1 {
        doc.save_to(&mut out).map_err(|e| anyhow!("could not write the shrunk PDF ({e})"))?;
    } else {
        if doc.version.as_str() < "1.5" {
            doc.version = "1.5".into();
        }
        let o = lopdf::SaveOptions::builder().use_object_streams(true).use_xref_streams(true).build();
        doc.save_with_options(&mut out, o).map_err(|e| anyhow!("could not write the shrunk PDF ({e})"))?;
    }
    // Never larger than it was.
    if out.len() as u64 >= report.before {
        std::fs::write(output, &bytes).with_context(|| format!("could not write {}", output.display()))?;
        report.after = report.before;
        report.notes.push("the file could not be made smaller; it was copied as it is".into());
        return Ok(report);
    }
    std::fs::write(output, &out).with_context(|| format!("could not write {}", output.display()))?;
    report.after = out.len() as u64;
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let check = pdfium.load_pdf_from_file(output, None).map_err(|e| anyhow!("the shrunk PDF could not be read back ({e})"))?;
    if check.pages().len() as usize != doc.get_pages().len() {
        bail!("the shrunk PDF lost pages");
    }
    if signed > 0 {
        report.notes.push(format!("{signed} digital signature{} no longer valid: the file was rewritten", if signed == 1 { " is" } else { "s are" }));
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photos_and_drawings_are_told_apart() {
        let photo = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(200, 200, |x, y| image::Rgb([(x * 7 % 256) as u8, (y * 13 % 256) as u8, ((x * y) % 256) as u8])));
        let drawing = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(200, 200, |x, _| if x < 100 { image::Rgb([255, 255, 255]) } else { image::Rgb([20, 40, 200]) }));
        assert!(photographic(&photo));
        assert!(!photographic(&drawing));
        assert_eq!(size_text(1536), "2 KB");
        assert_eq!(mul(&[2.0, 0.0, 0.0, 2.0, 0.0, 0.0], &[1.0, 0.0, 0.0, 1.0, 5.0, 5.0]), [2.0, 0.0, 0.0, 2.0, 5.0, 5.0]);
    }
}
