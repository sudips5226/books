//! Writes `tests/fixtures/aligned.pdf`: the page of `math.pdf` with an
//! `align`-style block of three lines added below it, whose relation symbols
//! (=, =, ≥) stand one under the other, set in the same Computer Modern
//! fonts, with a line of text above and below. Positions follow TeX's spacing: a thick
//! space (5/18 em) around relations, a medium one (4/18 em) around binary
//! operators, superscripts in 7 pt raised 3.6 pt, 15 pt between baselines.
//!
//! cargo run -p pdf2word-core --example make_align_fixture -- \
//!     crates/core/tests/fixtures/math.pdf crates/core/tests/fixtures/aligned.pdf

use lopdf::{Document, Object, Stream};

/// A font of math.pdf by the end of its BaseFont, with its widths.
struct Font {
    res: String,
    first: i64,
    widths: Vec<f32>,
}

impl Font {
    fn find(doc: &Document, fonts: &lopdf::Dictionary, base: &str) -> Font {
        for (res, f) in fonts.iter() {
            let f = doc.dereference(f).unwrap().1.as_dict().unwrap();
            let name = f.get(b"BaseFont").unwrap().as_name().unwrap();
            if name.ends_with(base.as_bytes()) {
                let first = f.get(b"FirstChar").unwrap().as_i64().unwrap();
                let widths = doc.dereference(f.get(b"Widths").unwrap()).unwrap().1.as_array().unwrap();
                let widths = widths.iter().map(|w| w.as_float().unwrap_or_else(|_| w.as_i64().unwrap() as f32)).collect();
                return Font { res: String::from_utf8_lossy(res).into_owned(), first, widths };
            }
        }
        panic!("no font {base}");
    }

    fn width(&self, codes: &[u8], size: f32) -> f32 {
        codes.iter().map(|&c| self.widths[(c as i64 - self.first) as usize] * size / 1000.0).sum()
    }
}

/// Text drawn piece by piece from a pen position.
struct Line<'a> {
    ops: &'a mut String,
    x: f32,
    y: f32,
}

impl Line<'_> {
    fn put(&mut self, f: &Font, size: f32, codes: &[u8], rise: f32) -> &mut Self {
        // TeX fonts have no space: words are placed one by one.
        if let Some(sp) = codes.iter().position(|&c| c == b' ') {
            self.put(f, size, &codes[..sp], rise);
            self.x += size / 3.0;
            return self.put(f, size, &codes[sp + 1..], rise);
        }
        let hex: String = codes.iter().map(|c| format!("{c:02X}")).collect();
        self.ops.push_str(&format!("BT /{} {size} Tf {:.2} {:.2} Td <{hex}> Tj ET\n", f.res, self.x, self.y + rise));
        self.x += f.width(codes, size);
        self
    }

    fn skip(&mut self, d: f32) -> &mut Self {
        self.x += d;
        self
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (input, out) = (&args[1], &args[2]);
    let mut doc = Document::load(input).expect("math.pdf");
    let page = *doc.get_pages().values().next().unwrap();
    let res = doc.get_dictionary(page).unwrap().get(b"Resources").unwrap().clone();
    let res = doc.dereference(&res).unwrap().1.as_dict().unwrap().clone();
    let fonts = doc.dereference(res.get(b"Font").unwrap()).unwrap().1.as_dict().unwrap().clone();
    let rm = Font::find(&doc, &fonts, "CMR10");
    let mi = Font::find(&doc, &fonts, "CMMI10");
    let sy = Font::find(&doc, &fonts, "CMSY10");
    let r8 = Font::find(&doc, &fonts, "CMR8");

    let (s, sup) = (10.0, 7.0);
    let thick = 5.0 / 18.0 * s;
    let med = 4.0 / 18.0 * s;
    let rel_x = 270.0;
    let mut ops = String::new();
    let left = 125.8;
    Line { ops: &mut ops, x: left, y: 405.0 }.put(&rm, s, b"Aligned lines:", 0.0);
    // f(x) = (x + 1)^2
    let lhs = mi.width(b"f", s) + rm.width(b"(", s) + mi.width(b"x", s) + rm.width(b")", s);
    Line { ops: &mut ops, x: rel_x - thick - lhs, y: 375.0 }
        .put(&mi, s, b"f", 0.0)
        .put(&rm, s, b"(", 0.0)
        .put(&mi, s, b"x", 0.0)
        .put(&rm, s, b")", 0.0)
        .skip(thick)
        .put(&rm, s, b"=", 0.0)
        .skip(thick)
        .put(&rm, s, b"(", 0.0)
        .put(&mi, s, b"x", 0.0)
        .skip(med)
        .put(&rm, s, b"+", 0.0)
        .skip(med)
        .put(&rm, s, b"1)", 0.0)
        .put(&r8, sup, b"2", 3.6);
    //      = x^2 + 2x + 1
    Line { ops: &mut ops, x: rel_x, y: 360.0 }
        .put(&rm, s, b"=", 0.0)
        .skip(thick)
        .put(&mi, s, b"x", 0.0)
        .put(&r8, sup, b"2", 3.6)
        .skip(med)
        .put(&rm, s, b"+", 0.0)
        .skip(med)
        .put(&rm, s, b"2", 0.0)
        .put(&mi, s, b"x", 0.0)
        .skip(med)
        .put(&rm, s, b"+", 0.0)
        .skip(med)
        .put(&rm, s, b"1", 0.0);
    //      ≥ 2x + 1
    Line { ops: &mut ops, x: rel_x, y: 345.0 }
        .put(&sy, s, &[0x15], 0.0)
        .skip(thick)
        .put(&rm, s, b"2", 0.0)
        .put(&mi, s, b"x", 0.0)
        .skip(med)
        .put(&rm, s, b"+", 0.0)
        .skip(med)
        .put(&rm, s, b"1", 0.0);
    Line { ops: &mut ops, x: left, y: 315.0 }.put(&rm, s, b"That is all.", 0.0);

    // After what the page draws already.
    let content = doc.add_object(Stream::new(lopdf::dictionary! {}, ops.into_bytes()));
    let page_dict = doc.get_dictionary_mut(page).unwrap();
    let mut contents = match page_dict.get(b"Contents").unwrap().clone() {
        Object::Array(a) => a,
        other => vec![other],
    };
    contents.push(Object::Reference(content));
    page_dict.set("Contents", contents);
    doc.prune_objects();
    doc.compress();
    doc.save(out).unwrap();
}
