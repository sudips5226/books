//! Type 1 and CFF fonts rebuilt as TrueType.
//!
//! Word embeds only TrueType outlines, while LaTeX and print PDFs mostly carry
//! Type 1 (`FontFile`) or CFF (`FontFile3`) programs. Their glyphs are drawn
//! here (Type 1 charstrings with `read-fonts`, CFF with `ttf-parser`), the
//! cubic curves turned into quadratic ones within half a font unit, and
//! written as a `glyf` font with the metrics the PDF gives. Only the glyphs
//! the caller asks for are kept (glyph 0 is `.notdef`); `cmap`, `name` and the
//! style bits are added afterwards by [`crate::embed::rebuild_font`].

use std::collections::BTreeMap;

/// A glyph: closed contours of quadratic points (x, y, on curve), in font units.
#[derive(Clone, Debug, Default)]
pub struct Glyph {
    pub contours: Vec<Vec<(f32, f32, bool)>>,
    pub advance: f32,
}

/// Collects a glyph's outline as quadratic contours.
#[derive(Default)]
pub struct QuadPen {
    contours: Vec<Vec<(f32, f32, bool)>>,
    current: Vec<(f32, f32, bool)>,
    last: (f32, f32),
}

/// How far (font units) a quadratic piece may stray from the cubic curve.
const TOLERANCE: f32 = 0.5;

impl QuadPen {
    pub fn move_to(&mut self, x: f32, y: f32) {
        self.finish();
        self.current.push((x, y, true));
        self.last = (x, y);
    }

    pub fn line_to(&mut self, x: f32, y: f32) {
        if self.current.is_empty() {
            self.current.push((self.last.0, self.last.1, true));
        }
        self.current.push((x, y, true));
        self.last = (x, y);
    }

    pub fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        if self.current.is_empty() {
            self.current.push((self.last.0, self.last.1, true));
        }
        self.current.push((cx, cy, false));
        self.current.push((x, y, true));
        self.last = (x, y);
    }

    pub fn curve_to(&mut self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32) {
        let p0 = self.last;
        let (c1, c2, p3) = ((c1x, c1y), (c2x, c2y), (x, y));
        // The third difference bounds how far one quadratic can be from the cubic.
        let d = (p3.0 - 3.0 * c2.0 + 3.0 * c1.0 - p0.0, p3.1 - 3.0 * c2.1 + 3.0 * c1.1 - p0.1);
        let err = 3f32.sqrt() / 36.0 * (d.0 * d.0 + d.1 * d.1).sqrt();
        let n = ((err / TOLERANCE).cbrt().ceil() as usize).clamp(1, 32);
        let at = |t: f32| {
            let u = 1.0 - t;
            let (a, b, c, e) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            (a * p0.0 + b * c1.0 + c * c2.0 + e * p3.0, a * p0.1 + b * c1.1 + c * c2.1 + e * p3.1)
        };
        let slope = |t: f32| {
            let u = 1.0 - t;
            let (a, b, c) = (3.0 * u * u, 6.0 * u * t, 3.0 * t * t);
            (a * (c1.0 - p0.0) + b * (c2.0 - c1.0) + c * (p3.0 - c2.0), a * (c1.1 - p0.1) + b * (c2.1 - c1.1) + c * (p3.1 - c2.1))
        };
        for i in 0..n {
            let (t0, t1) = (i as f32 / n as f32, (i + 1) as f32 / n as f32);
            let h = (t1 - t0) / 3.0;
            let (s, e) = (at(t0), if i + 1 == n { p3 } else { at(t1) });
            let (d0, d1) = (slope(t0), slope(t1));
            let a = (s.0 + h * d0.0, s.1 + h * d0.1);
            let b = (e.0 - h * d1.0, e.1 - h * d1.1);
            let q = ((3.0 * (a.0 + b.0) - s.0 - e.0) / 4.0, (3.0 * (a.1 + b.1) - s.1 - e.1) / 4.0);
            self.quad_to(q.0, q.1, e.0, e.1);
        }
    }

    pub fn close(&mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        let mut c = std::mem::take(&mut self.current);
        if c.len() > 1 {
            let (f, l) = (c[0], c[c.len() - 1]);
            if l.2 && (f.0 - l.0).abs() < 1e-3 && (f.1 - l.1).abs() < 1e-3 {
                c.pop();
            }
        }
        if c.len() >= 3 {
            // TrueType fills clockwise outer contours; PostScript draws them
            // counter-clockwise.
            c.reverse();
            self.contours.push(c);
        }
    }

    /// The contours drawn so far.
    pub fn into_contours(mut self) -> Vec<Vec<(f32, f32, bool)>> {
        self.finish();
        self.contours
    }
}

