//! Checking an edit: the page is drawn before and after, and every change
//! outside the places the edits were meant to touch is reported, as is text
//! the edits did not concern that moved or changed. This catches the
//! failures that matter most when editing a PDF in place: a neighbouring
//! word shifted, a line lost, a picture disturbed.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use anyhow::anyhow;
use pdfium_render::prelude::*;

use super::{annotation_texts, page_comments, page_text, CommentChange, ImageChange, ObjPath, PageText, ShapeChange, TextEdit};

/// How well the edits of one page kept the rest of it.
#[derive(Clone, Debug, Default)]
pub struct PageQuality {
    pub page: usize,
    /// Areas that changed (fractions of the displayed page: x, y, w, h).
    pub changed: Vec<[f32; 4]>,
    /// Changed areas outside the places the edits were meant to touch.
    pub unexpected: Vec<[f32; 4]>,
    /// Share of the page's pixels that changed unexpectedly.
    pub unexpected_share: f32,
    /// Runs of text the edits did not concern, and those of them that are
    /// no longer where they were (their text).
    pub text_checked: usize,
    pub text_moved: Vec<String>,
    /// 100 = only what was meant to change changed.
    pub score: f32,
}

/// How well a set of edits kept the rest of the document.
#[derive(Clone, Debug, Default)]
pub struct EditQuality {
    pub pages: Vec<PageQuality>,
    /// The lowest page score.
    pub score: f32,
}

type Rect = [f32; 4];

fn union(a: Option<Rect>, b: Rect) -> Rect {
    match a {
        None => b,
        Some(a) => {
            let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
            let (x1, y1) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
            [x0, y0, x1 - x0, y1 - y0]
        }
    }
}

/// The box of the runs drawn by `objects`.
fn objects_box(pt: &PageText, objects: &[ObjPath]) -> Option<Rect> {
    let set: HashSet<&ObjPath> = objects.iter().collect();
    let mut out = None;
    for it in &pt.items {
        if it.objects.iter().any(|o| set.contains(o)) {
            out = Some(union(out, [it.x, it.y, it.w, it.h]));
        }
    }
    out
}

