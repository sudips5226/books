//! Writes `tests/fixtures/cff.pdf`: two lines set in subsets of two OpenType
//! CFF fonts (Inter Regular and Bold, SIL Open Font License), the first
//! embedded as an OpenType font (`FontFile3 /OpenType`), the second as bare
//! CID-keyed CFF (`FontFile3 /CIDFontType0C`), both with Identity-H and a
//! ToUnicode map.
//!
//! cargo run -p pdf2word-core --example make_cff_fixture -- \
//!     /usr/share/fonts/opentype/inter/Inter-Regular.otf \
//!     /usr/share/fonts/opentype/inter/Inter-Bold.otf crates/core/tests/fixtures/cff.pdf

use lopdf::{dictionary, Document, Object, Stream};

const LINES: [&str; 2] = ["Rebuilt outlines: quick brown fox, 0123456789.", "Bold CFF text keeps its own shapes."];

fn font(doc: &mut Document, path: &str, text: &str, bare: bool, tag: &str) -> lopdf::ObjectId {
    let data = std::fs::read(path).expect("font file");
    let face = ttf_parser::Face::parse(&data, 0).expect("font");
    let mut chars: Vec<char> = text.chars().collect();
    chars.sort();
    chars.dedup();
    let mut glyphs = vec![0u16];
    glyphs.extend(chars.iter().map(|c| face.glyph_index(*c).expect("glyph").0));
    let mapper = subsetter::GlyphRemapper::new_from_glyphs(&glyphs);
    let sub = subsetter::subset(&data, 0, &mapper).expect("subset");
    let program = if bare {
        let f = ttf_parser::Face::parse(&sub, 0).unwrap();
        f.raw_face().table(ttf_parser::Tag::from_bytes(b"CFF ")).unwrap().to_vec()
    } else {
        sub
    };
    let upem = face.units_per_em() as f32;
    let k = 1000.0 / upem;
    let ps = face.names().into_iter().find(|n| n.name_id == ttf_parser::name_id::POST_SCRIPT_NAME).and_then(|n| n.to_string()).unwrap_or_else(|| "Inter".into());
    let mut widths = Vec::new();
    let mut cmap = String::new();
    for c in &chars {
        let g = face.glyph_index(*c).unwrap();
        let cid = mapper.get(g.0).unwrap();
        let w = face.glyph_hor_advance(g).unwrap_or(0) as f32 * k;
        widths.push(Object::Integer(cid as i64));
        widths.push(Object::Array(vec![Object::Integer(w.round() as i64)]));
        cmap.push_str(&format!("<{cid:04X}> <{:04X}>\n", *c as u32));
    }
    let to_unicode = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n/CMapName /Adobe-Identity-UCS def /CMapType 2 def\n\
         1 begincodespacerange <0000> <FFFF> endcodespacerange\n{} beginbfchar\n{cmap}endbfchar\nendcmap CMapName currentdict /CMap defineresource pop end end",
        chars.len()
    );
    let tu = doc.add_object(Stream::new(dictionary! {}, to_unicode.into_bytes()));
    let file = doc.add_object(Stream::new(dictionary! { "Subtype" => if bare { "CIDFontType0C" } else { "OpenType" } }, program));
    let bb = face.global_bounding_box();
    let name = format!("{tag}+{ps}");
    let desc = doc.add_object(dictionary! {
        "Type" => "FontDescriptor", "FontName" => Object::Name(name.clone().into_bytes()), "Flags" => 32,
        "FontBBox" => vec![((bb.x_min as f32) * k).into(), ((bb.y_min as f32) * k).into(), ((bb.x_max as f32) * k).into(), ((bb.y_max as f32) * k).into()],
        "ItalicAngle" => 0, "Ascent" => (face.ascender() as f32 * k).round() as i64, "Descent" => (face.descender() as f32 * k).round() as i64,
        "CapHeight" => 700, "StemV" => 80, "FontFile3" => file,
    });
    let cid_font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "CIDFontType0", "BaseFont" => Object::Name(name.clone().into_bytes()),
        "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"), "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
        "FontDescriptor" => desc, "DW" => 0, "W" => widths,
    });
    doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "BaseFont" => Object::Name(name.into_bytes()), "Encoding" => "Identity-H",
        "DescendantFonts" => vec![cid_font.into()], "ToUnicode" => tu,
    })
}

fn hex(path: &str, text: &str) -> String {
    let data = std::fs::read(path).unwrap();
    let face = ttf_parser::Face::parse(&data, 0).unwrap();
    let mut chars: Vec<char> = text.chars().collect();
    chars.sort();
    chars.dedup();
    let mut glyphs = vec![0u16];
    glyphs.extend(chars.iter().map(|c| face.glyph_index(*c).unwrap().0));
    let mapper = subsetter::GlyphRemapper::new_from_glyphs(&glyphs);
    text.chars().map(|c| format!("{:04X}", mapper.get(face.glyph_index(c).unwrap().0).unwrap())).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (regular, bold, out) = (&args[1], &args[2], &args[3]);
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let f1 = font(&mut doc, regular, LINES[0], false, "AAAAAA");
    let f2 = font(&mut doc, bold, LINES[1], true, "BBBBBB");
    let content = format!("BT /F1 18 Tf 72 700 Td <{}> Tj ET\nBT /F2 18 Tf 72 670 Td <{}> Tj ET\n", hex(regular, LINES[0]), hex(bold, LINES[1]));
    let c = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => c, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => f1, "F2" => f2 } },
    });
    doc.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", cat);
    doc.compress();
    doc.save(out).unwrap();
}