impl ttf_parser::OutlineBuilder for QuadPen {
    fn move_to(&mut self, x: f32, y: f32) {
        QuadPen::move_to(self, x, y)
    }
    fn line_to(&mut self, x: f32, y: f32) {
        QuadPen::line_to(self, x, y)
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        QuadPen::quad_to(self, x1, y1, x, y)
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        QuadPen::curve_to(self, x1, y1, x2, y2, x, y)
    }
    fn close(&mut self) {
        QuadPen::close(self)
    }
}

impl read_fonts::model::pen::OutlinePen for QuadPen {
    fn move_to(&mut self, x: f32, y: f32) {
        QuadPen::move_to(self, x, y)
    }
    fn line_to(&mut self, x: f32, y: f32) {
        QuadPen::line_to(self, x, y)
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        QuadPen::quad_to(self, cx0, cy0, x, y)
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        QuadPen::curve_to(self, cx0, cy0, cx1, cy1, x, y)
    }
    fn close(&mut self) {
        QuadPen::close(self)
    }
}

/// Font-wide values for [`build`].
#[derive(Clone, Debug)]
pub struct FontInfo {
    pub upem: u16,
    pub ascent: i16,
    pub descent: i16,
    pub italic_angle: f32,
    pub fixed_pitch: bool,
}

fn be16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_be_bytes());
}

fn bei16(v: &mut Vec<u8>, x: i16) {
    v.extend_from_slice(&x.to_be_bytes());
}

fn be32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_be_bytes());
}

/// One simple glyph in `glyf` form, with its bounds.
fn glyph_data(g: &[Vec<(i16, i16, bool)>]) -> (Vec<u8>, [i16; 4]) {
    let pts: Vec<&(i16, i16, bool)> = g.iter().flatten().collect();
    if pts.is_empty() {
        return (Vec::new(), [0; 4]);
    }
    let b = pts.iter().fold([i16::MAX, i16::MAX, i16::MIN, i16::MIN], |b, p| [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)]);
    let mut out = Vec::new();
    bei16(&mut out, g.len() as i16);
    for v in b {
        bei16(&mut out, v);
    }
    let mut end = 0usize;
    for c in g {
        end += c.len();
        be16(&mut out, (end - 1) as u16);
    }
    be16(&mut out, 0); // no instructions
    let (mut flags, mut xs, mut ys) = (Vec::new(), Vec::new(), Vec::new());
    let (mut px, mut py) = (0i32, 0i32);
    for p in &pts {
        let mut f = p.2 as u8;
        let (dx, dy) = (p.0 as i32 - px, p.1 as i32 - py);
        (px, py) = (p.0 as i32, p.1 as i32);
        for (d, short, same, buf) in [(dx, 0x02u8, 0x10u8, &mut xs), (dy, 0x04, 0x20, &mut ys)] {
            if d == 0 {
                f |= same;
            } else if d.abs() < 256 {
                f |= short | if d > 0 { same } else { 0 };
                buf.push(d.unsigned_abs() as u8);
            } else {
                buf.extend_from_slice(&(d as i16).to_be_bytes());
            }
        }
        flags.push(f);
    }
    out.extend(flags);
    out.extend(xs);
    out.extend(ys);
    while out.len() % 4 != 0 {
        out.push(0);
    }
    (out, b)
}