/// Where the edits of a page may change it, and whether they may change the
/// pages after it (text flowing on).
fn expected_areas(input: &Path, password: Option<&str>, page: usize, pt: &PageText, edits: &[&TextEdit]) -> (Vec<Rect>, bool) {
    let mut out = Vec::new();
    let mut flows = false;
    // A line band across the page, for text that may grow either way.
    let band = |r: Rect, up: f32, down: f32| [0.0, r[1] - r[3] * up, 1.0, r[3] * (1.0 + up + down)];
    for e in edits {
        match e {
            TextEdit::Replace { objects, .. } | TextEdit::Delete { objects, .. } | TextEdit::StyledRun { objects, .. } => {
                if let Some(r) = objects_box(pt, objects) {
                    out.push(band(r, 0.3, 0.3));
                }
            }
            TextEdit::Restyle { objects, change, .. } => {
                if let Some(r) = objects_box(pt, objects) {
                    let grow = change.size.map(|s| (s / (r[3] * pt.height).max(1.0)).max(1.0)).unwrap_or(1.0);
                    out.push(band(r, 0.3 + grow, 0.3 + grow));
                }
            }
            TextEdit::Move { objects, dx, dy, .. } => {
                if let Some(r) = objects_box(pt, objects) {
                    out.push(r);
                    out.push([r[0] + dx, r[1] + dy, r[2], r[3]]);
                }
            }
            TextEdit::Paragraph { objects, push_down, flow, format, .. } => {
                if let Some(r) = objects_box(pt, objects) {
                    let top = format.top.map(|t| t.min(r[1])).unwrap_or(r[1]);
                    let bottom = if *push_down || *flow { 1.0 } else { r[1] + r[3] * 3.0 };
                    out.push([0.0, top - r[3] * 0.1, 1.0, bottom - top + r[3] * 0.1]);
                    flows |= *flow;
                }
            }
            TextEdit::Cell { x, y, w, h, objects, .. } => {
                let r = objects_box(pt, objects).map(|o| union(Some(o), [*x, *y, *w, *h])).unwrap_or([*x, *y, *w, *h]);
                out.push([0.0, r[1], 1.0, 1.0 - r[1]]);
            }
            TextEdit::Insert { x, y, size, text, style, .. } => {
                let mut lines = text.lines().count().max(1) as f32;
                let w = style.width.filter(|w| *w > 0.0).unwrap_or(1.0 - x);
                if style.width.is_some() {
                    // Wrapped: about half an em a character, and a spare line.
                    let per_line = (w * pt.width / (size * 0.45)).max(1.0);
                    lines = text.lines().map(|l| (l.chars().count() as f32 / per_line).ceil().max(1.0)).sum::<f32>() + 1.0;
                }
                let h = size / pt.height.max(1.0);
                out.push([*x, y - h * 0.5, w + 0.01, h * (1.5 * lines + 1.0)]);
            }
            TextEdit::Outlined { y, h, .. } => out.push([0.0, y - h * 0.3, 1.0, h * 1.6]),
            // Invisible: nothing on the page changes.
            TextEdit::HiddenText { .. } => {}
            TextEdit::ScanText { at, .. } => {
                let q = at.corners(pt.width as f64, pt.height as f64, at.ascent as f64 * 0.3, at.ascent as f64 * 0.3);
                let x0 = q.iter().map(|p| p.0).fold(f64::MAX, f64::min);
                let (y0, y1) = (q.iter().map(|p| p.1).fold(f64::MAX, f64::min), q.iter().map(|p| p.1).fold(f64::MIN, f64::max));
                let (w, h) = (pt.width as f64, pt.height as f64);
                // New text may run on past the old line's end.
                out.push([(x0 / w) as f32, (y0 / h) as f32, (1.0 - x0 / w) as f32, ((y1 - y0) / h) as f32]);
            }
            TextEdit::Redact { x, y, w, h, .. } | TextEdit::InsertImage { x, y, w, h, .. } => out.push([*x, *y, *w, *h]),
            TextEdit::Story { frames, .. } => out.extend(frames.iter().filter(|f| f.page == page).map(|f| [f.x, f.y, f.w, f.h])),
            TextEdit::Shape { path, change, .. } => {
                if let Some(s) = pt.shapes.iter().find(|s| s.path == *path) {
                    let r = [s.x - 0.01, s.y - 0.01, s.w + 0.02, s.h + 0.02];
                    out.push(r);
                    if let ShapeChange::Move { dx, dy } = change {
                        out.push([r[0] + dx, r[1] + dy, r[2], r[3]]);
                    }
                }
            }
            // Links are not drawn.
            TextEdit::Link { .. } => {}
            TextEdit::Comment { change, .. } => match change {
                CommentChange::Note { x, y, .. } => out.push([x - 0.01, y - 0.01, 30.0 / pt.width.max(1.0), 32.0 / pt.height.max(1.0)]),
                CommentChange::Markup { boxes, .. } => out.extend(boxes.iter().map(|b| [b[0] - 0.005, b[1] - 0.005, b[2] + 0.01, b[3] + 0.01])),
                CommentChange::Color { annot, .. } | CommentChange::Delete { annot } => {
                    if let Some(c) = page_comments(input, password, Some(page)).ok().and_then(|v| v.into_iter().find(|c| c.annot == *annot)) {
                        out.push([c.x - 0.005, c.y - 0.005, c.w + 0.01, c.h + 0.01]);
                    }
                }
                // Answers, states and text are not drawn.
                CommentChange::Reply { .. } | CommentChange::State { .. } | CommentChange::Text { .. } => {}
            },
            TextEdit::Stamp { .. } => out.push([0.0, 0.0, 1.0, 1.0]),
            TextEdit::InsertShape { x, y, w, h, line_width, .. } => {
                let m = 0.01 + line_width / pt.width.max(1.0) * 4.0;
                out.push([x.min(x + w) - m, y.min(y + h) - m, w.abs() + 2.0 * m, h.abs() + 2.0 * m]);
            }
            TextEdit::Image { path, change, .. } => {
                if let Some(im) = pt.images.iter().find(|i| &i.path == path) {
                    out.push([im.x, im.y, im.w, im.h]);
                }
                if let ImageChange::Place { x, y, w, h } = change {
                    out.push([*x, *y, *w, *h]);
                }
            }
            TextEdit::AnnotationText { annot, .. } => {
                if let Some(a) = annotation_texts(input, password, Some(page)).ok().and_then(|v| v.into_iter().find(|a| a.annot == *annot)) {
                    out.push([a.x, a.y, a.w, a.h]);
                }
            }
        }
    }
    (out, flows)
}

/// Objects the edits name (their runs may change).
fn edited_objects(edits: &[&TextEdit]) -> HashSet<ObjPath> {
    let mut s = HashSet::new();
    for e in edits {
        let objs: &[ObjPath] = match e {
            TextEdit::Replace { objects, .. }
            | TextEdit::Delete { objects, .. }
            | TextEdit::Restyle { objects, .. }
            | TextEdit::Move { objects, .. }
            | TextEdit::Paragraph { objects, .. }
            | TextEdit::StyledRun { objects, .. }
            | TextEdit::Cell { objects, .. } => objects,
            _ => &[],
        };
        s.extend(objs.iter().cloned());
    }
    s
}

