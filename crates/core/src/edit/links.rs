//! Links on a page: listed with where they go, added over text, sent
//! elsewhere and removed. They are link annotations, written with lopdf.

use std::path::Path;

use anyhow::{anyhow, bail, Context};
use lopdf::{dictionary, Dictionary, Object, ObjectId};

use super::fonts::{deref, obj_num};

/// Where a link goes.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    /// A web address, e-mail address (mailto:) or other URI.
    Uri(String),
    /// A page of the document (from 0), and where on it (fraction of the
    /// page height from the top), if the link says.
    Page { page: usize, y: Option<f32> },
    /// Something else (another file, a script, a named action).
    Other(String),
}

/// A link on a page.
#[derive(Clone, Debug)]
pub struct LinkItem {
    /// Index in the page's annotations.
    pub annot: usize,
    /// Box as fractions of the displayed page (0..1, origin top-left).
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub target: LinkTarget,
}

/// A change to the links of a page.
#[derive(Clone, Debug)]
pub enum LinkChange {
    /// A new link over a box (fractions of the displayed page).
    Add { x: f32, y: f32, w: f32, h: f32, target: LinkTarget },
    /// Sends link `annot` somewhere else.
    Target { annot: usize, target: LinkTarget },
    /// Removes link `annot` (the text under it stays).
    Delete { annot: usize },
}

/// The links of a page (from 0).
pub fn page_links(input: &Path, password: Option<&str>, page: usize) -> anyhow::Result<Vec<LinkItem>> {
    let bytes = std::fs::read(input).with_context(|| format!("could not read {}", input.display()))?;
    let doc = super::load_lopdf(&bytes, password)?;
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let page_id = *pages.get(page).ok_or_else(|| anyhow!("page {} does not exist", page + 1))?;
    Ok(links_of(&doc, &pages, page_id))
}

pub(crate) fn links_of(doc: &lopdf::Document, pages: &[ObjectId], page_id: ObjectId) -> Vec<LinkItem> {
    let Some(annots) = annots_array(doc, page_id) else { return Vec::new() };
    let geo = Geometry::of(doc, page_id);
    annots
        .iter()
        .enumerate()
        .filter_map(|(i, o)| {
            let d = deref(doc, o).as_dict().ok()?;
            if d.get(b"Subtype").ok().and_then(|s| s.as_name().ok()) != Some(b"Link") {
                return None;
            }
            let r = rect(doc, d)?;
            let (x, y, w, h) = geo.to_display(r);
            Some(LinkItem { annot: i, x, y, w, h, target: target_of(doc, pages, d) })
        })
        .collect()
}

/// Applies a change to the links of page `page`.
pub(crate) fn apply(doc: &mut lopdf::Document, pages: &[ObjectId], page: usize, change: &LinkChange) -> anyhow::Result<()> {
    let page_id = *pages.get(page).ok_or_else(|| anyhow!("page {} does not exist", page + 1))?;
    let geo = Geometry::of(doc, page_id);
    let link_at = |doc: &lopdf::Document, annot: usize| -> anyhow::Result<Object> {
        let a = annots_array(doc, page_id).ok_or_else(|| anyhow!("the page has no links"))?;
        let o = a.get(annot).cloned().ok_or_else(|| anyhow!("link not found"))?;
        let is_link = deref(doc, &o).as_dict().ok().and_then(|d| d.get(b"Subtype").ok()).and_then(|s| s.as_name().ok()) == Some(b"Link");
        if !is_link {
            bail!("annotation {annot} is not a link");
        }
        Ok(o)
    };
    match change {
        LinkChange::Add { x, y, w, h, target } => {
            let r = geo.to_user([*x, *y, *w, *h]);
            let mut d = dictionary! {
                "Type" => "Annot",
                "Subtype" => "Link",
                "Rect" => r.iter().map(|v| Object::Real(*v as f32)).collect::<Vec<_>>(),
                "Border" => vec![0.into(), 0.into(), 0.into()],
                "P" => page_id,
            };
            set_target(doc, pages, &mut d, target)?;
            let id = doc.add_object(d);
            push_annot(doc, page_id, Object::Reference(id))?;
        }
        LinkChange::Target { annot, target } => {
            let o = link_at(doc, *annot)?;
            let mut d = deref(doc, &o).as_dict()?.clone();
            set_target(doc, pages, &mut d, target)?;
            match o {
                Object::Reference(id) => *doc.get_object_mut(id)? = Object::Dictionary(d),
                _ => edit_annots(doc, page_id, |a| a[*annot] = Object::Dictionary(d))?,
            }
        }
        LinkChange::Delete { annot } => {
            link_at(doc, *annot)?;
            edit_annots(doc, page_id, |a| {
                a.remove(*annot);
            })?;
        }
    }
    Ok(())
}

pub(super) fn rect(doc: &lopdf::Document, d: &Dictionary) -> Option<[f64; 4]> {
    let a = deref(doc, d.get(b"Rect").ok()?).as_array().ok()?;
    let v: Vec<f64> = a.iter().filter_map(|o| obj_num(doc, o)).collect();
    (v.len() == 4).then(|| [v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])])
}