/// Writes `glyphs` (glyph 0 is `.notdef`) as a TrueType font with `head`,
/// `hhea`, `hmtx`, `maxp`, `glyf`, `loca`, `OS/2` and `post` tables.
pub fn build(glyphs: &[Glyph], info: &FontInfo) -> Vec<u8> {
    let rounded: Vec<Vec<Vec<(i16, i16, bool)>>> = glyphs
        .iter()
        .map(|g| g.contours.iter().map(|c| c.iter().map(|p| (p.0.round().clamp(-32768.0, 32767.0) as i16, p.1.round().clamp(-32768.0, 32767.0) as i16, p.2)).collect()).collect())
        .collect();
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    let mut bounds = Vec::new();
    for g in &rounded {
        be32(&mut loca, glyf.len() as u32);
        let (d, b) = glyph_data(g);
        glyf.extend(d);
        bounds.push((b, !g.is_empty()));
    }
    be32(&mut loca, glyf.len() as u32);
    let drawn: Vec<[i16; 4]> = bounds.iter().filter(|b| b.1).map(|b| b.0).collect();
    let fb = drawn.iter().fold([0i16, info.descent, 0, info.ascent], |a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
    let adv: Vec<u16> = glyphs.iter().map(|g| g.advance.round().clamp(0.0, 65535.0) as u16).collect();

    let mut head = Vec::new();
    be32(&mut head, 0x0001_0000);
    be32(&mut head, 0x0001_0000);
    be32(&mut head, 0); // checkSumAdjustment, set when writing
    be32(&mut head, 0x5F0F_3CF5);
    be16(&mut head, 0x000B); // baseline and left sidebearing at 0, integer scaling
    be16(&mut head, info.upem);
    head.extend_from_slice(&[0; 16]); // created, modified
    for v in fb {
        bei16(&mut head, v);
    }
    be16(&mut head, 0); // macStyle (set later)
    be16(&mut head, 8);
    bei16(&mut head, 2);
    bei16(&mut head, 1); // long loca offsets
    bei16(&mut head, 0);

    let mut hhea = Vec::new();
    be32(&mut hhea, 0x0001_0000);
    bei16(&mut hhea, info.ascent);
    bei16(&mut hhea, info.descent);
    bei16(&mut hhea, 0);
    be16(&mut hhea, adv.iter().copied().max().unwrap_or(0));
    let lsb_min = bounds.iter().filter(|b| b.1).map(|b| b.0[0]).min().unwrap_or(0);
    let rsb_min = bounds.iter().zip(&adv).filter(|(b, _)| b.1).map(|(b, a)| *a as i32 - b.0[2] as i32).min().unwrap_or(0);
    let extent = bounds.iter().filter(|b| b.1).map(|b| b.0[2]).max().unwrap_or(0);
    bei16(&mut hhea, lsb_min);
    bei16(&mut hhea, rsb_min.clamp(-32768, 32767) as i16);
    bei16(&mut hhea, extent);
    let slope = info.italic_angle.to_radians().tan();
    if slope.abs() > 1e-4 {
        bei16(&mut hhea, 1000);
        bei16(&mut hhea, (-slope * 1000.0).round() as i16);
    } else {
        bei16(&mut hhea, 1);
        bei16(&mut hhea, 0);
    }
    hhea.extend_from_slice(&[0; 12]); // caretOffset, reserved, metricDataFormat
    be16(&mut hhea, glyphs.len() as u16);

    let mut hmtx = Vec::new();
    for (b, a) in bounds.iter().zip(&adv) {
        be16(&mut hmtx, *a);
        bei16(&mut hmtx, if b.1 { b.0[0] } else { 0 });
    }

    let mut maxp = Vec::new();
    be32(&mut maxp, 0x0001_0000);
    be16(&mut maxp, glyphs.len() as u16);
    be16(&mut maxp, rounded.iter().map(|g| g.iter().map(|c| c.len()).sum::<usize>()).max().unwrap_or(0) as u16);
    be16(&mut maxp, rounded.iter().map(|g| g.len()).max().unwrap_or(0) as u16);
    for v in [0u16, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0] {
        be16(&mut maxp, v);
    }

    let mut post = Vec::new();
    be32(&mut post, 0x0003_0000);
    be32(&mut post, (info.italic_angle * 65536.0).round() as i32 as u32);
    bei16(&mut post, -((info.upem / 10) as i16));
    bei16(&mut post, (info.upem / 20) as i16);
    be32(&mut post, info.fixed_pitch as u32);
    post.extend_from_slice(&[0; 16]);

    let mut tables: BTreeMap<[u8; 4], Vec<u8>> = BTreeMap::new();
    tables.insert(*b"head", head);
    tables.insert(*b"hhea", hhea);
    tables.insert(*b"hmtx", hmtx);
    tables.insert(*b"maxp", maxp);
    tables.insert(*b"glyf", glyf);
    tables.insert(*b"loca", loca);
    tables.insert(*b"post", post);
    tables.insert(*b"OS/2", os2(info, &adv, fb));
    crate::embed::write_font(&tables)
}

/// An `OS/2` table: editable embedding (the font came embedded in the PDF).
fn os2(info: &FontInfo, adv: &[u16], fb: [i16; 4]) -> Vec<u8> {
    let mut t = Vec::new();
    be16(&mut t, 3);
    let used: Vec<u32> = adv.iter().filter(|a| **a > 0).map(|a| *a as u32).collect();
    bei16(&mut t, used.iter().sum::<u32>().checked_div(used.len() as u32).unwrap_or(info.upem as u32 / 2) as i16);
    be16(&mut t, 400);
    be16(&mut t, 5);
    be16(&mut t, 0x0008); // fsType: editable embedding
    let u = info.upem as i32;
    for v in [u * 7 / 10, u * 13 / 20, 0, u * 7 / 50, u * 7 / 10, u * 13 / 20, 0, u * 12 / 25, u / 20, u / 4] {
        bei16(&mut t, v as i16); // sub/superscript sizes and offsets, strikeout
    }
    bei16(&mut t, 0); // family class
    t.extend_from_slice(&[0; 10]); // panose
    be32(&mut t, 1); // Basic Latin
    be32(&mut t, 0);
    be32(&mut t, 0);
    be32(&mut t, 0);
    t.extend_from_slice(b"PDF2");
    be16(&mut t, 0x40); // fsSelection (set later)
    be16(&mut t, 0x20);
    be16(&mut t, 0xFFFF);
    bei16(&mut t, info.ascent);
    bei16(&mut t, info.descent);
    bei16(&mut t, 0);
    be16(&mut t, fb[3].max(info.ascent).max(0) as u16);
    be16(&mut t, (-(fb[1].min(info.descent) as i32)).clamp(0, 65535) as u16);
    be32(&mut t, 1); // Latin 1
    be32(&mut t, 0);
    bei16(&mut t, (u / 2) as i16); // x height
    bei16(&mut t, (u * 7 / 10) as i16); // cap height
    be16(&mut t, 0);
    be16(&mut t, 0x20);
    be16(&mut t, 1);
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubics_become_close_quadratics() {
        let mut pen = QuadPen::default();
        pen.move_to(0.0, 0.0);
        pen.curve_to(0.0, 552.0, 448.0, 1000.0, 1000.0, 1000.0);
        pen.line_to(1000.0, 0.0);
        pen.close();
        let c = pen.into_contours();
        assert_eq!(c.len(), 1);
        // Every on-curve point lies on the quarter circle-like cubic or the lines.
        let cubic = |t: f32| {
            let u = 1.0 - t;
            (3.0 * u * t * t * 448.0 + t * t * t * 1000.0, 3.0 * u * u * t * 552.0 + 3.0 * u * t * t * 1000.0 + t * t * t * 1000.0)
        };
        let samples: Vec<(f32, f32)> = (0..=1000).map(|i| cubic(i as f32 / 1000.0)).collect();
        // Points of the quadratic pieces are within the tolerance of the cubic.
        let pts = &c[0];
        let n = pts.len();
        for i in 0..n {
            let (a, b, e) = (pts[i], pts[(i + 1) % n], pts[(i + 2) % n]);
            if !(a.2 && !b.2 && e.2) {
                continue;
            }
            for k in 0..=10 {
                let t = k as f32 / 10.0;
                let u = 1.0 - t;
                let q = (u * u * a.0 + 2.0 * u * t * b.0 + t * t * e.0, u * u * a.1 + 2.0 * u * t * b.1 + t * t * e.1);
                let d = samples.iter().map(|s| ((s.0 - q.0).powi(2) + (s.1 - q.1).powi(2)).sqrt()).fold(f32::MAX, f32::min);
                assert!(d < 1.0, "a quadratic piece strays {d} units from the curve");
            }
        }
    }

    #[test]
    fn built_fonts_parse_and_keep_outlines() {
        let mut pen = QuadPen::default();
        pen.move_to(100.0, 0.0);
        pen.line_to(100.0, 700.0);
        pen.line_to(400.0, 700.0);
        pen.curve_to(500.0, 700.0, 550.0, 600.0, 550.0, 500.0);
        pen.line_to(550.0, 0.0);
        pen.close();
        let glyphs = vec![Glyph { contours: Vec::new(), advance: 500.0 }, Glyph { contours: pen.into_contours(), advance: 650.0 }];
        let info = FontInfo { upem: 1000, ascent: 750, descent: -250, italic_angle: 0.0, fixed_pitch: false };
        let data = build(&glyphs, &info);
        let face = ttf_parser::Face::parse(&data, 0).unwrap();
        assert_eq!(face.number_of_glyphs(), 2);
        assert_eq!(face.glyph_hor_advance(ttf_parser::GlyphId(1)), Some(650));
        let b = face.glyph_bounding_box(ttf_parser::GlyphId(1)).unwrap();
        assert_eq!((b.x_min, b.y_min, b.x_max, b.y_max), (100, 0, 550, 700));
        assert!(face.glyph_bounding_box(ttf_parser::GlyphId(0)).is_none());
    }
}