fn inside(r: &Rect, x: f32, y: f32) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

/// Changed cells of a page: (cells across, down, cell size in pixels, changed
/// cells with their changed-pixel counts). `None` when the page size changed.
/// Grid width and height in cells, and the changed cells (x, y, pixels).
type CellDiff = (u32, u32, Vec<(u32, u32, u32)>);

pub(super) fn diff(a: &image::RgbaImage, b: &image::RgbaImage, cell: u32) -> Option<CellDiff> {
    if a.dimensions() != b.dimensions() {
        return None;
    }
    let (w, h) = a.dimensions();
    let (cw, ch) = (w.div_ceil(cell), h.div_ceil(cell));
    let mut counts = vec![0u32; (cw * ch) as usize];
    for (x, y, p) in a.enumerate_pixels() {
        let q = b.get_pixel(x, y);
        if p.0.iter().zip(q.0).take(3).any(|(u, v)| (*u as i32 - v as i32).abs() > 48) {
            counts[((y / cell) * cw + x / cell) as usize] += 1;
        }
    }
    let cells = counts.iter().enumerate().filter(|(_, n)| **n > 0).map(|(i, n)| (i as u32 % cw, i as u32 / cw, *n)).collect();
    Some((cw, ch, cells))
}

/// Groups cells into boxes of touching cells (fractions of the page).
pub(super) fn boxes(cells: &[(u32, u32)], cw: u32, ch: u32) -> Vec<Rect> {
    let set: HashSet<(u32, u32)> = cells.iter().copied().collect();
    let mut seen: HashSet<(u32, u32)> = HashSet::new();
    let mut out = Vec::new();
    for &c in cells {
        if !seen.insert(c) {
            continue;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (c.0, c.1, c.0, c.1);
        let mut stack = vec![c];
        while let Some((x, y)) = stack.pop() {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1), (1, 1), (-1, -1), (1, -1), (-1, 1)] {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx < 0 || ny < 0 {
                    continue;
                }
                let n = (nx as u32, ny as u32);
                if set.contains(&n) && seen.insert(n) {
                    stack.push(n);
                }
            }
        }
        out.push([x0 as f32 / cw as f32, y0 as f32 / ch as f32, (x1 + 1 - x0) as f32 / cw as f32, (y1 + 1 - y0) as f32 / ch as f32]);
    }
    out
}