pub(super) fn annots_array(doc: &lopdf::Document, page_id: ObjectId) -> Option<Vec<Object>> {
    let p = doc.get_dictionary(page_id).ok()?;
    deref(doc, p.get(b"Annots").ok()?).as_array().ok().cloned()
}

/// Changes the page's annotation array where it is kept (in the page or
/// in an object of its own).
pub(super) fn edit_annots(doc: &mut lopdf::Document, page_id: ObjectId, f: impl FnOnce(&mut Vec<Object>)) -> anyhow::Result<()> {
    let annots = doc.get_dictionary(page_id)?.get(b"Annots").ok().cloned();
    match annots {
        Some(Object::Reference(id)) => {
            let a = doc.get_object_mut(id)?.as_array_mut()?;
            f(a);
        }
        Some(Object::Array(mut a)) => {
            f(&mut a);
            doc.get_dictionary_mut(page_id)?.set("Annots", a);
        }
        _ => {
            let mut a = Vec::new();
            f(&mut a);
            doc.get_dictionary_mut(page_id)?.set("Annots", a);
        }
    }
    Ok(())
}

pub(super) fn push_annot(doc: &mut lopdf::Document, page_id: ObjectId, o: Object) -> anyhow::Result<()> {
    edit_annots(doc, page_id, |a| a.push(o))
}

fn set_target(doc: &lopdf::Document, pages: &[ObjectId], d: &mut Dictionary, target: &LinkTarget) -> anyhow::Result<()> {
    d.remove(b"A");
    d.remove(b"Dest");
    match target {
        LinkTarget::Uri(uri) => {
            let uri = uri.trim();
            if uri.is_empty() {
                bail!("the link has no address");
            }
            d.set("A", dictionary! { "S" => "URI", "URI" => Object::string_literal(uri.as_bytes().to_vec()) });
        }
        LinkTarget::Page { page, y } => {
            let id = *pages.get(*page).ok_or_else(|| anyhow!("page {} does not exist", page + 1))?;
            let top = match y {
                Some(y) => {
                    let geo = Geometry::of(doc, id);
                    let r = geo.to_user([0.0, *y, 0.0, 0.0]);
                    Object::Real(r[3] as f32)
                }
                None => Object::Null,
            };
            d.set("Dest", vec![Object::Reference(id), "XYZ".into(), Object::Null, top, Object::Null]);
        }
        LinkTarget::Other(_) => bail!("links can go to a web address or a page"),
    }
    Ok(())
}

fn target_of(doc: &lopdf::Document, pages: &[ObjectId], d: &Dictionary) -> LinkTarget {
    if let Some(a) = d.get(b"A").ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()) {
        let s = a.get(b"S").ok().and_then(|s| s.as_name().ok()).unwrap_or(b"");
        match s {
            b"URI" => {
                if let Some(u) = a.get(b"URI").ok().map(|o| deref(doc, o)).and_then(|o| o.as_str().ok()) {
                    return LinkTarget::Uri(String::from_utf8_lossy(u).into_owned());
                }
            }
            b"GoTo" => {
                if let Some(t) = a.get(b"D").ok().and_then(|dest| dest_target(doc, pages, dest)) {
                    return t;
                }
            }
            _ => return LinkTarget::Other(String::from_utf8_lossy(s).into_owned()),
        }
    }
    d.get(b"Dest").ok().and_then(|dest| dest_target(doc, pages, dest)).unwrap_or_else(|| LinkTarget::Other(String::new()))
}

/// A destination: an array `[page /XYZ left top zoom]` (or /Fit …), or a
/// name looked up in the document's destinations.
fn dest_target(doc: &lopdf::Document, pages: &[ObjectId], dest: &Object) -> Option<LinkTarget> {
    let dest = deref(doc, dest);
    let arr = match dest {
        Object::Array(a) => a.clone(),
        Object::Name(n) => named_dest(doc, n)?,
        Object::String(s, _) => named_dest(doc, s)?,
        _ => return None,
    };
    let page_id = arr.first()?.as_reference().ok()?;
    let page = pages.iter().position(|p| *p == page_id)?;
    let kind = arr.get(1).and_then(|k| k.as_name().ok()).unwrap_or(b"");
    let top = match kind {
        b"XYZ" => arr.get(3).and_then(|v| obj_num(doc, v)),
        b"FitH" | b"FitBH" => arr.get(2).and_then(|v| obj_num(doc, v)),
        b"FitR" => arr.get(5).and_then(|v| obj_num(doc, v)),
        _ => None,
    };
    let y = top.map(|t| Geometry::of(doc, page_id).to_display([0.0, t, 0.0, t]).1);
    Some(LinkTarget::Page { page, y })
}