/// Compares `after` (the edited PDF) with `before` for `edits`: what changed
/// outside the places the edits were meant to touch, and which text the
/// edits did not concern moved.
pub fn check_edits(before: &Path, after: &Path, password: Option<&str>, edits: &[TextEdit], pdfium_path: Option<&Path>) -> anyhow::Result<EditQuality> {
    let pdfium = crate::load_pdfium(pdfium_path)?;
    let da = pdfium.load_pdf_from_file(before, password).map_err(|e| anyhow!("could not open {}: {e}", before.display()))?;
    let db = pdfium.load_pdf_from_file(after, password).map_err(|e| anyhow!("could not open {}: {e}", after.display()))?;
    let mut by_page: std::collections::BTreeMap<usize, Vec<&TextEdit>> = std::collections::BTreeMap::new();
    for e in edits {
        match e {
            TextEdit::Story { frames, .. } => {
                for p in frames.iter().map(|f| f.page).collect::<BTreeSet<_>>() {
                    by_page.entry(p).or_default().push(e);
                }
            }
            _ => by_page.entry(e.page()).or_default().push(e),
        }
    }
    let n = da.pages().len() as usize;
    let mut pages: BTreeSet<usize> = by_page.keys().copied().filter(|p| *p < n).collect();
    let mut out = EditQuality { pages: Vec::new(), score: 100.0 };
    let mut free_from: Option<usize> = None;
    let scale = 1.5;
    let cell = 6;
    // Pages with edits, then (for text flowing on) every later page is allowed to change.
    let first = pages.iter().next().copied();
    if let Some(f) = first {
        pages.extend(f..n.min(f + 3));
    }
    for page in pages {
        let list = by_page.get(&page).cloned().unwrap_or_default();
        let pt_before = page_text(before, password, page, pdfium_path)?;
        let pt_after = page_text(after, password, page, pdfium_path)?;
        let (mut areas, flows) = expected_areas(before, password, page, &pt_before, &list);
        if flows {
            free_from = Some(free_from.map_or(page + 1, |f: usize| f.min(page + 1)));
        }
        if free_from.is_some_and(|f| page >= f) {
            areas.push([0.0, 0.0, 1.0, 1.0]);
        }
        // Pixels.
        let pa = da.pages().get(page as PdfPageIndex)?;
        let pb = db.pages().get(page as PdfPageIndex)?;
        let ta = crate::extract::PageTransform::new(&pa);
        let tb = crate::extract::PageTransform::new(&pb);
        let ia = ta.render_with(&pa, scale, true)?.to_rgba8();
        let ib = tb.render_with(&pb, scale, true)?.to_rgba8();
        let mut q = PageQuality { page, ..Default::default() };
        let total = (ia.width() * ia.height()).max(1) as f32;
        match diff(&ia, &ib, cell) {
            None => {
                q.changed = vec![[0.0, 0.0, 1.0, 1.0]];
                if !areas.iter().any(|a| a[2] >= 0.99 && a[3] >= 0.99) {
                    q.unexpected = q.changed.clone();
                    q.unexpected_share = 1.0;
                }
            }
            Some((cw, ch, cells)) => {
                let all: Vec<(u32, u32)> = cells.iter().map(|c| (c.0, c.1)).collect();
                q.changed = boxes(&all, cw, ch);
                // A cell is expected when its centre is in an expected area
                // (widened by a cell for antialiasing at the edges).
                let pad = (1.5 / cw as f32, 1.5 / ch as f32);
                let expected = |x: u32, y: u32| {
                    let (fx, fy) = ((x as f32 + 0.5) / cw as f32, (y as f32 + 0.5) / ch as f32);
                    areas.iter().any(|a| inside(&[a[0] - pad.0, a[1] - pad.1, a[2] + 2.0 * pad.0, a[3] + 2.0 * pad.1], fx, fy))
                };
                let bad: Vec<(u32, u32, u32)> = cells.into_iter().filter(|c| !expected(c.0, c.1)).collect();
                q.unexpected_share = bad.iter().map(|c| c.2).sum::<u32>() as f32 / total;
                q.unexpected = boxes(&bad.iter().map(|c| (c.0, c.1)).collect::<Vec<_>>(), cw, ch);
            }
        }
        // Text the edits did not concern: same text at the same place.
        let edited = edited_objects(&list);
        let tol = (1.0 / pt_before.width.max(1.0), 1.0 / pt_before.height.max(1.0));
        let mut used = vec![false; pt_after.items.len()];
        for it in &pt_before.items {
            if it.objects.iter().any(|o| edited.contains(o)) || areas.iter().any(|a| inside(a, it.x + it.w / 2.0, it.y + it.h / 2.0)) {
                continue;
            }
            q.text_checked += 1;
            let found = pt_after.items.iter().enumerate().position(|(k, b)| !used[k] && b.text == it.text && (b.x - it.x).abs() <= tol.0 && (b.y - it.y).abs() <= tol.1);
            match found {
                Some(k) => used[k] = true,
                None => q.text_moved.push(it.text.clone()),
            }
        }
        let kept = if q.text_checked == 0 { 1.0 } else { 1.0 - q.text_moved.len() as f32 / q.text_checked as f32 };
        q.score = (100.0 * kept * (1.0 - (q.unexpected_share * 200.0).min(1.0))).clamp(0.0, 100.0);
        out.score = out.score.min(q.score);
        out.pages.push(q);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_group_into_boxes() {
        let b = boxes(&[(0, 0), (1, 0), (1, 1), (5, 5)], 10, 10);
        assert_eq!(b.len(), 2);
        assert!(b.iter().any(|r| (r[0] - 0.0).abs() < 1e-6 && (r[2] - 0.2).abs() < 1e-6 && (r[3] - 0.2).abs() < 1e-6));
        assert!(b.iter().any(|r| (r[0] - 0.5).abs() < 1e-6 && (r[2] - 0.1).abs() < 1e-6));
    }

    #[test]
    fn pixel_differences() {
        let a = image::RgbaImage::from_pixel(12, 12, image::Rgba([255, 255, 255, 255]));
        let mut b = a.clone();
        b.put_pixel(7, 1, image::Rgba([0, 0, 0, 255]));
        b.put_pixel(8, 8, image::Rgba([250, 250, 250, 255]));
        let (cw, ch, cells) = diff(&a, &b, 6).unwrap();
        assert_eq!((cw, ch), (2, 2));
        assert_eq!(cells, vec![(1, 0, 1)], "faint differences are ignored");
        assert!(diff(&a, &image::RgbaImage::new(10, 12), 6).is_none());
    }
}