fn named_dest(doc: &lopdf::Document, name: &[u8]) -> Option<Vec<Object>> {
    let cat = doc.catalog().ok()?;
    let from = |o: &Object| -> Option<Vec<Object>> {
        match deref(doc, o) {
            Object::Array(a) => Some(a.clone()),
            Object::Dictionary(d) => deref(doc, d.get(b"D").ok()?).as_array().ok().cloned(),
            _ => None,
        }
    };
    // PDF 1.1: a /Dests dictionary in the catalog.
    if let Some(d) = cat.get(b"Dests").ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok()) {
        if let Ok(o) = d.get(name) {
            return from(o);
        }
    }
    // Later: a name tree under /Names /Dests.
    let tree = cat.get(b"Names").ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok())?.get(b"Dests").ok()?;
    let mut stack = vec![deref(doc, tree).as_dict().ok()?.clone()];
    let mut guard = 0;
    while let Some(node) = stack.pop() {
        guard += 1;
        if guard > 10_000 {
            break;
        }
        if let Some(names) = node.get(b"Names").ok().map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()) {
            for pair in names.chunks(2) {
                if let [k, v] = pair {
                    if deref(doc, k).as_str().ok() == Some(name) {
                        return from(v);
                    }
                }
            }
        }
        if let Some(kids) = node.get(b"Kids").ok().map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()) {
            stack.extend(kids.iter().filter_map(|k| deref(doc, k).as_dict().ok().cloned()));
        }
    }
    None
}

/// The page's visible box and rotation, to go between PDF user space and
/// fractions of the displayed page.
pub(super) struct Geometry {
    c: [f64; 4],
    rot: i64,
}

impl Geometry {
    pub(super) fn of(doc: &lopdf::Document, page_id: ObjectId) -> Geometry {
        let page = doc.get_dictionary(page_id).ok();
        let inherited = |k: &[u8]| -> Option<Object> {
            let mut cur = page?;
            for _ in 0..32 {
                if let Ok(b) = cur.get(k) {
                    return Some(deref(doc, b).clone());
                }
                cur = deref(doc, cur.get(b"Parent").ok()?).as_dict().ok()?;
            }
            None
        };
        let boxed = |k: &[u8]| -> Option<[f64; 4]> {
            let v: Vec<f64> = inherited(k)?.as_array().ok()?.iter().filter_map(|o| obj_num(doc, o)).collect();
            (v.len() == 4).then(|| [v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])])
        };
        let c = boxed(b"CropBox").or_else(|| boxed(b"MediaBox")).unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let rot = inherited(b"Rotate").and_then(|o| o.as_i64().ok()).unwrap_or(0).rem_euclid(360);
        Geometry { c, rot }
    }

    /// The page's rotation in degrees (0, 90, 180 or 270).
    pub(super) fn rotation(&self) -> i64 {
        self.rot
    }

    /// User space (left, bottom, right, top) → (x, y, w, h) fractions of the display.
    pub(super) fn to_display(&self, r: [f64; 4]) -> (f32, f32, f32, f32) {
        let c = self.c;
        let (w, h) = (c[2] - c[0], c[3] - c[1]);
        let map = |x: f64, y: f64| -> (f64, f64) {
            match self.rot {
                90 => ((y - c[1]) / h, (x - c[0]) / w),
                180 => ((c[2] - x) / w, (y - c[1]) / h),
                270 => ((c[3] - y) / h, (c[2] - x) / w),
                _ => ((x - c[0]) / w, (c[3] - y) / h),
            }
        };
        let (a, b) = (map(r[0], r[1]), map(r[2], r[3]));
        (a.0.min(b.0) as f32, a.1.min(b.1) as f32, (a.0 - b.0).abs() as f32, (a.1 - b.1).abs() as f32)
    }

    /// A point (fractions of the display) → user space.
    pub(super) fn point_to_user(&self, fx: f64, fy: f64) -> (f64, f64) {
        let c = self.c;
        let (w, h) = (c[2] - c[0], c[3] - c[1]);
        match self.rot {
            90 => (c[0] + fy * w, c[1] + fx * h),
            180 => (c[2] - fx * w, c[1] + fy * h),
            270 => (c[2] - fy * w, c[3] - fx * h),
            _ => (c[0] + fx * w, c[3] - fy * h),
        }
    }

    /// (x, y, w, h) fractions of the display → user space (left, bottom, right, top).
    pub(super) fn to_user(&self, b: [f32; 4]) -> [f64; 4] {
        let (p, q) = (self.point_to_user(b[0] as f64, b[1] as f64), self.point_to_user((b[0] + b[2]) as f64, (b[1] + b[3]) as f64));
        [p.0.min(q.0), p.1.min(q.1), p.0.max(q.0), p.1.max(q.1)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_and_user_space_agree_on_turned_pages() {
        for rot in [0, 90, 180, 270] {
            let g = Geometry { c: [0.0, 0.0, 600.0, 800.0], rot };
            let u = g.to_user([0.1, 0.2, 0.3, 0.05]);
            let d = g.to_display(u);
            assert!((d.0 - 0.1).abs() < 1e-5 && (d.1 - 0.2).abs() < 1e-5 && (d.2 - 0.3).abs() < 1e-5 && (d.3 - 0.05).abs() < 1e-5, "{rot}: {d:?}");
        }
    }
}
